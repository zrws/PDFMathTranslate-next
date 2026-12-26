//! Standalone browser mode. A narrow route table shares the desktop queue,
//! storage, renderers and cancellation protocol. No desktop bearer or server
//! filesystem paths are handed to the browser.
use super::{
    ApiError, ApiResult, App, Store,
    auth::Auth,
    blocking, documents, migration,
    server::{self, Object},
    share::{self, PublicOrigin},
    text, worker,
};
use crate::{files, settings};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path as Param, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio_util::{io::ReaderStream, sync::CancellationToken};
use uuid::Uuid;

#[path = "download.rs"]
mod download;
#[path = "reveal.rs"]
mod reveal;

const INDEX: &str = include_str!("../../../../../webui/index.html");
const I18N: &str = include_str!("../../../../../webui/i18n.js");
const JS: &str = include_str!("../../../../../webui/app.js");
const STYLES: &str = include_str!("../../../../../webui/styles.css");
const UI: &str = include_str!("../../../../../webui/ui.css");
const CSRF: &str = "x-pdf2zh-csrf";
const TASK_FIELDS: &[&str] = &[
    "lang_in",
    "lang_out",
    "pages",
    "no_dual",
    "no_mono",
    "auto_term_extraction",
    "watermark_output_mode",
];
const SETTINGS_FIELDS: &[&str] = &[
    "service",
    "api_key",
    "base_url",
    "model",
    "custom_system_prompt",
    "rpc_doclayout",
    "qps",
    "pool_max_workers",
    "primary_font_family",
    "ui_lang",
    "lang_in",
    "lang_out",
    "no_mono",
    "no_dual",
    "auto_term_extraction",
    "watermark_output_mode",
    "resource_tier",
    "term_service",
    "term_api_key",
    "term_base_url",
    "term_model",
    "provider_options",
    "term_provider_options",
];
fn nullable(key: &str) -> bool {
    matches!(
        key,
        "max_pages_per_part"
            | "formular_font_pattern"
            | "formular_char_pattern"
            | "term_qps"
            | "term_pool_max_workers"
            | "pool_max_workers"
            | "rpc_doclayout"
    )
}
type Reply = ApiResult<Json<Value>>;

struct Browser {
    auth: Arc<Auth>,
    public: Option<PublicOrigin>,
    language: Option<String>,
    users: Vec<[u8; 32]>,
    csrf: String,
    // Scoped to this Web process. Only access while holding app.store().
    // RPC layout and term-only saves need not change the main channel revision.
    settings_tag: Mutex<String>,
    welcome: String,
    services: Vec<&'static str>,
    locked: bool,
    save: bool,
    prefs: Mutex<Value>,
    prefs_path: PathBuf,
    locator: Option<reveal::Locator>,
    source_root: Option<PathBuf>,
}

// The corresponding source is part of the distribution. Never serve an
// archive selected by a request, the user's home, or PDF2ZH_LEGACY_ROOT.
fn open_source(root: &Path) -> Result<fs::File> {
    use std::io::{Read, Seek};
    let path = files::owned(root, &root.join("licenses/source.zip"))?;
    let mut file = migration::open_regular(&path)?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    ensure!(&magic == b"PK\x03\x04", "源码包无效。");
    file.rewind()?;
    Ok(file)
}

async fn source_archive(
    Extension(browser): Extension<Arc<Browser>>,
    uri: Uri,
) -> ApiResult<Response> {
    let missing = || ApiError::missing("未找到随附源码包。");
    if uri.query().is_some() {
        return Err(missing());
    }
    let root = browser.source_root.clone().ok_or_else(missing)?;
    let (file, size) = blocking(move || {
        let file = open_source(&root).map_err(|_| missing())?;
        let size = file.metadata().map_err(|_| missing())?.len();
        Ok((file, size))
    })
    .await?;
    let body = ReaderStream::new(tokio::fs::File::from_std(file));
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=source.zip".to_owned(),
            ),
        ],
        axum::body::Body::from_stream(body),
    )
        .into_response())
}

