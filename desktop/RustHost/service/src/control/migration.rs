//! Only import a legacy history into an empty store. Never move an original,
//! and never accept an output that points outside the legacy outputs tree.
use super::{Store, documents, store::terminal, text};
use crate::files;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};
use tempfile::NamedTempFile;

/// Only actual migration work can earn a one-time startup extension,
/// including verification of a moved portable profile.
#[derive(Default)]
pub(super) struct Progress {
    bytes: u64,
    notify: Option<fn()>,
}

impl Progress {
    pub(super) fn new(notify: Option<fn()>) -> Self {
        Self { bytes: 0, notify }
    }

    pub(super) fn checking(&mut self, bytes: u64) {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes >= 32 * 1024 * 1024
            && let Some(notify) = self.notify.take()
        {
            notify();
        }
    }
}

// The old WebUI recorded an absolute upload path and a few PDF choices.
// It did not record a channel or a reproducible settings snapshot. Never
// reconstruct one from the current profile or trust output paths as inputs.
pub(super) fn legacy(task: &Value) -> bool {
    task["legacy_web"] == true || task["stage"] == "已迁移的历史"
}

/// Open only a regular file without hard links or a final symlink/reparse
/// point. Callers must independently check the path and its ancestor chain.
pub(super) fn open_regular(path: &Path) -> Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    ensure!(file.metadata()?.is_file(), "原文不是普通文件。");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(file.metadata()?.nlink() == 1, "原文含硬链接。");
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns a live handle and info has space for the result.
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        ensure!(
            ok != 0
                && info.nNumberOfLinks == 1
                && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "原文包含链接或重解析点。"
        );
    }
    Ok(file)
}

fn upload(
    home: &Path,
    root: &Path,
    old: &Value,
    copied: &mut HashMap<String, Value>,
    progress: &mut Progress,
) -> Result<Value> {
    let source = Path::new(text(&old["file_path"]));
    let id = source
        .file_name()
        .and_then(|n| n.to_str())
        .context("无原文。")?;
    let name = text(&old["filename"]);
    ensure!(
        documents::upload_id(id)
            && &id[10..] == name
            && !name.chars().any(char::is_control)
            && source == root.join("pdf2zh_files/uploads").join(id),
        "旧原文位置无效。"
    );
    let count = old["page_count"]
        .as_u64()
        .filter(|n| (1..=10_000).contains(n))
        .context("旧原文页数无效。")?;
    // Multiple legacy retries may point at the same 100 MiB upload.
    if let Some(row) = copied.get(id) {
        ensure!(row["page_count"] == count, "原文页数不一致。");
        return Ok(row.clone());
    }
    let checked = files::owned(root, source)?;
    let mut input = open_regular(&checked)?;
    let size = input.metadata()?.len();
    ensure!(
        (5..=documents::MAX_PDF as u64).contains(&size),
        "旧原文大小无效。"
    );
    let mut head = vec![0u8; size.min(1024) as usize];
    input.read_exact(&mut head)?;
    ensure!(head.windows(5).any(|v| v == b"%PDF-"), "原文不是 PDF。");

    let dir = files::owned(home, &home.join("work/uploads"))?;
    let path = files::owned(home, &dir.join(id))?;
    let meta = files::owned(home, &path.with_extension("meta.json"))?;
    let reader = head.as_slice().chain(input).take(size + 1);
    progress.checking(size);
    if path.try_exists()? || meta.try_exists()? {
        // A retry in the old WebUI reused its upload. Reuse only our own
        // verified, byte-identical previous import, never an unrelated file.
        let row = documents::metadata(home, id).map_err(|_| anyhow::anyhow!("原文标识冲突。"))?;
        let (length, hash) = pdfmath_core::export::transfer(reader, None)?;
        ensure!(
            row["legacy_web"] == true
                && row.get("source_directory").is_none()
                && row["filename"] == name
                && row["page_count"] == count
                && row["size_bytes"] == size
                && length == size
                && row["sha256"] == files::hex(&hash)
                && path.metadata()?.len() == size
                && files::identity(&path)?["sha256"] == row["sha256"],
            "原文标识冲突。"
        );
        copied.insert(id.to_owned(), row.clone());
        return Ok(row);
    }
    fs::create_dir_all(&dir)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    let (length, hash) = pdfmath_core::export::transfer(reader, Some(temp.as_file_mut()))?;
    ensure!(length == size, "原文发生改变。");
    temp.as_file().sync_all()?;
    let row = json!({"legacy_web":true, "file_id":id, "filename":name, "page_count":count,
        "path":path, "size_bytes":length, "sha256":files::hex(&hash)});
    temp.persist_noclobber(&path)?;
    if let Err(err) = files::atomic_json(&meta, &row) {
        let _ = fs::remove_file(path);
        return Err(err);
    }
    copied.insert(id.to_owned(), row.clone());
    Ok(row)
}

