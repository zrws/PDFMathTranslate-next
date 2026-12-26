//! Stream multipart data straight to a private spool. Parsing is intentionally
//! outside the controller so closing a preview connection cancels its process.
use super::{ApiError, ApiResult, App, blocking, child, text};
use crate::{files, settings};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Multipart, Path as Param, Query, State, multipart::MultipartError},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{Stream, TryStreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tempfile::TempPath;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Child,
    time::timeout,
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

pub(super) const MAX_PDF: usize = 100 * 1024 * 1024;
pub(super) const MAX_CSV: usize = 20 * 1024 * 1024;
const MAX_PREVIEW: usize = 32 * 1024 * 1024;

impl From<MultipartError> for ApiError {
    fn from(err: MultipartError) -> Self {
        Self::new(err.status(), "无法读取导入文件，请检查文件大小与格式。")
    }
}

#[derive(Clone)]
struct Frame {
    count: u32,
    index: u32,
    png: Bytes,
}

impl IntoResponse for Frame {
    fn into_response(self) -> Response {
        (
            [
                ("content-type", "image/png".to_owned()),
                ("x-page-count", self.count.to_string()),
                ("x-page-index", self.index.to_string()),
                ("cache-control", "private, max-age=30".to_owned()),
            ],
            self.png,
        )
            .into_response()
    }
}

#[derive(PartialEq, Eq)]
struct Key {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
    page: u32,
    width: u32,
}

#[derive(Default)]
pub(super) struct Cache(VecDeque<(Key, Frame)>);
impl Cache {
    fn get(&mut self, key: &Key) -> Option<Frame> {
        let i = self.0.iter().position(|(k, _)| k == key)?;
        let item = self.0.remove(i)?;
        let frame = item.1.clone();
        self.0.push_front(item);
        Some(frame)
    }

    fn add(&mut self, key: Key, frame: Frame) {
        self.0.push_front((key, frame));
        while self.0.len() > 8
            || self.0.iter().map(|(_, f)| f.png.len()).sum::<usize>() > MAX_PREVIEW
        {
            self.0.pop_back();
        }
    }
}

/// An aborted HTTP request drops its preview future immediately. Actively
/// reap the child on disconnect instead of leaving a zombie until another
/// process happens to deliver SIGCHLD to the Tokio runtime.
struct PreviewChild(Option<Child>);
impl Drop for PreviewChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take()
            && child.id().is_some()
        {
            let _ = child.start_kill();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = child.wait().await;
                });
            }
        }
    }
}

async fn render_child(home: &Path, path: &Path, page: u32, width: u32) -> Result<Frame> {
    let mut process = child(home, "preview")?
        .arg(path)
        .arg(page.to_string())
        .arg(width.to_string())
        .spawn()?;
    let mut buf = Vec::new();
    let max = if width == 0 { 4096 } else { MAX_PREVIEW + 4096 };
    let mut stream = process
        .stdout
        .take()
        .context("预览管道不可用。")?
        .take(max as u64);
    let mut process = PreviewChild(Some(process));
    stream.read_to_end(&mut buf).await?;
    ensure!(
        stream.limit() > 0 && process.0.as_mut().unwrap().wait().await?.success(),
        "预览失败。"
    );
    let offset = buf
        .iter()
        .position(|b| *b == b'\n')
        .context("页数不可用。")?;
    let metadata: Value = serde_json::from_slice(&buf[..offset])?;
    let count = metadata["page_count"].as_u64().context("页数不可用。")?;
    let index = metadata["page_index"].as_u64().context("页码不可用。")?;
    ensure!(
        (1..=10000).contains(&count) && (1..=count).contains(&index),
        "页数超出范围。"
    );
    // Vec growth can otherwise keep almost twice the cache's byte budget.
    buf.shrink_to_fit();
    let png = Bytes::from(buf).slice(offset + 1..);
    ensure!(
        width == 0 || (png.len() <= MAX_PREVIEW && png.starts_with(b"\x89PNG\r\n\x1a\n")),
        "无效的预览图像。"
    );
    Ok(Frame {
        count: count as u32,
        index: index as u32,
        png,
    })
}

