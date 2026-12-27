use crate::{Message, text};
use anyhow::{Context, Result, bail, ensure};
use base64::{engine::general_purpose::STANDARD, write::EncoderStringWriter};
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
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc::Sender, oneshot},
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
    let path = crate::data_dir::resolve(root)?;
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub(crate) fn downloads(root: &Path, home: &Path) -> PathBuf {
    if root.join("portable.marker").is_file() {
        home.join("Downloads")
    } else {
        crate::window::downloads().unwrap_or_else(|_| home.join("Downloads"))
    }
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

/// Only one optional, PID-checked progress frame may precede the port.
/// Neither repeated messages nor a stalled service can extend startup forever.
async fn handshake(
    stdout: &mut (impl AsyncBufRead + Unpin),
    pid: u32,
    progress: oneshot::Sender<()>,
) -> Result<u16> {
    let mut progress = Some(progress);
    let mut line = String::new();
    loop {
        line.clear();
        (&mut *stdout).take(4096).read_line(&mut line).await?;
        ensure!(
            line.ends_with('\n'),
            "服务启动失败，请检查数据目录占用或运行环境。"
        );
        let hello: Value = serde_json::from_str(&line).context("本机服务启动消息无效。")?;
        ensure!(hello["pid"] == pid, "服务身份验证失败");
        if hello["type"] == "large_history" {
            let sender = progress.take().context("重复的迁移通知。")?;
            let _ = sender.send(());
            continue;
        }
        return hello["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n > 0)
            .context("服务端口无效");
    }
}

impl Server {
    pub async fn start(root: &Path, home: &Path, progress: oneshot::Sender<()>) -> Result<Self> {
        let service = root.join("pdf2zh.exe");
        ensure!(service.is_file(), "找不到 pdf2zh.exe，请检查安装目录。");
        let mut cmd = Command::new(service);
        cmd.arg("serve")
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
            .env("NO_PROXY", "127.0.0.1,localhost,::1");
        let mut child = cmd.spawn()?;
        let job = own_tree(&child)?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let downloads = downloads(root, home);
        let boot = json!({"token":token,"downloads":downloads,"history_progress":true});
        let stdin = child.stdin.as_mut().context("管道未连接")?;
        stdin.write_all(format!("{boot}\n").as_bytes()).await?;
        stdin.flush().await?;
        let mut stdout = BufReader::new(child.stdout.take().context("管道未连接")?);
        let port = handshake(&mut stdout, child.id().context("后台进程已退出")?, progress).await?;
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        });
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            // The loopback server closes idle HTTP/1 connections after five seconds.
            .pool_idle_timeout(Duration::from_secs(2))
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

#[cfg(test)]
#[tokio::test]
async fn only_one_pid_checked_history_notice_extends_startup() {
    for (frames, expected, notified) in [
        ("{\"pid\":15,\"port\":123}\n", Some(123), false),
        (
            "{\"pid\":15,\"type\":\"large_history\"}\n{\"pid\":15,\"port\":456}\n",
            Some(456),
            true,
        ),
        (
            "{\"pid\":15,\"type\":\"large_history\"}\n{\"pid\":15,\"type\":\"large_history\"}\n",
            None,
            true,
        ),
        ("{\"pid\":99,\"type\":\"large_history\"}\n", None, false),
        ("{\"pid\":15,\"port\":99999}\n", None, false),
        ("{\"pid\":15,\"port\":0}\n", None, false),
        ("{\"pid\":15,\"port\":123}", None, false),
    ] {
        let (tx, rx) = oneshot::channel();
        let mut input = frames.as_bytes();
        assert_eq!(handshake(&mut input, 15, tx).await.ok(), expected);
        assert_eq!(rx.await.is_ok(), notified);
    }
}

#[cfg(test)]
#[tokio::test]
async fn old_pending_retry_needs_a_valid_receipt_before_removal() -> Result<()> {
    use crate::storage::{Outbox, save};
    use std::io::{BufRead, Read, Write};

    let home = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let path = home.join("ui/operation-outbox.json");
    let key = Uuid::new_v4().to_string();
    let endpoint = "api/tasks/old/retry";
    let op = json!({"Identity":"legacy","Key":key,"Kind":"retry","Endpoint":endpoint,"Payload":{}});
    let pending = json!({"legacy":op});
    save(&path, &pending)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let api = Api::fixture(format!("http://{}/", listener.local_addr()?));
    let server = std::thread::spawn(move || {
        for reply in [
            json!({"task":null}),
            json!({"task":{}}),
            json!({"task":{"id":"accepted","status":"failed"}}),
        ] {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            let lower = headers.to_ascii_lowercase();
            assert!(lower.starts_with("post /api/task-receipts "));
            assert!(lower.contains(&format!("idempotency-key: {key}\r\n")));
            let length = lower
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"parent_task_id":"old","payload":{}})
            );
            let body = reply.to_string();
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let mut out = Outbox::load(&home)?;
    // Repeating the UI action on a pending retry cannot bypass the check.
    assert!(out.send(&api, "retry", endpoint, json!({})).await.is_err());
    assert_eq!(Outbox::load(&home)?.pending, pending);
    assert!(out.reconcile(&api, &op).await.is_err());
    assert_eq!(Outbox::load(&home)?.pending, pending);
    assert_eq!(out.reconcile(&api, &op).await?.unwrap()["id"], "accepted");
    assert_eq!(Outbox::load(&home)?.pending, json!({}));
    server.join().unwrap();
    fs::remove_file(path)?;
    fs::remove_dir(home.join("ui"))?;
    fs::remove_dir(home)?;
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn dropped_export_response_reuses_same_operation() {
    use std::io::{BufRead, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let api = Api::fixture(format!("http://{}/", listener.local_addr().unwrap()));
    let server = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            let lower = headers.to_lowercase();
            assert!(lower.contains("idempotency-key: fixture-key\r\n"));
            let length: usize = lower
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap()["export_id"],
                "fixture-key"
            );
            if attempt == 1 {
                reader
                    .get_mut()
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .unwrap();
            }
        }
    });
    let value = api
        .send(
            Method::POST,
            "api/tasks/test/export",
            &json!({"export_id":"fixture-key"}),
            Some("fixture-key"),
        )
        .await
        .unwrap();
    assert_eq!(value, json!({}));
    server.join().unwrap();
}

