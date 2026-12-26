//! Pinned native resources. No Python packages, CMap pickle files or tokenizer
//! downloads are needed. Only an explicit prepare request may access a mirror.
use crate::{control::Shared, files};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sha3::Sha3_256;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use tokio_util::sync::CancellationToken;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MANIFEST: &str = include_str!("../../../../source/pdf2zh_next/desktop/assets.lock.json");
const OCR: &str = include_str!("ocr.lock.json");
const OFFLINE: &str = "offline_assets_rust_v1.zip";

#[derive(Deserialize)]
struct Asset {
    path: String,
    bytes: u64,
    #[serde(default)]
    sha3_256: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    source: String,
}

fn inventory() -> &'static [Asset] {
    static ROWS: OnceLock<Vec<Asset>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let mut rows: Vec<Asset> = serde_json::from_str(MANIFEST).expect("asset lockfile");
        rows.retain(|r| r.path.starts_with("fonts/") || r.path.starts_with("models/"));
        rows.extend(serde_json::from_str::<Vec<Asset>>(OCR).expect("OCR lockfile"));
        rows
    })
}

impl Asset {
    fn ocr(&self) -> bool {
        !self.source.is_empty()
    }
    fn urls(&self) -> Vec<String> {
        let path = &self.path;
        if self.ocr() {
            return vec![self.source.clone()];
        }
        if let Some(name) = path.strip_prefix("models/") {
            return vec![
                format!(
                    "https://huggingface.co/wybxc/DocLayout-YOLO-DocStructBench-onnx/resolve/main/{name}?download=true"
                ),
                format!(
                    "https://www.modelscope.cn/models/AI-ModelScope/DocLayout-YOLO-DocStructBench-onnx/resolve/master/{name}"
                ),
            ];
        }
        vec![
            format!(
                "https://raw.githubusercontent.com/funstory-ai/BabelDOC-Assets/refs/heads/main/{path}"
            ),
            format!(
                "https://huggingface.co/datasets/awwaawwa/BabelDOC-Assets/resolve/main/{path}?download=true"
            ),
            format!(
                "https://www.modelscope.cn/datasets/awwaawwa/BabelDOCAssets/resolve/master/{path}"
            ),
        ]
    }

    fn target(&self, home: &Path) -> Result<PathBuf> {
        files::owned(home, &home.join(".cache/babeldoc").join(&self.path))
    }

    fn check(&self, path: &Path, cancel: &CancellationToken) -> Result<()> {
        let file = File::open(path)?;
        ensure!(file.metadata()?.len() == self.bytes, "资源大小不符");
        let mut reader = file.take(self.bytes + 1);
        let mut buf = vec![0; 128 * 1024];
        let mut sha2 = Sha256::new();
        let mut sha3 = Sha3_256::new();
        loop {
            check_cancel(cancel)?;
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if self.ocr() {
                sha2.update(&buf[..n]);
            } else {
                sha3.update(&buf[..n]);
            }
        }
        let valid = if self.ocr() {
            files::hex(&sha2.finalize()) == self.sha256
        } else {
            files::hex(&sha3.finalize()) == self.sha3_256
        };
        ensure!(valid, "资源校验失败");
        Ok(())
    }

    fn stage(
        &self,
        home: &Path,
        mut src: impl Read,
        cancel: &CancellationToken,
    ) -> Result<NamedTempFile> {
        let parent = self.target(home)?.parent().unwrap().to_owned();
        fs::create_dir_all(&parent)?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        let mut left = self.bytes;
        let mut buf = vec![0; 128 * 1024];
        loop {
            check_cancel(cancel)?;
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64).context("资源超出清单大小")?;
            tmp.write_all(&buf[..n])?;
        }
        ensure!(left == 0, "资源不完整");
        tmp.as_file().sync_all()?;
        self.check(tmp.path(), cancel)?;
        Ok(tmp)
    }

    async fn fetch(
        &self,
        client: &reqwest::Client,
        home: &Path,
        url: &str,
        cancel: &CancellationToken,
        progress: &mut impl FnMut(u64),
    ) -> Result<()> {
        let path = self.target(home)?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        let mut resp = client.get(url).send().await?.error_for_status()?;
        ensure!(
            resp.content_length().is_none_or(|size| size == self.bytes),
            "响应长度不符"
        );
        let mut bytes = 0;
        while let Some(chunk) = resp.chunk().await? {
            bytes += chunk.len() as u64;
            ensure!(bytes <= self.bytes, "超过资源大小限制");
            tmp.write_all(&chunk)?;
            progress(bytes);
        }
        tmp.as_file().sync_all()?;
        self.check(tmp.path(), cancel)?;
        check_cancel(cancel)?;
        tmp.persist(&path)?;
        Ok(())
    }
}

