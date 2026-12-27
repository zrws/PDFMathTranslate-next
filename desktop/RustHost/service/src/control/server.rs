//! Boot protocol shared with RustHost. Standard input stays open for exactly
//! the lifetime of the parent. stdout is reserved for the startup handshake.
use super::{
    Shared, Store,
    auth::{self, Auth},
    calls::{self, Calls},
    documents, now, text,
    worker::{self, Queue},
};
use crate::{assets::Assets, exports::Exports, files, settings};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequest, Path as Param, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    fs::{self, File},
    future::IntoFuture,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, process::Command, sync::Semaphore, time::timeout};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(super) struct App {
    pub home: Arc<PathBuf>,
    pub shared: Shared,
    pub auth: Arc<Auth>,
    pub calls: Arc<Calls>,
    pub queue: Queue,
    pub assets: Assets,
    pub exports: Exports,
    pub render: Arc<tokio::sync::Mutex<documents::Cache>>,
    pub csv_gate: Arc<Semaphore>,
    pub glossary_streams: Arc<Semaphore>,
    probes: Arc<Semaphore>,
    pub stop: CancellationToken,
}

impl App {
    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.shared.lock().unwrap()
    }
    pub fn task(&self, id: &str) -> ApiResult<Value> {
        self.store().state["tasks"]
            .get(id)
            .cloned()
            .ok_or_else(|| ApiError::missing("任务不存在。"))
    }

    pub(super) fn new(mut store: Store, auth: Auth, stop: CancellationToken) -> Result<Self> {
        let home = Arc::new(store.home.clone());
        files::owned(&home, &home.join("config/model-calls.sqlite3"))?;
        let calls = Arc::new(Calls::new(&home));
        settings::initialize(&mut store)?;
        store.persist()?;
        let shared = Arc::new(Mutex::new(store));
        let assets = Assets::new(shared.clone());
        let initial = assets.status();
        shared.lock().unwrap().set_assets(initial);
        Ok(Self {
            home,
            auth: Arc::new(auth),
            calls,
            queue: Queue::default(),
            assets,
            exports: Exports::new(shared.clone()),
            shared,
            render: Arc::default(),
            csv_gate: Arc::new(Semaphore::new(1)),
            glossary_streams: Arc::new(Semaphore::new(2)),
            probes: Arc::new(Semaphore::new(2)),
            stop,
        })
    }
}

#[derive(Debug)]
pub(super) struct ApiError {
    pub status: StatusCode,
    detail: String,
}
pub(super) type ApiResult<T> = std::result::Result<T, ApiError>;
type Reply = ApiResult<Json<Value>>;

impl ApiError {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, msg)
    }
    pub fn missing(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, msg)
    }
    pub fn large(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, msg)
    }
    fn io() -> Self {
        Self::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "无法访问或写入文件，请检查目录权限、磁盘空间和文件占用。",
        )
    }
    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "服务未完成操作，请检查配置、资源与磁盘后重试。",
        )
    }
}
impl From<io::Error> for ApiError {
    fn from(_: io::Error) -> Self {
        Self::io()
    }
}
impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        if error.is::<io::Error>() {
            Self::io()
        } else if error.is::<settings::Conflict>() {
            Self::conflict(error.to_string())
        } else if error.is::<serde_json::Error>()
            || error.is::<rusqlite::Error>()
            || error.is::<toml::de::Error>()
            || error.is::<reqwest::Error>()
        {
            Self::internal()
        } else {
            Self::bad(error.to_string())
        }
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"detail":self.detail}))).into_response()
    }
}

pub(super) struct Object(pub Value);
impl<S: Send + Sync> FromRequest<S> for Object {
    type Rejection = ApiError;
    async fn from_request(request: Request, state: &S) -> ApiResult<Self> {
        let invalid = || {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "请求参数无效，请核对必填项与取值。",
            )
        };
        let Json(v) = Json::<Value>::from_request(request, state)
            .await
            .map_err(|_| invalid())?;
        if !v.is_object() {
            return Err(invalid());
        }
        Ok(Self(v))
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::internal())?
}