fn startup_text(path: &Value) -> Result<Option<String>> {
    let Some(name) = path.as_str().filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let metadata = fs::metadata(name).context("无法读取 Web 启动文件。")?;
    ensure!(
        metadata.is_file() && metadata.len() <= 1024 * 1024,
        "Web 启动文件需为 1 MB 以内的普通文本。"
    );
    let text = fs::read_to_string(name).context("Web 启动文件需为 UTF-8 文本。")?;
    Ok(Some(text.trim_start_matches('\u{feff}').to_owned()))
}

fn users(path: &Value, shared: bool) -> Result<Vec<[u8; 32]>> {
    let Some(source) = startup_text(path)? else {
        ensure!(!shared, "使用 --share 时必须配置 --auth-file。");
        return Ok(Vec::new());
    };
    let mut users = Vec::new();
    for row in source.lines().map(str::trim).filter(|row| !row.is_empty()) {
        let (name, password) = row
            .split_once(',')
            .context("认证文件需每行填写用户名和密码，以逗号分隔。")?;
        ensure!(
            !name.is_empty()
                && !name.contains(':')
                && !password.is_empty()
                && !row.chars().any(char::is_control),
            "用户名或密码无效。"
        );
        ensure!(
            !shared || password.chars().count() >= 12,
            "共享账户的密码至少需要 12 个字符。"
        );
        users.push(Sha256::digest(format!("{name}:{password}")).into());
    }
    ensure!(!users.is_empty(), "认证文件为空，未启动 Web 服务。");
    Ok(users)
}