fn check_cancel(c: &CancellationToken) -> Result<()> {
    ensure!(!c.is_cancelled(), "资源准备已取消");
    Ok(())
}

#[derive(Default)]
struct State {
    status: Value,
    active: Option<CancellationToken>,
}

#[derive(Clone)]
pub struct Assets {
    home: PathBuf,
    store: Shared,
    state: Arc<Mutex<State>>,
}

impl Assets {
    pub fn new(store: Shared) -> Self {
        let home = store.lock().unwrap().home.clone();
        let state = State {
            status: initial(false),
            active: None,
        };
        Self {
            home,
            store,
            state: Arc::new(Mutex::new(state)),
        }
    }
    pub fn status(&self) -> Value {
        self.state.lock().unwrap().status.clone()
    }
    pub fn verify(&self) {
        self.start(false, false);
    }
    pub fn prepare(&self) -> Value {
        self.start(true, false)
    }
    pub fn prepare_ocr(&self) -> Value {
        self.start(true, true)
    }
    pub fn cancel(&self) -> Value {
        let state = self.state.lock().unwrap();
        if let Some(cancel) = &state.active {
            cancel.cancel();
        }
        state.status.clone()
    }
    fn publish(&self, data: Value, finished: bool) {
        {
            let mut state = self.state.lock().unwrap();
            state.status = data.clone();
            if finished {
                state.active = None;
            }
        }
        self.store.lock().unwrap().emit("assets.updated", data);
    }
    fn start(&self, online: bool, ocr: bool) -> Value {
        let cancel = CancellationToken::new();
        let data = initial(ocr);
        {
            let mut state = self.state.lock().unwrap();
            if state.active.is_some() {
                return state.status.clone();
            }
            state.active = Some(cancel.clone());
            state.status = data.clone();
        }
        let this = self.clone();
        std::thread::spawn(move || {
            let mut update = |v: Value| this.publish(v, false);
            match run(&this.home, online, ocr, &cancel, &mut update) {
                Ok(done) => this.publish(done, true),
                Err(_) => {
                    let mut status = this.status();
                    let (state, phase, msg) = if cancel.is_cancelled() {
                        (
                            "missing",
                            "cancelled",
                            "资源准备已取消，已校验的文件会保留。",
                        )
                    } else {
                        (
                            "failed_retryable",
                            "failed_retryable",
                            "资源准备失败，请检查网络、磁盘空间和目录权限后重试，或导入离线资源。",
                        )
                    };
                    status["state"] = json!(state);
                    status["phase"] = json!(phase);
                    status["message"] = json!(msg);
                    // Optional OCR must not prevent use of an intact native layout.
                    if ocr
                        && let Ok(normal) = run(
                            &this.home,
                            false,
                            false,
                            &CancellationToken::new(),
                            &mut |_| {},
                        )
                        && normal["state"] == "ready"
                    {
                        status["state"] = json!("ready");
                        status["ocr_ready"] = json!(false);
                        status["message"] = json!(format!("普通 PDF 可翻译。OCR {msg}"));
                    }
                    this.publish(status, true);
                }
            }
        });
        data
    }
}

fn initial(ocr: bool) -> Value {
    let total: u64 = inventory()
        .iter()
        .filter(|r| ocr || !r.ocr())
        .map(|r| r.bytes)
        .sum();
    json!({"state":"verifying","phase":"verifying","message":"正在核对离线资源…","completed_bytes":0,
        "total_bytes":total,"ocr_ready":false,"preparing_ocr":ocr})
}