pub(super) fn child(home: &Path, command: &str) -> Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(command)
        .current_dir(home.join("work"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    // The CLI also accepts provider secrets from PDF2ZH_* variables. A
    // renderer never needs them. Workers receive one scoped stdin frame.
    for (key, _) in std::env::vars_os() {
        let upper = key.to_string_lossy().to_ascii_uppercase().replace('-', "_");
        if upper.starts_with("PDF2ZH_")
            && !matches!(
                upper.as_str(),
                "PDF2ZH_ORT_DYLIB"
                    | "PDF2ZH_OCR_CLS"
                    | "PDF2ZH_NO_IMAGE_OCR"
                    | "PDF2ZH_NO_BATCH"
                    | "PDF2ZH_NO_BRIEF"
                    | "PDF2ZH_TERMS"
                    | "PDF2ZH_NO_GPU"
            )
        {
            cmd.env_remove(key);
        }
    }
    for (k, dir) in [
        ("PDF2ZH_HOME", ""),
        ("HOME", ""),
        ("USERPROFILE", ""),
        ("TEMP", "tmp"),
        ("TMP", "tmp"),
        ("TMPDIR", "tmp"),
        ("APPDATA", "AppData/Roaming"),
        ("LOCALAPPDATA", "AppData/Local"),
        ("XDG_CACHE_HOME", ".cache"),
    ] {
        cmd.env(k, home.join(dir));
    }
    Ok(cmd)
}

pub(super) fn own(home: &Path) -> Result<File> {
    fs::create_dir_all(home)?;
    let path = files::owned(home, &home.join(".writer.lock"))?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .context("数据目录由其他应用占用，请先退出。")?;
    for dir in [
        "work",
        "work/uploads",
        "work/outputs",
        "tmp",
        "config",
        ".cache",
        "AppData/Roaming",
        "AppData/Local",
    ] {
        fs::create_dir_all(files::owned(home, &home.join(dir))?)?;
    }
    Ok(file)
}

#[derive(Deserialize)]
struct Boot {
    token: String,
    downloads: String,
    #[serde(default)]
    history_progress: bool,
}

fn large_history() {
    let mut out = io::stdout().lock();
    let _ = writeln!(
        out,
        "{}",
        json!({"type":"large_history","pid":std::process::id()})
    );
    let _ = out.flush();
}

pub async fn serve(home: &Path, legacy_root: &Path) -> Result<()> {
    let mut line = String::new();
    io::stdin().lock().take(128 * 1024).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "会话启动参数无效。");
    let boot: Boot = serde_json::from_str(&line).context("会话启动参数无效。")?;
    drop(line);
    ensure!(
        (32..=1024).contains(&boot.token.len()) && boot.token.bytes().all(|b| b.is_ascii_graphic()),
        "会话凭据无效。"
    );
    let downloads = files::directory(&boot.downloads)?;
    let _writer = own(home)?;
    let stop = CancellationToken::new();
    let parent = stop.clone();
    std::thread::Builder::new()
        .name("desktop-parent".to_string())
        .spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            parent.cancel();
        })?;

    settings::recover(home, legacy_root)?;
    // Older hosts and API clients expect the port in the first line.
    let mut progress =
        super::migration::Progress::new(boot.history_progress.then_some(large_history));
    let mut store = Store::open_with_progress(home, &downloads, &mut progress)?;
    super::migration::history_with_progress(&mut store, legacy_root, &mut progress)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let app = App::new(store, Auth::new(port, &boot.token), stop.clone())?;
    let router = routes(app.clone());
    writeln!(
        io::stdout().lock(),
        "{}",
        json!({"port":port,"pid":std::process::id()})
    )?;
    io::stdout().flush()?;
    run(listener, app, router).await
}

pub(super) async fn run(listener: TcpListener, app: App, router: Router) -> Result<()> {
    let stop = app.stop.clone();
    app.assets.verify();
    let runner = tokio::spawn(worker::run(app.clone()));
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(stop.clone().cancelled_owned())
        .into_future();
    tokio::pin!(server);
    let result = tokio::select! {
        r=&mut server=>r,
        _=stop.cancelled()=>Ok(()),
    };
    stop.cancel();
    app.assets.cancel();
    // The Windows host will also close its kill-on-close Job after two seconds.
    let _ = timeout(Duration::from_millis(1750), runner).await;
    Ok(result?)
}