async fn render(app: &App, path: &Path, page: u32, width: u32) -> ApiResult<Frame> {
    let mut cache = app.render.lock().await;
    let meta = path.metadata()?;
    let key = Key {
        path: path.to_owned(),
        modified: meta.modified()?,
        size: meta.len(),
        page,
        width,
    };
    if let Some(hit) = cache.get(&key) {
        return Ok(hit);
    }
    let frame = tokio::select! {
        _=app.stop.cancelled()=>return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "服务正在停止。")),
        result=timeout(Duration::from_secs(30), render_child(&app.home, path, page, width))=>result,
    }
    .map_err(|_| {
        ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "预览读取超时，请更换页面或继续翻译。",
        )
    })?
    .map_err(|_| ApiError::bad("无法读取 PDF，请确认文件未损坏、未加密且不超过 10,000 页。"))?;
    if width > 0 {
        cache.add(key, frame.clone());
    }
    Ok(frame)
}

/// The older .NET client sends an RFC 2047 encoded filename.
fn filename(raw: &str) -> String {
    let parts = raw.split('?').collect::<Vec<_>>();
    let decoded = match parts.as_slice() {
        ["=", charset, encoding, encoded, "="]
            if charset.eq_ignore_ascii_case("utf-8") && encoding.eq_ignore_ascii_case("b") =>
        {
            STANDARD
                .decode(encoded)
                .ok()
                .and_then(|data| String::from_utf8(data).ok())
        }
        _ => None,
    };
    decoded
        .as_deref()
        .unwrap_or(raw)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .replace(|c: char| c.is_control() || r#"<>:"|?*"#.contains(c), "_")
}

fn file_id(filename: &str) -> String {
    let stem = &filename[..filename.len() - 4];
    // An upload and its .meta.json sidecar may move between NTFS, a
    // network share and a UTF-8 filesystem. Keep both limits on every host.
    // The full display name stays in metadata and existing IDs remain valid.
    let mut name = String::new();
    let mut units = 0;
    for ch in stem.chars() {
        units += ch.len_utf16();
        if name.len() + ch.len_utf8() > 225 || units > 176 {
            break;
        }
        name.push(ch);
    }
    format!("{}__{name}.pdf", &Uuid::new_v4().simple().to_string()[..8])
}

pub(super) fn upload_id(id: &str) -> bool {
    id.len() >= 15
        && !id.contains(['/', '\\', '\0', ':'])
        && id.as_bytes()[..8].iter().all(u8::is_ascii_hexdigit)
        && id[8..].starts_with("__")
        && id.to_ascii_lowercase().ends_with(".pdf")
}

pub(super) fn upload_path(home: &Path, id: &str) -> ApiResult<PathBuf> {
    let invalid = || ApiError::missing("文件不存在，请重新导入。");
    if !upload_id(id) {
        return Err(invalid());
    }
    let path = files::owned(home, &home.join("work/uploads").join(id)).map_err(|_| invalid())?;
    if !path.is_file() {
        return Err(invalid());
    }
    Ok(path)
}

pub(super) fn metadata(home: &Path, id: &str) -> ApiResult<Value> {
    let path = upload_path(home, id)?;
    let meta = files::owned(home, &path.with_extension("meta.json"))?;
    let mut row =
        files::read_json(&meta).map_err(|_| ApiError::missing("文件信息不可用，请重新导入。"))?;
    if row["file_id"] != id
        || (Path::new(text(&row["path"])) != path
            && !super::relocate::upload(home, &path, &mut row))
        || !row["filename"].is_string()
        || !row["page_count"]
            .as_u64()
            .is_some_and(|n| (1..=10_000).contains(&n))
    {
        return Err(ApiError::conflict("文件信息已改变，请重新导入。"));
    }
    Ok(row)
}

pub(super) fn output_path(home: &Path, task: &Value, kind: &str) -> ApiResult<PathBuf> {
    let path = Path::new(text(&task["outputs"][kind]["path"]));
    let root = home.join("work/outputs").join(text(&task["id"]));
    if !path.starts_with(&root) || files::owned(home, path).is_err() || !path.is_file() {
        return Err(ApiError::missing("产物已移动或不可用，请重试翻译。"));
    }
    Ok(path.to_owned())
}

struct Staged {
    path: TempPath,
    name: String,
    size: usize,
    hash: String,
}
async fn read_pdf(
    dir: &Path,
    name: String,
    chunks: impl Stream<Item = ApiResult<Bytes>>,
) -> ApiResult<Staged> {
    let mut chunks = std::pin::pin!(chunks);
    if name.len() <= 4 || !name.to_ascii_lowercase().ends_with(".pdf") {
        return Err(ApiError::bad("仅支持 PDF 文件。"));
    }
    let (file, path) = tempfile::Builder::new()
        .suffix(".pdf")
        .tempfile_in(dir)?
        .into_parts();
    let mut out = tokio::fs::File::from_std(file);
    let mut sha = Sha256::new();
    let mut size = 0;
    let mut head = Vec::with_capacity(1024);
    while let Some(chunk) = chunks.try_next().await? {
        size += chunk.len();
        if size > MAX_PDF {
            return Err(ApiError::large("PDF 超过 100 MB，请拆分后导入。"));
        }
        head.extend_from_slice(&chunk[..chunk.len().min(1024 - head.len())]);
        out.write_all(&chunk).await?;
        sha.update(&chunk);
    }
    if !head.windows(5).any(|prefix| prefix == b"%PDF-") {
        return Err(ApiError::bad("文件不是有效的 PDF。"));
    }
    out.flush().await?;
    out.sync_all().await?;
    Ok(Staged {
        path,
        name,
        size,
        hash: files::hex(&sha.finalize()),
    })
}

pub(super) async fn upload(State(app): State<App>, form: Multipart) -> ApiResult<Json<Value>> {
    upload_impl(app, form, true).await
}

pub(super) async fn upload_impl(
    app: App,
    mut form: Multipart,
    allow_source: bool,
) -> ApiResult<Json<Value>> {
    let dir = files::owned(&app.home, &app.home.join("work/uploads"))?;
    let mut pdf = None;
    let mut source = String::new();
    while let Some(mut field) = form.next_field().await? {
        match field.name() {
            Some("file") if pdf.is_none() => {
                let name = filename(field.file_name().unwrap_or("文档.pdf"));
                pdf = Some(read_pdf(&dir, name, field.map_err(ApiError::from)).await?);
            }
            Some("source_path") if allow_source && source.is_empty() => {
                let mut data = Vec::new();
                while let Some(chunk) = field.chunk().await? {
                    if data.len() + chunk.len() > 4 * 32767 {
                        return Err(ApiError::bad("源文件路径无效。"));
                    }
                    data.extend_from_slice(&chunk);
                }
                source =
                    String::from_utf8(data).map_err(|_| ApiError::bad("源文件路径编码无效。"))?;
            }
            _ => return Err(ApiError::bad("导入请求无效，请选择单个 PDF 文件。")),
        }
    }
    let pdf = pdf.ok_or_else(|| ApiError::bad("请选择 PDF 文件。"))?;
    publish(app, dir, pdf, source).await
}

// The link importer uses the exact multipart spool, byte cap, header,
// renderer and metadata validation, with no local source path.
pub(super) async fn download_pdf(
    app: App,
    label: &str,
    chunks: impl Stream<Item = ApiResult<Bytes>>,
) -> ApiResult<Json<Value>> {
    let dir = files::owned(&app.home, &app.home.join("work/uploads"))?;
    let mut name = filename(label);
    if name.trim_matches([' ', '.']).is_empty() || name.eq_ignore_ascii_case(".pdf") {
        name = "document".into();
    }
    if !name.to_ascii_lowercase().ends_with(".pdf") {
        name.push_str(".pdf");
    }
    let pdf = read_pdf(&dir, name, chunks).await?;
    publish(app, dir, pdf, String::new()).await
}

async fn publish(app: App, dir: PathBuf, pdf: Staged, source: String) -> ApiResult<Json<Value>> {
    let count = render(&app, &pdf.path, 1, 0).await?.count;
    blocking(move || {
        let id = file_id(&pdf.name);
        let path = files::owned(&app.home, &dir.join(&id))?;
        let meta = files::owned(&app.home, &path.with_extension("meta.json"))?;
        let mut row = json!({"file_id":id,"filename":pdf.name,"path":path,"page_count":count,
            "size_bytes":pdf.size,"sha256":pdf.hash});
        if !source.is_empty() {
            let original = files::directory(&source)?;
            if source.chars().count() > 32767
                || !original.is_file()
                || files::identity(&original)? != json!({"size_bytes":pdf.size,"sha256":pdf.hash})
            {
                return Err(ApiError::conflict(
                    "源文件已改变，请重新导入后再保存到源目录。",
                ));
            }
            row["source_directory"] = json!(original.parent());
        }
        if meta.try_exists()? || pdf.path.persist_noclobber(&path).is_err() {
            return Err(ApiError::conflict(
                "保存文件失败，请检查目录权限后重新导入；已有文件已保留。",
            ));
        }
        if let Err(err) = files::atomic_json(&meta, &row) {
            let _ = fs::remove_file(path);
            return Err(err.into());
        }
        row.as_object_mut().unwrap().remove("path");
        Ok(Json(row))
    })
    .await
}

pub(super) async fn upload_glossary(
    State(app): State<App>,
    Query(opts): Query<super::server::GlossaryPage>,
    mut form: Multipart,
) -> ApiResult<Response> {
    let page = opts.page()?;
    // Only one CSV buffer may coexist with the parsed glossary result.
    let permit = app
        .csv_gate
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::conflict("正在处理另一份术语表，请稍后再试。"))?;
    let mut field = form
        .next_field()
        .await?
        .filter(|f| f.name() == Some("file"))
        .ok_or_else(|| ApiError::bad("请选择 CSV 文件。"))?;
    let name = filename(field.file_name().unwrap_or("glossary.csv"));
    let mut data = Vec::new();
    while let Some(chunk) = field.chunk().await? {
        if data.len() + chunk.len() > MAX_CSV {
            return Err(ApiError::large("术语表超过 20 MB，请精简后重试。"));
        }
        let additional = chunk.len();
        if data.len() + additional > data.capacity() {
            let reserve = additional.max(256 * 1024).min(MAX_CSV - data.len());
            data.try_reserve_exact(reserve)
                .map_err(|_| ApiError::large("术语表过大，请精简后重试。"))?;
        }
        data.extend_from_slice(&chunk);
    }
    let Some((offset, limit)) = page else {
        return super::glossary::legacy(app, move |store, out| {
            let _permit = permit;
            settings::upload_glossary_stream(store, &name, &data, out)
        })
        .await;
    };
    blocking(move || {
        let _permit = permit;
        let mut store = app.store();
        Ok(Json(settings::upload_glossary_page(
            &mut store, &name, &data, offset, limit,
        )?)
        .into_response())
    })
    .await
}