/// Run on a blocking thread, independent of the controller event loop.
fn run(
    home: &Path,
    online: bool,
    ocr: bool,
    cancel: &CancellationToken,
    update: &mut impl FnMut(Value),
) -> Result<Value> {
    let bundle = std::env::current_exe()?
        .parent()
        .context("缺少程序目录")?
        .join("resources/babeldoc");
    let mut status = initial(ocr);
    update(status.clone());
    let mut done = 0;
    let mut missing = 0;
    let mut ocr_ready = true;
    let mut network = None;
    let mut last = Instant::now();
    for row in inventory() {
        check_cancel(cancel)?;
        let target = row.target(home)?;
        let required = ocr || !row.ocr();
        let mut valid = row.check(&target, cancel).is_ok();
        if !valid {
            // The offline installer may contain uncompressed assets. Validate
            // each before exposing it to the PDF renderer or ONNX Runtime.
            if let Ok(input) = File::open(bundle.join(&row.path))
                && let Ok(tmp) = row.stage(home, input, cancel)
            {
                tmp.persist(&target)?;
                valid = true;
            }
        }
        if !valid && required && online {
            if network.is_none() {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let client = reqwest::Client::builder()
                    .https_only(true)
                    .connect_timeout(Duration::from_secs(12))
                    .read_timeout(Duration::from_secs(45))
                    .timeout(Duration::from_secs(600))
                    .user_agent(concat!("PDFMathTranslate/", env!("CARGO_PKG_VERSION")))
                    .build()?;
                network = Some((rt, client));
            }
            let (rt, client) = network.as_ref().unwrap();
            status["phase"] = json!("downloading");
            status["state"] = json!("downloading");
            status["message"] = json!(format!("正在准备 {}", row.path));
            update(status.clone());
            for url in row.urls() {
                let mut show = |n: u64| {
                    if last.elapsed() > Duration::from_millis(200) {
                        status["completed_bytes"] = json!(done + n);
                        update(status.clone());
                        last = Instant::now();
                    }
                };
                valid = rt.block_on(async {
                    tokio::select! {
                        _=cancel.cancelled()=>false,
                        res=row.fetch(client,home,&url,cancel,&mut show)=>res.is_ok()
                    }
                });
                check_cancel(cancel)?;
                if valid {
                    break;
                }
            }
            if !valid {
                bail!("资源下载或校验失败 {}", row.path);
            }
        }
        if row.ocr() {
            ocr_ready &= valid;
        }
        if required {
            if valid {
                done += row.bytes;
            } else {
                missing += 1;
            }
            status["completed_bytes"] = json!(done);
            if last.elapsed() > Duration::from_millis(200) {
                update(status.clone());
                last = Instant::now();
            }
        }
    }
    check_cancel(cancel)?;
    let ready = missing == 0;
    let state = if ready { "ready" } else { "missing" };
    status["state"] = json!(state);
    status["phase"] = json!(state);
    status["message"] = if !ready {
        json!(format!(
            "缺少或损坏 {missing} 项资源，请点击「准备 / 重试资源」。"
        ))
    } else if ocr_ready {
        json!("排版与 OCR 资源已校验 · 可以开始翻译")
    } else {
        json!("排版资源已校验 · 可以开始翻译")
    };
    status["missing_count"] = json!(missing);
    status["ocr_ready"] = json!(ocr_ready);
    status["preparing_ocr"] = json!(false);
    Ok(status)
}

/// The main asset check deliberately ignores unusable *optional* OCR files.
/// Before loading models in a document worker, require all three verified files.
pub(crate) fn has_ocr(home: &Path) -> bool {
    let token = CancellationToken::new();
    inventory()
        .iter()
        .filter(|row| row.ocr())
        .all(|row| row.target(home).and_then(|p| row.check(&p, &token)).is_ok())
}

pub fn warmup(home: &Path, ocr: bool, cancel: &CancellationToken) -> Result<Value> {
    let mut last = Value::Null;
    run(home, true, ocr, cancel, &mut |s| {
        if last != s["message"] {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{}",
                s["message"].as_str().unwrap_or_default()
            );
            last = s["message"].clone();
        }
    })
}

pub fn pack(home: &Path, output: &Path, cancel: &CancellationToken) -> Result<PathBuf> {
    let status = warmup(home, false, cancel)?;
    fs::create_dir_all(output)?;
    let mut tmp = NamedTempFile::new_in(output)?;
    let mut zip = ZipWriter::new(tmp.as_file_mut());
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for row in inventory() {
        check_cancel(cancel)?;
        if row.ocr() && status["ocr_ready"] != true {
            continue;
        }
        zip.start_file(&row.path, opts)?;
        std::io::copy(&mut File::open(row.target(home)?)?, &mut zip)?;
    }
    zip.finish()?;
    tmp.as_file().sync_all()?;
    let path = output.join(OFFLINE);
    tmp.persist(&path)?;
    Ok(path)
}

