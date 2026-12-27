//! Single writer for the existing desktop-state.json schema. Mutations retain
//! only the replaced records for rollback. A live task is stored exactly once.
//! Clearing history moves it to its 24-hour replay record.
use super::{now, text};
use crate::files;
use anyhow::{Context, Result, ensure};
use axum::body::Bytes;
use pdfmath_core::jobs::job_transition_v1;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::watch;
use uuid::Uuid;

const REPLAY_SECONDS: f64 = 86_400.0;
const EVENT_LIMIT: usize = 1024;
const EVENT_BYTES: usize = 4 * 1024 * 1024;

pub struct Store {
    pub home: PathBuf,
    pub(super) first_open: bool,
    pub state: Value,
    /// Per-session GUI overrides and credentials. Never serialized.
    pub session: Option<Value>,
    pub(super) instance_id: String,
    seq: u64,
    assets: Value,
    journal: VecDeque<Bytes>,
    journal_bytes: usize,
    changed: watch::Sender<u64>,
    last_progress: HashMap<String, Instant>,
}

pub(super) fn terminal(row: &Value) -> bool {
    matches!(text(&row["status"]), "done" | "failed" | "cancelled")
}

pub(super) fn transition(action: u32, task: &Value, ok: bool) -> u32 {
    let state = match text(&task["status"]) {
        "queued" => 1,
        "running" => 2,
        _ => 3,
    };
    let flags = u32::from(task["cancel_requested"] == true)
        | (u32::from(task["saving"] == true) << 1)
        | (u32::from(ok) << 2)
        | (u32::from(task["options"]["auto_export"] == true) << 3);
    job_transition_v1(action, state, flags)
}

fn newer(a: &Value, b: &Value) -> std::cmp::Ordering {
    stamp(a)
        .total_cmp(&stamp(b))
        .then_with(|| text(&a["id"]).cmp(text(&b["id"])))
}
fn stamp(v: &Value) -> f64 {
    v["created_at"].as_f64().unwrap_or_default()
}
fn recent(record: &Value, time: f64) -> bool {
    record["ts"]
        .as_f64()
        .is_some_and(|ts| time - ts < REPLAY_SECONDS)
}
fn next_revision(row: &mut Value) {
    row["revision"] = json!(row["revision"].as_u64().unwrap_or(0).saturating_add(1));
}

fn unsaved_kinds(task: &Value) -> Vec<&str> {
    task["outputs"]
        .as_object()
        .into_iter()
        .flat_map(|outputs| outputs.keys())
        .map(String::as_str)
        .filter(|kind| {
            !task["saved_kinds"]
                .as_array()
                .is_some_and(|saved| saved.iter().any(|v| v == *kind))
        })
        .collect()
}

// Both Python and Rust saved per-kind receipts before the task itself
// tracked coverage. A reserved path or a filename suffix is not a receipt.
fn restore_saved_kinds(state: &mut Value) {
    let receipts = state["receipts"].take();
    let tasks = state["tasks"].as_object_mut().unwrap();
    for task in tasks.values_mut() {
        if task["status"] == "done" {
            task["saved_kinds"] = json!([]);
        }
    }
    for receipt in receipts.as_object().unwrap().values() {
        if receipt["status"] != "verified" {
            continue;
        }
        let identity = &receipt["identity"];
        let Some(task) = tasks.get_mut(text(&identity["task_id"])) else {
            continue;
        };
        let kind = &identity["kind"];
        let Some(output) = task["outputs"].get(text(kind)) else {
            continue;
        };
        if ["sha256", "size_bytes", "output_revision"]
            .iter()
            .any(|&key| output[key].is_null() || output[key] != identity[key])
            || !task["saved_paths"]
                .as_array()
                .is_some_and(|paths| paths.contains(&identity["saved_path"]))
        {
            continue;
        }
        if let Some(saved) = task["saved_kinds"].as_array_mut()
            && !saved.contains(kind)
        {
            saved.push(kind.clone());
        }
    }
    state["receipts"] = receipts;
}