impl Browser {
    fn new(app: &App, gui: &Value) -> Result<Self> {
        let active = settings::get(&app.store())?;
        let current = text(&active["service"]);
        let shared = gui["share"] == true;
        if shared {
            ensure!(
                ![current, text(&active["term_service"])]
                    .iter()
                    .any(|name| matches!(*name, "CLITranslator" | "ClaudeCode")),
                "共享模式不支持可执行程序翻译服务。"
            );
        }
        let allowed: Vec<_> = text(&gui["enabled_services"])
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let services: Vec<_> = settings::services()
            .into_iter()
            .filter(|service| {
                // Only the local launcher can opt into an executable-backed service.
                (!matches!(*service, "CLITranslator" | "ClaudeCode") || *service == current)
                    && (allowed.is_empty()
                        || allowed
                            .iter()
                            .any(|name| service.eq_ignore_ascii_case(name)))
            })
            .collect();
        ensure!(!services.is_empty(), "没有可用的 Web 翻译引擎。");
        let locked = shared || gui["disable_gui_sensitive_input"] == true;
        ensure!(
            !locked || services.contains(&current),
            "请在本机配置中指定已启用的翻译引擎。"
        );
        let prefs_path = files::owned(&app.home, &app.home.join(".config/pdf2zh/ui-prefs.json"))?;
        let prefs = if prefs_path.try_exists()? {
            let p = files::read_json(&prefs_path)?;
            ensure!(p.is_object(), "本机界面偏好文件无效，原件已保留。");
            p
        } else {
            json!({})
        };
        Ok(Self {
            auth: app.auth.clone(),
            public: None,
            language: None,
            users: users(&gui["auth_file"], shared)?,
            csrf: Uuid::new_v4().simple().to_string(),
            settings_tag: Mutex::new(Self::new_tag()),
            welcome: if shared {
                String::new()
            } else {
                startup_text(&gui["welcome_page"])?.unwrap_or_default()
            },
            services,
            locked,
            save: !shared && gui["disable_config_auto_save"] != true,
            prefs: Mutex::new(prefs),
            prefs_path,
            locator: (!shared).then(reveal::Locator::default),
            source_root: std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_owned))
                .filter(|root| open_source(root).is_ok()),
        })
    }
    fn credentials(&self, headers: &HeaderMap) -> bool {
        if self.users.is_empty() {
            return true;
        }
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
            return false;
        }
        let Some(data) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Basic"))
            .and_then(|(_, b)| STANDARD.decode(b).ok())
        else {
            return false;
        };
        let hash: [u8; 32] = Sha256::digest(data).into();
        self.users
            .iter()
            .fold(0u8, |found, user| found | hash.ct_eq(user).unwrap_u8())
            == 1
    }
    fn service(&self, name: &str) -> ApiResult<()> {
        if !self.services.contains(&name) {
            return Err(ApiError::bad("此翻译服务未在 Web 模式中启用。"));
        }
        Ok(())
    }
    fn new_tag() -> String {
        format!(r#""{}""#, Uuid::new_v4().simple())
    }

    fn check_settings(&self, headers: &HeaderMap) -> ApiResult<()> {
        // Existing API clients may omit the condition. Never echo client
        // headers, model names, credentials or addresses on a mismatch.
        if let Some(tag) = headers.get(header::IF_MATCH)
            && (headers.get_all(header::IF_MATCH).iter().count() != 1
                || tag.as_bytes() != self.settings_tag.lock().unwrap().as_bytes())
        {
            return Err(ApiError::new(
                StatusCode::PRECONDITION_FAILED,
                "设置已更改，请刷新页面后核对。",
            ));
        }
        Ok(())
    }

    fn settings(&self, mut row: Value) -> Value {
        if self.public.is_some() {
            // Public sessions only expose the fields needed to prepare a PDF.
            let mut public = selected(&row, TASK_FIELDS);
            for &key in worker::PDF_OPTIONS {
                if !matches!(key, "formular_font_pattern" | "formular_char_pattern") {
                    public[key] = row[key].clone();
                }
            }
            public["shared_session"] = json!(true);
            // Warn about image transfer without revealing the host address.
            public["rpc_doclayout_enabled"] = json!(row["rpc_doclayout_enabled"] == true);
            public["sensitive_input_disabled"] = json!(true);
            public["config_auto_save"] = json!(false);
            public["services"] = json!([]);
            public["channel_guides"] = json!({});
            return public;
        }
        row["settings_etag"] = json!(self.settings_tag.lock().unwrap().as_str());
        row["services"] = json!(self.services);
        if self.locked {
            row.as_object_mut().unwrap().remove("rpc_doclayout");
        }
        row["sensitive_input_disabled"] = json!(self.locked);
        row["config_auto_save"] = json!(self.save);
        row["api_key_masked"] = json!(if row["api_key_set"] == true {
            "••••••••"
        } else {
            ""
        });
        row["glossaries"] = json!(
            text(&row["glossaries"])
                .split([',', ';'])
                .filter_map(|s| Path::new(s.trim()).file_name()?.to_str())
                .collect::<Vec<_>>()
                .join(",")
        );
        if !self.services.contains(&text(&row["service"])) {
            for key in ["service", "base_url", "model", "api_key_masked"] {
                row[key] = json!("");
            }
            row["api_key_set"] = json!(false);
            row["provider_options"] = json!({});
        }
        if let Some(terms) = row["term_services"].as_array_mut() {
            terms.retain(|v| self.services.contains(&text(v)));
        }
        if !self.services.contains(&text(&row["term_service"])) {
            for k in ["term_service", "term_base_url", "term_model"] {
                row[k] = json!("");
            }
            row["term_api_key_set"] = json!(false);
            row["term_provider_options"] = json!({});
        }
        if let Some(guides) = row["channel_guides"].as_object_mut() {
            guides.retain(|name, _| self.services.contains(&name.as_str()));
        }
        row
    }
}