fn routes(app: App) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route(
            "/api/version",
            get(async || Json(json!({"version":env!("CARGO_PKG_VERSION")}))),
        )
        .route("/api/capabilities", get(capabilities))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/prefs", get(get_prefs).put(put_prefs))
        .route("/api/channels", get(list_channels).post(save_channel))
        .route("/api/channels/{id}", delete(delete_channel))
        .route("/api/channels/{id}/activate", post(activate))
        .route("/api/channels/probe", post(probe))
        .route("/api/model-calls", get(model_calls))
        .route(
            "/api/assets/status",
            get(async |State(app): State<App>| Json(app.assets.status())),
        )
        .route(
            "/api/assets/prepare",
            post(async |State(app): State<App>| Json(app.assets.prepare())),
        )
        .route(
            "/api/assets/prepare-ocr",
            post(async |State(app): State<App>| Json(app.assets.prepare_ocr())),
        )
        .route(
            "/api/assets/ocr",
            post(async |State(app): State<App>| Json(app.assets.prepare_ocr())),
        )
        .route(
            "/api/assets/cancel",
            post(async |State(app): State<App>| Json(app.assets.cancel())),
        )
        .route("/api/auth/ticket", post(auth::ticket))
        .route("/api/events", get(events))
        .route(
            "/api/files",
            post(documents::upload).layer(DefaultBodyLimit::max(documents::MAX_PDF + 256 * 1024)),
        )
        .route("/api/files/{id}/preview", get(documents::file_preview))
        .route("/api/tasks", get(list_tasks).post(create).delete(clear))
        .route("/api/task-receipts", post(task_receipt))
        .route("/api/tasks/{id}", get(task))
        .route("/api/tasks/{id}/configuration", get(configuration))
        .route("/api/tasks/{id}/preview", get(documents::task_preview))
        .route("/api/tasks/{id}/source", get(super::web::source))
        .route(
            "/api/tasks/{id}/source-preview",
            get(documents::source_preview),
        )
        .route("/api/tasks/{id}/download", get(documents::download))
        .route("/api/tasks/{id}/retry", post(retry))
        .route("/api/tasks/{id}/cancel", post(cancel))
        .route("/api/tasks/{id}/export-target", post(export_target))
        .route("/api/tasks/{id}/export", post(export))
        .route("/api/export-receipts", post(receipt))
        .route("/api/history", get(history))
        .route(
            "/api/glossary",
            get(glossary)
                .post(documents::upload_glossary)
                .delete(delete_glossary_by_query)
                .layer(DefaultBodyLimit::max(documents::MAX_CSV + 128 * 1024)),
        )
        .route("/api/glossary/{source}", delete(delete_glossary))
        .layer(middleware::from_fn_with_state(app.clone(), auth::authorize))
        .with_state(app)
}

async fn health(State(app): State<App>) -> Json<Value> {
    let home = app.home.as_path();
    let warm = app.assets.status();
    let id = app.store().instance_id.clone();
    Json(json!({
        "api_version":"1.0","instance_id":id,"app_version":env!("CARGO_PKG_VERSION"),
        "control_ready":true,"warmup":warm,"data_dirs":{
            "home":home,"config":home.join(".config/pdf2zh"),"work":home.join("work"),"cache":home.join(".cache"),"logs":home.join("logs")
        }
    }))
}

async fn capabilities(State(app): State<App>) -> Reply {
    let Json(settings) = get_settings(State(app)).await?;
    Ok(Json(json!({
        "services":settings["services"],"outputs":["dual","mono","glossary","dual_no_watermark","mono_no_watermark"],
        "effective_policy":settings["effective_policy"],"preview_max_width":1600,"preview_max_height":2400,
        "preview_cache_bytes":32*1024*1024
    })))
}

async fn get_settings(State(app): State<App>) -> Reply {
    blocking(move || Ok(Json(settings::get(&app.store())?))).await
}

async fn put_settings(State(app): State<App>, Object(payload): Object) -> Reply {
    blocking(move || Ok(Json(settings::put(&mut app.store(), &payload)?))).await
}

async fn get_prefs(State(app): State<App>) -> Json<Value> {
    Json(app.store().state["prefs"].clone())
}

async fn put_prefs(State(app): State<App>, Object(payload): Object) -> Reply {
    blocking(move || {
        let dir = files::directory(text(&payload["download_dir"]))?;
        if dir.try_exists()? && !dir.is_dir() {
            return Err(ApiError::bad("保存位置必须是文件夹。"));
        }
        let mut store = app.store();
        let mut prefs = store.state["prefs"].clone();
        prefs["download_dir"] = json!(dir);
        let mode = payload
            .get("save_mode")
            .or_else(|| prefs.get("save_mode"))
            .map_or("custom", text);
        if !matches!(mode, "custom" | "source") {
            return Err(ApiError::bad("请选择有效的保存方式。"));
        }
        prefs["save_mode"] = json!(mode);
        let old = std::mem::replace(&mut store.state["prefs"], prefs.clone());
        if let Err(e) = store.persist() {
            store.state["prefs"] = old;
            return Err(e.into());
        }
        store.emit("settings.updated", json!({"changed":true}));
        Ok(Json(prefs))
    })
    .await
}

