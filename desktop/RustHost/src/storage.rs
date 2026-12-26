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

/// Environment variables such as USERNAME can be identical on two machines.
/// Use the SID in this process's access token for remembering local choices.
pub(crate) fn current_user() -> Option<Vec<u8>> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Security::{GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    // SAFETY: the OS fills an aligned buffer with TOKEN_USER and its inline
    // SID. Never use the SID pointer after the buffer goes out of scope.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let _owner = OwnedHandle::from_raw_handle(token.0);
        let mut data = [0usize; 32];
        let mut length = 0;
        GetTokenInformation(
            token,
            TokenUser,
            Some(data.as_mut_ptr().cast()),
            size_of_val(&data) as u32,
            &mut length,
        )
        .ok()?;
        let sid = (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if sid.is_invalid() {
            return None;
        }
        Some(std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize).to_vec())
    }
}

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

/// Resolve an interrupted "save beside source" create request. Its export_dir
/// is only a fallback, not the directory the worker would actually use.
pub(crate) fn uploaded_source(home: &Path, id: &str) -> Result<String> {
    const INVALID: &str = "无法核对原文目录，请重新导入。";
    ensure!(
        id.len() >= 15
            && id.as_bytes()[..8].iter().all(u8::is_ascii_hexdigit)
            && id[8..].starts_with("__")
            && id.to_ascii_lowercase().ends_with(".pdf")
            && !id.contains(['/', '\\', ':', '\0']),
        INVALID
    );
    let work = home.join("work");
    ordinary(home)?;
    ordinary(&work)?;
    let path = work.join("uploads").join(id);
    let meta = read(&path.with_extension("meta.json"), 512 * 1024)?;
    ensure!(
        meta["file_id"] == id && Path::new(text(&meta["path"])) == path,
        INVALID
    );
    Ok(meta["source_directory"]
        .as_str()
        .context(INVALID)?
        .to_owned())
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
    fn prepare(&mut self, kind: &str, endpoint: &str, body: Value) -> Result<(Value, bool)> {
        let entries = self.pending.as_object().unwrap();
        if let Some(op) = entries
            .values()
            .find(|p| p["Kind"] == kind && p["Endpoint"] == endpoint && p["Payload"] == body)
        {
            return Ok((op.clone(), false));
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
        Ok((op, true))
    }
    pub async fn send(
        &mut self,
        api: &Api,
        kind: &str,
        endpoint: &str,
        body: Value,
    ) -> Result<Value> {
        let (op, fresh) = self.prepare(kind, endpoint, body)?;
        if !fresh && kind != "export" {
            return self.reconcile(api, &op).await?.context(
                "此翻译请求尚无回执。请先核对任务队列，再到设置的「数据与维护」重试待同步操作。",
            );
        }
        self.replay(api, &op).await
    }

    /// Reconcile both current and 2.9.3 outboxes without using file timestamps.
    /// A never-delivered request and an expired receipt are indistinguishable.
    /// Acknowledgement failures and missing receipts must both retain the entry.
    pub async fn reconcile(&mut self, api: &Api, op: &Value) -> Result<Option<Value>> {
        // Export replay is a write, never a read-only receipt lookup. Only
        // resume() may replay an old export after checking the actual target.
        ensure!(op["Kind"] != "export", "请先确认保存目录。");
        let parent = if op["Kind"] == "retry" {
            Some(
                text(&op["Endpoint"])
                    .split('/')
                    .nth(2)
                    .context("原任务标识无效。")?,
            )
        } else {
            None
        };
        let body = json!({"parent_task_id":parent, "payload":op["Payload"]});
        let mut reply = api
            .send(
                Method::POST,
                "api/task-receipts",
                &body,
                Some(text(&op["Key"])),
            )
            .await?;
        let task = reply
            .get_mut("task")
            .context("无法核对原请求的回执。")?
            .take();
        if task.is_null() {
            return Ok(None);
        }
        self.acknowledge(op, &task)?;
        Ok(Some(task))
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
        self.acknowledge(op, &task)?;
        Ok(task)
    }

    fn acknowledge(&mut self, op: &Value, task: &Value) -> Result<()> {
        ensure!(
            !text(&task["id"]).is_empty() && !text(&task["status"]).is_empty(),
            "任务回执无效。"
        );
        let id = text(&op["Identity"]);
        ensure!(
            self.pending.get(id) == Some(op),
            "待同步记录已改变，请重新核对。"
        );
        let mut next = self.pending.clone();
        next.as_object_mut().unwrap().remove(id);
        self.replace(next)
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
    fn account_identity_is_stable() {
        let sid = current_user().expect("current Windows process SID");
        assert!(!sid.is_empty());
        assert_eq!(current_user(), Some(sid));
    }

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
        let (a, fresh) = out.prepare("create", "api/tasks", body.clone())?;
        assert!(fresh);
        let mut out = Outbox::load(&dir)?;
        assert_eq!(out.prepare("create", "api/tasks", body)?, (a, false));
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