async fn authorize(
    State(browser): State<Arc<Browser>>,
    req: Request,
    next: Next,
) -> ApiResult<Response> {
    let h = req.headers();
    if let Some(public) = &browser.public {
        public.check(h, req.method())?;
    } else {
        browser.auth.origin(h)?;
    }
    if h.get("sec-fetch-site")
        .is_some_and(|v| v != "same-origin" && v != "none")
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "仅允许本机同源页面访问。",
        ));
    }
    if !browser.credentials(h) {
        return Ok((
            StatusCode::UNAUTHORIZED,
            [(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"PDFMathTranslate\", charset=\"UTF-8\"",
            )],
            "请使用认证文件中的账户登录。",
        )
            .into_response());
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD)
        && (h.get_all(CSRF).iter().count() != 1
            || !h
                .get(CSRF)
                .is_some_and(|v| bool::from(v.as_bytes().ct_eq(browser.csrf.as_bytes()))))
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "页面会话已失效，请刷新后重试。",
        ));
    }
    if browser.public.is_some() {
        let path = req.uri().path();
        if path == "/api/settings" && req.method() != Method::GET
            || path.starts_with("/api/assets/") && path != "/api/assets/status"
            || path.starts_with("/api/glossary") && req.method() != Method::GET
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "共享会话中只能提交和管理翻译任务。",
            ));
        }
    }
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        ("x-frame-options", "DENY"),
        (
            "content-security-policy",
            "default-src 'self'; connect-src 'self' https:; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        ("cache-control", "private, no-store"),
    ] {
        headers.insert(k, HeaderValue::from_static(v));
    }
    if browser.public.is_some() {
        headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        ));
    }
    Ok(response)
}

fn language(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 40
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

async fn index(Extension(browser): Extension<Arc<Browser>>) -> Html<String> {
    let source = if browser.source_root.is_some() {
        r#"href="/source.zip" download="source.zip""#
    } else {
        r#"href="https://github.com/zrws/PDFMathTranslate-next/tree/codex/rust-easyui-desktop" target="_blank""#
    };
    let welcome = if browser.welcome.is_empty() {
        String::new()
    } else {
        format!(
            r#"<iframe class="welcome" title="欢迎" sandbox referrerpolicy="no-referrer" srcdoc="{}"></iframe>"#,
            html_escape::encode_double_quoted_attribute(&browser.welcome)
        )
    };
    let shared = if browser.public.is_some() {
        r#"<meta name="pdf2zh-shared" content="true">"#
    } else {
        ""
    };
    let prefs = browser.prefs.lock().unwrap();
    let language = browser
        .language
        .as_deref()
        .or_else(|| language(&prefs["ui_lang"]))
        .unwrap_or_default();
    Html(
        INDEX
            .replacen(r##"href="#project-source""##, source, 1)
            .replacen(
                "</head>",
                &format!(
                    "<meta name=\"pdf2zh-csrf\" content=\"{}\">{shared}<meta name=\"pdf2zh-language\" content=\"{language}\">\n</head>",
                    browser.csrf
                ),
                1,
            )
            .replacen("<!-- web-welcome -->", &welcome, 1)
            .replacen("<!-- web-language -->", r#"<script src="i18n.js"></script>"#, 1),
    )
}

fn routes(app: App, browser: Arc<Browser>) -> Router {
    let mut router = Router::new();
    // Local downloads and file-manager access are absent from the shared router.
    if browser.public.is_none() && browser.locator.is_some() {
        router = router
            .route(
                "/api/files/from-url",
                post(download::import).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/api/reveal",
                post(reveal::locate).layer(DefaultBodyLimit::max(128 * 1024)),
            );
    }
    router
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/source.zip", get(source_archive))
        .route(
            "/i18n.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    I18N,
                )
            }),
        )
        .route(
            "/app.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    JS,
                )
            }),
        )
        .route(
            "/ui.css",
            get(async || ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], UI)),
        )
        .route(
            "/styles.css",
            get(async || ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES)),
        )
        .route(
            "/api/version",
            get(async || Json(json!({"version":env!("CARGO_PKG_VERSION")}))),
        )
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/prefs", get(get_prefs).put(put_prefs))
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
            "/api/assets/cancel",
            post(async |State(app): State<App>| Json(app.assets.cancel())),
        )
        .route(
            "/api/files",
            post(upload).layer(DefaultBodyLimit::max(documents::MAX_PDF + 256 * 1024)),
        )
        .route("/api/files/{id}/preview", get(documents::file_preview))
        .route("/api/tasks", get(tasks).post(create).delete(clear))
        .route("/api/history", get(history))
        .route("/api/tasks/{id}", get(task))
        .route("/api/tasks/{id}/cancel", post(cancel))
        .route("/api/tasks/{id}/retry", post(retry))
        .route("/api/tasks/{id}/source", get(source))
        .route("/api/tasks/{id}/preview", get(documents::task_preview))
        .route(
            "/api/tasks/{id}/source-preview",
            get(documents::source_preview),
        )
        .route("/api/tasks/{id}/download", get(download))
        .route(
            "/api/glossary",
            get(server::glossary)
                .post(documents::upload_glossary)
                .delete(server::delete_glossary_by_query)
                .layer(DefaultBodyLimit::max(documents::MAX_CSV + 128 * 1024)),
        )
        .route("/api/glossary/{source}", delete(server::delete_glossary))
        .layer(Extension(browser.clone()))
        .layer(middleware::from_fn_with_state(browser, authorize))
        .with_state(app)
}