async fn list_channels(State(app): State<App>) -> Json<Value> {
    Json(settings::channels(&app.store()))
}
async fn save_channel(State(app): State<App>, Object(payload): Object) -> Reply {
    blocking(move || Ok(Json(settings::save_channel(&mut app.store(), &payload)?))).await
}
async fn delete_channel(State(app): State<App>, Param(id): Param<String>) -> Reply {
    blocking(move || Ok(Json(settings::delete_channel(&mut app.store(), &id)?))).await
}
async fn activate(State(app): State<App>, Param(id): Param<String>) -> Reply {
    blocking(move || Ok(Json(settings::activate(&mut app.store(), &id)?))).await
}

struct Probe {
    calls: Arc<Calls>,
    kind: &'static str,
    name: String,
    model: String,
    started: Instant,
    done: bool,
}
impl Probe {
    fn record(&mut self, event: &Value) {
        self.calls
            .append(self.kind, &self.name, &self.model, event, &Value::Null);
        self.done = true;
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        if !self.done {
            let duration = self.started.elapsed();
            self.record(&json!({
                "status":"cancelled","code":"cancelled","started":now()-duration.as_secs_f64(),"duration":duration.as_millis()
            }));
        }
    }
}

async fn probe(State(app): State<App>, Object(payload): Object) -> Reply {
    let _permit = app
        .probes
        .try_acquire()
        .map_err(|_| ApiError::conflict("已有渠道探测正在进行，请稍后重试。"))?;
    let draft = settings::draft_probe(&app.store(), &payload)?;
    let models = payload["action"] == "models";
    let mut report = Probe {
        calls: app.calls.clone(),
        kind: if models { "discovery" } else { "test" },
        name: text(&draft["name"]).to_owned(),
        model: if models {
            String::new()
        } else {
            text(&draft["model"]).to_owned()
        },
        started: Instant::now(),
        done: false,
    };
    let (result, event) = settings::probe(&draft, models).await;
    report.record(&event);
    Ok(Json(result?))
}

async fn model_calls(State(app): State<App>, Query(filter): Query<calls::Filter>) -> Reply {
    blocking(move || {
        let ids: HashMap<_, _> = if filter.by_document() {
            app.store().state["tasks"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(id, row)| (id.clone(), text(&row["file_sha256"]).to_owned()))
                .collect()
        } else {
            HashMap::new()
        };
        Ok(Json(app.calls.query(filter, &ids)?))
    })
    .await
}

/// Existing clients expect a flat array. New clients can page through even
/// very large dictionaries without keeping every term in memory.
#[derive(Deserialize)]
pub(super) struct GlossaryPage {
    file: Option<String>,
    source: Option<String>,
    q: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}
impl GlossaryPage {
    pub(super) fn page(&self) -> ApiResult<Option<(usize, usize)>> {
        if self.offset.is_none() && self.limit.is_none() {
            return Ok(None);
        }
        let limit = self.limit.unwrap_or(100);
        if !(1..=200).contains(&limit) {
            return Err(ApiError::bad("术语表每页应为 1 到 200 条。"));
        }
        Ok(Some((self.offset.unwrap_or(0), limit)))
    }
}

pub(super) async fn glossary(
    State(app): State<App>,
    Query(opts): Query<GlossaryPage>,
) -> ApiResult<Response> {
    let Some((offset, limit)) = opts.page()?.or_else(|| opts.q.as_ref().map(|_| (0, 100))) else {
        return super::glossary::legacy(app, |store, out| settings::glossary_stream(store, out))
            .await;
    };
    let query = opts.q.as_deref().unwrap_or_default();
    if query.chars().count() > 256 {
        return Err(ApiError::bad("术语搜索内容不能超过 256 个字符。"));
    }
    let query = query.trim().to_owned();
    blocking(move || {
        let store = app.store();
        let result = if query.is_empty() {
            settings::glossary_page(&store, offset, limit)?
        } else {
            settings::glossary_search_page(&store, offset, limit, &query)?
        };
        Ok(Json(result).into_response())
    })
    .await
}

// Browsers normalize path segments such as "." and ".." even when percent-
// encoded. The JSON body also avoids URL length limits for long Unicode terms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlossaryEntry {
    source: String,
    file: Option<String>,
}

