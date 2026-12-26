//! Migrate only into the selected home. Keep an authenticated, byte-for-byte
//! archive before removing credentials from TOML or a legacy local backup.
use super::{schema, vault};
use crate::{
    control::Store,
    files::{atomic_bytes, atomic_json, digest, owned, read_json},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

const CONFIG: &str = ".config/pdf2zh/config.v3.toml";
const BACKUPS: &str = "config/legacy-backup";
const MARKER: &str = "config/migration-v1.json";
const JOURNAL: &str = "config/settings-transaction.private.json";
const INVALID: &str = "配置恢复记录无效，原件已保留。";

pub(super) fn local(home: &Path, rel: &str) -> Result<PathBuf> {
    owned(home, &home.join(rel))
}

pub(super) fn config_path(home: &Path) -> Result<PathBuf> {
    local(home, CONFIG)
}

fn private_backup(home: &Path, path: &Value) -> Result<PathBuf> {
    let path = owned(home, Path::new(path.as_str().context(INVALID)?))?;
    ensure!(path.starts_with(home.join(BACKUPS)), INVALID);
    Ok(path)
}

fn new_copy(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().context(INVALID)?;
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn restore(home: &Path, path: &Path) -> Result<Vec<u8>> {
    let data = read_json(&owned(home, path)?)?;
    ensure!(
        data["schema"] == 1 && data["format"] == vault::ARCHIVE_FORMAT,
        "无法在本机恢复旧配置归档。"
    );
    let decoded = vault::open(home, data["ciphertext"].as_str().context(INVALID)?)?;
    let raw = STANDARD.decode(decoded).context(INVALID)?;
    ensure!(
        data["size_bytes"] == raw.len() && data["sha256"] == digest(&raw),
        "旧配置归档完整性校验失败。"
    );
    Ok(raw)
}

pub(super) fn archive(home: &Path, path: &Path, raw: &[u8]) -> Result<()> {
    if !path.try_exists()? {
        let protected = json!({
            "schema":1, "format":vault::ARCHIVE_FORMAT,
            "size_bytes":raw.len(), "sha256":digest(raw),
            "ciphertext":vault::seal(home,&STANDARD.encode(raw))?
        });
        new_copy(path, &serde_json::to_vec(&protected)?)?;
    }
    ensure!(
        restore(home, path)? == raw,
        "旧配置归档已有不同内容，原件已保留。"
    );
    Ok(())
}

fn legacy_file(root: &Path, name: &str) -> Result<PathBuf> {
    owned(root, &root.join("home").join(name))
}

/// CLI parsing precedes acquisition of the Web writer lock. On an explicit
/// first import only, expose the old defaults to *this* local session too.
/// Leave archiving, migration markers and all writes to recover() under lock.
pub(crate) fn legacy_web_config(
    home: &Path,
    root: &Path,
    include_credentials: bool,
) -> Result<Option<Value>> {
    for path in [CONFIG, MARKER, JOURNAL, "config/desktop-state.json"] {
        if local(home, path)?.try_exists()? {
            return Ok(None);
        }
    }
    let source = legacy_file(root, CONFIG)?;
    if !source.try_exists()? {
        return Ok(None);
    }
    let mut cfg = schema::normalize_partial(schema::read_config(&source)?)?;
    // The previous CLI's launch actions and config path must not run again.
    let fields = cfg.as_object_mut().context(INVALID)?;
    fields.remove("basic");
    fields.remove("config_file");
    if !include_credentials {
        vault::scrub(&mut cfg, false);
    }
    Ok(Some(cfg))
}

fn migrate_prefs(home: &Path, root: &Path) -> Result<()> {
    let marker = local(home, "config/migration-ui-prefs-v1.json")?;
    if marker.try_exists()? {
        return Ok(());
    }
    let path = ".config/pdf2zh/ui-prefs.json";
    let source = legacy_file(root, path)?;
    let target = local(home, path)?;
    let mut entries = Vec::new();
    if !target.try_exists()? && source.is_file() {
        let backup = local(home, BACKUPS)?.join(Uuid::new_v4().simple().to_string());
        let raw = fs::read(&source)?;
        new_copy(&backup.join("ui-prefs.json"), &raw)?;
        ensure!(
            fs::read(backup.join("ui-prefs.json"))? == raw,
            "旧界面偏好备份校验失败。"
        );
        new_copy(&target, &raw)?;
        entries.push(json!({"source":source,"target":target,"backup":backup}));
    }
    atomic_json(&marker, &json!({"version":1,"prefs":entries}))
}

/// Python and earlier native versions recorded absolute paths. When a
/// portable profile moves, derive its *old* root lexically from the recorded
/// target. Never read that path. Only rebind the exact UUID archive layout
/// produced by the migrator. protect_backups authenticates the new archive
/// and verifies its original byte identity before we persist any changes.
fn relocate_archive(home: &Path, data: &mut Value) -> Result<bool> {
    let Some([entry]) = data["config"].as_array_mut().map(Vec::as_mut_slice) else {
        return Ok(false);
    };
    let backup = Path::new(entry["backup"].as_str().context(INVALID)?);
    if backup.starts_with(home.join(BACKUPS)) {
        return Ok(false);
    }
    ensure!(
        entry["backup_format"] == vault::ARCHIVE_FORMAT && entry["original_identity"].is_object(),
        INVALID
    );
    let target = Path::new(entry["target"].as_str().context(INVALID)?);
    let previous = target
        .ancestors()
        .nth(Path::new(CONFIG).components().count())
        .context(INVALID)?;
    let dir = backup.parent().context(INVALID)?;
    let id = dir.file_name().and_then(|s| s.to_str()).context(INVALID)?;
    ensure!(
        previous.is_absolute()
            && previous.parent().is_some()
            && !previous
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            && previous.join(CONFIG) == target
            && id.len() == 32
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && previous.join(BACKUPS).join(id) == dir
            && dir.join("config.v3.toml.dpapi.json") == backup,
        INVALID
    );
    let new = local(home, BACKUPS)?.join(id);
    if !entry["original_backup_path"].is_null() {
        let plain = Path::new(entry["original_backup_path"].as_str().context(INVALID)?);
        ensure!(dir.join("config.v3.toml") == plain, INVALID);
        entry["original_backup_path"] = json!(owned(home, &new.join("config.v3.toml"))?);
    }
    entry["backup"] = json!(owned(home, &new.join("config.v3.toml.dpapi.json"))?);
    entry["target"] = json!(config_path(home)?);
    Ok(true)
}

fn protect_backups(home: &Path, marker: &Path, data: &mut Value) -> Result<()> {
    for index in 0..data["config"].as_array().map_or(0, Vec::len) {
        let entry = &mut data["config"][index];
        let mut path = private_backup(home, &entry["backup"])?;
        if entry["backup_format"].is_null() {
            if path.is_dir() {
                path = owned(home, &path.join("config.v3.toml"))?
            }
            ensure!(
                path.file_name().is_some_and(|p| p == "config.v3.toml"),
                INVALID
            );
            let raw = fs::read(&path)?;
            let sealed = owned(home, &path.with_file_name("config.v3.toml.dpapi.json"))?;
            archive(home, &sealed, &raw)?;
            entry["backup"] = json!(sealed);
            entry["backup_format"] = json!(vault::ARCHIVE_FORMAT);
            entry["original_backup_path"] = json!(path);
            entry["original_identity"] = json!({"size_bytes":raw.len(),"sha256":digest(&raw)});
            // Publish a verified recovery path before removing the local plaintext.
            atomic_json(marker, data)?;
        }
        let entry = &data["config"][index];
        ensure!(entry["backup_format"] == vault::ARCHIVE_FORMAT, INVALID);
        let sealed = private_backup(home, &entry["backup"])?;
        let original = restore(home, &sealed)?;
        if let Some(identity) = entry.get("original_identity") {
            ensure!(
                identity["sha256"] == digest(&original) && identity["size_bytes"] == original.len(),
                INVALID
            );
        }
        if !entry["original_backup_path"].is_null() {
            let plain = private_backup(home, &entry["original_backup_path"])?;
            ensure!(
                plain.file_name().is_some_and(|p| p == "config.v3.toml")
                    && plain.parent() == sealed.parent(),
                INVALID
            );
            if plain.try_exists()? {
                ensure!(fs::read(&plain)? == original, "旧备份已改变，原件已保留。");
                fs::remove_file(owned(home, &plain)?)?;
            }
        }
    }
    Ok(())
}

fn redacted(bytes: &[u8]) -> Result<Value> {
    let mut cfg = schema::parse(bytes)?;
    vault::scrub(&mut cfg, false);
    // Python's redact_toml redacts the literal "null" sentinel as a string
    // too. Retain this detail to resume archives prepared by the old service.
    fn null_secrets(node: &mut Value) {
        if let Some(fields) = node.as_object_mut() {
            for (key, value) in fields {
                if value.is_null() && vault::secret(key) {
                    *value = json!("");
                } else {
                    null_secrets(value);
                }
            }
        }
    }
    null_secrets(&mut cfg);
    Ok(cfg)
}

fn resume(home: &Path, marker: &Path, data: &mut Value) -> Result<()> {
    if data["phase"] != "prepared" {
        return Ok(());
    }
    let target = config_path(home)?;
    for row in data["config"].as_array().context(INVALID)? {
        ensure!(
            Path::new(row["target"].as_str().context(INVALID)?) == target,
            INVALID
        );
        let raw = restore(home, &private_backup(home, &row["backup"])?)?;
        let sanitized = redacted(&raw)?;
        if target.try_exists()? {
            // Python's tomlkit retains comments. Compare parsed values to also
            // resume a transaction started by a previous release.
            ensure!(
                schema::read_config(&target)? == sanitized,
                "迁移中的目标配置已改变，已保留原件与归档。"
            );
        } else {
            new_copy(&target, &schema::encode(&sanitized)?)?;
        }
    }
    data["phase"] = json!("committed");
    atomic_json(marker, data)
}

pub fn recover(home: &Path, legacy_root: &Path) -> Result<()> {
    let target = config_path(home)?;
    let backups = local(home, BACKUPS)?;
    let marker = local(home, MARKER)?;
    rollback(home)?;
    migrate_prefs(home, legacy_root)?;
    let mut data = if marker.try_exists()? {
        let mut v = read_json(&marker)?;
        ensure!(v["version"] == 1, INVALID);
        let moved = relocate_archive(home, &mut v)?;
        protect_backups(home, &marker, &mut v)?;
        if moved {
            atomic_json(&marker, &v)?;
        }
        v
    } else {
        let source = legacy_file(legacy_root, CONFIG)?;
        let mut value = json!({"version":1,"phase":"committed","config":[]});
        if !target.try_exists()? && source.is_file() {
            let path = backups
                .join(Uuid::new_v4().simple().to_string())
                .join("config.v3.toml.dpapi.json");
            ensure!(
                fs::metadata(&source)?.len() <= schema::MAX_TOML,
                "旧配置文件过大，原件已保留。"
            );
            let raw = fs::read(&source)?;
            schema::parse(&raw)?;
            archive(home, &path, &raw)?;
            value = json!({"version":1,"phase":"prepared","native_bootstrap_secrets":true,"config":[{
                "source":source,"backup":path,"target":target,"backup_format":vault::ARCHIVE_FORMAT,
                "original_identity":{"size_bytes":raw.len(),"sha256":digest(&raw)}
            }]});
        }
        atomic_json(&marker, &value)?;
        value
    };
    resume(home, &marker, &mut data)
}

// Called only when there is no named channel store yet. Never inject an old
// credential into a configuration that was edited after the archive was made.
pub(super) fn bootstrap(home: &Path, cfg: Value) -> Result<Value> {
    let marker = local(home, MARKER)?;
    if marker.is_file() {
        let data = read_json(&marker)?;
        if data["native_bootstrap_secrets"] == true {
            let entry = &data["config"][0];
            let raw = restore(home, &private_backup(home, &entry["backup"])?)?;
            ensure!(
                cfg == redacted(&raw)?,
                "旧版迁移后的配置已改变，未注入旧密钥。"
            );
            return schema::parse(&raw);
        }
    }
    Ok(cfg)
}

// An existing native home can itself contain a plaintext TOML (e.g. the
// portable CLI). Preserve its original bytes before writing a redacted copy.
pub(super) fn archive_current(home: &Path) -> Result<()> {
    let raw = fs::read(config_path(home)?)?;
    let path = local(home, BACKUPS)?
        .join(digest(&raw))
        .join("config.v3.toml.dpapi.json");
    archive(home, &owned(home, &path)?, &raw)
}

fn rollback(home: &Path) -> Result<()> {
    let path = local(home, JOURNAL)?;
    if !path.try_exists()? {
        return Ok(());
    }
    let journal = read_json(&path)?;
    match journal["phase"].as_str() {
        Some("prepared") => {
            let target = config_path(home)?;
            let prior = journal.get("config_before").context(INVALID)?;
            ensure!(journal["prefs_before"].is_object(), INVALID);
            if prior.is_null() {
                if target.try_exists()? {
                    fs::remove_file(target)?;
                }
            } else {
                let raw = prior.as_str().context(INVALID)?;
                // The original Python journal used plain base64. New journals
                // additionally seal any prior configuration containing secrets.
                let sealed = if journal["sealed"] == true {
                    Some(vault::open(home, raw)?)
                } else {
                    None
                };
                let bytes = STANDARD
                    .decode(sealed.as_deref().unwrap_or(raw))
                    .context(INVALID)?;
                atomic_bytes(&target, &bytes)?;
            }
            let file = local(home, "config/desktop-state.json")?;
            if file.try_exists()? {
                let mut state = read_json(&file)?;
                ensure!(state.is_object(), INVALID);
                state["prefs"] = journal["prefs_before"].clone();
                if let Some(channels) = journal.get("channels_before") {
                    if channels.is_null() {
                        state.as_object_mut().unwrap().remove("channels");
                    } else {
                        state["channels"] = channels.clone();
                    }
                }
                atomic_json(&file, &state)?;
            }
        }
        Some("committed") => (),
        _ => bail!(INVALID),
    }
    fs::remove_file(path)?;
    Ok(())
}

pub(super) fn commit(
    store: &mut Store,
    mut cfg: Value,
    prefs: Value,
    channels: Value,
) -> Result<()> {
    vault::scrub(&mut cfg, false);
    if store.session.is_none() {
        return persist(store, cfg, prefs, channels);
    }
    let mut external = store.session.as_ref().unwrap()["external"].clone();
    let save = cfg["gui_settings"]["disable_config_auto_save"] != true;
    if save && external.is_object() {
        super::custom::save(&store.home, &cfg, &channels, &mut external)?;
    } else if save {
        // The web editor exposes one active service. Retain all other desktop
        // channels when committing a web edit and never persist CLI commands,
        // authentication files or positional inputs from the launch arguments.
        let mut data = channels.clone();
        let rows = data["profiles"].as_array_mut().context(INVALID)?;
        for previous in store.state["channels"]["profiles"]
            .as_array()
            .context(INVALID)?
        {
            if !rows.iter().any(|p| p["id"] == previous["id"]) {
                rows.push(previous.clone());
            }
        }
        let mut disk = cfg.clone();
        let original = schema::complete(schema::read_config(&config_path(&store.home)?)?)?;
        for key in [
            "clitranslator_detail",
            "basic",
            "config_file",
            "gui_settings",
        ] {
            disk[key] = original[key].clone();
        }
        disk["claudecode_detail"]["claude_code_path"] =
            original["claudecode_detail"]["claude_code_path"].clone();
        disk["gui_settings"]["ui_lang"] = cfg["gui_settings"]["ui_lang"].clone();
        persist(store, disk, prefs.clone(), data)?;
    }
    store.session =
        Some(json!({"config":cfg,"channels":channels,"prefs":prefs,"external":external}));
    Ok(())
}

/// The caller holds the single-writer lock. Only prefs and channels can change
/// during this transaction, so no copy of all tasks or export history is needed.
fn persist(store: &mut Store, cfg: Value, prefs: Value, channels: Value) -> Result<()> {
    let journal = local(&store.home, JOURNAL)?;
    if journal.try_exists()? {
        ensure!(
            read_json(&journal)?["phase"] == "committed",
            "上次设置恢复尚未完成，请重启服务。"
        );
        fs::remove_file(&journal)?;
    }
    let path = config_path(&store.home)?;
    let bytes = schema::encode(&cfg)?;
    let old = if path.try_exists()? {
        Some(fs::read(&path)?)
    } else {
        None
    };
    let mut sealed = false;
    let before = if let Some(prior) = old.as_deref() {
        let mut base64 = STANDARD.encode(prior);
        if !vault::scrub(&mut schema::parse(prior)?, false).is_empty() {
            sealed = true;
            base64 = vault::seal(&store.home, &base64)?;
        }
        json!(base64)
    } else {
        Value::Null
    };
    let original = json!({"phase":"prepared","config_before":before,"sealed":sealed,
        "prefs_before":store.state["prefs"],"channels_before":store.state["channels"]});
    atomic_json(&journal, &original)?;
    let result = (|| -> Result<()> {
        if old.as_deref() != Some(bytes.as_slice()) {
            atomic_bytes(&path, &bytes)?;
        }
        store.state["prefs"] = prefs;
        store.state["channels"] = channels;
        store.persist()?;
        atomic_json(&journal, &json!({"phase":"committed"}))
    })();
    if let Err(error) = result {
        store.state["prefs"] = original["prefs_before"].clone();
        if original["channels_before"].is_null() {
            store.state.as_object_mut().unwrap().remove("channels");
        } else {
            store.state["channels"] = original["channels_before"].clone();
        }
        rollback(&store.home)?;
        return Err(error);
    }
    // Committed marker is authoritative even when a scanner holds the file.
    let _ = fs::remove_file(&journal);
    Ok(())
}