// Keep only the data URI and the current network chunk. In particular, avoid
// retaining a second complete PNG when a scanned page is shown in WebView2.
const MAX_PREVIEW: usize = 32 * 1024 * 1024;
const PREVIEW_PREFIX: &str = "data:image/png;base64,";
async fn preview_image<T: AsRef<[u8]>>(
    length: Option<u64>,
    chunks: impl futures_util::Stream<Item = reqwest::Result<T>>,
) -> Result<String> {
    use futures_util::TryStreamExt;
    use std::io::Write;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let hint = length.unwrap_or_default();
    ensure!(hint <= MAX_PREVIEW as u64, "预览过大");
    // Reserve once for a size-checked local PNG. Chunked replies start small.
    let capacity = PREVIEW_PREFIX.len() + 4 * hint.div_ceil(3) as usize;
    let mut image = String::new();
    image
        .try_reserve_exact(capacity)
        .map_err(|_| anyhow::anyhow!("预览内存不足"))?;
    image.push_str(PREVIEW_PREFIX);
    let mut encoder = EncoderStringWriter::from_consumer(image, &STANDARD);
    let mut chunks = std::pin::pin!(chunks);
    let mut size = 0;
    while let Some(chunk) = chunks.try_next().await? {
        let bytes = chunk.as_ref();
        ensure!(bytes.len() <= MAX_PREVIEW - size, "预览过大");
        if size < PNG.len() {
            let end = PNG.len().min(size + bytes.len());
            ensure!(bytes.starts_with(&PNG[size..end]), "预览内容无效");
        }
        encoder.write_all(bytes)?;
        size += bytes.len();
    }
    ensure!(size >= PNG.len(), "预览内容无效");
    Ok(encoder.into_inner())
}

#[cfg(test)]
#[tokio::test]
async fn streamed_preview_validates_split_headers_and_carries_base64_remainders() -> Result<()> {
    use base64::Engine;
    use futures_util::stream;
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend((0..=255).cycle().take(20_000));
    for trim in 0..3 {
        let body = &png[..png.len() - trim];
        let expected = format!("{PREVIEW_PREFIX}{}", STANDARD.encode(body));
        for split in [1, 2, 3, 7, 769, 8192] {
            for length in [None, Some(body.len() as u64)] {
                let chunks = stream::iter(body.chunks(split).map(Ok));
                assert_eq!(preview_image(length, chunks).await?, expected);
            }
        }
    }
    for body in [&png[..7], b"\x89PNG\r\n\x1aXbad"] {
        let chunks = stream::iter(body.chunks(3).map(Ok));
        assert!(preview_image(None, chunks).await.is_err());
    }
    let oversized = Some(MAX_PREVIEW as u64 + 1);
    assert_eq!(
        preview_image(oversized, stream::iter([Ok(&png)]))
            .await
            .unwrap_err()
            .to_string(),
        "预览过大"
    );
    // Chunked responses have no declared length. Reuse one small input block.
    let over_limit = std::iter::repeat_n(&png, MAX_PREVIEW / png.len() + 1);
    assert_eq!(
        preview_image(None, stream::iter(over_limit.map(Ok)))
            .await
            .unwrap_err()
            .to_string(),
        "预览过大"
    );
    Ok(())
}

impl Api {
    #[cfg(test)]
    pub(crate) fn fixture(base: String) -> Self {
        Self {
            base,
            token: "fixture".to_owned(),
            client: Client::builder().no_proxy().build().unwrap(),
        }
    }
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
        let build = || {
            let req = self.request(method.clone(), path).json(body);
            if let Some(key) = key {
                req.header("Idempotency-Key", key)
            } else {
                req
            }
        };
        let result = self.read(build()).await;
        // Only retry a transport failure for an outbox operation. In particular
        // an export must keep its original export_id if the response was lost.
        if key.is_some()
            && result.as_ref().is_err_and(|e| {
                e.downcast_ref::<reqwest::Error>().is_some_and(|e| {
                    !e.is_timeout() && (e.is_connect() || e.is_request() || e.is_body())
                })
            })
        {
            sleep(Duration::from_millis(200)).await;
            return self.read(build()).await;
        }
        result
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
        let path = if glossary {
            format!("api/glossary?offset=0&limit={}", crate::GLOSSARY_PAGE_SIZE)
        } else {
            "api/files".to_owned()
        };
        self.read(self.request(Method::POST, &path).multipart(form))
            .await
    }
    pub async fn preview(&self, path: &str) -> Result<Value> {
        let res = self
            .request(Method::GET, path)
            .send()
            .await?
            .error_for_status()?;
        let number = |key: &str| res.headers().get(key)?.to_str().ok()?.parse::<u32>().ok();
        let pages = number("X-Page-Count").context("页数不可用")?;
        let page = number("X-Page-Index").context("页码不可用")?;
        ensure!(page > 0 && page <= pages, "页码无效");
        let image = preview_image(res.content_length(), res.bytes_stream()).await?;
        let mut frame = json!({"page":page,"pages":pages});
        frame["image"] = Value::String(image);
        Ok(frame)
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
