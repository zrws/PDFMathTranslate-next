mod actions;
mod advanced;
mod backend;
mod data_dir;
mod frames;
mod imports;
mod locations;
mod state;
mod storage;
mod tasks;
mod update;
mod window;
#[cfg(test)]
mod workflow;

use anyhow::{Context, Result, ensure};
use backend::{Api, Server};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use storage::Outbox;
use tasks::Tasks;
use tokio::{
    sync::{
        mpsc::{Receiver, Sender},
        oneshot,
    },
    task::JoinHandle,
    time::{sleep, timeout},
};
use update::{Package, Release};
use window::Output;

const GLOSSARY_PAGE_SIZE: u64 = 25;

fn main() {
    if let Err(e) = window::run() {
        window::alert(&e.to_string());
    }
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn escape(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

struct Request {
    id: u64,
    action: String,
    data: Value,
    files: Vec<PathBuf>,
    preview_stop: Option<oneshot::Receiver<()>>,
}
enum Message {
    Request(Request),
    Event(u64, Value),
    Offline(u64),
    Connected(u64),
    Preview(u64, Result<Value>),
    Probe(u64, bool, Result<Value>),
    AutoCheck,
    Checked(u64, Result<Option<Package>>),
    Progress(u64),
    Downloaded(Result<PathBuf>),
    ImportProgress(usize),
    Imported(imports::Batch),
    Flush,
}
struct Pending {
    id: u64,
    handle: JoinHandle<()>,
}
struct App {
    root: PathBuf,
    home: PathBuf,
    release: Release,
    state: Value,
    saved_options: state::SavedJobOptions,
    key: String,
    revision: u64,
    tasks: Tasks,
    locations: locations::Locations,
    outbox: Option<Outbox>,
    server: Option<Server>,
    events: Option<JoinHandle<()>>,
    epoch: u64,
    preview: Option<Pending>,
    probe: Option<Pending>,
    package: Option<Package>,
    download: Option<PathBuf>,
    pending_update: Option<update::PendingUpdate>,
    updating: bool,
    tx: Sender<Message>,
    output: Output,
    connected: bool,
    dirty: bool,
}

impl App {
    fn new(root: PathBuf, home: PathBuf, tx: Sender<Message>, output: Output) -> Self {
        let release = Release::read(&root);
        let state = state::initial(&home, &release);
        let locations = locations::Locations::load(&home, backend::downloads(&root, &home));
        Self {
            root,
            home,
            release,
            state,
            saved_options: state::SavedJobOptions::default(),
            key: String::new(),
            revision: 0,
            tasks: Tasks::default(),
            locations,
            outbox: None,
            server: None,
            events: None,
            epoch: 0,
            preview: None,
            probe: None,
            package: None,
            download: None,
            pending_update: None,
            updating: false,
            tx,
            output,
            connected: false,
            dirty: false,
        }
    }

    fn api(&self) -> Result<Api> {
        ensure!(self.state["ready"] == true, "请等待翻译服务就绪。");
        Ok(self.server.as_ref().context("翻译服务未启动")?.api.clone())
    }
    fn unsaved_edits(&self) -> bool {
        state::channel_dirty(&self.state, &self.key)
            || self.saved_options.unsaved(&self.state)
            || self.state["advancedDirty"] == true
    }
    fn publish(&mut self) {
        if self.connected {
            state::derived(&mut self.state);
            self.state["optionsDirty"] = json!(self.saved_options.changed(&self.state));
            self.state["channelDirty"] = json!(state::channel_dirty(&self.state, &self.key));
            self.state["unsavedEdits"] = json!(self.unsaved_edits());
            self.tasks.sync_view(&mut self.state);
            self.output.state(&self.state, &self.tasks.table);
        }
    }
    fn reply(&self, id: u64, result: Result<Value>) {
        if id == 0 {
            return;
        }
        let ok = result.is_ok();
        let data = result.unwrap_or_else(|e| json!(e.to_string()));
        let mut reply = json!({"type":"reply","ok":ok,"id":id});
        // Move large preview strings into the frame, without a JSON clone.
        reply["data"] = data;
        self.output.emit(reply);
    }
    fn cancel(&mut self, probe: bool) {
        let pending = if probe {
            self.probe.take()
        } else {
            self.preview.take()
        };
        if let Some(job) = pending {
            job.handle.abort();
            if probe {
                self.state["channelState"] = json!("配置已改变，已取消旧探测。");
            }
            self.reply(
                job.id,
                Ok(if probe {
                    json!({"success":false})
                } else {
                    Value::Null
                }),
            );
        }
    }
    async fn start(&mut self) -> Result<()> {
        self.cancel(true);
        self.cancel(false);
        if let Some(events) = self.events.take() {
            events.abort();
        }
        self.epoch += 1;
        self.state["ready"] = json!(false);
        self.state["serviceState"] = json!("正在启动本机翻译服务…");
        self.state["syncState"] = json!("等待服务");
        self.publish();
        if let Some(server) = self.server.take() {
            server.stop().await;
        }
        let (progress, migration) = oneshot::channel();
        let (root, home) = (self.root.clone(), self.home.clone());
        let mut start = std::pin::pin!(Server::start(&root, &home, progress));
        let server = tokio::select! {
            result = timeout(Duration::from_secs(45), &mut start) => result.context("启动服务超时")??,
            Ok(()) = migration => {
                self.state["serviceState"] = json!("正在迁移并校验历史文档，大批文件可能需要几分钟…");
                self.publish();
                timeout(Duration::from_secs(15 * 60), &mut start).await
                    .context("迁移历史文档超时，原件已保留。请检查磁盘后重试。")??
            }
        };
        let api = server.api.clone();
        self.outbox = Some(Outbox::load(&self.home)?);
        state::settings(&mut self.state, &api.get("api/settings").await?);
        self.saved_options = state::SavedJobOptions::capture(&self.state);
        state::prefs(&mut self.state, &api.get("api/prefs").await?);
        self.revision = state::channels(
            &mut self.state,
            &mut self.key,
            &api.get("api/channels").await?,
        )?;
        state::assets(&mut self.state, &api.get("api/assets/status").await?);
        self.events = Some(tokio::spawn(api.events(self.tx.clone(), self.epoch)));
        self.server = Some(server);
        self.state["serviceState"] = json!("翻译服务已就绪");
        self.state["ready"] = json!(true);
        self.resume(false).await;
        Ok(())
    }
    async fn initialize(&mut self) {
        if let Err(e) = self.start().await {
            self.state["serviceState"] = json!("服务未就绪 · 请在设置中重试启动");
            self.state["notice"] = json!(format!("启动失败，{e}"));
        }
        self.publish();
    }
    fn check(&mut self, id: u64) -> Result<()> {
        ensure!(!self.updating, "更新操作进行中");
        let Release::Installed(version) = &self.release else {
            self.state["notice"] = json!(self.release.status());
            return Ok(());
        };
        let version = version.clone();
        ensure!(self.download.is_none(), "更新已下载，请直接安装。");
        self.updating = true;
        self.package = None;
        self.download = None;
        self.state["canInstallUpdate"] = json!(false);
        self.state["canDownloadUpdate"] = json!(false);
        self.state["updateState"] = json!("正在检查更新…");
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = timeout(Duration::from_secs(15), update::check(&version))
                .await
                .context("更新检查超时")
                .and_then(|v| v);
            let _ = tx.send(Message::Checked(id, result)).await;
        });
        Ok(())
    }
    async fn handle(&mut self, msg: Message) {
        match msg {
            Message::Request(req) => {
                let id = req.id;
                let action = req.action.clone();
                let result = self.dispatch(req).await;
                if result.is_err() {
                    // The request's reply is delivered to its own form or error alert.
                    // Do not also publish it as a second, long-lived success notice.
                    self.state["notice"] = json!("");
                    self.state["submitting"] = json!(false);
                }
                if !matches!(action.as_str(), "preview" | "modelCalls" | "readAdvanced") {
                    self.publish();
                }
                match result {
                    Ok(Some(data)) => self.reply(id, Ok(data)),
                    Ok(None) => {}
                    Err(e) => self.reply(id, Err(e)),
                }
                return;
            }
            Message::Event(epoch, event) if epoch == self.epoch => {
                self.state["syncState"] = json!("进度实时同步");
                if self.tasks.apply(&event) {
                    match text(&event["type"]) {
                        "snapshot" => state::assets(&mut self.state, &event["data"]["assets"]),
                        "assets.updated" => state::assets(&mut self.state, &event["data"]),
                        _ => {}
                    }
                    if !self.dirty {
                        self.dirty = true;
                        let tx = self.tx.clone();
                        tokio::spawn(async move {
                            sleep(Duration::from_millis(120)).await;
                            let _ = tx.send(Message::Flush).await;
                        });
                    }
                }
                return;
            }
            Message::Flush => {
                self.dirty = false;
                self.tasks.refresh(&mut self.state);
            }
            Message::Offline(epoch) if epoch == self.epoch => {
                self.state["syncState"] = json!("连接中断，正在恢复进度…");
                if let Some(server) = self.server.as_mut()
                    && server.child.try_wait().ok().flatten().is_some()
                {
                    self.state["ready"] = json!(false);
                    self.state["serviceState"] = json!("服务已退出，请在设置中重试启动。");
                    if let Some(events) = self.events.take() {
                        events.abort();
                    }
                }
            }
            Message::Connected(epoch)
                if epoch == self.epoch && self.state["syncState"] != "进度实时同步" =>
            {
                self.state["syncState"] = json!("进度实时同步")
            }
            Message::Preview(id, result) if self.preview.as_ref().is_some_and(|v| v.id == id) => {
                self.preview = None;
                self.reply(id, result);
                return;
            }
            Message::Probe(id, models, result)
                if self.probe.as_ref().is_some_and(|v| v.id == id) =>
            {
                self.probe = None;
                self.state["channelProbeResult"] = json!(true);
                if let Ok(ref data) = result {
                    if models {
                        self.state["detectedModels"] = data["models"].clone();
                        if text(&self.state["model"]).trim().is_empty()
                            && rows(&data["models"]).len() == 1
                        {
                            self.state["model"] = data["models"][0].clone();
                        }
                    }
                    self.state["channelState"] = json!(format!(
                        "{} {} ms",
                        text(&data["message"]),
                        data["latency_ms"]
                    ));
                } else if let Err(ref e) = result {
                    self.state["channelState"] = json!(e.to_string());
                }
                self.publish();
                self.reply(id, result.map(|_| json!({"success":true})));
                return;
            }
            Message::AutoCheck
                if self.release.can_update()
                    && self.state["ready"] == true
                    && self.state["autoCheckUpdates"] == true
                    && !self.updating
                    && self.package.is_none() =>
            {
                let _ = self.check(0);
            }
            Message::Checked(id, result) => {
                self.updating = false;
                self.state["updateState"] = match result {
                    Ok(Some(pkg)) => {
                        self.state["canDownloadUpdate"] = json!(true);
                        if id == 0 {
                            self.state["notice"] = json!("发现新版本，可在设置中下载更新。");
                        }
                        let label = json!(format!("发现 {}，可下载更新。", pkg.name));
                        self.package = Some(pkg);
                        label
                    }
                    Ok(None) => json!("当前已是最新版本。"),
                    Err(_) => json!("更新检查失败，请检查网络后重试。"),
                };
                self.reply(id, Ok(Value::Null));
            }
            Message::ImportProgress(done) => self.state["importDone"] = json!(done),
            Message::Imported(batch) => self.finish_import(batch),
            Message::Progress(percent) => {
                self.state["updateState"] = json!(format!("正在下载更新 {percent}%"))
            }
            Message::Downloaded(result) => {
                self.updating = false;
                self.download = result.ok();
                self.state["canInstallUpdate"] = json!(self.download.is_some());
                self.state["canDownloadUpdate"] = json!(self.download.is_none());
                self.state["updateState"] = json!(if self.download.is_some() {
                    "更新已下载并通过校验，可安装。"
                } else {
                    "更新下载或校验失败，请重试。"
                });
            }
            _ => return,
        }
        self.publish();
    }
}

async fn run(
    root: PathBuf,
    home: PathBuf,
    tx: Sender<Message>,
    mut rx: Receiver<Message>,
    output: Output,
    stop: oneshot::Receiver<()>,
) -> Option<update::PendingUpdate> {
    let mut app = App::new(root, home, tx.clone(), output);
    tokio::select! {
        _=stop=>{},
        _=async{
            while let Some(msg)=rx.recv().await{
                if matches!(&msg,Message::Request(r) if r.action=="ready"){
                    let first=!app.connected;
                    app.connected=true;
                    app.publish();
                    if first{
                        app.initialize().await;
                        let tx=tx.clone();
                        tokio::spawn(async move{sleep(Duration::from_secs(8)).await;let _=tx.send(Message::AutoCheck).await;});
                    }
                }else{
                    app.handle(msg).await;
                    if app.pending_update.is_some() { break; }
                }
            }
        }=>{}
    }
    if let Some(job) = app.events.take() {
        job.abort();
    }
    if let Some(server) = app.server.take() {
        server.stop().await;
    }
    app.pending_update
}
