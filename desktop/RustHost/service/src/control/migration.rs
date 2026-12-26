//! Only import a legacy history into an empty store. Never move an original,
//! and never accept an output that points outside the legacy outputs tree.
use super::{Store, store::terminal, text};
use crate::files;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    path::Path,
};
use tempfile::NamedTempFile;

fn copy_once(source: &Path, target: &Path) -> Result<Value> {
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

pub(super) fn history(store: &mut Store, legacy_root: &Path) -> Result<()> {
    let home = &store.home;
    let marker = files::owned(home, &home.join("config/history-migration-v1.json"))?;
    if marker.try_exists()? {
        return Ok(());
    }
    let legacy = legacy_root.join("pdf2zh_files");
    let source = legacy.join("tasks.json");
    let mut imported = 0usize;
    let mut missing = 0usize;
    if store.state["tasks"].as_object().unwrap().is_empty() && source.is_file() {
        let source = files::owned(legacy_root, &source)?;
        let backup = files::owned(home, &home.join("config/legacy-history-backup.json"))?;
        copy_once(&source, &backup)?;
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
                task["error"] = json!("旧入口的任务未完成，请重新导入 PDF。");
            }
            for (kind, value) in old["outputs"].as_object().into_iter().flatten() {
                let path = Path::new(text(value));
                if !matches!(kind.as_str(), "dual" | "mono" | "glossary")
                    || !path.starts_with(legacy.join("outputs"))
                    || files::owned(legacy_root, path).is_err()
                    || !path.is_file()
                {
                    missing += 1;
                    continue;
                }
                let filename = path.file_name().context("旧产物文件名无效。")?;
                let output =
                    files::owned(home, &home.join("work/outputs").join(id).join(filename))?;
                let mut meta = copy_once(path, &output)?;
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
        store.persist()?;
    }
    files::atomic_json(
        &marker,
        &json!({
            "version":1,"imported":imported,"missing_outputs":missing,"originals_retained":true
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