fn selected(row: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|k| Some((k.to_string(), row.get(k)?.clone())))
            .collect(),
    )
}

fn prefs(row: &Value) -> Value {
    selected(row, &["theme", "ui_lang", "auto_update", "open_output_dir"])
}

async fn get_prefs(Extension(browser): Extension<Arc<Browser>>) -> Json<Value> {
    Json(prefs(&browser.prefs.lock().unwrap()))
}
async fn put_prefs(
    State(app): State<App>,
    Extension(browser): Extension<Arc<Browser>>,
    Object(data): Object,
) -> Reply {
    blocking(move || {
        let mut original = browser.prefs.lock().unwrap();
        let mut row = original.clone();
        for (key, value) in data.as_object().unwrap() {
            match key.as_str() {
                "theme" if matches!(text(value), "light" | "dark" | "system") => (),
                "ui_lang" if language(value).is_some() => (),
                "auto_update" | "open_output_dir" if value.is_boolean() => (),
                "download_directory" if text(value).is_empty() => continue,
                _ => return Err(ApiError::bad("不支持此网页偏好设置。")),
            }
            row[key] = value.clone();
        }
        if browser.save {
            files::atomic_json(&files::owned(&app.home, &browser.prefs_path)?, &row)?;
        }
        *original = row;
        Ok(Json(prefs(&original)))
    })
    .await
}

async fn get_settings(
    State(app): State<App>,
    Extension(browser): Extension<Arc<Browser>>,
) -> Reply {
    blocking(move || {
        let store = app.store();
        Ok(Json(browser.settings(settings::get(&store)?)))
    })
    .await
}
async fn put_settings(
    State(app): State<App>,
    Extension(browser): Extension<Arc<Browser>>,
    headers: HeaderMap,
    Object(mut update): Object,
) -> Reply {
    blocking(move || {
        let fields = update.as_object_mut().unwrap();
        fields.retain(|key, v| !v.is_null() || nullable(key));
        for key in fields.keys() {
            if !SETTINGS_FIELDS.contains(&key.as_str())
                && !worker::PDF_OPTIONS.contains(&key.as_str())
            {
                return Err(ApiError::bad("网页不支持此设置。"));
            }
            if browser.locked
                && matches!(
                    key.as_str(),
                    "api_key"
                        | "rpc_doclayout"
                        | "service"
                        | "base_url"
                        | "model"
                        | "provider_options"
                        | "term_service"
                        | "term_api_key"
                        | "term_base_url"
                        | "term_model"
                        | "term_provider_options"
                )
            {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "启动时已锁定服务及敏感参数。",
                ));
            }
        }
        let mut store = app.store();
        browser.check_settings(&headers)?;
        let active = settings::get(&store)?;
        browser.service(
            update["service"]
                .as_str()
                .unwrap_or_else(|| text(&active["service"])),
        )?;
        if let Some(term) = update["term_service"].as_str().filter(|s| !s.is_empty()) {
            browser.service(term)?;
        }
        let row = settings::put(&mut store, &update)?;
        *browser.settings_tag.lock().unwrap() = Browser::new_tag();
        Ok(Json(browser.settings(row)))
    })
    .await
}

async fn upload(State(app): State<App>, form: Multipart) -> Reply {
    let Json(row) = documents::upload_impl(app, form, false).await?;
    Ok(Json(file_info(&row)))
}

