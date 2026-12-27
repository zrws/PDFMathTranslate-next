//! Versioned exports. The record names each file before it is copied. Replaying
//! an operation verifies or restores that version and never chooses a new name.
use crate::{
    control::{Shared, Store},
    files::{self, directory, fingerprint, identity},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

#[derive(Clone)]
pub struct Exports {
    store: Shared,
    // Separate from Store: a slow network volume must not hold the state lock.
    serial: Arc<Mutex<()>>,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn stem(filename: &str) -> String {
    let basename = filename.rsplit(['/', '\\']).next().unwrap_or("");
    let raw = Path::new(basename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut result: String = raw
        .trim_matches([' ', '.'])
        .chars()
        .take(100)
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    result.truncate(result.trim_end_matches([' ', '.']).len());
    let name = result
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if result.is_empty() {
        return "文档".into();
    }
    if matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (name.len() == 4
            && (name.starts_with("COM") || name.starts_with("LPT"))
            && matches!(name.as_bytes()[3], b'1'..=b'9'))
    {
        result.insert(0, '_');
    }
    result
}

fn label(kind: &str) -> Option<&'static str> {
    match kind {
        "dual" => Some("双语对照"),
        "mono" => Some("译文"),
        "dual_no_watermark" => Some("双语对照_无水印"),
        "mono_no_watermark" => Some("译文_无水印"),
        "glossary" => Some("术语表"),
        _ => None,
    }
}

// NTFS accepts longer UTF-8 names than Unix filesystems and many shares.
// Keep the selected suffix intact, including the lock used during copying.
fn component_prefix(base: &str, budget: usize) -> &str {
    base[..base.floor_char_boundary(budget)].trim_end_matches([' ', '.'])
}

fn export_folder(target: &Path, base: &str, files: &Value) -> PathBuf {
    let original = target.join(base);
    // A replay must stay bound to its own original NTFS directory. Do not
    // accept any other directory from the receipt, including similarly named siblings.
    if base.len() <= 255
        || files.as_object().is_some_and(|v| {
            v.values()
                .any(|p| Path::new(text(p)).parent() == Some(original.as_path()))
        })
    {
        return original;
    }
    target.join(component_prefix(base, 255))
}

struct Reservation(PathBuf);
impl Drop for Reservation {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn reserve(folder: &Path, base: &str, kind: &str, id: &str) -> Result<(PathBuf, Reservation)> {
    let label = label(kind).context("无效的输出类型。")?;
    let ext = if kind == "glossary" { "csv" } else { "pdf" };
    for index in 1..=100_000 {
        let version = if index == 1 {
            String::new()
        } else {
            format!("_第{index}版")
        };
        let suffix = format!("_{label}{version}.{ext}");
        let prefix = component_prefix(base, 255 - ".reserve".len() - suffix.len());
        let name = format!("{prefix}{suffix}");
        let path = folder.join(&name);
        let lock = folder.join(format!("{name}.reserve"));
        let mut f = match File::create_new(&lock) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        };
        let reservation = Reservation(lock);
        f.write_all(id.as_bytes())?;
        drop(f);
        if !path.try_exists()? {
            return Ok((path, reservation));
        }
    }
    anyhow::bail!("同名版本过多，请更换保存目录。")
}

fn valid(path: &Path, output: &Value) -> Result<bool> {
    ensure!(path.symlink_metadata()?.is_file(), "目标文件类型已改变。");
    let actual = identity(path)?;
    Ok(actual["size_bytes"] == output["size_bytes"] && actual["sha256"] == output["sha256"])
}

/// Write through an exclusively created file on the destination volume. Check
/// both the bytes read from staging and those written, then publish atomically.
pub fn copy_verified(source: &Path, dest: &Path, output: &Value) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(dest.parent().context("保存目录无效。")?)?;
    let (size, hash) =
        pdfmath_core::export::transfer(File::open(source)?, Some(tmp.as_file_mut()))?;
    ensure!(
        output["size_bytes"] == size && output["sha256"] == files::hex(&hash),
        "暂存文件内容已改变，未提交保存。"
    );
    tmp.as_file().sync_all()?;
    ensure!(valid(tmp.path(), output)?, "写入校验失败，暂存文件仍保留。");
    tmp.persist_noclobber(dest)
        .map_err(|e| e.error)
        .context("保存文件已存在或不可写，未覆盖文件。")?;
    Ok(())
}

fn retained(task: &Value) -> Value {
    let mut result = task.clone();
    if let Some(data) = result.as_object_mut() {
        data.remove("file_path");
        data.remove("cancel_requested");
        if let Some(options) = data.get_mut("options").and_then(Value::as_object_mut) {
            options.retain(|k, _| {
                matches!(
                    k.as_str(),
                    "export_dir"
                        | "save_mode"
                        | "source_directory"
                        | "no_dual"
                        | "no_mono"
                        | "auto_term_extraction"
                )
            });
        }
    }
    result
}

/// Keep one sanitized recovery copy per task. Every version and every
/// individual receipt still owns its original identity, path and digest.
/// The controller never expires these records. Re-verifying the first
/// receipt or adding another file must not remove its recovery copy.
fn record(store: &mut Store, group: &str, key: &str, mut value: Value, task: &Value) -> Result<()> {
    let id = text(&task["id"]);
    ensure!(!id.is_empty(), "保存任务缺少标识。");
    let old = &store.state[group][key];
    if let Some(snapshot) = old.get("task").filter(|v| v.is_object()) {
        ensure!(snapshot["id"] == id, "保存标识已关联其他任务。");
        value["task"] = snapshot.clone();
    } else if store.export_snapshot(id).is_none() {
        value["task"] = retained(task);
    } else {
        value
            .as_object_mut()
            .context("保存记录损坏。")?
            .remove("task");
        value["task_id"] = json!(id);
    }
    let prev = store.state[group]
        .as_object_mut()
        .context("保存记录损坏。")?
        .insert(key.into(), value);
    if let Err(e) = store.persist() {
        let entries = store.state[group].as_object_mut().unwrap();
        if let Some(prev) = prev {
            entries.insert(key.into(), prev);
        } else {
            entries.remove(key);
        }
        return Err(e);
    }
    Ok(())
}

fn saveable(task: &Value, automatic: bool) -> Result<()> {
    ensure!(
        task["status"] == "done" || (automatic && task["saving"] == true),
        "任务尚无可保存的产物。"
    );
    Ok(())
}

impl Exports {
    pub fn new(store: Shared) -> Self {
        Self {
            store,
            serial: Arc::default(),
        }
    }
    fn state(&self) -> Result<MutexGuard<'_, Store>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("无法读取任务记录。"))
    }
    pub fn receipt(&self, payload: &Value) -> Result<Value> {
        let _guard = self
            .serial
            .lock()
            .map_err(|_| anyhow::anyhow!("保存已中断。"))?;
        self.receipt_locked(payload, false)
    }
    fn receipt_locked(&self, payload: &Value, automatic: bool) -> Result<Value> {
        let key = text(&payload["export_id"]);
        let task_id = text(&payload["task_id"]);
        let kind = text(&payload["kind"]);
        ensure!(
            !key.is_empty() && key.len() <= 128 && label(kind).is_some(),
            "保存标识或类型无效。"
        );
        let path = directory(text(&payload["saved_path"]))?;
        let task = self.state()?.retained(task_id).context("任务不存在。")?;
        saveable(&task, automatic)?;
        let output = task["outputs"].get(kind).context("产物不存在。")?;
        let mut immutable =
            json!({"task_id":task_id,"kind":kind,"saved_path":payload["saved_path"]});
        for k in ["size_bytes", "sha256", "output_revision"] {
            ensure!(
                !payload[k].is_null() && payload[k] == output[k],
                "保存回执与产物内容或修订不符。"
            );
            immutable[k] = payload[k].clone();
        }
        let matches = valid(&path, output).unwrap_or(false);
        let mut store = self.state()?;
        let old = &store.state["receipts"][key];
        ensure!(
            old.is_null() || old["identity"] == immutable,
            "同一保存标识不能更改路径、修订或内容。"
        );
        let status = if matches {
            "verified"
        } else {
            "pending_verification"
        };
        let saved_at = if old.is_null() {
            &payload["saved_at"]
        } else {
            &old["saved_at"]
        };
        let result =
            json!({"export_id":key,"identity":immutable,"status":status,"saved_at":saved_at});
        record(&mut store, "receipts", key, result.clone(), &task)?;
        let mut paths = task["saved_paths"].as_array().cloned().unwrap_or_default();
        let mut kinds = task["saved_kinds"].as_array().cloned().unwrap_or_default();
        let path = json!(path);
        let kind = json!(kind);
        if matches && (!paths.contains(&path) || !kinds.contains(&kind)) {
            if !paths.contains(&path) {
                paths.push(path);
            }
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
            store.saved(task_id, Value::Array(paths), Value::Array(kinds))?;
        } else if !matches && kinds.contains(&kind) {
            let other = store.state["receipts"]
                .as_object()
                .unwrap()
                .values()
                .any(|r| {
                    r["status"] == "verified"
                        && r["identity"]["task_id"] == task_id
                        && r["identity"]["kind"] == kind
                        && r["identity"]["saved_path"] != path
                        && r["identity"]["output_revision"] == output["output_revision"]
                        && r["identity"]["sha256"] == output["sha256"]
                });
            if !other {
                kinds.retain(|v| v != &kind);
                store.saved(task_id, Value::Array(paths), Value::Array(kinds))?;
            }
        }
        Ok(result)
    }

    pub fn save(
        &self,
        task_id: &str,
        destination: &str,
        export_id: &str,
        alongside: bool,
        kinds: Option<&Value>,
        automatic: bool,
    ) -> Result<Value> {
        let uuid = Uuid::parse_str(export_id).context("保存标识无效。")?;
        let target = directory(destination)?;
        let _guard = self
            .serial
            .lock()
            .map_err(|_| anyhow::anyhow!("保存已中断。"))?;
        let task = self.state()?.retained(task_id).context("任务不存在。")?;
        saveable(&task, automatic)?;
        let source_root = self.state()?.home.join("work/outputs");
        let base = stem(text(&task["filename"]));
        let options = &task["options"];
        let mut outputs = Map::new();
        for (kind, out) in task["outputs"].as_object().context("输出记录损坏。")? {
            if label(kind).is_none()
                || (kind.starts_with("dual") && options["no_dual"] == true)
                || (kind.starts_with("mono") && options["no_mono"] == true)
            {
                continue;
            }
            outputs.insert(kind.clone(),json!({"output_revision":out["output_revision"],"size_bytes":out["size_bytes"],"sha256":out["sha256"]}));
        }
        let mut request = json!({"task_id":task_id,"directory":target});
        if alongside {
            request["layout"] = json!("source");
        }
        if let Some(v) = kinds.filter(|v| !v.is_null()) {
            let selected = v.as_array().context("请至少选择一种输出。")?;
            ensure!(
                (1..=5).contains(&selected.len())
                    && selected.iter().all(|k| outputs.contains_key(text(k))),
                "请至少选择一种已生成的输出。"
            );
            let names: BTreeSet<_> = selected.iter().map(text).collect();
            outputs.retain(|k, _| names.contains(k.as_str()));
            request["selected_kinds"] = json!(names);
        }
        ensure!(!outputs.is_empty(), "未生成所选输出。");
        request["outputs"] = Value::Object(outputs);
        let hash = fingerprint(&request);
        let mut operation = {
            let mut store = self.state()?;
            if let Some(old) = store.state["exports"].get(export_id) {
                ensure!(
                    old["fingerprint"] == hash,
                    "同一保存请求不能更改内容或目录。"
                );
                old.clone()
            } else {
                let op = json!({"fingerprint":hash,"files":{}});
                record(&mut store, "exports", export_id, op.clone(), &task)?;
                op
            }
        };
        let folder = if alongside {
            target
        } else {
            export_folder(&target, &base, &operation["files"])
        };
        fs::create_dir_all(&folder)?;
        let outputs = request["outputs"].as_object().unwrap();
        let needed = outputs
            .iter()
            .filter(|(k, _)| !Path::new(text(&operation["files"][*k])).is_file())
            .try_fold(0u64, |n, (_, v)| n.checked_add(v["size_bytes"].as_u64()?))
            .context("无效的输出大小。")?;
        if needed > 0 {
            ensure!(
                fs2::available_space(&folder)? >= needed.saturating_add(8 * 1024 * 1024),
                "保存目录磁盘空间不足，暂存产物已保留。"
            );
        }
        for (kind, output) in outputs {
            let (path, _reservation) = if let Some(saved) = operation["files"][kind].as_str() {
                let dest = directory(saved)?;
                ensure!(
                    dest.parent() == Some(folder.as_path()),
                    "保存记录中的路径与目标目录不一致。"
                );
                (dest, None)
            } else {
                let (path, lock) = reserve(&folder, &base, kind, export_id)?;
                operation["files"][kind] = json!(path);
                record(
                    &mut *self.state()?,
                    "exports",
                    export_id,
                    operation.clone(),
                    &task,
                )?;
                (path, Some(lock))
            };
            if path.try_exists()? {
                ensure!(
                    valid(&path, output)?,
                    "上次保存的文件已改变，请发起新的保存。暂存产物仍保留。"
                );
            } else {
                let src = files::owned(
                    &source_root,
                    Path::new(text(&task["outputs"][kind]["path"])),
                )?;
                copy_verified(&src, &path, output)?;
            }
            let mut receipt = output.clone();
            receipt["export_id"] = json!(Uuid::new_v5(&uuid, kind.as_bytes()).to_string());
            receipt["task_id"] = json!(task_id);
            receipt["kind"] = json!(kind);
            receipt["saved_path"] = json!(path);
            let result = self.receipt_locked(&receipt, automatic)?;
            ensure!(
                result["status"] == "verified",
                "无法确认已保存的文件。暂存产物仍保留。"
            );
        }
        self.state()?
            .retained(task_id)
            .context("任务的恢复期限已过。")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_versions_receipts_and_tampering() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let base = home.join("work/outputs/job");
        fs::create_dir_all(&base)?;
        let src = base.join("result.pdf");
        fs::write(&src, b"%PDF-original")?;
        let mut output = identity(&src)?;
        output["path"] = json!(src);
        output["output_revision"] = json!(1);
        let mut store = Store::open(home, home)?;
        store.state["tasks"]["job"] = json!({"id":"job","filename":"文档.pdf","status":"done","revision":3,
            "outputs":{"dual":output},"options":{"settings_snapshot":{"custom_system_prompt":"private"}},"saved_paths":[]});
        let export = Exports::new(Arc::new(Mutex::new(store)));
        let id = Uuid::new_v4().to_string();
        let save = |key: &str, alongside: bool| {
            export.save("job", home.to_str().unwrap(), key, alongside, None, false)
        };
        let first = save(&id, false)?;
        let saved = home.join("文档").join("文档_双语对照.pdf");
        assert_eq!(first["saved_paths"], json!([saved]));
        assert!(save(&id, true).is_err());
        fs::remove_file(&saved)?;
        assert_eq!(save(&id, false)?["saved_paths"], first["saved_paths"]);
        assert_eq!(fs::read(&saved)?, b"%PDF-original");
        let second = save(&Uuid::new_v4().to_string(), false)?;
        assert_eq!(
            second["saved_paths"][1],
            json!(home.join("文档").join("文档_双语对照_第2版.pdf"))
        );
        fs::write(&saved, b"changed")?;
        assert!(save(&id, false).is_err());
        assert_eq!(fs::read(&saved)?, b"changed");
        fs::write(&src, b"corrupt")?;
        assert!(save(&Uuid::new_v4().to_string(), true).is_err());
        assert!(!home.join("文档_双语对照.pdf").exists());
        let store = export.state()?;
        for key in ["exports", "receipts"] {
            assert!(!store.state[key].to_string().contains("private"));
        }
        Ok(())
    }
    #[test]
    fn long_export_names_preserve_versions_and_legacy_directories() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        // An existing 250-byte source name must export with every localized
        // label, even when a version and the .reserve extension are appended.
        let base = "论".repeat(82);
        fs::write(root.join(format!("{base}.pdf")), b"source")?;
        let folder = export_folder(root, &base, &json!({}));
        assert_eq!(folder, root.join(&base));
        fs::create_dir_all(&folder)?;
        for (kind, label, ext) in [
            ("dual_no_watermark", "双语对照_无水印", "pdf"),
            ("glossary", "术语表", "csv"),
        ] {
            for version in ["", "_第2版"] {
                let (path, lock) = reserve(&folder, &base, kind, "test")?;
                let suffix = format!("_{label}{version}.{ext}");
                let keep = (255 - suffix.len() - ".reserve".len()) / "论".len();
                assert_eq!(path, folder.join(format!("{}{suffix}", "论".repeat(keep))));
                assert!(lock.0.is_file());
                fs::write(&path, b"saved")?;
                let lock_path = lock.0.clone();
                drop(lock);
                assert!(!lock_path.exists());
            }
        }
        let long = "🧮".repeat(90);
        let old = root.join(&long);
        let new = export_folder(root, &long, &json!({}));
        assert_eq!(new, root.join("🧮".repeat(63)));
        fs::create_dir_all(&new)?;
        let (path, _lock) = reserve(&new, &long, "mono", "test")?;
        fs::write(&path, b"saved")?;
        assert_eq!(export_folder(root, &long, &json!({"mono":path})), new);
        assert_eq!(
            export_folder(root, &long, &json!({"mono":old.join("old.pdf")})),
            old
        );
        assert_eq!(
            export_folder(
                root,
                &long,
                &json!({"mono":root.join("other").join("other.pdf")})
            ),
            new
        );
        Ok(())
    }

    #[test]
    fn reserved_names() {
        assert_eq!(stem("private/CON.pdf"), "_CON");
        assert_eq!(stem("Lpt1.txt.pdf"), "_Lpt1.txt");
        assert_eq!(stem("  a*b.pdf"), "a_b");
        assert_eq!(stem(".pdf"), "pdf");
    }
}
