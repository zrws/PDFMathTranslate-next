//! CSV uploads are owned copies. Editing a glossary that points at an external
//! CLI file creates a new local version, without modifying the user's original.
//! Frozen tasks point at immutable copies named by the original file hash.
use super::{Conflict, config, migrate};
use crate::{
    control::Store,
    files::{fingerprint, identity, owned},
};
use anyhow::{Context, Result, ensure};
use csv::{ReaderBuilder, StringRecord, WriterBuilder};
use serde::ser::{SerializeSeq, Serializer};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile, TempDir};

const LIMIT: u64 = 20 * 1024 * 1024;
const UPLOAD_FIELD_LIMIT: usize = 8 * 1024;
const LARGE: &str = "术语表超过 20 MB，请精简后重试。";
const MANUAL: &str = ".config/pdf2zh/glossaries";
const SNAPSHOTS: &str = "work/glossary-snapshots";
const PREFIX: &str = "manual-";
const INVALID: &str = "请使用 UTF-8 编码的 CSV 术语表，每行包含原文和译文。";
const CHANGED: Conflict = Conflict("术语快照已改变或不可用，请重新导入并创建任务。");

fn name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .context("术语表文件名无效。")
}

fn paths(cfg: &Value) -> Vec<PathBuf> {
    cfg["translation"]["glossaries"]
        .as_str()
        .unwrap_or_default()
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn bind(cfg: &mut Value, paths: &[PathBuf], separator: &str) -> Result<()> {
    let mut names = Vec::new();
    for p in paths {
        let s = p.to_str().context("无法读取术语表路径。")?;
        ensure!(
            !s.contains([',', ';']),
            "术语表路径不能包含英文逗号或分号。"
        );
        names.push(s);
    }
    cfg["translation"]["glossaries"] = if names.is_empty() {
        Value::Null
    } else {
        json!(names.join(separator))
    };
    Ok(())
}

fn open(home: &Path, path: &Path) -> Result<File> {
    if path.starts_with(home) {
        owned(home, path)?;
    }
    let metadata = fs::metadata(path).context("无法读取术语表，请检查配置中的文件路径。")?;
    ensure!(metadata.is_file(), "无效的术语表文件。");
    ensure!(metadata.len() <= LIMIT, LARGE);
    Ok(File::open(path)?)
}

// Accept the two-column legacy format, and the source,target[,tgt_lng]
// format with arbitrary column order, quoted newlines and a UTF-8 BOM.
fn read(
    input: impl Read,
    upload: bool,
    mut row: impl FnMut(&StringRecord, Option<(&str, &str)>) -> Result<()>,
) -> Result<()> {
    let mut csv = ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(input.take(LIMIT + 1));
    let mut first = true;
    let mut indices = (0, 1);
    // Reuse the parser's record buffer even when counting millions of rows
    // beyond the requested UI page.
    let mut record = StringRecord::new();
    while csv
        .read_record(&mut record)
        .map_err(|_| anyhow::anyhow!(INVALID))?
    {
        let first_column = record.get(0).unwrap_or_default().trim();
        // Preserve comment rows, but "#" and "#tag" are valid terms when
        // a separate target column is present.
        let comment = first_column
            .strip_prefix('#')
            .is_some_and(|rest| record.len() == 1 || rest.starts_with(char::is_whitespace));
        if comment || record.iter().all(|s| s.trim().is_empty()) {
            continue;
        }
        if first {
            first = false;
            let idx = |key: &str| {
                record
                    .iter()
                    .position(|v| v.trim().eq_ignore_ascii_case(key))
            };
            if let (Some(src), Some(tgt)) = (idx("source"), idx("target")) {
                indices = (src, tgt);
                let header = record
                    .iter()
                    .map(|v| match v.trim().to_ascii_lowercase().as_str() {
                        "source" => "source",
                        "target" => "target",
                        "tgt_lng" => "tgt_lng",
                        _ => v,
                    })
                    .collect::<StringRecord>();
                row(&header, None)?;
                continue;
            }
            let header = if record.len() >= 3 {
                vec!["source", "target", "tgt_lng"]
            } else {
                vec!["source", "target"]
            };
            row(&StringRecord::from(header), None)?;
        }
        let source = record.get(indices.0).context(INVALID)?.trim();
        let target = record.get(indices.1).context(INVALID)?.trim();
        if !source.is_empty() {
            // Preserve arbitrary metadata and older files. The limit applies
            // only to the two visible fields of a newly uploaded entry.
            if upload {
                ensure!(
                    source.len().max(target.len()) <= UPLOAD_FIELD_LIMIT,
                    "术语表第 {} 行的原文或译文超过 8192 个 UTF-8 字节，请缩短或拆分后重新上传。",
                    record.position().map_or(1, |p| p.line())
                );
            }
            row(&record, Some((source, target)))?;
        }
    }
    Ok(())
}

fn visit(
    home: &Path,
    files: &[PathBuf],
    q: &str,
    mut row: impl FnMut(&str, &str, &str) -> Result<()>,
) -> Result<()> {
    // Compile the literal once. Unicode-aware search can then borrow the
    // reusable CSV record directly, without allocating folded copies of it.
    let query = if q.is_empty() {
        None
    } else {
        Some(
            regex::RegexBuilder::new(&regex::escape(q))
                .case_insensitive(true)
                .size_limit(1 << 20)
                .dfa_size_limit(1 << 20)
                .build()
                .context("请缩短术语搜索内容。")?,
        )
    };
    for file in files {
        if !file.try_exists()? {
            continue;
        }
        let filename = name(file)?;
        let filter = query.as_ref().filter(|pattern| !pattern.is_match(filename));
        read(open(home, file)?, false, |_, entry| {
            if let Some((source, target)) = entry
                && filter.is_none_or(|pattern| pattern.is_match(source) || pattern.is_match(target))
            {
                row(source, target, filename)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn list(home: &Path, files: &[PathBuf], page: Option<(usize, usize)>, q: &str) -> Result<Value> {
    let (offset, limit) = page.unwrap_or((0, usize::MAX));
    let mut total = 0usize;
    let mut rows = Vec::new();
    visit(home, files, q, |source, target, filename| {
        if total >= offset && rows.len() < limit {
            rows.push(json!({"source":source,"target":target,"file":filename}));
        }
        total += 1;
        Ok(())
    })?;
    if page.is_some() {
        let mut value = json!({"total":total});
        value["rows"] = rows.into();
        Ok(value)
    } else {
        Ok(rows.into())
    }
}

// The legacy API returns an unpaged array. Encode each borrowed CSV record
// straight into the controller's buffered temporary file. The writer must
// report success (including flush) before changing the active CSV binding.
fn stream(home: &Path, files: &[PathBuf], out: &mut dyn io::Write) -> Result<()> {
    #[derive(serde::Serialize)]
    struct Row<'a> {
        source: &'a str,
        target: &'a str,
        file: &'a str,
    }
    let mut serializer = serde_json::Serializer::new(&mut *out);
    let mut rows = serializer.serialize_seq(None).map_err(io::Error::from)?;
    visit(home, files, "", |source, target, file| {
        rows.serialize_element(&Row {
            source,
            target,
            file,
        })
        .map_err(io::Error::from)?;
        Ok(())
    })?;
    rows.end().map_err(io::Error::from)?;
    out.flush()?;
    Ok(())
}

pub fn glossary_stream(store: &Store, out: &mut dyn io::Write) -> Result<()> {
    stream(&store.home, &paths(&config(store)?), out)
}

pub fn glossary(store: &Store) -> Result<Value> {
    list(&store.home, &paths(&config(store)?), None, "")
}

pub fn glossary_page(store: &Store, offset: usize, limit: usize) -> Result<Value> {
    glossary_search_page(store, offset, limit, "")
}

pub fn glossary_search_page(store: &Store, offset: usize, limit: usize, q: &str) -> Result<Value> {
    list(
        &store.home,
        &paths(&config(store)?),
        Some((offset, limit)),
        q,
    )
}

fn validate_upload_name(filename: &str) -> Result<()> {
    let stem = filename
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    ensure!(
        filename.len() <= 255
            && !stem.is_empty()
            && filename.to_ascii_lowercase().ends_with(".csv")
            && !filename.contains(['\\', '/', ':', '<', '>', '"', '|', '?', '*', ';', ','])
            && !filename.chars().any(char::is_control)
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !["COM", "LPT"].iter().any(|p| stem
                .strip_prefix(p)
                .is_some_and(|n| n.parse::<u8>().is_ok())),
        "请选择文件名有效的 CSV 术语表。"
    );
    Ok(())
}

/// An upload gets a private manual-XXXXXX directory. Only rebind names
/// produced by stage(), when that exact directory and a valid local CSV
/// were moved along with the default profile. Never open the previous
/// path or rewrite user-supplied CLI and external TOML overrides.
pub(super) fn relocate_uploads(home: &Path, cfg: &mut Value) -> Result<bool> {
    let mut files = paths(cfg);
    let root = home.join(MANUAL);
    let mut changed = false;
    for file in &mut files {
        if !file.is_absolute()
            || file.starts_with(&root)
            || file
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            continue;
        }
        let Some(dir) = file.parent() else { continue };
        let Some(folder) = dir.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !dir.parent().is_some_and(|p| p.ends_with(MANUAL))
            || !folder
                .strip_prefix(PREFIX)
                .is_some_and(|id| id.len() == 6 && id.bytes().all(|c| c.is_ascii_alphanumeric()))
        {
            continue;
        }
        let filename = name(file)?;
        validate_upload_name(filename)?;
        let candidate = owned(home, &root.join(folder).join(filename))?;
        if !candidate.try_exists()? {
            continue;
        }
        read(open(home, &candidate)?, false, |_, _| Ok(()))?;
        *file = candidate;
        changed = true;
    }
    if changed {
        bind(cfg, &files, ";")?;
    }
    Ok(changed)
}

fn stage(
    home: &Path,
    filename: &str,
    input: impl Read,
    remove: Option<&str>,
) -> Result<(TempDir, PathBuf, usize, usize)> {
    validate_upload_name(filename)?;
    let root = migrate::local(home, MANUAL)?;
    fs::create_dir_all(&root)?;
    let dir = Builder::new().prefix(PREFIX).tempdir_in(root)?;
    let path = owned(home, &dir.path().join(filename))?;
    let mut out = WriterBuilder::new()
        .flexible(true)
        .from_writer(File::create_new(&path)?);
    let (mut kept, mut deleted) = (0, 0);
    read(input, remove.is_none(), |row, entry| {
        if let Some((source, _)) = entry {
            if Some(source) == remove {
                deleted += 1;
                return Ok(());
            }
            kept += 1;
        }
        out.write_record(row)?;
        Ok(())
    })?;
    out.flush()?;
    let file = out.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    ensure!(file.metadata()?.len() <= LIMIT, LARGE);
    Ok((dir, path, kept, deleted))
}

fn save<T>(
    store: &mut Store,
    mut cfg: Value,
    files: Vec<PathBuf>,
    staged: Vec<TempDir>,
    render: impl FnOnce(&Path, &[PathBuf]) -> Result<T>,
) -> Result<T> {
    let old = paths(&cfg);
    bind(&mut cfg, &files, ";")?;
    let result = render(&store.home, &files)?;
    let root = migrate::local(&store.home, MANUAL)?;
    migrate::commit(
        store,
        cfg,
        super::live(store)["prefs"].clone(),
        super::live(store)["channels"].clone(),
    )?;
    for folder in staged {
        let _ = folder.keep();
    }
    // Only retire old uploads from our own staging directories.
    for file in old.into_iter().filter(|_| {
        store.session.as_ref().is_none_or(|s| {
            s["external"].is_null()
                && s["config"]["gui_settings"]["disable_config_auto_save"] != true
        })
    }) {
        if !files.contains(&file)
            && let Some(dir) = file.parent()
            && dir.parent() == Some(root.as_path())
            && name(dir).is_ok_and(|s| s.starts_with(PREFIX))
            && owned(&store.home, &file).is_ok()
        {
            let _ = fs::remove_file(&file);
            let _ = fs::remove_dir(dir);
        }
    }
    store.emit("settings.updated", json!({"changed":true}));
    Ok(result)
}

pub fn upload_glossary(store: &mut Store, filename: &str, bytes: &[u8]) -> Result<Value> {
    upload(store, filename, bytes, |home, files| {
        list(home, files, None, "")
    })
}

pub fn upload_glossary_stream(
    store: &mut Store,
    filename: &str,
    bytes: &[u8],
    out: &mut dyn io::Write,
) -> Result<()> {
    upload(store, filename, bytes, |home, files| {
        stream(home, files, out)
    })
}

pub fn upload_glossary_page(
    store: &mut Store,
    filename: &str,
    bytes: &[u8],
    offset: usize,
    limit: usize,
) -> Result<Value> {
    upload(store, filename, bytes, |home, files| {
        list(home, files, Some((offset, limit)), "")
    })
}

fn upload<T>(
    store: &mut Store,
    filename: &str,
    bytes: &[u8],
    render: impl FnOnce(&Path, &[PathBuf]) -> Result<T>,
) -> Result<T> {
    ensure!(bytes.len() <= LIMIT as usize, LARGE);
    let cfg = config(store)?;
    let mut files = paths(&cfg);
    let (dir, path, count, _) = stage(&store.home, filename, bytes, None)?;
    ensure!(count > 0, INVALID);
    files.retain(|f| name(f).is_ok_and(|n| !n.eq_ignore_ascii_case(filename)));
    files.push(path);
    save(store, cfg, files, vec![dir], render)
}

pub fn delete_glossary(store: &mut Store, source: &str, filename: Option<&str>) -> Result<Value> {
    delete(store, source, filename, |home, files| {
        list(home, files, None, "")
    })
}

pub fn delete_glossary_stream(
    store: &mut Store,
    source: &str,
    filename: Option<&str>,
    out: &mut dyn io::Write,
) -> Result<()> {
    delete(store, source, filename, |home, files| {
        stream(home, files, out)
    })
}

pub fn delete_glossary_page(
    store: &mut Store,
    source: &str,
    filename: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    delete(store, source, filename, |home, files| {
        list(home, files, Some((offset, limit)), "")
    })
}

fn delete<T>(
    store: &mut Store,
    source: &str,
    filename: Option<&str>,
    render: impl FnOnce(&Path, &[PathBuf]) -> Result<T>,
) -> Result<T> {
    let cfg = config(store)?;
    let mut files = Vec::new();
    let mut staged = Vec::new();
    for file in paths(&cfg) {
        let current = name(&file)?;
        if file.try_exists()? && filename.is_none_or(|name| name == current) {
            let (dir, path, kept, deleted) = stage(
                &store.home,
                current,
                open(&store.home, &file)?,
                Some(source),
            )?;
            if deleted != 0 {
                if kept != 0 {
                    staged.push(dir);
                    files.push(path);
                }
                continue;
            }
        }
        files.push(file);
    }
    save(store, cfg, files, staged, render)
}

pub(super) fn freeze(home: &Path, settings: &mut Value) -> Result<Value> {
    let dir = migrate::local(home, SNAPSHOTS)?;
    let mut fingerprints = Vec::new();
    let mut copies = Vec::new();
    for file in paths(settings) {
        let src = open(home, &file)?;
        let mut hash = identity(&file)?;
        ensure!(
            hash["size_bytes"].as_u64().is_some_and(|n| n <= LIMIT),
            LARGE
        );
        let dest = owned(
            home,
            &dir.join(format!("{}.csv", hash["sha256"].as_str().unwrap())),
        )?;
        if !dest.try_exists()? {
            fs::create_dir_all(&dir)?;
            let mut tmp = NamedTempFile::new_in(&dir)?;
            ensure!(
                io::copy(&mut src.take(LIMIT + 1), &mut tmp)? <= LIMIT,
                LARGE
            );
            tmp.as_file().sync_all()?;
            ensure!(
                identity(tmp.path())? == hash,
                Conflict("术语表在复制时发生变化，请重试。")
            );
            if let Err(e) = tmp.persist_noclobber(&dest)
                && e.error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(e.error.into());
            }
        }
        ensure!(identity(&owned(home, &dest)?)? == hash, CHANGED);
        hash["path"] = json!(dest);
        fingerprints.push(hash);
        copies.push(dest);
    }
    bind(settings, &copies, ",")?;
    Ok(fingerprints.into())
}

pub(super) fn verify(home: &Path, options: &Value) -> Result<()> {
    let dir = migrate::local(home, SNAPSHOTS)?;
    let files = paths(&options["settings_snapshot"]);
    let hashes = options["glossary_fingerprints"]
        .as_array()
        .context(CHANGED)?;
    ensure!(files.len() == hashes.len(), CHANGED);
    for (file, entry) in files.iter().zip(hashes) {
        let sha = entry["sha256"].as_str().context(CHANGED)?;
        ensure!(
            sha.len() == 64
                && sha.bytes().all(|b| b.is_ascii_hexdigit())
                && file == &dir.join(format!("{sha}.csv"))
                && entry["path"] == json!(file),
            CHANGED
        );
        let file = owned(home, file).context(CHANGED)?;
        ensure!(
            file.is_file() && fs::metadata(&file).context(CHANGED)?.len() <= LIMIT,
            CHANGED
        );
        ensure!(
            identity(&file).context(CHANGED)?
                == json!({"sha256":sha,"size_bytes":entry["size_bytes"]}),
            CHANGED
        );
    }
    Ok(())
}

/// The caller has verified an upload or output in the relocated profile.
/// Never open an old path or grant an unverified snapshot a new fingerprint.
/// Fail without modifying the task if any copy is absent or different.
pub(crate) fn relocate_snapshot(
    options: &mut Value,
    previous_home: &Path,
    home: &Path,
) -> Result<bool> {
    let snapshot = &options["settings_snapshot"];
    let files = paths(snapshot);
    if files.is_empty() || previous_home == home {
        return Ok(false);
    }
    ensure!(
        previous_home.is_absolute()
            && home.is_absolute()
            && options["settings_fingerprint"] == fingerprint(snapshot),
        CHANGED
    );
    let old = previous_home.join(SNAPSHOTS);
    let new = migrate::local(home, SNAPSHOTS)?;
    let mut candidate = json!({
        "settings_snapshot":snapshot,
        "glossary_fingerprints":options["glossary_fingerprints"],
    });
    let entries = candidate["glossary_fingerprints"]
        .as_array_mut()
        .context(CHANGED)?;
    ensure!(files.len() == entries.len(), CHANGED);
    let mut moved = Vec::with_capacity(files.len());
    for (file, entry) in files.iter().zip(entries) {
        ensure!(
            file.parent() == Some(old.as_path()) && entry["path"] == json!(file),
            CHANGED
        );
        let path = new.join(name(file)?);
        entry["path"] = json!(path);
        moved.push(path);
    }
    bind(&mut candidate["settings_snapshot"], &moved, ",")?;
    verify(home, &candidate)?;
    options["settings_fingerprint"] = json!(fingerprint(&candidate["settings_snapshot"]));
    options["settings_snapshot"] = candidate["settings_snapshot"].take();
    options["glossary_fingerprints"] = candidate["glossary_fingerprints"].take();
    Ok(true)
}