fn recover_source(
    home: &Path,
    root: &Path,
    old: &Value,
    task: &mut Value,
    copied: &mut HashMap<String, Value>,
    progress: &mut Progress,
) {
    task["legacy_web"] = json!(true);
    let options = &mut task["options"];
    let saved = &old["options"];
    for key in ["no_dual", "no_mono", "auto_term_extraction"] {
        if let Some(value) = saved[key].as_bool() {
            options[key] = json!(value);
        }
    }
    if matches!(
        text(&saved["watermark_output_mode"]),
        "watermarked" | "no_watermark" | "both"
    ) {
        options["watermark_output_mode"] = saved["watermark_output_mode"].clone();
    }
    if let Some(pages) = old["pages"].as_str().or_else(|| saved["pages"].as_str())
        && pages.len() <= 4096
        && pages
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_whitespace() || matches!(b, b',' | b'-'))
    {
        options["pages"] = json!(pages);
    }
    // A missing source must not prevent viewing or exporting old results.
    if let Ok(row) = upload(home, root, old, copied, progress) {
        task["file_path"] = row["path"].clone();
        task["file_sha256"] = row["sha256"].clone();
    }
    // Old exception text may contain a request URL, keys, or local paths.
    // Keep the original only in the private history backup.
    task["message"] = json!("");
    task["error"] = json!(match (text(&task["status"]), task["file_sha256"] == "") {
        ("failed", false) => "旧任务未完成。请载入原文并核对当前设置。",
        ("failed", true) => "旧任务未完成，原文不可用。请重新导入 PDF。",
        _ => "",
    });
}

fn backfill(store: &mut Store, root: &Path, progress: &mut Progress) -> Result<()> {
    // The first native releases already imported outputs, but dropped the
    // file link. Read their immutable backup only for still-visible rows.
    let eligible = |row: &Value| {
        row["stage"] == "已迁移的历史"
            && row["legacy_web"].is_null()
            && row["hidden"] != true
            && row["file_path"] == ""
            && row["file_sha256"] == ""
            && row["options"].as_object().is_some_and(|v| v.is_empty())
    };
    if !store.state["tasks"]
        .as_object()
        .unwrap()
        .values()
        .any(eligible)
    {
        return Ok(());
    }
    let Ok(backup) = files::owned(
        &store.home,
        &store.home.join("config/legacy-history-backup.json"),
    )
    .and_then(|p| files::read_json(&p)) else {
        return Ok(());
    };
    let mut changed = false;
    let mut copied = HashMap::new();
    for old in backup["tasks"].as_array().into_iter().flatten() {
        if let Some(row) = store.state["tasks"].get_mut(text(&old["id"]))
            && eligible(row)
            && row["filename"] == old["filename"]
            && row["created_at"] == old["created_at"]
        {
            recover_source(&store.home, root, old, row, &mut copied, progress);
            changed = true;
        }
    }
    if changed {
        store.persist()?;
    }
    Ok(())
}

