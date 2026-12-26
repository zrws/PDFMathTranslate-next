//! Old portable profiles contain absolute paths, even when no task or PDF
//! survives to prove a move. Never probe an old location to decide whether
//! to write to it. Bind local choices to the account and the current home.
use crate::{storage, text};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

const LIMIT: usize = 128;
const INVALID: &str = "无法确认原保存位置，请重新选择目录。";

pub(crate) struct Locations {
    path: Option<PathBuf>,
    downloads: PathBuf,
    scope: Sha256,
    primary: String,
    recent: Vec<String>,
}

fn directory(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    let normalized = value.replace('/', "\\");
    ensure!(
        path.is_absolute()
            && !normalized.starts_with(r"\\?\")
            && !normalized.starts_with(r"\\.\")
            && !path.components().any(|c| c == Component::ParentDir)
            && !value.chars().any(|c| c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')),
        INVALID
    );
    Ok(path.components().collect())
}

impl Locations {
    pub fn load(home: &Path, downloads: PathBuf) -> Self {
        Self::for_user(home, downloads, storage::current_user().as_deref())
    }

    fn for_user(home: &Path, downloads: PathBuf, sid: Option<&[u8]>) -> Self {
        let mut scope = Sha256::new();
        let machine = std::env::var_os("COMPUTERNAME").unwrap_or_default();
        for bytes in [
            sid.unwrap_or_default(),
            machine.as_encoded_bytes(),
            home.as_os_str().as_encoded_bytes(),
        ] {
            scope.update((bytes.len() as u64).to_le_bytes());
            scope.update(bytes);
        }
        let path = home.join("ui/save-locations.json");
        let record = storage::read(&path, 32 * 1024).unwrap_or_default();
        // A missing account identity or a damaged file must never prevent
        // startup. In that case retain approvals only for this session.
        let writable = sid.is_some() && (record == json!({}) || record["version"] == 1);
        let mut locations = Self {
            path: writable.then_some(path),
            downloads,
            scope,
            primary: String::new(),
            recent: Vec::new(),
        };
        if writable && record["version"] == 1 {
            locations.primary = text(&record["primary"]).to_owned();
            locations.recent = crate::rows(&record["recent"])
                .iter()
                .filter_map(Value::as_str)
                .take(LIMIT)
                .map(str::to_owned)
                .collect();
        }
        locations
    }

    /// Only explicit choices, the current OS/portable Downloads folder and
    /// previously confirmed paths can proceed without asking. The on-disk
    /// cache never contains a user name, SID or an export path in plaintext.
    pub fn approve(
        &mut self,
        folder: &str,
        primary: bool,
        ask: impl FnOnce(&str) -> bool,
    ) -> Result<()> {
        let folder = directory(folder)?;
        if folder == self.downloads {
            return Ok(());
        }
        let hash = format!(
            "{:x}",
            self.scope
                .clone()
                .chain_update(folder.as_os_str().as_encoded_bytes())
                .finalize()
        );
        if self.primary == hash || (!primary && self.recent.contains(&hash)) {
            return Ok(());
        }
        ensure!(
            self.recent.contains(&hash) || ask(folder.to_str().context(INVALID)?),
            "未写入原保存位置。请先核对保存目录。"
        );
        if primary {
            self.primary = hash;
        } else {
            self.recent.insert(0, hash);
            self.recent.truncate(LIMIT);
        }
        // The approval cache is optional. A failed write must not lose a
        // request or imply a retry of a translation that may already be paid.
        if let Some(path) = &self.path {
            let _ = storage::save(
                path,
                &json!({"version":1,"primary":self.primary,"recent":self.recent}),
            );
        }
        Ok(())
    }
}

pub(crate) fn needs_task(op: &Value) -> bool {
    let payload = &op["Payload"];
    op["Kind"] == "retry"
        || op["Kind"] == "export"
            && (payload["save_mode"] != "custom" || text(&payload["directory"]).is_empty())
}

/// Mirror the controller's destination selection without changing a payload,
/// idempotency key or frozen job. For exports beside the original, the form's
/// "directory" field is deliberately ignored by the controller.
pub(crate) fn pending(
    op: &Value,
    task: &Value,
    home: &Path,
    state: &Value,
) -> Result<Option<String>> {
    let data = &op["Payload"];
    let options = &task["options"];
    let default = text(&state["defaultDirectory"]);
    let target = match text(&op["Kind"]) {
        "retry" if options["auto_export"] == true => text(&options["export_dir"]),
        "create" if data["auto_export"] == true => {
            let mode = data
                .get("save_mode")
                .map(text)
                .unwrap_or_else(|| crate::state::mode(&state["savedToSource"]));
            if mode == "source" {
                return storage::uploaded_source(home, text(&data["file_id"])).map(Some);
            }
            ensure!(mode == "custom", INVALID);
            data["export_dir"]
                .as_str()
                .filter(|p| !p.is_empty())
                .unwrap_or(default)
        }
        "export" => {
            match data
                .get("save_mode")
                .or_else(|| options.get("save_mode"))
                .and_then(Value::as_str)
                .unwrap_or("custom")
            {
                "source" => text(&options["source_directory"]),
                "custom" => [text(&data["directory"]), text(&options["export_dir"])]
                    .into_iter()
                    .find(|p| !p.is_empty())
                    .unwrap_or(default),
                _ => anyhow::bail!(INVALID),
            }
        }
        "create" | "retry" => return Ok(None),
        _ => anyhow::bail!(INVALID),
    };
    ensure!(!target.is_empty(), INVALID);
    Ok(Some(target.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn approval_follows_neither_a_moved_profile_nor_another_account() -> Result<()> {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let home = root.join("旧版");
        let moved = root.join("新版");
        let target = root.join("旧项目");
        let previous = target.to_str().unwrap();
        let profile =
            |dir: &Path, user: &[u8]| Locations::for_user(dir, dir.join("Downloads"), Some(user));
        let mut first = profile(&home, b"old-user");
        first.approve(home.join("Downloads").to_str().unwrap(), true, |_| panic!())?;
        // A previous absolute custom path with no proof must wait for a
        // decision. Neither asking nor declining should touch the old drive.
        assert!(first.approve(previous, true, |_| false).is_err());
        assert!(!root.exists());
        first.approve(previous, true, |shown| shown == previous)?;
        assert!(!target.exists());
        let saved = fs::read_to_string(home.join("ui/save-locations.json"))?;
        assert!(!saved.contains("旧项目") && !saved.contains("old-user"));
        let mut restart = profile(&home, b"old-user");
        restart.approve(previous, true, |_| panic!())?;
        assert!(
            restart
                .approve(root.join("其他").to_str().unwrap(), true, |_| false)
                .is_err()
        );
        assert!(
            profile(&home, b"new-user")
                .approve(previous, true, |_| false)
                .is_err()
        );
        fs::rename(&home, &moved)?;
        let mut after = profile(&moved, b"old-user");
        assert!(after.approve(previous, true, |_| false).is_err());
        assert!(
            after
                .approve(home.join("Downloads").to_str().unwrap(), true, |_| false)
                .is_err()
        );
        after.approve(
            moved.join("Downloads").to_str().unwrap(),
            true,
            |_| panic!(),
        )?;
        assert!(!home.exists() && !target.exists());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn damaged_or_unbound_location_cache_is_never_required_for_startup() -> Result<()> {
        let home = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let path = home.join("ui/save-locations.json");
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, "{")?;
        let target = home.join("destination");
        for sid in [None, Some(&b"local"[..])] {
            let mut locations = Locations::for_user(&home, home.join("Downloads"), sid);
            locations.approve(target.to_str().unwrap(), false, |_| true)?;
            locations.approve(target.to_str().unwrap(), false, |_| panic!())?;
            assert!(
                locations
                    .approve("../untrusted", true, |_| panic!())
                    .is_err()
            );
            assert_eq!(fs::read_to_string(&path)?, "{");
        }
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[test]
    fn old_exports_and_retries_check_the_actual_target_not_the_form_default() -> Result<()> {
        let home = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let state = json!({"defaultDirectory":"default","savedToSource":false});
        let mut task = json!({"options":{
            "save_mode":"source","source_directory":"original","export_dir":"snapshot","auto_export":true
        }});
        let mut op = json!({"Kind":"export","Payload":{"directory":"ignored"}});
        let resolve = |op: &Value, task: &Value| pending(op, task, &home, &state);
        assert!(needs_task(&op));
        assert_eq!(resolve(&op, &task)?.as_deref(), Some("original"));
        op["Payload"]["save_mode"] = json!("custom");
        assert!(!needs_task(&op));
        assert_eq!(resolve(&op, &task)?.as_deref(), Some("ignored"));
        op["Payload"]["directory"] = json!("");
        assert!(needs_task(&op));
        assert_eq!(resolve(&op, &task)?.as_deref(), Some("snapshot"));
        op["Kind"] = json!("retry");
        assert!(needs_task(&op));
        assert_eq!(resolve(&op, &task)?.as_deref(), Some("snapshot"));
        task["options"]["auto_export"] = json!(false);
        assert_eq!(resolve(&op, &task)?, None);
        op = json!({"Kind":"create","Payload":{"auto_export":true}});
        assert_eq!(resolve(&op, &task)?.as_deref(), Some("default"));
        op["Payload"]["save_mode"] = json!("source");
        op["Payload"]["export_dir"] = json!("ignored");
        let id = "00001234__论文.pdf";
        op["Payload"]["file_id"] = json!(id);
        assert!(resolve(&op, &task).is_err());
        let pdf = home.join("work/uploads").join(id);
        let meta = pdf.with_extension("meta.json");
        storage::save(
            &meta,
            &json!({"file_id":id,"path":pdf,"source_directory":"original"}),
        )?;
        assert_eq!(resolve(&op, &task)?.as_deref(), Some("original"));
        storage::save(
            &meta,
            &json!({"file_id":id,"path":home.join("elsewhere"),"source_directory":"other"}),
        )?;
        assert!(resolve(&op, &task).is_err());
        assert!(storage::uploaded_source(&home, "00001234__../any.pdf").is_err());
        fs::remove_dir_all(home)?;
        Ok(())
    }
}