pub(super) async fn delete_glossary_by_query(
    app: State<App>,
    Query(mut opts): Query<GlossaryPage>,
    req: Request,
) -> ApiResult<Response> {
    let is_json = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
    let _permit = app
        .csv_gate
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::conflict("正在处理另一份术语表，请稍后再试。"))?;
    let body = axum::body::to_bytes(req.into_body(), documents::MAX_CSV + 1024)
        .await
        .map_err(|_| ApiError::large("术语原文过长，请在源 CSV 中修改后重新导入。"))?;
    let source = if body.is_empty() {
        opts.source
            .take()
            .ok_or_else(|| ApiError::bad("缺少术语原文。"))?
    } else {
        if !is_json || opts.source.is_some() || opts.file.is_some() {
            return Err(ApiError::bad("请使用 JSON 或查询参数指定术语，不能混用。"));
        }
        let entry = serde_json::from_slice::<GlossaryEntry>(&body)
            .map_err(|_| ApiError::bad("请提供术语原文和所属文件名。"))?;
        opts.file = entry.file;
        entry.source
    };
    drop(body);
    delete_glossary(app, Param(source), Query(opts)).await
}

pub(super) async fn delete_glossary(
    State(app): State<App>,
    Param(source): Param<String>,
    Query(opts): Query<GlossaryPage>,
) -> ApiResult<Response> {
    if source.trim().is_empty() || opts.source.is_some() {
        return Err(ApiError::bad("请指定一个有效的术语原文。"));
    }
    let Some((offset, limit)) = opts.page()? else {
        return super::glossary::legacy(app, move |store, out| {
            settings::delete_glossary_stream(store, &source, opts.file.as_deref(), out)
        })
        .await;
    };
    blocking(move || {
        let mut store = app.store();
        let file = opts.file.as_deref();
        Ok(Json(settings::delete_glossary_page(
            &mut store, &source, file, offset, limit,
        )?)
        .into_response())
    })
    .await
}