fn copy_once(source: &Path, target: &Path, progress: &mut Progress) -> Result<Value> {
    progress.checking(source.metadata()?.len());
    let expected = files::identity(source)?;
    if !target.try_exists()? {
        let dir = target.parent().context("旧产物目录无效。")?;
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        io::copy(&mut File::open(source)?, temp.as_file_mut())?;
        temp.as_file().sync_all()?;
        ensure!(
            files::identity(temp.path())? == expected,
            "旧产物复制校验失败，原件已保留。"
        );
        temp.persist_noclobber(target)?;
    }
    ensure!(
        files::identity(target)? == expected,
        "旧产物已改变，原件已保留。"
    );
    Ok(expected)
}

const MARKER: &str = "config/history-migration-v1.json";
pub(super) const PENDING: &str = "pending_history_v1";
const IN_USE: &str = "工作区已使用、已清空或已开始迁移，不能再次导入。请保留原件并将 PDF2ZH_HOME 指向全新的数据目录。";

fn empty_workspace(home: &Path) -> Result<bool> {
    if files::owned(home, &home.join("config/legacy-history-backup.json"))?.try_exists()? {
        return Ok(false);
    }
    for name in ["work/uploads", "work/outputs", "work/glossary-snapshots"] {
        let dir = files::owned(home, &home.join(name))?;
        if dir.try_exists()? && fs::read_dir(dir)?.next().is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn may_offer_import(home: &Path, legacy: &Path) -> Result<bool> {
    Ok(!legacy.try_exists()?
        && !files::owned(home, &home.join(".config/pdf2zh/config.v3.toml"))?.try_exists()?
        && empty_workspace(home)?)
}

/// This local CLI action is the sole exception to "import on first launch".
/// Never open or merge either side's settings. Inspect the history before
/// Store::open can recover jobs, expire keys or rewrite an occupied workspace.
pub(crate) fn import_legacy_history(home: &Path, root: &str) -> Result<(usize, usize)> {
    let root = files::directory(root).context("旧目录必须为可信的绝对路径。")?;
    let source = files::owned(&root, &root.join("pdf2zh_files/tasks.json"))?;
    open_regular(&source).context("无法打开旧目录中的 pdf2zh_files/tasks.json。")?;
    // The preflight walks the complete JSON without retaining task contents.
    // A typo or malformed JSON must not consume the user's one import.
    #[derive(serde::Deserialize)]
    struct Source {
        #[serde(rename = "tasks")]
        _tasks: Vec<serde::de::IgnoredAny>,
    }
    files::read_json_as::<Source>(&source)
        .context("tasks.json 需要有效的 JSON 和 tasks 数组。请核对旧版目录。")?;
    ensure!(
        !home.starts_with(root.join("pdf2zh_files")),
        "请使用旧版 pdf2zh_files 目录以外的数据目录。"
    );
    let _lock = super::server::own(home)?;
    let marker = files::owned(home, &home.join(MARKER))?;
    let state = files::owned(home, &home.join("config/desktop-state.json"))?;
    ensure!(empty_workspace(home)?, IN_USE);
    if marker.try_exists()? || state.try_exists()? {
        ensure!(
            marker.try_exists()?
                && state.try_exists()?
                && files::read_json(&marker)?[PENDING] == true,
            IN_USE
        );
        let current = files::read_json_as::<super::history_reader::History>(&state)?.0;
        ensure!(
            current[PENDING] == true
                && ["tasks", "keys", "receipts", "exports"]
                    .iter()
                    .all(|k| { current[*k].as_object().is_some_and(|v| v.is_empty()) }),
            IN_USE
        );
    } else {
        // A crash must never let a later ordinary launch pick a different
        // source for a partially copied history.
        files::atomic_json(&marker, &json!({"version":1,"import_started":true}))?;
    }
    let mut store = Store::open(home, &home.join("downloads"))?;
    copy_history(&mut store, &root, &mut Progress::default(), &marker, true)
        .context("旧历史导入中断，原件已保留。请检查目录权限及旧记录，并使用新的数据目录重试。")
}

pub(super) fn history(store: &mut Store, legacy_root: &Path) -> Result<()> {
    history_with_progress(store, legacy_root, &mut Progress::default())
}

pub(super) fn history_with_progress(
    store: &mut Store,
    legacy_root: &Path,
    progress: &mut Progress,
) -> Result<()> {
    let home = &store.home;
    let marker = files::owned(home, &home.join(MARKER))?;
    if marker.try_exists()? {
        return backfill(store, legacy_root, progress);
    }
    copy_history(store, legacy_root, progress, &marker, false).map(|_| ())
}

fn copy_history(
    store: &mut Store,
    legacy_root: &Path,
    progress: &mut Progress,
    marker: &Path,
    explicit: bool,
) -> Result<(usize, usize)> {
    let home = &store.home;
    let legacy = legacy_root.join("pdf2zh_files");
    let source = legacy.join("tasks.json");
    let mut imported = 0usize;
    let mut missing = 0usize;
    let mut copied = HashMap::new();
    let available = store.state["tasks"].as_object().unwrap().is_empty() && source.is_file();
    ensure!(!explicit || available, IN_USE);
    if available {
        let source = files::owned(legacy_root, &source)?;
        let backup = files::owned(home, &home.join("config/legacy-history-backup.json"))?;
        copy_once(&source, &backup, progress)?;
        let raw = files::read_json(&backup)?;
        let rows = raw["tasks"].as_array().context("旧任务记录格式无效。")?;
        for old in rows {
            let id = text(&old["id"]);
            if id.is_empty() || !id.chars().all(char::is_alphanumeric) {
                continue;
            }
            let mut task = json!({
                "id":id,"filename":"历史文档.pdf","created_at":0,
                "status":old["status"],"revision":1,"phase":"finalizing","stage":"已迁移的历史",
                "options":{},"outputs":{},"saved_paths":[],"file_path":"","file_sha256":"",
                "cancel_requested":false
            });
            for k in [
                "filename",
                "lang_in",
                "lang_out",
                "created_at",
                "progress",
                "message",
                "error",
                "finished_at",
                "page_count",
            ] {
                if let Some(v) = old.get(k) {
                    task[k] = v.clone();
                }
            }
            if !terminal(&task) {
                task["status"] = json!("failed");
            }
            recover_source(home, legacy_root, old, &mut task, &mut copied, progress);
            for (kind, value) in old["outputs"].as_object().into_iter().flatten() {
                let path = Path::new(text(value));
                let ext = if kind == "glossary" { "csv" } else { "pdf" };
                if !matches!(kind.as_str(), "dual" | "mono" | "glossary")
                    || !path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
                    || !path.starts_with(legacy.join("outputs"))
                    || files::owned(legacy_root, path).is_err()
                    || !path.is_file()
                    || open_regular(path).is_err()
                {
                    missing += 1;
                    continue;
                }
                let filename = path.file_name().context("旧产物文件名无效。")?;
                let output =
                    files::owned(home, &home.join("work/outputs").join(id).join(filename))?;
                let mut meta = copy_once(path, &output, progress)?;
                meta["path"] = json!(output);
                meta["output_revision"] = json!(1);
                task["outputs"][kind] = meta;
            }
            ensure!(
                store.state["tasks"].get(id).is_none(),
                "旧历史含重复任务标识，原件已保留。"
            );
            store.state["tasks"][id] = task;
            imported += 1;
        }
        store.state.as_object_mut().unwrap().remove(PENDING);
        store.persist()?;
    }
    let mut record = json!({
        "version":1,"imported":imported,"missing_outputs":missing,"originals_retained":true
    });
    // An unreadable optional location can never grant this exception.
    // It must not prevent ordinary startup, either.
    if store.first_open && !available && may_offer_import(home, &legacy).unwrap_or(false) {
        // Two independent records must agree. Existing zero-count markers,
        // restored state without a matching marker and cleared homes stay closed.
        record[PENDING] = json!(true);
        store.state[PENDING] = json!(true);
        // App::new persists this alongside the initial channel and prefs.
    }
    files::atomic_json(marker, &record)?;
    Ok((imported, missing))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(home: &Path, root: &Path) -> Result<Store> {
        let mut store = Store::open(home, home)?;
        history(&mut store, root)?;
        assert_eq!(store.state[PENDING], true);
        store.persist()?;
        Ok(store)
    }

    #[test]
    fn deferred_history_is_explicit_and_never_replaces_channels() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path().join("new");
        let old = temp.path().join("old");
        let mut store = idle(&home, &old)?;
        let profile = home.join(".config/pdf2zh/config.v3.toml");
        fs::create_dir_all(profile.parent().unwrap())?;
        fs::write(&profile, "google = true\n")?;
        store.state["channels"] = json!({"profiles":[{"id":"current","secret":"existing"}]});
        store.persist()?;
        let source = old.join("pdf2zh_files/tasks.json");
        files::atomic_json(
            &source,
            &json!({"tasks":[{"id":"history","status":"done"}]}),
        )?;
        let root = old.to_str().unwrap();
        history(&mut store, &old)?;
        assert!(store.state["tasks"]["history"].is_null());
        let lock = super::super::server::own(&home)?;
        assert!(import_legacy_history(&home, root).is_err());
        drop(lock);
        assert_eq!(import_legacy_history(&home, root)?, (1, 0));
        let mut next = Store::open(&home, &home)?;
        assert_eq!(next.state["tasks"]["history"]["legacy_web"], true);
        assert_eq!(next.state["channels"], store.state["channels"]);
        assert_eq!(fs::read_to_string(profile)?, "google = true\n");
        next.clear()?;
        assert!(import_legacy_history(&home, root).is_err());
        assert_eq!(Store::open(&home, &home)?.state["tasks"], json!({}));
        Ok(())
    }

    #[test]
    fn never_reopen_used_or_interrupted_workspaces() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("old");
        let root = old.to_str().unwrap();
        let source = old.join("pdf2zh_files/tasks.json");
        files::atomic_json(
            &source,
            &json!({"tasks":[{"id":"history","status":"done"}]}),
        )?;
        for kind in [
            "clear", "create", "prior", "snapshot", "backup", "receipt", "orphan",
        ] {
            let home = temp.path().join(kind);
            let mut store = idle(&home, &temp.path().join("absent"))?;
            match kind {
                "clear" => store.clear()?,
                "create" => {
                    let row = store.create(
                        "id",
                        &json!({"sha256":"present"}),
                        json!({}),
                        None,
                        "hash".into(),
                    )?;
                    assert!(store.state.get(PENDING).is_none());
                    store.update(text(&row["id"]), json!({"status":"done"}), true)?;
                    store.clear()?;
                    store.state["keys"] = json!({});
                    store.persist()?;
                }
                "prior" => {
                    files::atomic_json(&home.join(MARKER), &json!({"version":1,"imported":0}))?
                }
                "snapshot" => {
                    files::atomic_json(&home.join("work/glossary-snapshots/a.csv"), &json!([]))?
                }
                "backup" => fs::write(home.join("config/legacy-history-backup.json"), b"partial")?,
                "receipt" => {
                    store.state["receipts"]["old"] = json!({"task_id":"history"});
                    store.persist()?;
                }
                "orphan" => fs::remove_file(home.join(MARKER))?,
                _ => unreachable!(),
            }
            let state = home.join("config/desktop-state.json");
            let before = fs::read(&state)?;
            assert!(import_legacy_history(&home, root).is_err(), "{kind}");
            assert_eq!(fs::read(&state)?, before, "{kind}");
        }
        let fresh = temp.path().join("fresh");
        assert_eq!(import_legacy_history(&fresh, root)?, (1, 0));
        assert!(import_legacy_history(&fresh, root).is_err());
        let broken = temp.path().join("broken");
        for wrong in ["{", "{}", r#"{"tasks":{}}"#, r#"{"tasks":[1,}"#] {
            fs::write(&source, wrong)?;
            assert!(import_legacy_history(&broken, root).is_err());
            assert!(!broken.join(MARKER).exists());
        }
        files::atomic_json(&source, &json!({"tasks":[{"id":"other","status":"done"}]}))?;
        assert_eq!(import_legacy_history(&broken, root)?, (1, 0));
        let interrupted = temp.path().join("interrupted");
        files::atomic_json(
            &interrupted.join(MARKER),
            &json!({"version":1,"import_started":true}),
        )?;
        let mut next = Store::open(&interrupted, &interrupted)?;
        history(&mut next, &old)?;
        assert_eq!(next.state["tasks"], json!({}));
        assert!(import_legacy_history(&interrupted, root).is_err());
        Ok(())
    }

    #[test]
    fn unavailable_optional_files_do_not_block_normal_startup() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path().join("new");
        let old = temp.path().join("absent");
        let mut store = Store::open(&home, &home)?;
        fs::create_dir_all(home.join("work"))?;
        // A non-directory here makes the optional read_dir check fail.
        fs::write(home.join("work/glossary-snapshots"), b"blocked")?;
        history(&mut store, &old)?;
        assert!(store.state[PENDING].is_null());
        assert!(files::read_json(&home.join(MARKER))?[PENDING].is_null());
        Ok(())
    }

    #[test]
    fn only_large_migrations_report_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let mut progress = Progress::new(Some(|| {
            CALLS.fetch_add(1, Ordering::Relaxed);
        }));
        progress.checking(31 * 1024 * 1024);
        assert_eq!(CALLS.load(Ordering::Relaxed), 0);
        progress.checking(1024 * 1024);
        progress.checking(u64::MAX);
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn legacy_uploads_recover_pdf_choices_without_importing_old_service_or_path() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = root.join("pdf2zh_files/uploads");
        let home = root.join("current");
        fs::create_dir_all(&dir)?;
        let id = "c0ffee01__原文.pdf";
        let file = dir.join(id);
        let old = json!({"id":"old","filename":"原文.pdf","file_path":file,
            "status":"cancelled","created_at":10,"page_count":5,"pages":"1,3-4",
            "message":"private-info","error":"private-info",
            "options":{"no_dual":true,"watermark_output_mode":"both","auto_term_extraction":true,
                       "source_directory":"private-info","channel_id":"private-info","auto_export":true,
                       "settings_snapshot":{"secret":"private-info"}}});
        let mut second = old.clone();
        second["id"] = json!("second");
        fs::write(&file, b"%PDF-1.7\nlegacy")?;
        files::atomic_json(
            &root.join("pdf2zh_files/tasks.json"),
            &json!({"tasks":[old,second]}),
        )?;
        let mut store = Store::open(&home, root)?;
        // Count actual bytes checked by the migration, not task counts or
        // duplicate references to the same upload. Simulate earlier large files.
        let history_size = root.join("pdf2zh_files/tasks.json").metadata()?.len();
        let mut progress = Progress::new(Some(|| {}));
        progress.bytes = 32 * 1024 * 1024 - history_size - file.metadata()?.len();
        history_with_progress(&mut store, root, &mut progress)?;
        assert_eq!(progress.bytes, 32 * 1024 * 1024);
        assert!(progress.notify.is_none());
        let row = &store.state["tasks"]["old"];
        assert_eq!(row["legacy_web"], true);
        assert_eq!(row["status"], "cancelled");
        assert_eq!(
            row["file_path"],
            json!(home.join("work").join("uploads").join(id))
        );
        assert_eq!(row["file_sha256"], files::identity(&file)?["sha256"]);
        assert_eq!(
            row["options"],
            json!({"no_dual":true, "auto_term_extraction":true,
            "watermark_output_mode":"both","pages":"1,3-4"})
        );
        assert!(!row.to_string().contains("private-info"));
        assert_eq!(
            store.state["tasks"]["second"]["file_path"],
            row["file_path"]
        );
        let meta = documents::metadata(&home, id).unwrap();
        assert_eq!(meta["sha256"], row["file_sha256"]);
        assert!(meta.get("source_directory").is_none());
        assert_eq!(store.state["keys"], json!({}));
        // The older native importer had already consumed the marker and
        // created these same rows with no upload, even though files remain.
        store.state["tasks"]["old"] = json!({"id":"old","filename":"原文.pdf",
            "created_at":10,"page_count":5,"status":"failed","stage":"已迁移的历史",
            "file_path":"","file_sha256":"","options":{}});
        history(&mut store, root)?;
        assert_eq!(store.state["tasks"]["old"]["file_path"], meta["path"]);
        assert_eq!(store.state["tasks"]["old"]["status"], "failed");
        fs::write(&file, b"changed old upload")?;
        history(&mut store, root)?;
        assert_eq!(
            files::identity(&home.join("work/uploads").join(id))?["sha256"],
            meta["sha256"]
        );
        Ok(())
    }

    #[test]
    fn untrusted_or_changed_uploads_leave_existing_files_and_visible_history_intact() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = root.join("pdf2zh_files/uploads");
        let home = root.join("current");
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(home.join("work/uploads"))?;
        let external = root.join("abcd1234__paper.pdf");
        let existing = home.join("work/uploads/00000001__paper.pdf");
        fs::write(&external, b"%PDF-1.7\nprivate")?;
        fs::write(&existing, b"never replace this")?;
        fs::write(dir.join("00000001__paper.pdf"), b"%PDF-1.7\ndata")?;
        fs::hard_link(&external, dir.join("00000002__paper.pdf"))?;
        fs::write(dir.join("00000003__paper.pdf"), b"not a document")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, dir.join("00000004__paper.pdf"))?;
        let paths = [
            external,
            dir.join("00000001__paper.pdf"),
            dir.join("00000002__paper.pdf"),
            dir.join("00000003__paper.pdf"),
            dir.join("00000004__paper.pdf"),
            dir.join("../../abcd1234__paper.pdf"),
            dir.join("not-a-valid-name.pdf"),
        ];
        let tasks: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                json!({"id":format!("old{i}"), "file_path":path,"filename":"paper.pdf",
                "page_count":1, "status":"running"})
            })
            .collect();
        files::atomic_json(
            &root.join("pdf2zh_files/tasks.json"),
            &json!({"tasks":tasks}),
        )?;
        let mut store = Store::open(&home, root)?;
        history(&mut store, root)?;
        let rows = store.state["tasks"].as_object().unwrap();
        assert_eq!(rows.len(), paths.len());
        for row in rows.values() {
            assert_eq!(row["status"], "failed");
            assert_eq!(row["file_path"], "");
            assert_eq!(row["file_sha256"], "");
        }
        assert_eq!(fs::read(existing)?, b"never replace this");
        assert_eq!(fs::read_dir(home.join("work/uploads"))?.count(), 1);
        Ok(())
    }

    #[test]
    fn only_copy_owned_output_once() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        let old = root.join("pdf2zh_files");
        let source = old.join("outputs/paper.pdf");
        fs::create_dir_all(source.parent().unwrap())?;
        fs::write(&source, b"%PDF-1.7")?;
        let legacy = old.join("tasks.json");
        files::atomic_json(
            &legacy,
            &json!({"tasks":[{"id":"abc","status":"done","outputs":{
             "dual":source,"mono":legacy}},{"id":"r","status":"running"}]}),
        )?;
        let mut s = Store::open(&root.join("local"), root)?;
        history(&mut s, root)?;
        assert_eq!(s.state["tasks"]["abc"]["outputs"]["dual"]["size_bytes"], 8);
        assert!(s.state["tasks"]["abc"]["outputs"]["mono"].is_null());
        assert_eq!(s.state["tasks"]["r"]["status"], "failed");
        assert!(source.is_file());
        s.clear()?;
        history(&mut s, root)?;
        assert!(s.state["tasks"].as_object().unwrap().is_empty());
        Ok(())
    }
}