#[derive(Deserialize, Default)]
pub(super) struct Options {
    page: Option<i64>,
    width: Option<i64>,
    kind: Option<String>,
}

impl Options {
    pub(super) fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or("dual")
    }
    async fn preview(&self, app: &App, path: &Path) -> ApiResult<Response> {
        let page = self.page.unwrap_or(1).clamp(1, 10_000) as u32;
        let width = self.width.unwrap_or(1200).clamp(200, 1600) as u32;
        Ok(render(app, path, page, width).await?.into_response())
    }
}

pub(super) async fn file_preview(
    State(app): State<App>,
    Param(id): Param<String>,
    Query(opts): Query<Options>,
) -> ApiResult<Response> {
    let path = upload_path(&app.home, &id)?;
    opts.preview(&app, &path).await
}

pub(super) async fn task_preview(
    State(app): State<App>,
    Param(id): Param<String>,
    Query(opts): Query<Options>,
) -> ApiResult<Response> {
    let path = output_path(&app.home, &app.task(&id)?, opts.kind())?;
    opts.preview(&app, &path).await
}

pub(super) async fn source_preview(
    State(app): State<App>,
    Param(id): Param<String>,
    Query(opts): Query<Options>,
) -> ApiResult<Response> {
    let task = app.task(&id)?;
    let file = Path::new(text(&task["file_path"]));
    let path = upload_path(
        &app.home,
        file.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default(),
    )?;
    if path != file {
        return Err(ApiError::missing("原文不可用，请重新导入。"));
    }
    opts.preview(&app, &path).await
}