struct Change(&'static str, String, Option<Value>);

impl Store {
    pub fn open(home: &Path, downloads: &Path) -> Result<Self> {
        Self::open_with_progress(home, downloads, &mut super::migration::Progress::default())
    }

    pub(super) fn open_with_progress(
        home: &Path,
        downloads: &Path,
        progress: &mut super::migration::Progress,
    ) -> Result<Self> {
        let path = files::owned(home, &home.join("config/desktop-state.json"))?;
        fs::create_dir_all(home.join("config"))?;
        let first_open = !path.try_exists()?;
        let mut state = if !first_open {
            files::read_json_as::<super::history_reader::History>(&path)?.0
        } else {
            json!({"tasks":{}, "keys":{}, "receipts":{}, "exports":{}, "prefs":{
                "download_dir":downloads, "resource_tier":"balanced", "requested_qps":4
            }})
        };
        for group in ["tasks", "keys", "receipts", "exports", "prefs"] {
            ensure!(state[group].is_object(), "本机历史格式无效，原件已保留。");
        }
        if state["prefs"].get("auto_update").is_none() {
            let old = files::owned(home, &home.join(".config/pdf2zh/ui-prefs.json"))?;
            state["prefs"]["auto_update"] = json!(
                !old.try_exists()?
                    || files::read_json(&old).is_ok_and(
                        |v| v.is_object() && v.get("auto_update").is_none_or(|v| v == true)
                    )
            );
        }
        let time = now();
        for (id, row) in state["tasks"].as_object_mut().unwrap() {
            ensure!(
                row["id"] == *id && row["status"].is_string(),
                "本机历史条目无效，原件已保留。"
            );
            if row["saving"] == true && row["outputs"].as_object().is_some_and(|m| !m.is_empty()) {
                row["status"] = json!("done");
                row["saving"] = json!(false);
                row["progress"] = json!(100);
                row["stage"] = json!("自动保存中断");
                row["export_error"] = json!("上次保存中断，请核对已保存文件并补存缺少的版本。");
            } else if !terminal(row) {
                row["status"] = json!("failed");
                row["stage"] = json!("任务已中断");
                row["error"] = json!("应用上次退出时任务未完成，请重试。");
            } else {
                continue;
            }
            row["finished_at"] = json!(time);
            next_revision(row);
        }
        // The streaming reader already handled task-first legacy files.
        // Finish keys-first files here and expire old keys in either layout.
        let mut keys = state["keys"].take();
        keys.as_object_mut().unwrap().retain(|_, r| {
            if !recent(r, time) {
                return false;
            }
            if state["tasks"].get(text(&r["task_id"])).is_some() {
                r["response"] = Value::Null;
            }
            true
        });
        state["keys"] = keys;
        super::relocate::history(home, &mut state, progress);
        restore_saved_kinds(&mut state);
        let result = Self {
            home: home.to_owned(),
            first_open,
            state,
            session: None,
            instance_id: Uuid::new_v4().simple().to_string(),
            seq: 0,
            assets: Value::Null,
            journal: VecDeque::new(),
            journal_bytes: 0,
            changed: watch::channel(0).0,
            last_progress: HashMap::new(),
        };
        result.persist()?;
        Ok(result)
    }

    pub fn persist(&self) -> Result<()> {
        let path = files::owned(&self.home, &self.home.join("config/desktop-state.json"))?;
        files::atomic_json(&path, &self.state)
    }

    fn change(&mut self, change: Change) -> Change {
        let Change(group, key, next) = change;
        let section = self.state[group].as_object_mut().unwrap();
        let old = match next {
            Some(row) => section.insert(key.clone(), row),
            None => section.remove(&key),
        };
        Change(group, key, old)
    }

    fn commit(&mut self, changes: Vec<Change>) -> Result<()> {
        let original: Vec<_> = changes
            .into_iter()
            .map(|change| self.change(change))
            .collect();
        // Revoke a deferred first import atomically with the first accepted
        // task or clear, even when clear has no rows or replay keys expire.
        let pending = self
            .state
            .as_object_mut()
            .unwrap()
            .remove(super::migration::PENDING);
        if let Err(err) = self.persist() {
            if let Some(value) = pending {
                self.state[super::migration::PENDING] = value;
            }
            for change in original.into_iter().rev() {
                self.change(change);
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn public(task: &Value) -> Value {
        let mut result = Value::Object(
            task.as_object()
                .into_iter()
                .flatten()
                .filter(|(k, _)| {
                    !matches!(
                        k.as_str(),
                        "file_path" | "cancel_requested" | "cancelling" | "hidden" | "options"
                    )
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        result["options"] = Value::Object(
            task["options"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(k, _)| !matches!(k.as_str(), "settings_snapshot" | "credential_fields"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        // The request flag can outlive the worker, including across restart.
        // Expose a transient state only while the running process is retiring.
        if task["status"] == "running" && task["cancel_requested"] == true && task["saving"] != true
        {
            result["cancelling"] = json!(true);
        }
        if task["status"] == "done" {
            result["unsaved_kinds"] = json!(unsaved_kinds(task));
        }
        if !text(&task["export_error"]).is_empty() {
            result["stage"] = json!("翻译完成 · 保存未完成");
            result["message"] = task["export_error"].clone();
        } else if task["status"] == "done"
            && task["saved_paths"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        {
            if result["unsaved_kinds"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            {
                result["stage"] = json!("部分保存");
                result["message"] = json!("仍有结果仅在暂存目录，请另存剩余文件。");
            } else {
                result["stage"] = json!("已有结果保存记录");
                result["message"] = json!("文件已保存，可打开结果或目录");
            }
        }
        result["output_identities"] = result["outputs"].take();
        result["outputs"] = Value::Object(
            task["outputs"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(kind, v)| (kind.clone(), v["path"].clone()))
                .collect(),
        );
        result
    }

    pub(super) fn history(&self, cursor: Option<&str>, limit: usize) -> Result<Value> {
        self.history_with(cursor, limit, Self::public)
    }

    /// Select the page first and serialize only the requested view. In
    /// particular browser polling never needs a copy of desktop output paths,
    /// export receipts, or the frozen task configuration.
    pub(super) fn history_with(
        &self,
        cursor: Option<&str>,
        limit: usize,
        view: fn(&Value) -> Value,
    ) -> Result<Value> {
        let cursor = cursor
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (ts, id) = s.split_once(':').context("历史记录游标格式无效。")?;
                let ts = ts.parse::<f64>().context("历史记录游标格式无效。")?;
                ensure!(ts.is_finite() && !id.is_empty(), "历史记录游标格式无效。");
                Ok::<_, anyhow::Error>((ts, id))
            })
            .transpose()?;
        let (mut history, mut active): (Vec<_>, Vec<_>) = self.state["tasks"]
            .as_object()
            .unwrap()
            .values()
            .filter(|row| row["hidden"] != true)
            .partition(|row| terminal(row));
        active.sort_unstable_by(|a, b| newer(b, a));
        if let Some(cursor) = cursor {
            history.retain(|row| (stamp(row), text(&row["id"])) < cursor);
        }
        let limit = limit.clamp(1, 100);
        let more = history.len() > limit;
        if more {
            history.select_nth_unstable_by(limit, |a, b| newer(b, a));
            history.truncate(limit);
        }
        history.sort_unstable_by(|a, b| newer(b, a));
        let next = if more {
            let last = history.last().unwrap();
            json!(format!("{}:{}", stamp(last), text(&last["id"])))
        } else {
            Value::Null
        };
        let mut result = json!({"next_cursor":next});
        result["active"] = Value::Array(active.into_iter().map(view).collect());
        result["history"] = Value::Array(history.into_iter().map(view).collect());
        Ok(result)
    }

    pub(super) fn tasks(&self) -> Value {
        self.tasks_with(Self::public)
    }

    pub(super) fn tasks_with(&self, view: fn(&Value) -> Value) -> Value {
        let mut page = self.history_with(None, 50, view).unwrap();
        let mut tasks = page["active"].take();
        tasks
            .as_array_mut()
            .unwrap()
            .append(page["history"].as_array_mut().unwrap());
        tasks
    }

    pub fn retained(&self, id: &str) -> Option<Value> {
        let time = now();
        self.state["tasks"]
            .get(id)
            .or_else(|| {
                self.state["keys"]
                    .as_object()?
                    .values()
                    .find(|r| r["task_id"] == id && recent(r, time) && r["response"].is_object())
                    .map(|r| &r["response"])
            })
            .cloned()
            .or_else(|| {
                let mut task = self.export_snapshot(id)?.clone();
                // Python captured the job before auto-save finished. Clearing
                // history updated only its paths and revision. Once its 24 h
                // receipt expires this can be the only recovery copy. Expose
                // completed output to export only, never revive a live job or
                // rewrite the archived snapshot.
                if task["status"] == "running"
                    && task["phase"] == "finalizing"
                    && task["saving"] == true
                    && task["outputs"].as_object().is_some_and(|v| !v.is_empty())
                {
                    task["status"] = json!("done");
                    task["saving"] = json!(false);
                    task["progress"] = json!(100);
                }
                Some(task)
            })
    }

    /// Both the older Python store and the native controller recover cleared
    /// jobs by looking for a nested task in either kind of save record.
    pub(crate) fn export_snapshot(&self, id: &str) -> Option<&Value> {
        ["exports", "receipts"]
            .into_iter()
            .flat_map(|group| self.state[group].as_object().unwrap().values())
            .filter_map(|row| row.get("task"))
            .find(|row| row["id"] == id)
    }

    pub fn saved(&mut self, id: &str, paths: Value, kinds: Value) -> Result<Value> {
        if self.state["tasks"].get(id).is_some() {
            return self.update(id, json!({"saved_paths":paths,"saved_kinds":kinds}), true);
        }
        let time = now();
        let mut changes = Vec::new();
        for (group, name) in [
            ("keys", "response"),
            ("exports", "task"),
            ("receipts", "task"),
        ] {
            for (key, r) in self.state[group].as_object().unwrap() {
                if r[name]["id"] == id && (group != "keys" || recent(r, time)) {
                    let mut record = r.clone();
                    record[name]["saved_paths"] = paths.clone();
                    record[name]["saved_kinds"] = kinds.clone();
                    next_revision(&mut record[name]);
                    changes.push(Change(group, key.to_owned(), Some(record)));
                }
            }
        }
        ensure!(!changes.is_empty(), "任务的恢复期限已过，请重新创建任务。");
        self.commit(changes)?;
        self.retained(id)
            .context("任务的恢复期限已过，请重新创建任务。")
    }

    pub(super) fn lookup(&self, namespace: &str) -> Option<(&Value, &Value)> {
        let r = self.state["keys"].get(namespace)?;
        if !recent(r, now()) {
            return None;
        }
        let task = self.state["tasks"]
            .get(text(&r["task_id"]))
            .unwrap_or(&r["response"]);
        Some((r, task))
    }

    /// A desktop retry is a new attempt *of one specific failed attempt*.
    /// A second click can carry a different outbox key. Give it its own
    /// durable receipt for the existing child, never a second paid job.
    pub(super) fn reuse_retry(
        &mut self,
        namespace: &str,
        parent: &str,
        request_hash: String,
    ) -> Result<Option<Value>> {
        let Some(child) = self.state["tasks"]
            .as_object()
            .unwrap()
            .values()
            .filter(|t| t["parent_task_id"] == parent)
            .max_by(|a, b| newer(a, b))
        else {
            return Ok(None);
        };
        let row = Self::public(child);
        let record = json!({
            "task_id":child["id"],"request_hash":request_hash,"ts":now(),"response":null
        });
        self.commit(vec![Change("keys", namespace.to_owned(), Some(record))])?;
        Ok(Some(row))
    }

    pub(super) fn create(
        &mut self,
        namespace: &str,
        file: &Value,
        options: Value,
        parent: Option<&str>,
        request_hash: String,
    ) -> Result<Value> {
        let time = now();
        ensure!(self.lookup(namespace).is_none(), "请求标识已使用。");
        let id = Uuid::new_v4().simple().to_string()[..16].to_string();
        ensure!(
            !self.state["tasks"].as_object().unwrap().contains_key(&id)
                && !self.home.join("work/outputs").join(&id).try_exists()?,
            "任务标识冲突，请重试。"
        );
        let fingerprint = files::fingerprint(
            &json!({"file_sha256":file["sha256"],"options":options,"parent_task_id":parent}),
        );
        let mut task = json!({
            "id":id, "filename":file["filename"], "file_path":file["path"],
            "file_sha256":file["sha256"], "page_count":file["page_count"],
            "lang_in":options["lang_in"], "lang_out":options["lang_out"],
            "status":"queued", "phase":"preparing","stage":"等待资源与工作线程","message":"排队中",
            "error":"", "progress":0,"revision":1,"created_at":time,"finished_at":null,
            "outputs":{}, "saved_paths":[], "parent_task_id":parent,"cancel_requested":false
        });
        task["options"] = options;
        let mut changes: Vec<_> = self.state["keys"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, r)| !recent(r, time))
            .map(|(k, _)| Change("keys", k.clone(), None))
            .collect();
        let row = Self::public(&task);
        changes.push(Change("tasks", id.clone(), Some(task)));
        changes.push(Change("keys",namespace.into(),Some(json!({
            "fingerprint":fingerprint, "request_hash":request_hash, "task_id":id, "ts":time, "response":null
        }))));
        self.commit(changes)?;
        self.task_event("task.created", &id, row.clone());
        Ok(row)
    }

    // Hot path: thousands of updates per book. Avoid cloning the frozen
    // configuration or serializing anything for coalesced progress frames.
    pub(super) fn progress(
        &mut self,
        id: &str,
        phase: &str,
        stage: &str,
        progress: f64,
    ) -> Result<()> {
        let task = self.state["tasks"].get_mut(id).context("任务不存在。")?;
        if task["status"] != "running" || task["cancel_requested"] == true || task["saving"] == true
        {
            return Ok(());
        }
        task["phase"] = json!(phase);
        task["stage"] = json!(stage);
        task["message"] = json!(stage);
        task["progress"] = json!(progress);
        next_revision(task);
        if self
            .last_progress
            .get(id)
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
        {
            self.last_progress.insert(id.to_owned(), Instant::now());
            let event = Self::public(task);
            self.task_event("task.updated", id, event);
        }
        Ok(())
    }

    pub fn update(&mut self, id: &str, changes: Value, persist: bool) -> Result<Value> {
        let old = self.state["tasks"].get(id).context("任务不存在。")?;
        if terminal(old)
            && changes
                .as_object()
                .context("任务更新无效。")?
                .keys()
                .any(|k| !matches!(k.as_str(), "saved_paths" | "saved_kinds" | "export_error"))
        {
            return Ok(old.clone());
        }
        let mut task = old.clone();
        if let Value::Object(data) = changes {
            task.as_object_mut().unwrap().extend(data);
        }
        next_revision(&mut task);
        let final_state = terminal(&task);
        if persist || final_state {
            self.commit(vec![Change("tasks", id.to_owned(), Some(task.clone()))])?;
        } else {
            self.state["tasks"][id] = task.clone();
        }
        if final_state
            || persist
            || self
                .last_progress
                .get(id)
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
        {
            if final_state {
                self.last_progress.remove(id);
            } else {
                self.last_progress.insert(id.to_owned(), Instant::now());
            }
            self.task_event(
                if final_state {
                    "task.final"
                } else {
                    "task.updated"
                },
                id,
                Self::public(&task),
            );
        }
        Ok(task)
    }

    pub(super) fn fail(&mut self, id: &str, message: &str) {
        if self.state["tasks"].get(id).is_none_or(terminal) {
            return;
        }
        let failure = json!({"status":"failed","stage":"任务未完成","error":message,"message":message,"finished_at":now()});
        if self.update(id, failure.clone(), true).is_err() {
            let row = &mut self.state["tasks"][id];
            row.as_object_mut()
                .unwrap()
                .extend(failure.as_object().unwrap().clone());
            row["state_storage"] = json!("unsaved");
            next_revision(row);
            let event = Self::public(row);
            self.task_event("task.final", id, event);
        }
    }

    pub(super) fn clear(&mut self) -> Result<()> {
        self.clear_with_policy(false).map(|_| ())
    }

    pub(super) fn clear_desktop(&mut self) -> Result<usize> {
        self.clear_with_policy(true)
    }

    fn clear_with_policy(&mut self, protect_unsaved: bool) -> Result<usize> {
        let tasks = self.state["tasks"].as_object().unwrap();
        let mut changes = Vec::new();
        let mut kept = 0;
        let removable = |task: &Value| {
            terminal(task)
                && !(protect_unsaved
                    && task["status"] == "done"
                    && (!unsaved_kinds(task).is_empty() || !text(&task["export_error"]).is_empty()))
        };
        for (id, task) in tasks.iter().filter(|(_, t)| terminal(t)) {
            if !removable(task) {
                kept += 1;
                continue;
            }
            changes.push(Change("tasks", id.clone(), None));
        }
        for (key, r) in self.state["keys"].as_object().unwrap() {
            if !recent(r, now()) {
                changes.push(Change("keys", key.clone(), None));
            } else if let Some(task) = tasks.get(text(&r["task_id"])).filter(|t| removable(t)) {
                let mut entry = r.clone();
                entry["response"] = task.clone();
                changes.push(Change("keys", key.clone(), Some(entry)));
            }
        }
        for group in ["exports", "receipts"] {
            for (k, r) in self.state[group].as_object().unwrap() {
                if let Some(task) = tasks.get(text(&r["task"]["id"])).filter(|t| removable(t)) {
                    let mut entry = r.clone();
                    for key in [
                        "saved_paths",
                        "saved_kinds",
                        "revision",
                        "status",
                        "saving",
                        "export_error",
                        "progress",
                        "finished_at",
                    ] {
                        if let Some(value) = task.get(key) {
                            entry["task"][key] = value.clone();
                        }
                    }
                    changes.push(Change(group, k.clone(), Some(entry)));
                }
            }
        }
        self.commit(changes)?;
        self.emit("snapshot", self.snapshot());
        Ok(kept)
    }

    pub fn emit(&mut self, kind: &str, data: Value) {
        self.task_event(kind, "", data);
    }

    pub(super) fn set_assets(&mut self, data: Value) {
        self.assets = data;
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn task_event(&mut self, kind: &str, id: &str, data: Value) {
        self.seq += 1;
        if kind == "assets.updated" {
            self.assets = data.clone();
        }
        let bytes = self.encode(kind, id, data);
        self.journal_bytes += bytes.len();
        self.journal.push_back(bytes);
        while self.journal_bytes > EVENT_BYTES || self.journal.len() > EVENT_LIMIT {
            self.journal_bytes -= self.journal.pop_front().unwrap().len();
        }
        self.changed.send_replace(self.seq);
    }

    fn snapshot(&self) -> Value {
        let mut page = self.history(None, 50).unwrap();
        let mut tasks = page["active"].take();
        tasks
            .as_array_mut()
            .unwrap()
            .append(page["history"].as_array_mut().unwrap());
        let mut data = json!({"next_cursor":page["next_cursor"],"assets":self.assets});
        data["tasks"] = tasks;
        data
    }

    fn encode(&self, kind: &str, id: &str, mut data: Value) -> Bytes {
        if kind == "snapshot" {
            data["last_event_id"] = json!(self.seq);
        }
        let mut event = json!({
            "instance_id": self.instance_id, "event_id": self.seq, "type":kind,
            "task_id": (!id.is_empty()).then_some(id), "ts":now()
        });
        event["data"] = data;
        Bytes::from(format!(
            "id: {}:{}\nevent: {kind}\ndata: {event}\n\n",
            self.instance_id, self.seq
        ))
    }

    /// Read one frame at a time so a stalled viewer cannot pin the replay ring.
    pub(super) fn replay(&self, cursor: &mut Option<u64>) -> Option<(Bytes, bool)> {
        match *cursor {
            None => {
                *cursor = Some(self.seq);
                Some((self.encode("snapshot", "", self.snapshot()), false))
            }
            Some(n) if n == self.seq => None,
            Some(n) if n > self.seq || self.seq - n > self.journal.len() as u64 => {
                Some((self.encode("resync", "", json!({"reason":"gap"})), true))
            }
            Some(n) => {
                let index = self.journal.len() - (self.seq - n) as usize;
                *cursor = Some(n + 1);
                Some((self.journal[index].clone(), false))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn add(store: &mut Store, key: &str) -> Result<String> {
        let file =
            json!({"path":"internal.pdf","filename":"研究.pdf","sha256":"abc","page_count":1});
        let options = json!({"lang_in":"en","lang_out":"zh-CN","settings_snapshot":{"prompt":"private"},
            "credential_fields":[["engine","key"]],"settings_fingerprint":"same"});
        let row = store.create(key, &file, options, None, "hash".to_owned())?;
        assert!(row.get("file_path").is_none());
        assert!(row["options"].get("credential_fields").is_none());
        assert!(row["options"].get("settings_snapshot").is_none());
        Ok(text(&row["id"]).to_owned())
    }

    #[test]
    fn many_versions_share_one_recovery_record_through_clear_and_restart() -> Result<()> {
        use crate::{exports::Exports, files::identity};
        use std::sync::{Arc, Mutex};
        for receipt_first in [false, true] {
            let dir = tempfile::tempdir()?;
            let home = dir.path();
            let root = home.join("work/outputs/abc");
            fs::create_dir_all(&root)?;
            let src = root.join("dual.pdf");
            fs::write(&src, b"%PDF-version")?;
            let mut output = identity(&src)?;
            output["path"] = json!(src);
            output["output_revision"] = json!(1);
            let mut store = Store::open(home, home)?;
            store.state["tasks"]["abc"] = json!({
                "id":"abc","filename":"试验.pdf","status":"done","revision":2,
                "outputs":{"dual":output},"saved_paths":[],
                "options":{"settings_snapshot":{"field":"private-value"}}
            });
            let data = Arc::new(Mutex::new(store));
            let exports = Exports::new(Arc::clone(&data));
            let mut receipt = output.clone();
            receipt["kind"] = json!("dual");
            receipt["saved_path"] = json!(src);
            receipt["task_id"] = json!("abc");
            receipt["export_id"] = json!("external");
            if receipt_first {
                assert_eq!(exports.receipt(&receipt)?["status"], "verified");
            }
            let save = |e: &Exports, id: &str| {
                e.save("abc", home.to_str().unwrap(), id, false, None, false)
            };
            let keys: Vec<_> = (0..12).map(|_| Uuid::new_v4().to_string()).collect();
            for id in &keys {
                save(&exports, id)?;
            }
            let expected = 12 + usize::from(receipt_first);
            let expected_paths = {
                let mut store = data.lock().unwrap();
                store.clear()?;
                store.retained("abc").unwrap()["saved_paths"].clone()
            };
            assert_eq!(expected_paths.as_array().unwrap().len(), expected);
            drop(exports);
            drop(data);
            let check = |store: &Store| {
                let mut snapshots = 0;
                for group in ["exports", "receipts"] {
                    for entry in store.state[group].as_object().unwrap().values() {
                        if let Some(t) = entry.get("task") {
                            assert_eq!(t["id"], "abc");
                            assert!(!t.to_string().contains("private-value"));
                            assert_eq!(t["saved_paths"], expected_paths);
                            snapshots += 1;
                        } else {
                            assert_eq!(entry["task_id"], "abc");
                        }
                    }
                }
                assert_eq!(snapshots, 1);
            };
            let store = Store::open(home, home)?;
            check(&store);
            let data = Arc::new(Mutex::new(store));
            let exports = Exports::new(Arc::clone(&data));
            assert_eq!(save(&exports, &keys[0])?["saved_paths"], expected_paths);
            if receipt_first {
                assert_eq!(exports.receipt(&receipt)?["status"], "verified");
            }
            check(&data.lock().unwrap());
            let new = save(&exports, &Uuid::new_v4().to_string())?;
            assert_eq!(new["saved_paths"].as_array().unwrap().len(), expected + 1);
            assert_eq!(
                Store::open(home, home)?.retained("abc").unwrap()["saved_paths"],
                new["saved_paths"]
            );
        }
        Ok(())
    }

    #[test]
    fn clear_keeps_active_and_retains_replays_then_expires() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path(), dir.path())?;
        let first = add(&mut store, "create:one")?;
        let second = add(&mut store, "create:two")?;
        assert!(store.state["keys"]["create:one"]["response"].is_null());
        store.update(&first, json!({"status":"done"}), true)?;
        store.clear()?;
        assert!(
            store.history(None, 20)?["history"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.tasks()[0]["id"], second);
        assert_eq!(store.lookup("create:one").unwrap().1["status"], "done");
        assert_eq!(
            store.saved(&first, json!(["translation.pdf"]), json!(["mono"]))?["revision"],
            3
        );
        let mut next = Store::open(dir.path(), dir.path())?;
        assert_eq!(
            next.lookup("create:one").unwrap().1["saved_paths"][0],
            "translation.pdf"
        );
        assert_eq!(next.state["tasks"][&second]["status"], "failed");
        next.state["keys"]["create:one"]["ts"] = json!(now() - REPLAY_SECONDS);
        assert!(next.lookup("create:one").is_none());
        assert!(next.retained(&first).is_none());
        Ok(())
    }

    #[test]
    fn progress_is_coalesced_and_terminal_events_are_durable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path(), dir.path())?;
        let mut cursor = None;
        let snap = store.replay(&mut cursor).unwrap().0;
        assert!(String::from_utf8_lossy(&snap).contains(r#""last_event_id":0"#));
        let id = add(&mut store, "create:1")?;
        store.update(&id, json!({"status":"running"}), true)?;
        for i in 0..100 {
            store.progress(&id, "running", "翻译正文", f64::from(i))?;
        }
        assert_eq!(store.state["tasks"][&id]["revision"], 102);
        assert!(store.journal.len() < 10);
        let done = store.update(&id, json!({"status":"done","progress":100}), true)?;
        store.progress(&id, "running", "翻译正文", 1.)?;
        assert_eq!(store.state["tasks"][&id], done);
        assert_eq!(store.update(&id, json!({"status":"failed"}), true)?, done);
        let mut events = String::new();
        while let Some((frame, close)) = store.replay(&mut cursor) {
            assert!(!close);
            events.push_str(std::str::from_utf8(&frame)?);
        }
        assert!(events.contains("event: task.final"));
        assert!(!events.contains("private"));
        assert!(!events.contains("internal.pdf"));
        let mut stale = cursor;
        for _ in 0..=EVENT_LIMIT {
            store.emit("test", Value::Null);
        }
        assert!(store.journal.len() <= EVENT_LIMIT);
        let (frame, close) = store.replay(&mut stale).unwrap();
        assert!(close && std::str::from_utf8(&frame)?.contains("event: resync"));
        store.emit("large", json!("x".repeat(EVENT_BYTES)));
        assert!(store.journal_bytes <= EVENT_BYTES);
        Ok(())
    }

    #[test]
    fn cancellation_appears_only_after_a_committed_request_and_before_settlement() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut store = Store::open(home.path(), home.path())?;
        let id = add(&mut store, "create:cancel")?;
        store.update(&id, json!({"status":"running"}), true)?;
        let request = json!({"cancel_requested":true});
        let path = home.path().join("config/desktop-state.json");
        let moved = home.path().join("held.json");
        fs::rename(&path, &moved)?;
        fs::create_dir(&path)?;
        assert!(store.update(&id, request.clone(), true).is_err());
        assert!(store.snapshot()["tasks"][0].get("cancelling").is_none());
        fs::remove_dir(&path)?;
        fs::rename(moved, &path)?;

        let running = Store::public(&store.update(&id, request, true)?);
        assert_eq!(running["cancelling"], true);
        assert!(running.get("cancel_requested").is_none());
        assert_eq!(store.snapshot()["tasks"][0], running);
        let settled = store.update(&id, json!({"status":"cancelled"}), true)?;
        assert!(Store::public(&settled).get("cancelling").is_none());
        assert!(store.snapshot()["tasks"][0].get("cancelling").is_none());
        Ok(())
    }

    #[test]
    fn restart_marks_unfinished_work_failed_without_replaying_paid_calls() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut store = Store::open(home.path(), home.path())?;
        let queued = add(&mut store, "create:new")?;
        let running = add(&mut store, "create:active")?;
        let cancelling = add(&mut store, "create:retiring")?;
        store.update(&running, json!({"status":"running","progress":37}), true)?;
        store.update(
            &cancelling,
            json!({"status":"running","progress":37,"cancel_requested":true}),
            true,
        )?;
        let old_instance = store.instance_id.clone();
        drop(store);
        let store = Store::open(home.path(), home.path())?;
        assert_ne!(store.instance_id, old_instance);
        assert_eq!(store.history(None, 10)?["active"], json!([]));
        for (key, id, rev) in [
            ("create:new", queued, 2),
            ("create:active", running, 3),
            ("create:retiring", cancelling, 3),
        ] {
            let (_, row) = store.lookup(key).unwrap();
            assert_eq!(row["id"], id);
            assert_eq!(row["status"], "failed");
            assert!(Store::public(row).get("cancelling").is_none());
            assert_eq!(row["revision"], rev);
            assert!(row["finished_at"].is_number());
        }
        assert_eq!(Store::open(home.path(), home.path())?.state, store.state);
        Ok(())
    }

    #[test]
    fn rollback_failed_writes_and_recover_save_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path(), dir.path())?;
        let id = add(&mut store, "create:1")?;
        let old = store.state.clone();
        let path = dir.path().join("config/desktop-state.json");
        let moved = dir.path().join("held.json");
        fs::rename(&path, &moved)?;
        fs::create_dir(&path)?;
        assert!(store.update(&id, json!({"status":"done"}), true).is_err());
        assert!(add(&mut store, "create:2").is_err());
        assert_eq!(store.state, old);
        assert_eq!(store.seq, 1);
        fs::remove_dir(&path)?;
        fs::rename(moved, &path)?;
        store.update(
            &id,
            json!({"status":"running","saving":true,"outputs":{"mono":{"path":"ready.pdf"}}}),
            true,
        )?;
        let recovered = Store::open(dir.path(), dir.path())?;
        let row = &recovered.state["tasks"][&id];
        assert_eq!(row["status"], "done");
        assert_eq!(row["saving"], false);
        assert!(row["export_error"].is_string());
        assert_eq!(Store::public(row)["outputs"]["mono"], "ready.pdf");
        fs::write(&path, b"{bad state")?;
        assert!(Store::open(dir.path(), dir.path()).is_err());
        assert_eq!(fs::read(path)?, b"{bad state");
        Ok(())
    }

    #[test]
    fn stable_cursor_skips_hidden_rows_and_keeps_active() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path(), dir.path())?;
        for (id, status) in [
            ("a", "done"),
            ("b", "failed"),
            ("c", "cancelled"),
            ("d", "running"),
            ("z", "done"),
        ] {
            store.state["tasks"][id] =
                json!({"id":id,"status":status,"created_at":123.5,"hidden":id=="z"});
        }
        let first = store.history(None, 2)?;
        assert_eq!(first["history"][0]["id"], "c");
        assert_eq!(first["history"][1]["id"], "b");
        assert_eq!(first["active"][0]["id"], "d");
        let last = store.history(first["next_cursor"].as_str(), 2)?;
        assert_eq!(last["history"][0]["id"], "a");
        assert!(last["next_cursor"].is_null());
        assert_eq!(last["active"], first["active"]);
        assert_eq!(
            store.tasks_with(|row| row["id"].clone()),
            json!(["d", "c", "b", "a"])
        );
        for invalid in ["not-a-cursor", "NaN:bad", "inf:bad", "-inf:bad", "1:"] {
            assert!(store.history(Some(invalid), 2).is_err());
        }
        Ok(())
    }
}
