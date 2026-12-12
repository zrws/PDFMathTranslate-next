use crate::{Message, text};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Method, RequestBuilder, Response, multipart, redirect::Policy};
use serde_json::{Value, json};
use std::{
    env, fs,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::mpsc::Sender,
    time::{sleep, timeout},
};
use tokio_util::io::{ReaderStream, StreamReader};
use uuid::Uuid;
use windows::Win32::{
    Foundation::HANDLE,
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
};

pub struct Server {
    pub child: Child,
    _job: OwnedHandle,
    pub api: Api,
}
#[derive(Clone)]
pub struct Api {
    client: Client,
    base: String,
    token: String,
}

pub fn home(root: &Path) -> Result<PathBuf> {
    let path = if let Some(override_path) = env::var_os("PDF2ZH_HOME").filter(|s| !s.is_empty()) {
        PathBuf::from(override_path)
    } else if root.join("portable.marker").is_file() {
        root.join("home")
    } else {
        PathBuf::from(env::var_os("LOCALAPPDATA").context("本机应用目录不可用")?)
            .join("PDFMathTranslate")
    };
    ensure!(path.is_absolute(), "请使用绝对路径作为数据目录");
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn own_tree(child: &Child) -> Result<OwnedHandle> {
    // The server blocks on stdin until the entire child tree is contained.
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        let mut options = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        options.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &options as *const _ as *const std::ffi::c_void,
            size_of_val(&options) as u32,
        )?;
        AssignProcessToJobObject(job, HANDLE(child.raw_handle().context("后台进程已退出")?))?;
        Ok(owned)
    }
}

impl Server {
    pub async fn start(root: &Path, home: &Path) -> Result<Self> {
        let packages = root.join("uv-tools/pdf2zh-next/Lib/site-packages");
        let python = root.join("uv-python/cpython-3.12.13-windows-x86_64-none/python.exe");
        ensure!(
            python.is_file() && packages.join("pdf2zh_next/desktop/server.py").is_file(),
            "缺少锁定的翻译运行环境，请检查安装目录。"
        );
        let mut cmd = Command::new(python);
        cmd.args(["-u", "-P", "-m", "pdf2zh_next.desktop.server"])
            .kill_on_drop(true)
            .current_dir(home.join("work"))
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, _) in env::vars_os() {
            let key = k.to_string_lossy().to_ascii_uppercase();
            if ["PDF2ZH_", "BABELDOC_", "PYTHON", "WEBVIEW2_"]
                .iter()
                .any(|p| key.starts_with(p))
            {
                cmd.env_remove(k);
            }
        }
        for k in ["SSL_CERT_DIR", "SSL_CERT_FILE"] {
            if env::var_os(k).is_some_and(|v| !Path::new(&v).exists()) {
                cmd.env_remove(k);
            }
        }
        for (key, sub) in [
            ("HOME", ""),
            ("USERPROFILE", ""),
            ("TEMP", "tmp"),
            ("TMP", "tmp"),
            ("APPDATA", "AppData/Roaming"),
            ("LOCALAPPDATA", "AppData/Local"),
            ("XDG_CACHE_HOME", ".cache"),
        ] {
            let path = home.join(sub);
            fs::create_dir_all(&path)?;
            cmd.env(key, path);
        }
        fs::create_dir_all(home.join("work"))?;
        cmd.env("PDF2ZH_HOME", home)
            .env("PDF2ZH_LEGACY_ROOT", root)
            .env(
                "PDF2ZH_CONFIG_FILE",
                home.join(".config/pdf2zh/config.v3.toml"),
            )
            .env("PYTHONPATH", packages)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONUTF8", "1")
            .env("BABELDOC_ASSETS_UPSTREAM", "modelscope")
            .env("NO_PROXY", "127.0.0.1,localhost,::1");
        let mut child = cmd.spawn()?;
        let job = own_tree(&child)?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let downloads = if root.join("portable.marker").exists() {
            home.join("Downloads")
        } else {
            crate::window::downloads().unwrap_or_else(|_| home.join("Downloads"))
        };
        let boot = json!({"token":token,"downloads":downloads});
        let stdin = child.stdin.as_mut().context("管道未连接")?;
        stdin.write_all(format!("{boot}\n").as_bytes()).await?;
        stdin.flush().await?;
        let mut stdout = BufReader::new(child.stdout.take().context("管道未连接")?);
        let mut line = String::new();
        stdout.read_line(&mut line).await?;
        let hello: Value =
            serde_json::from_str(&line).context("服务启动失败，请检查数据目录占用或运行环境。")?;
        let port = hello["port"].as_u64().context("服务端口无效")?;
        ensure!(
            (1..=65535).contains(&port) && hello["pid"] == child.id().unwrap_or(0),
            "服务身份验证失败"
        );
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        });
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()?;
        let api = Api {
            client,
            base: format!("http://127.0.0.1:{port}/"),
            token,
        };
        loop {
            if let Ok(data) = api.get("api/health").await
                && data["control_ready"] == true
            {
                break;
            }
            ensure!(child.try_wait()?.is_none(), "服务已退出，请重试启动");
            sleep(Duration::from_millis(150)).await;
        }
        Ok(Self {
            child,
            _job: job,
            api,
        })
    }
    pub async fn stop(mut self) {
        self.child.stdin.take();
        let _ = timeout(Duration::from_secs(2), self.child.wait()).await;
    }
}