async fn events(State(app): State<App>, headers: HeaderMap) -> ApiResult<Response> {
    let mut cursor = None;
    if let Some(value) = headers.get("last-event-id") {
        let (instance, seq) = value
            .to_str()
            .ok()
            .and_then(|s| s.rsplit_once(':'))
            .and_then(|(id, n)| Some((id, n.parse::<u64>().ok()?)))
            .ok_or_else(|| ApiError::bad("进度游标无效，请重新连接。"))?;
        if instance == app.store().instance_id {
            cursor = Some(seq);
        }
    }
    let mut changed = app.store().subscribe();
    let stream = async_stream::stream! {
        loop {
            if app.stop.is_cancelled() {break;}
            let next=app.store().replay(&mut cursor);
            if let Some((frame,close))=next {
                yield Ok::<_,Infallible>(frame);
                if close {break;}
                continue;
            }
            tokio::select! {
                _=app.stop.cancelled()=>break,
                r=changed.changed()=>if r.is_err(){break;},
                _=tokio::time::sleep(Duration::from_secs(10))=>yield Ok(Bytes::from_static(b": keepalive\n\n")),
            }
        }
    };
    Ok((
        [
            ("content-type", "text/event-stream"),
            ("cache-control", "no-cache"),
            ("x-accel-buffering", "no"),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct History {
    pub(super) cursor: Option<String>,
    pub(super) limit: Option<usize>,
}
async fn history(State(app): State<App>, Query(opts): Query<History>) -> Reply {
    Ok(Json(app.store().history(
        opts.cursor.as_deref(),
        opts.limit.unwrap_or(50),
    )?))
}
async fn list_tasks(State(app): State<App>) -> Json<Value> {
    Json(app.store().tasks())
}
async fn task(State(app): State<App>, Param(id): Param<String>) -> Reply {
    Ok(Json(Store::public(&app.task(&id)?)))
}
async fn configuration(State(app): State<App>, Param(id): Param<String>) -> Reply {
    let mut options = app.task(&id)?["options"].take();
    if let Some(m) = options.as_object_mut() {
        m.remove("credential_fields");
        if let Some(snapshot) = m.get_mut("settings_snapshot") {
            settings::redact_snapshot(snapshot);
        }
    }
    Ok(Json(options))
}

pub(super) fn key(headers: &HeaderMap) -> ApiResult<String> {
    headers
        .get("idempotency-key")
        .and_then(|h| h.to_str().ok())
        .filter(|s| !s.trim().is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .ok_or_else(|| ApiError::bad("提交需要有效的请求标识。"))
}
async fn create(State(app): State<App>, headers: HeaderMap, Object(payload): Object) -> Reply {
    let key = key(&headers)?;
    blocking(move || Ok(Json(worker::submit(&app, &payload, &key, None)?))).await
}
async fn retry(State(app): State<App>, Param(id): Param<String>, headers: HeaderMap) -> Reply {
    let key = key(&headers)?;
    blocking(move || Ok(Json(worker::submit(&app, &json!({}), &key, Some(&id))?))).await
}

// A dedicated, desktop-only route fails closed against older services. An
// unrecognized header on the normal submit endpoint could start a paid job.
async fn task_receipt(
    State(app): State<App>,
    headers: HeaderMap,
    Object(request): Object,
) -> Reply {
    let key = key(&headers)?;
    blocking(move || {
        let parent = match &request["parent_task_id"] {
            Value::Null => None,
            Value::String(id)
                if !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
            {
                Some(id.as_str())
            }
            _ => return Err(ApiError::bad("原任务标识无效。")),
        };
        let payload = &request["payload"];
        if !payload.is_object() {
            return Err(ApiError::bad("待同步操作格式无效。"));
        }
        let store = app.store();
        let mut row = worker::task_receipt(&store, payload, &key, parent)?;
        if let Some(task) = &mut row
            && store.state["tasks"].get(text(&task["id"])).is_none()
        {
            task["history_cleared"] = json!(true);
        }
        Ok(Json(json!({"task":row})))
    })
    .await
}
async fn cancel(State(app): State<App>, Param(id): Param<String>) -> Reply {
    blocking(move || Ok(Json(worker::cancel(&app, &id)?))).await
}
async fn clear(State(app): State<App>) -> Reply {
    blocking(move || {
        let kept = app.store().clear_desktop()?;
        Ok(Json(json!({"cleared":"terminal_only","kept_unsaved":kept})))
    })
    .await
}

// Keep the desktop outbox preflight read-only and separate from /export.
// A cleared task stays absent from /tasks/{id}. The pending save still
// needs the actual target for the account/workspace confirmation.
fn export_destination(store: &Store, id: &str, payload: &Value) -> ApiResult<(String, bool)> {
    let task = store
        .retained(id)
        .ok_or_else(|| ApiError::missing("任务不存在。"))?;
    if task["status"] != "done" {
        return Err(ApiError::conflict("任务尚无可保存的产物。"));
    }
    let options = &task["options"];
    let mode = payload
        .get("save_mode")
        .or_else(|| options.get("save_mode"))
        .and_then(Value::as_str)
        .unwrap_or("custom");
    let directory = match mode {
        "source" => options["source_directory"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::bad("该历史任务没有源目录，请选择另存目录或重新导入。"))?,
        "custom" => [text(&payload["directory"]), text(&options["export_dir"])]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| text(&store.state["prefs"]["download_dir"])),
        _ => return Err(ApiError::bad("请选择有效的保存方式。")),
    };
    Ok((directory.to_owned(), mode == "source"))
}

async fn export_target(
    State(app): State<App>,
    Param(id): Param<String>,
    Object(payload): Object,
) -> Reply {
    blocking(move || {
        let (directory, _) = export_destination(&app.store(), &id, &payload)?;
        Ok(Json(json!({"directory":directory})))
    })
    .await
}

async fn export(
    State(app): State<App>,
    Param(id): Param<String>,
    Object(payload): Object,
) -> Reply {
    blocking(move || {
        let (directory, alongside) = export_destination(&app.store(), &id, &payload)?;
        let mut task = app
            .exports
            .save(
                &id,
                &directory,
                text(&payload["export_id"]),
                alongside,
                payload.get("kinds"),
                false,
            )
            .map_err(|e| ApiError::conflict(e.to_string()))?;
        let mut store = app.store();
        if store.state["tasks"].get(&id).is_none() {
            task["history_cleared"] = json!(true);
        } else if !text(&task["export_error"]).is_empty() {
            task = store.update(&id, json!({"export_error":""}), true)?;
        }
        drop(store);
        Ok(Json(Store::public(&task)))
    })
    .await
}

async fn receipt(State(app): State<App>, Object(payload): Object) -> Reply {
    blocking(move || {
        Ok(Json(
            app.exports
                .receipt(&payload)
                .map_err(|e| ApiError::conflict(e.to_string()))?,
        ))
    })
    .await
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
