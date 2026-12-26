//! A portable data folder may acquire a new path, particularly a different
//! drive letter. Treat old paths as text only. Proof of a move is a matching
//! application-owned file and digest under the current data folder.
use super::{documents, migration::Progress, text};
use crate::{files, settings};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, hash_map::Entry},
    fs,
    path::{Path, PathBuf},
};

fn component(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}

fn previous<'a>(home: &Path, path: &'a Path, relative: &Path) -> Option<&'a Path> {
    let parent = path.parent()?;
    if !parent.ends_with(relative) {
        return None;
    }
    let old = parent.ancestors().nth(relative.components().count())?;
    // The normal startup path stops here, with no filesystem operations.
    if old == home || !old.is_absolute() || files::directory(path.to_str()?).is_err() {
        return None;
    }
    Some(old)
}

#[derive(Default)]
struct Verified(HashMap<PathBuf, Option<Value>>);
impl Verified {
    fn matches(
        &mut self,
        path: &Path,
        size: Option<u64>,
        sha: &Value,
        progress: &mut Progress,
    ) -> bool {
        if text(sha).len() != 64 || !text(sha).bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let actual = match self.0.entry(path.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let Ok(meta) = fs::symlink_metadata(path) else {
                    return false;
                };
                if !meta.is_file()
                    || meta.len() == 0
                    || size.is_some_and(|n| meta.len() != n)
                    || (size.is_none() && meta.len() > documents::MAX_PDF as u64)
                {
                    return false;
                }
                progress.checking(meta.len());
                entry.insert(files::identity(path).ok())
            }
        };
        actual
            .as_ref()
            .is_some_and(|v| v["sha256"] == *sha && size.is_none_or(|n| v["size_bytes"] == n))
    }

    fn task(&mut self, home: &Path, task: &mut Value, progress: &mut Progress) -> Option<PathBuf> {
        let id = text(&task["id"]);
        if id.is_empty() || !id.chars().all(char::is_alphanumeric) {
            return None;
        }
        let directory = Path::new("work/outputs").join(id);
        let path = Path::new(text(&task["file_path"]));
        let mut old = None;
        let mut source = None;
        if let Some(root) = previous(home, path, Path::new("work/uploads"))
            && let Some(name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| component(s))
            && let Ok(target) = documents::upload_path(home, name)
            && self.matches(&target, None, &task["file_sha256"], progress)
        {
            old = Some(root.to_owned());
            source = Some(target);
        }
        if let Some(outputs) = task.get_mut("outputs").and_then(Value::as_object_mut) {
            for (kind, row) in outputs {
                let ext = match kind.as_str() {
                    "mono" | "mono_no_watermark" | "dual" | "dual_no_watermark" => "pdf",
                    "glossary" => "csv",
                    _ => continue,
                };
                let path = Path::new(text(&row["path"]));
                if let Some(root) = previous(home, path, &directory)
                    && old.as_deref().is_none_or(|picked| picked == root)
                    && path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
                    && let Some(name) = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| component(s))
                    && let Some(size) = row["size_bytes"].as_u64()
                    && let Ok(target) = files::owned(home, &home.join(&directory).join(name))
                    && self.matches(&target, Some(size), &row["sha256"], progress)
                {
                    old.get_or_insert_with(|| root.to_owned());
                    row["path"] = json!(target);
                }
            }
        }
        let old = old?;
        if let Some(options) = task.get_mut("options").filter(|o| o.is_object()) {
            // Keep external paths for inspection, but never automatically
            // write to a stale drive letter on retry.
            if options["auto_export"] == true {
                options["auto_export"] = json!(false);
            }
            // Keep the old source reference if a snapshot cannot be verified.
            // Moving the missing CSV into place later can then repair the job.
            if settings::relocate_snapshot(options, &old, home).is_err() {
                return Some(old);
            }
        }
        if let Some(path) = source {
            task["file_path"] = json!(path);
        }
        Some(old)
    }
}

/// Rebase upload metadata only in the returned copy. Bundling metadata writes
/// into the state commit would require a cross-file crash recovery protocol.
pub(super) fn upload(home: &Path, target: &Path, row: &mut Value) -> bool {
    let path = Path::new(text(&row["path"]));
    let Some(size) = row["size_bytes"].as_u64() else {
        return false;
    };
    if previous(home, path, Path::new("work/uploads")).is_none()
        || path.file_name() != target.file_name()
        || size > documents::MAX_PDF as u64
        || !Verified::default().matches(
            target,
            Some(size),
            &row["sha256"],
            &mut Progress::default(),
        )
    {
        return false;
    }
    row["path"] = json!(target);
    row.as_object_mut().unwrap().remove("source_directory");
    true
}