/// Historical Web uploads were originally parsed by a different renderer.
/// Check the saved count in our isolated PDF child when the user reopens one.
pub(super) async fn validate_pages(app: &App, path: &Path, pages: &Value) -> ApiResult<()> {
    if pages.as_u64() != Some(u64::from(render(app, path, 1, 0).await?.count)) {
        return Err(ApiError::conflict(
            "原文页数与历史记录不符，请重新导入 PDF。",
        ));
    }
    Ok(())
}

pub(super) async fn download(
    State(app): State<App>,
    Param(id): Param<String>,
    Query(opts): Query<Options>,
) -> ApiResult<Response> {
    let path = output_path(&app.home, &app.task(&id)?, opts.kind())?;
    let content = if opts.kind() == "glossary" {
        "text/csv; charset=utf-8"
    } else {
        "application/pdf"
    };
    let file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    Ok((
        [
            (header::CONTENT_TYPE, content.to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        Body::from_stream(ReaderStream::new(file)),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn link_download_uses_the_upload_spool_and_removes_incomplete_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let file = || "download.pdf".to_owned();
        let run = |parts: Vec<ApiResult<Bytes>>| {
            read_pdf(folder.path(), file(), futures_util::stream::iter(parts))
        };
        let ready = run(vec![
            Ok(Bytes::from_static(b"%PD")),
            Ok(Bytes::from_static(b"F-1.7")),
        ])
        .await
        .unwrap();
        assert_eq!(ready.size, 8);
        assert_eq!(ready.hash, files::digest(b"%PDF-1.7"));
        assert_eq!(fs::read(&ready.path)?, b"%PDF-1.7");
        drop(ready);
        assert!(run(vec![Ok(Bytes::from_static(b"HTML"))]).await.is_err());
        assert!(
            run(vec![
                Ok(Bytes::from_static(b"%PDF-")),
                Err(ApiError::bad("closed"))
            ])
            .await
            .is_err()
        );
        assert_eq!(fs::read_dir(folder.path())?.count(), 0);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn aborted_preview_is_reaped_without_launching_another_process() -> Result<()> {
        let child = tokio::process::Command::new("/bin/sleep")
            .arg("60")
            .kill_on_drop(true)
            .spawn()?;
        let path = PathBuf::from(format!("/proc/{}", child.id().unwrap()));
        drop(PreviewChild(Some(child)));
        timeout(Duration::from_secs(10), async {
            while path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }

    #[test]
    fn preview_cache_enforces_both_limits_and_refreshes_recency() {
        let mut cache = Cache::default();
        let key = |page| Key {
            path: PathBuf::from("paper.pdf"),
            modified: SystemTime::UNIX_EPOCH,
            size: 1,
            page,
            width: 900,
        };
        let frame = |index, png| Frame {
            count: 100,
            index,
            png,
        };
        for page in 1..=8 {
            cache.add(key(page), frame(page, Bytes::from_static(b"png")));
        }
        assert!(cache.get(&key(1)).is_some());
        cache.add(key(9), frame(9, Bytes::from_static(b"png")));
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&key(1)).is_some());
        // Share the same small allocation between test frames. The cache
        // charges the logical length of every image, even when shared.
        let png = Bytes::from(vec![0; MAX_PREVIEW / 8 + 1]);
        for page in 10..=17 {
            cache.add(key(page), frame(page, png.clone()));
        }
        assert!(cache.get(&key(10)).is_none());
        assert_eq!(cache.get(&key(11)).unwrap().index, 11);
        assert_eq!(cache.0.len(), 7);
    }

    #[test]
    fn bounded_unicode_uploads_and_no_escape() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let uploads = root.join("work").join("uploads");
        fs::create_dir_all(&uploads)?;
        for (stem, kept) in [
            ("论".repeat(190), "论".repeat(75)),
            ("a".repeat(190), "a".repeat(176)),
            ("🧮".repeat(70), "🧮".repeat(56)),
            ("x".repeat(173) + "🧮🧮", "x".repeat(173) + "🧮"),
        ] {
            let raw = format!("{stem}.pdf");
            let encoded = format!("=?UTF-8?B?{}?=", STANDARD.encode(raw.as_bytes()));
            assert_eq!(filename(&encoded), raw);
            let id = file_id(&raw);
            assert!(upload_id(&id));
            assert_eq!(id[10..], format!("{kept}.pdf"));
            let path = uploads.join(&id);
            fs::write(&path, b"test")?;
            assert_eq!(upload_path(root, &id).unwrap(), path);
            let row = json!({"file_id":id,"path":path,"filename":raw,"page_count":1});
            files::atomic_json(&path.with_extension("meta.json"), &row)?;
            assert_eq!(metadata(root, &id).unwrap(), row);
        }
        for id in [
            "../bad.pdf",
            "12345678__../x.pdf",
            "12345678__..\\x.pdf",
            "12345678__x.pdf:bad.pdf",
            "１２３４５６７８__x.pdf",
        ] {
            assert!(upload_path(root, id).is_err());
        }
        Ok(())
    }
}