fn file_info(row: &Value) -> Value {
    let name = text(&row["filename"])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("document.pdf");
    json!({"file_id":row["file_id"],"filename":name,"size":row["size_bytes"],"pages":row["page_count"]})
}

// Open an existing upload with the current options. This must never trigger
// another translation or expose the original desktop import directory.
pub(super) async fn source(State(app): State<App>, Param(id): Param<String>) -> Reply {
    let reader = app.clone();
    let (path, meta, legacy) = blocking(move || {
        let app = reader;
        let row = {
            let store = app.store();
            let task = store.state["tasks"]
                .get(&id)
                .filter(|task| task["hidden"] != true)
                .ok_or_else(|| ApiError::missing("任务不存在。"))?;
            selected(
                task,
                &[
                    "file_path",
                    "file_sha256",
                    "legacy_web",
                    "stage",
                    "page_count",
                ],
            )
        };
        let path = worker::source(&app.home, &row)?;
        let file_id = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let meta = documents::metadata(&app.home, file_id)?;
        let identity = files::identity(&path)?;
        if identity["sha256"] != row["file_sha256"]
            || identity["sha256"] != meta["sha256"]
            || identity["size_bytes"] != meta["size_bytes"]
            || (migration::legacy(&row) && meta["page_count"] != row["page_count"])
        {
            return Err(ApiError::conflict("原文件已改变，请重新导入 PDF。"));
        }
        Ok((path, meta, migration::legacy(&row)))
    })
    .await?;
    if legacy {
        documents::validate_pages(&app, &path, &meta["page_count"]).await?;
    }
    Ok(Json(file_info(&meta)))
}

fn result(row: &Value) -> Value {
    let mut result = selected(
        row,
        &[
            "id",
            "filename",
            "lang_in",
            "lang_out",
            "status",
            "progress",
            "stage",
            "message",
            "error",
            "page_count",
            "created_at",
            "finished_at",
            "parent_task_id",
            "glossary_reused",
            "glossary_scope",
        ],
    );
    worker::add_metrics(&mut result, row);
    result["has_source"] = json!(text(&row["file_sha256"]).len() == 64 && row["hidden"] != true);
    if migration::legacy(row) {
        result["legacy_web"] = json!(true);
    }
    // Legacy errors can contain filesystem paths or an entire HTTP URL.
    // Keep the local task inspectable without echoing them into HTML.
    for key in ["error", "message", "stage"] {
        let value = text(&result[key]);
        if !value.is_empty() && (value.contains(['/', '\\']) || migration::legacy(row)) {
            result[key] = json!(match text(&row["status"]) {
                "done" => "翻译完成",
                "failed" => "翻译失败，请在本机查看任务详情。",
                "cancelled" => "已取消",
                _ => "正在处理",
            });
        }
    }
    if let Some(name) = row["filename"].as_str() {
        result["filename"] = json!(name.rsplit(['/', '\\']).next().unwrap_or("document.pdf"));
    }
    result["pages"] = row["options"]["pages"].clone();
    result["options"] = selected(&row["options"], TASK_FIELDS);
    for &key in worker::PDF_OPTIONS {
        if !matches!(key, "formular_font_pattern" | "formular_char_pattern")
            && let Some(v) = row["options"].get(key)
        {
            result["options"][key] = v.clone();
        }
    }
    result["duration"] = json!(
        row["finished_at"]
            .as_f64()
            .zip(row["created_at"].as_f64())
            .map(|(a, b)| (a - b).max(0.))
    );
    result["outputs"] = json!({});
    for kind in [
        "mono",
        "dual",
        "mono_no_watermark",
        "dual_no_watermark",
        "glossary",
    ] {
        if row["outputs"].get(kind).is_some() {
            result["outputs"][kind] = json!(filename(row, kind));
        }
    }
    result
}

fn filename(row: &Value, kind: &str) -> String {
    let name = text(&row["filename"])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("document");
    let base = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let ext = if kind == "glossary" { "csv" } else { "pdf" };
    format!("{base}.{kind}.{ext}")
}