pub(super) fn history(home: &Path, state: &mut Value, progress: &mut Progress) {
    let mut verified = Verified::default();
    let download = PathBuf::from(text(&state["prefs"]["download_dir"]));
    // The native bootstrap uses "Downloads", the standalone WebUI uses
    // "downloads". Preserve the original spelling on case-sensitive volumes.
    let default_name = download
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| matches!(*name, "Downloads" | "downloads"));
    let mut default_moved = false;
    for (group, nested) in [
        ("tasks", ""),
        ("keys", "response"),
        ("exports", "task"),
        ("receipts", "task"),
    ] {
        for record in state[group].as_object_mut().unwrap().values_mut() {
            if !nested.is_empty()
                && record["task_id"].is_string()
                && record["task_id"] != record[nested]["id"]
            {
                continue;
            }
            let task = if nested.is_empty() {
                record
            } else if let Some(row) = record.get_mut(nested).filter(|t| t.is_object()) {
                row
            } else {
                continue;
            };
            if let Some(old) = verified.task(home, task, progress) {
                default_moved |= download.parent() == Some(old.as_path());
            }
        }
    }
    if default_moved
        && let Some(name) = default_name
        && let Ok(path) = files::owned(home, &home.join(name))
    {
        state["prefs"]["download_dir"] = json!(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Store, now};
    use anyhow::Result;

    #[test]
    fn moving_portable_home_restores_verified_files_and_keeps_receipts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("原目录");
        let home = dir.path().join("新目录");
        let external = dir.path().join("chosen");
        let id = "0123abcd__原文.pdf";
        let source = old.join("work/uploads").join(id);
        let output = old.join("work/outputs/A/译文.pdf");
        let csv = b"source,target\ncat,Katze\n";
        let terms =
            Path::new("work/glossary-snapshots").join(format!("{}.csv", files::digest(csv)));
        for file in [&source, &output, &old.join(&terms)] {
            fs::create_dir_all(file.parent().unwrap())?;
        }
        fs::write(&source, b"%PDF-1.7 source")?;
        fs::write(&output, b"%PDF-1.7 translated")?;
        fs::write(old.join(&terms), csv)?;
        let mut meta = files::identity(&source)?;
        meta.as_object_mut().unwrap().extend(
            json!({
                "file_id":id,"path":source,"page_count":1,"filename":"原文.pdf",
                "source_directory":external
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        files::atomic_json(&source.with_extension("meta.json"), &meta)?;
        let mut generated = files::identity(&output)?;
        generated["path"] = json!(output);
        let mut frozen = files::identity(&old.join(&terms))?;
        frozen["path"] = json!(old.join(&terms));
        let snapshot = json!({"translation":{"glossaries":old.join(&terms)}});
        let task = json!({"id":"A","status":"done","file_path":source,"file_sha256":meta["sha256"],
            "outputs":{"mono":generated},"saved_paths":[external],"options":{
                "auto_export":true,"export_dir":external,"source_directory":external,
                "settings_snapshot":snapshot,"settings_fingerprint":files::fingerprint(&snapshot),
                "glossary_fingerprints":[frozen]
            }
        });
        let mut replay = task.clone();
        replay["id"] = json!("B");
        replay["outputs"] = json!({});
        let state = json!({
            "prefs":{"download_dir":old.join("Downloads")},"tasks":{"A":task},
            "keys":{"create:b":{"ts":now(),"task_id":"B","request_hash":"same","response":replay}},
            "exports":{"x":{"task":task,"fingerprint":"unchanged"}},
            "receipts":{"r":{"task":task,"saved_path":external}}
        });
        files::atomic_json(&old.join("config/desktop-state.json"), &state)?;
        fs::rename(&old, &home)?;
        let store = Store::open(&home, &home.join("downloads"))?;
        assert!(!old.exists());
        let state = &store.state;
        // Keep the old mixed-separator fixtures. Relocation rebuilds each
        // component using the current platform's native separator.
        let source = home.join("work").join("uploads").join(id);
        let output = home.join("work").join("outputs").join("A").join("译文.pdf");
        let relocated_terms = home
            .join("work")
            .join("glossary-snapshots")
            .join(format!("{}.csv", files::digest(csv)));
        assert_eq!(
            state["prefs"]["download_dir"],
            json!(home.join("Downloads"))
        );
        // Identical export and receipt snapshots now share one saved task.
        // Whichever group was read first owns it. Both must still resolve to
        // the moved files independently of the task in the visible list.
        let saved = [&state["exports"]["x"], &state["receipts"]["r"]];
        assert_eq!(saved.iter().filter(|r| r.get("task").is_some()).count(), 1);
        let restored = saved.map(|record| {
            record.get("task").unwrap_or_else(|| {
                assert_eq!(record["task_id"], "A");
                store
                    .export_snapshot(record["task_id"].as_str().unwrap())
                    .unwrap()
            })
        });
        for row in [&state["tasks"]["A"], restored[0], restored[1]] {
            assert_eq!(row["file_path"], json!(source));
            assert_eq!(row["outputs"]["mono"]["path"], json!(output));
            assert_eq!(row["saved_paths"], json!([external]));
            let opts = &row["options"];
            assert_eq!(opts["auto_export"], false);
            assert_eq!(opts["export_dir"], json!(external));
            assert_eq!(opts["source_directory"], json!(external));
            assert_eq!(
                opts["glossary_fingerprints"][0]["path"],
                json!(relocated_terms)
            );
            assert_eq!(
                opts["settings_snapshot"]["translation"]["glossaries"],
                json!(relocated_terms)
            );
            assert_eq!(
                opts["settings_fingerprint"],
                files::fingerprint(&opts["settings_snapshot"])
            );
        }
        assert_eq!(state["exports"]["x"]["fingerprint"], "unchanged");
        assert_eq!(state["receipts"]["r"]["saved_path"], json!(external));
        let (key, row) = store.lookup("create:b").unwrap();
        assert_eq!(key["request_hash"], "same");
        assert_eq!(row["file_path"], json!(source));
        let read = documents::metadata(&home, id).unwrap();
        assert_eq!(read["path"], json!(source));
        assert!(read.get("source_directory").is_none());
        assert_eq!(files::read_json(&source.with_extension("meta.json"))?, meta);
        let mut checked = Verified::default();
        assert!(
            checked
                .task(
                    &home,
                    &mut state["tasks"]["A"].clone(),
                    &mut Progress::default()
                )
                .is_none()
        );
        assert!(checked.0.is_empty());
        assert_eq!(Store::open(&home, &home)?.state, *state);
        fs::write(&source, b"%PDF-1.7 foobar")?;
        assert!(documents::metadata(&home, id).is_err());
        Ok(())
    }

    #[test]
    fn mismatched_paths_hashes_and_sizes_are_never_rebased() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("old");
        let home = dir.path().join("new");
        let base = home.join("work/outputs/A");
        fs::create_dir_all(&base)?;
        fs::write(base.join("one.pdf"), b"%PDF-1.4")?;
        let identity = files::identity(&base.join("one.pdf"))?;
        let mut task = json!({"id":"A","outputs":{"mono":identity},"options":{"auto_export":true}});
        let mut verified = Verified::default();
        let mut progress = Progress::default();
        for invalid in [
            old.join("work/outputs/B/one.pdf"),
            old.join("work/outputs/A/sub/one.pdf"),
            old.join("work/outputs/A/../A/one.pdf"),
            old.join("lost/../work/outputs/A/one.pdf"),
            old.join("other/one.pdf"),
            PathBuf::from("work/outputs/A/one.pdf"),
        ] {
            task["outputs"]["mono"]["path"] = json!(invalid);
            assert!(verified.task(&home, &mut task, &mut progress).is_none());
        }
        let path = old.join("work/outputs/A/one.pdf");
        task["outputs"]["mono"]["path"] = json!(path);
        task["outputs"]["mono"]["size_bytes"] = json!(3);
        assert!(verified.task(&home, &mut task, &mut progress).is_none());
        task["outputs"]["mono"]["size_bytes"] = identity["size_bytes"].clone();
        task["outputs"]["mono"]["sha256"] = json!(files::digest(b"tampered"));
        assert!(verified.task(&home, &mut task, &mut progress).is_none());
        assert_eq!(task["outputs"]["mono"]["path"], json!(path));
        assert_eq!(task["options"]["auto_export"], true);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_output_directories_are_rejected_even_for_matching_digests() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().join("new");
        let target = dir.path().join("outside.pdf");
        fs::write(&target, b"%PDF-1.4")?;
        fs::create_dir_all(home.join("work/outputs"))?;
        std::os::unix::fs::symlink(dir.path(), home.join("work/outputs/A"))?;
        let mut row = files::identity(&target)?;
        row["path"] = json!(dir.path().join("old/work/outputs/A/outside.pdf"));
        let mut task = json!({"id":"A","outputs":{"dual":row}});
        assert!(
            Verified::default()
                .task(&home, &mut task, &mut Progress::default())
                .is_none()
        );
        assert_eq!(task["outputs"]["dual"], row);
        Ok(())
    }
}