/// Only read entries named in the application manifest. Even an old BabelDOC
/// archive can be used without extracting arbitrary paths, pickles or links.
pub fn restore(home: &Path, source: &Path, cancel: &CancellationToken) -> Result<()> {
    let mut path = source.to_owned();
    if source.is_dir() {
        path = source.join(OFFLINE);
        if !path.is_file() {
            let mut matches = fs::read_dir(source)?
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                            s.starts_with("offline_assets_") && s.ends_with(".zip")
                        })
                });
            path = matches.next().context("未找到离线资源包")?;
            ensure!(matches.next().is_none(), "请指定一个离线资源包文件");
        }
    }
    let mut archive = ZipArchive::new(File::open(path)?)?;
    let includes_ocr = inventory()
        .iter()
        .any(|r| r.ocr() && archive.index_for_name(&r.path).is_some());
    let mut staged = Vec::new();
    for row in inventory() {
        if !includes_ocr && row.ocr() {
            continue;
        }
        let input = archive
            .by_name(&row.path)
            .with_context(|| format!("离线资源包缺少 {}", row.path))?;
        ensure!(input.size() == row.bytes, "离线资源大小错误 {}", row.path);
        let tmp = row
            .stage(home, input, cancel)
            .with_context(|| format!("离线资源校验失败 {}", row.path))?;
        staged.push((tmp, row.target(home)?));
    }
    check_cancel(cancel)?;
    for (tmp, path) in staged {
        tmp.persist(path)?;
    }
    Ok(())
}

/// A shared browser session has a new private data root. Reuse only the
/// pinned, read-only fonts and models. The normal startup verifier still
/// hashes every resource before accepting any translation.
pub(crate) fn link_cache(source: &Path, dest: &Path) -> Result<()> {
    for asset in inventory() {
        let src = asset.target(source)?;
        if !src.try_exists()? {
            continue;
        }
        let meta = src.symlink_metadata()?;
        ensure!(meta.is_file(), "资源文件类型无效。");
        if meta.len() != asset.bytes {
            continue;
        }
        let dst = asset.target(dest)?;
        fs::create_dir_all(dst.parent().context("共享资源目录无效。")?)?;
        if fs::hard_link(&src, &dst).is_err() {
            // Some removable Windows drives have no hard links. Never replace
            // a file in the private directory, even on this fallback path.
            let mut out = File::create_new(&dst)?;
            let mut input = File::open(&src)?.take(asset.bytes + 1);
            ensure!(
                std::io::copy(&mut input, &mut out)? == asset.bytes,
                "资源大小发生变化。"
            );
        }
        ensure!(
            asset.target(dest)?.symlink_metadata()?.is_file(),
            "共享资源类型无效。"
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn shared_cache_contains_only_pinned_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let src = root.path();
    let dst = tempfile::tempdir_in(src)?;
    let asset = inventory().iter().min_by_key(|a| a.bytes).unwrap();
    let path = asset.target(src)?;
    fs::create_dir_all(path.parent().unwrap())?;
    File::create_new(&path)?.set_len(asset.bytes)?;
    fs::write(path.with_file_name("not-in-manifest"), b"secret")?;
    link_cache(src, dst.path())?;
    let link = asset.target(dst.path())?;
    assert_eq!(link.metadata()?.len(), asset.bytes);
    assert!(!link.with_file_name("not-in-manifest").exists());
    assert!(link_cache(src, dst.path()).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&path)?;
        std::os::unix::fs::symlink(&link, &path)?;
        assert!(link_cache(src, tempfile::tempdir_in(src)?.path()).is_err());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_and_limits() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let c = CancellationToken::new();
        assert_eq!(inventory().len(), 38);
        assert_eq!(inventory().iter().filter(|r| r.ocr()).count(), 3);
        let mut v = run(home, false, false, &c, &mut |_| {})?;
        assert_eq!(v["missing_count"], 35);
        let mut row = Asset {
            path: "fonts/test".into(),
            bytes: 3,
            sha3_256: String::new(),
            sha256: files::digest(b"abc"),
            source: "https://example.org".into(),
        };
        assert!(row.stage(home, &b"abcd"[..], &c).is_err());
        assert!(row.stage(home, &b"abc"[..], &c).is_ok());
        row.bytes += 1;
        assert!(row.stage(home, &b"abc"[..], &c).is_err());
        c.cancel();
        assert!(run(home, true, false, &c, &mut |s| v = s).is_err());
        Ok(())
    }
}