async fn tasks(State(app): State<App>) -> Json<Value> {
    Json(app.store().tasks_with(result))
}
async fn history(State(app): State<App>, Query(query): Query<server::History>) -> Reply {
    Ok(Json(app.store().history_with(
        query.cursor.as_deref(),
        query.limit.unwrap_or(50),
        result,
    )?))
}
async fn task(State(app): State<App>, Param(id): Param<String>) -> Reply {
    app.store().state["tasks"]
        .get(&id)
        .map(|row| Json(result(row)))
        .ok_or_else(|| ApiError::missing("任务不存在。"))
}

async fn enqueue(
    app: App,
    browser: Arc<Browser>,
    headers: HeaderMap,
    mut payload: Value,
    parent: Option<String>,
) -> Reply {
    let key = if headers.contains_key("idempotency-key") {
        server::key(&headers)?
    } else {
        Uuid::new_v4().to_string()
    };
    blocking(move || {
        let fields = payload.as_object_mut().unwrap();
        fields.retain(|key, v| !v.is_null() || nullable(key));
        if fields.keys().any(|k| {
            k != "file_id"
                && !TASK_FIELDS.contains(&k.as_str())
                && !worker::PDF_OPTIONS.contains(&k.as_str())
        }) {
            return Err(ApiError::bad(
                "网页不支持指定服务器文件路径、保存位置或渠道。",
            ));
        }
        if browser.public.is_some() {
            for key in ["formular_font_pattern", "formular_char_pattern"] {
                if !payload[key].is_null() {
                    return Err(ApiError::bad("共享会话不允许更改公式识别规则。"));
                }
                payload.as_object_mut().unwrap().remove(key);
            }
        }
        if parent.is_none() {
            payload["save_mode"] = json!("custom");
        }
        let task = worker::submit_checked(&app, &payload, &key, parent.as_deref(), |options| {
            // submit_checked holds the same store lock as PUT and returns any
            // previous receipt before this check. Retries use their snapshot.
            if parent.is_none() {
                browser.check_settings(&headers)?;
            }
            browser.service(text(&options["engine"]["service"]))?;
            let term = text(&options["term_credential_provider"]);
            if options["auto_term_extraction"] == true && !term.is_empty() {
                browser.service(term)?;
            }
            // A desktop retry can carry an automatic save, including its
            // original source directory. A browser job can only be downloaded.
            options["auto_export"] = json!(false);
            options["save_mode"] = json!("custom");
            options["source_directory"] = json!("");
            options["export_dir"] = json!(app.home.join("work/outputs"));
            Ok(())
        })?;
        Ok(Json(result(&task)))
    })
    .await
}

async fn create(
    State(app): State<App>,
    Extension(browser): Extension<Arc<Browser>>,
    headers: HeaderMap,
    Object(payload): Object,
) -> Reply {
    enqueue(app, browser, headers, payload, None).await
}
async fn retry(
    State(app): State<App>,
    Extension(browser): Extension<Arc<Browser>>,
    headers: HeaderMap,
    Param(id): Param<String>,
) -> Reply {
    enqueue(app, browser, headers, json!({}), Some(id)).await
}
async fn cancel(State(app): State<App>, Param(id): Param<String>) -> Reply {
    blocking(move || Ok(Json(result(&worker::cancel(&app, &id)?)))).await
}
async fn clear(State(app): State<App>) -> Reply {
    blocking(move || {
        app.store().clear()?;
        Ok(Json(json!({"cleared":true})))
    })
    .await
}

async fn download(
    State(app): State<App>,
    Param(id): Param<String>,
    Query(opts): Query<documents::Options>,
) -> ApiResult<Response> {
    let name = filename(&app.task(&id)?, opts.kind());
    let mut response = documents::download(State(app), Param(id), Query(opts)).await?;
    let header = format!(
        "attachment; filename*=UTF-8''{}",
        utf8_percent_encode(&name, NON_ALPHANUMERIC)
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&header).map_err(|_| ApiError::bad("无效文件名。"))?,
    );
    Ok(response)
}

async fn shutdown() -> io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {r=tokio::signal::ctrl_c()=>r,_=term.recv()=>Ok(())}
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