impl Api {
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(180))
    }
    async fn read(&self, req: RequestBuilder) -> Result<Value> {
        let response = req.send().await.context("本机翻译服务未响应，请重试。")?;
        let ok = response.status().is_success();
        let v: Value = response.json().await.context("服务返回内容无效")?;
        if !ok {
            bail!(
                "{}",
                v["detail"]
                    .as_str()
                    .unwrap_or("服务未完成操作，请检查输入。")
            );
        }
        Ok(v)
    }
    pub async fn get(&self, path: &str) -> Result<Value> {
        self.read(self.request(Method::GET, path)).await
    }
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: &Value,
        key: Option<&str>,
    ) -> Result<Value> {
        let mut req = self.request(method, path).json(body);
        if let Some(key) = key {
            req = req.header("Idempotency-Key", key);
        }
        self.read(req).await
    }
    pub async fn upload(&self, path: &Path, glossary: bool) -> Result<Value> {
        let ext = if glossary { "csv" } else { "pdf" };
        ensure!(
            path.is_absolute()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case(ext)),
            "请选择对应格式的本地文件。"
        );
        let f = tokio::fs::File::open(path).await.context("文件无法打开")?;
        let meta = f.metadata().await?;
        ensure!(
            meta.is_file() && meta.len() <= 100 * 1024 * 1024,
            "请选择不超过 100 MB 的文件。"
        );
        let stream = reqwest::Body::wrap_stream(ReaderStream::new(f));
        let part = multipart::Part::stream_with_length(stream, meta.len())
            .file_name(path.file_name().unwrap().to_string_lossy().into_owned());
        let mut form = multipart::Form::new().part("file", part);
        if !glossary {
            form = form.text("source_path", path.to_string_lossy().into_owned());
        }
        self.read(
            self.request(
                Method::POST,
                if glossary {
                    "api/glossary"
                } else {
                    "api/files"
                },
            )
            .multipart(form),
        )
        .await
    }
    pub async fn preview(&self, path: &str) -> Result<Value> {
        let mut res = self
            .request(Method::GET, path)
            .send()
            .await?
            .error_for_status()?;
        let number = |key: &str| res.headers().get(key)?.to_str().ok()?.parse::<u32>().ok();
        let pages = number("X-Page-Count").context("页数不可用")?;
        let page = number("X-Page-Index").context("页码不可用")?;
        ensure!(page > 0 && page <= pages, "页码无效");
        let mut bytes = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= 32 * 1024 * 1024, "预览过大");
            bytes.extend_from_slice(&chunk);
        }
        ensure!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "预览内容无效");
        Ok(
            json!({"page":page,"pages":pages,"image":format!("data:image/png;base64,{}",STANDARD.encode(bytes))}),
        )
    }
    async fn connect(&self, cursor: &str) -> Result<Response> {
        let mut req = self
            .client
            .get(format!("{}api/events", self.base))
            .bearer_auth(&self.token);
        if !cursor.is_empty() {
            req = req.header("Last-Event-ID", cursor);
        }
        Ok(timeout(Duration::from_secs(15), req.send())
            .await??
            .error_for_status()?)
    }
    pub async fn events(self, tx: Sender<Message>, epoch: u64) {
        use futures_util::TryStreamExt;
        let mut cursor = String::new();
        let mut delay = 500;
        while !tx.is_closed() {
            if let Ok(response) = self.connect(&cursor).await {
                let stream = response.bytes_stream().map_err(std::io::Error::other);
                let mut lines = BufReader::new(StreamReader::new(stream)).lines();
                let mut id = String::new();
                let mut kind = String::new();
                while let Ok(Ok(Some(line))) =
                    timeout(Duration::from_secs(35), lines.next_line()).await
                {
                    if let Some(s) = line.strip_prefix("id: ") {
                        id = s.to_owned();
                    }
                    if let Some(s) = line.strip_prefix("event: ") {
                        kind = s.to_owned();
                    }
                    if let Some(s) = line.strip_prefix("data: ") {
                        let Ok(event) = serde_json::from_str::<Value>(s) else {
                            break;
                        };
                        let expected =
                            format!("{}:{}", text(&event["instance_id"]), event["event_id"]);
                        if id != expected || event["type"] != kind || kind == "resync" {
                            cursor.clear();
                            break;
                        }
                        if tx.send(Message::Event(epoch, event)).await.is_err() {
                            return;
                        }
                        cursor = id.clone();
                        delay = 500;
                    }
                    if line.is_empty() {
                        id.clear();
                        kind.clear();
                    }
                    if line == ": keepalive" && tx.send(Message::Connected(epoch)).await.is_err() {
                        return;
                    }
                }
            }
            if tx.send(Message::Offline(epoch)).await.is_err() {
                return;
            }
            sleep(Duration::from_millis(delay)).await;
            delay = (delay * 2).min(30000);
        }
    }
}
