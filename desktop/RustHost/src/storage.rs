use crate::{backend::Api, text};
use anyhow::{Context, Result, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

fn ordinary(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            meta.file_attributes() & 0x400 == 0,
            "数据目录或文件包含重解析点。"
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

// A stale absolute path from a moved profile must not be opened, even if
// a different PDF now exists at the same location on the previous drive.
pub fn validate_output(home: &Path, id: &str, kind: &str, path: &Path) -> Result<()> {
    let ext = if kind == "glossary" { "csv" } else { "pdf" };
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "无效的任务标识。"
    );
    let work = home.join("work");
    let outputs = work.join("outputs");
    let root = outputs.join(id);
    ensure!(
        path.parent() == Some(root.as_path())
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| !name.contains([':', '\0']))
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(ext)),
        "暂存文件已移动，请重新翻译。"
    );
    for item in [home, &work, &outputs, &root, path] {
        ordinary(item)?;
    }
    Ok(())
}

pub fn read(path: &Path, limit: u64) -> Result<Value> {
    ordinary(path.parent().unwrap())?;
    ordinary(path)?;
    if !path.try_exists()? {
        return Ok(json!({}));
    }
    ensure!(path.metadata()?.len() <= limit, "配置文件超过大小限制");
    let data = fs::read_to_string(path)?;
    Ok(serde_json::from_str(data.trim_start_matches('\u{feff}'))?)
}

pub fn save(path: &Path, value: &Value) -> Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    ordinary(dir)?;
    ordinary(path)?;
    let temp = dir.join(format!("{}.partial", Uuid::new_v4()));
    let mut handle = File::create_new(&temp)?;
    let result = (|| -> Result<()> {
        handle.write_all(&serde_json::to_vec(value)?)?;
        handle.sync_all()?;
        drop(handle);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

// The PascalCase fields match the 2.9.3 OperationOutbox on disk. Compare payloads
// structurally, including across the different JSON escaping used by .NET.
pub struct Outbox {
    path: PathBuf,
    pub pending: Value,
}
impl Outbox {
    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join("ui/operation-outbox.json");
        let pending = read(&path, 32 * 1024 * 1024)?;
        let entries = pending.as_object().context("待同步记录格式错误")?;
        ensure!(entries.len() <= 128, "待同步操作过多");
        for (key, op) in entries {
            ensure!(
                key == text(&op["Identity"]) && valid(op),
                "存在无效的待同步操作，请检查数据目录。"
            );
        }
        Ok(Self { path, pending })
    }
    fn replace(&mut self, next: Value) -> Result<()> {
        save(&self.path, &next)?;
        self.pending = next;
        Ok(())
    }
    pub fn clear(&mut self) -> Result<()> {
        self.replace(json!({}))
    }
    fn prepare(&mut self, kind: &str, endpoint: &str, body: Value) -> Result<Value> {
        let entries = self.pending.as_object().unwrap();
        if let Some(op) = entries
            .values()
            .find(|p| p["Kind"] == kind && p["Endpoint"] == endpoint && p["Payload"] == body)
        {
            return Ok(op.clone());
        }
        ensure!(entries.len() < 128, "请先重试已有待同步操作");
        let key = format!(
            "{:X}",
            Sha256::digest(format!("{kind}\n{endpoint}\n{body}"))
        );
        let op = json!({"Identity":key,"Key":Uuid::new_v4().to_string(),"Kind":kind,"Endpoint":endpoint,"Payload":body});
        ensure!(valid(&op), "待同步操作无效");
        let mut next = self.pending.clone();
        next[key] = op.clone();
        self.replace(next)?;
        Ok(op)
    }
    pub async fn send(
        &mut self,
        api: &Api,
        kind: &str,
        endpoint: &str,
        body: Value,
    ) -> Result<Value> {
        let op = self.prepare(kind, endpoint, body)?;
        self.replay(api, &op).await
    }
    pub async fn replay(&mut self, api: &Api, op: &Value) -> Result<Value> {
        let key = text(&op["Key"]);
        let mut body = op["Payload"].clone();
        if op["Kind"] == "export" {
            body["export_id"] = json!(key);
        }
        let task = api
            .send(Method::POST, text(&op["Endpoint"]), &body, Some(key))
            .await?;
        let mut next = self.pending.clone();
        next.as_object_mut().unwrap().remove(text(&op["Identity"]));
        self.replace(next)?;
        Ok(task)
    }
}

fn valid(op: &Value) -> bool {
    if !op["Payload"].is_object() || Uuid::parse_str(text(&op["Key"])).is_err() {
        return false;
    }
    let kind = text(&op["Kind"]);
    let path = text(&op["Endpoint"]);
    if kind == "create" {
        return path == "api/tasks";
    }
    let parts: Vec<_> = path.split('/').collect();
    matches!(kind, "retry" | "export")
        && matches!(&parts[..],["api","tasks",id,verb] if *verb==kind&&!id.is_empty()&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_drives_and_other_tasks_cannot_supply_staged_files() -> Result<()> {
        let home = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let staged = home.join("work/outputs/cafe/论文.pdf");
        validate_output(&home, "cafe", "dual", &staged)?;
        assert!(validate_output(&home, "feed", "dual", &staged).is_err());
        assert!(validate_output(&home, "cafe", "glossary", &staged).is_err());
        assert!(validate_output(&home, "..", "dual", &staged).is_err());
        assert!(validate_output(&home.join("new"), "cafe", "dual", &staged).is_err());
        assert!(
            validate_output(
                &home,
                "cafe",
                "dual",
                &staged.with_file_name("file:page.pdf")
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn replay_survives_restart() -> Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let mut out = Outbox::load(&dir)?;
        let body = json!({"lang_in":"en","file_id":"论文.pdf"});
        let a = out.prepare("create", "api/tasks", body.clone())?;
        let mut out = Outbox::load(&dir)?;
        assert_eq!(out.prepare("create", "api/tasks", body)?, a);
        assert!(
            out.prepare("retry", "api/tasks/../retry", json!({}))
                .is_err()
        );
        out.clear()?;
        assert_eq!(Outbox::load(&dir)?.pending, json!({}));
        fs::remove_file(out.path)?;
        fs::remove_dir(dir.join("ui"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