pub async fn web(home: &Path, legacy_root: &Path, config: &Value) -> Result<()> {
    if config["gui_settings"]["share"] != true {
        return run_web(home, legacy_root, config, None).await;
    }
    let target = share::Target::configured()?;
    let private = share::private_home(home)?;
    let result = run_web(private.path(), legacy_root, config, Some(target)).await;
    private
        .close()
        .context("无法移除临时共享工作区，请退出占用文件的程序并检查本机数据目录。")?;
    result
}

async fn run_web(
    home: &Path,
    legacy_root: &Path,
    config: &Value,
    target: Option<share::Target>,
) -> Result<()> {
    let gui = &config["gui_settings"];
    let public = target.is_some();
    let port = gui
        .get("server_port")
        .map_or(Some(7860), |p| u16::try_from(p.as_u64()?).ok())
        .context("Web 端口无效。")?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .context("无法监听 Web 端口，请检查端口占用。")?;
    let port = listener.local_addr()?.port();
    let _writer = server::own(home)?;
    if public {
        // Do not import a single legacy configuration, upload or historical
        // task into an externally visible workspace.
        settings::recover(home, &home.join("unused-legacy-root"))?;
    } else {
        settings::recover(home, legacy_root)?;
    }
    let mut store = Store::open(home, &home.join("downloads"))?;
    if !public {
        migration::history(&mut store, legacy_root)?;
    }
    let stop = CancellationToken::new();
    let app = App::new(
        store,
        Auth::new(port, &Uuid::new_v4().to_string()),
        stop.clone(),
    )?;
    {
        let mut store = app.store();
        let mut raw = config.clone();
        let tier = raw
            .as_object_mut()
            .context("无效的 Web 设置。")?
            .remove("resource_tier");
        if public {
            raw["config_file"] = Value::Null;
            raw["basic"]["debug"] = json!(false);
            raw["gui_settings"]["disable_config_auto_save"] = json!(true);
            raw["gui_settings"]["disable_gui_sensitive_input"] = json!(true);
            raw["gui_settings"]["auth_file"] = Value::Null;
            raw["gui_settings"]["welcome_page"] = Value::Null;
            raw["translation"]["glossaries"] = Value::Null;
            raw["translation"]["custom_system_prompt"] = Value::Null;
            raw["translation"]["output"] = Value::Null;
        }
        settings::session(&mut store, &raw)?;
        if let Some(tier) = tier {
            ensure!(
                matches!(text(&tier), "eco" | "balanced" | "performance"),
                "无效的资源档位。"
            );
            store.session.as_mut().context("会话未初始化。")?["prefs"]["resource_tier"] = tier;
        }
    }
    let mut browser = Browser::new(&app, gui)?;
    browser.language = language(&config["web_ui_language"]).map(str::to_owned);
    let mut tunnel = if let Some(target) = target {
        // Credential, engine and workspace validation must finish before even
        // a trusted local tunnel process is allowed to start.
        let (origin, tunnel) = tokio::select! {
            result=target.start(port, home)=>result?,
            _=shutdown()=>return Ok(()),
        };
        if tunnel.is_none() {
            writeln!(
                io::stdout().lock(),
                "WebUI upstream: http://127.0.0.1:{port}/"
            )?;
        }
        writeln!(io::stdout().lock(), "WebUI ready: {}/", origin.url())?;
        browser.public = Some(origin);
        tunnel
    } else {
        writeln!(io::stdout().lock(), "WebUI ready: http://127.0.0.1:{port}/")?;
        None
    };
    io::stdout().flush()?;
    let router = routes(app.clone(), Arc::new(browser));
    let server = server::run(listener, app, router);
    tokio::pin!(server);
    let lost = tokio::select! {
        result=&mut server=>return result,
        _=shutdown()=>false,
        _=async {
            if let Some(tunnel) = &mut tunnel { tunnel.wait().await; }
            else { std::future::pending::<()>().await; }
        }=>true,
    };
    stop.cancel();
    if let Some(tunnel) = &mut tunnel {
        tunnel.stop().await;
    }
    server.await?;
    ensure!(!lost, "共享程序已退出，Web 会话随之关闭。");
    Ok(())
}

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
