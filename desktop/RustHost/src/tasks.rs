use crate::{rows, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

/// Rows are immutable once shown. All pending frames can share them until
/// that specific task changes, including while the window is minimized.
pub(crate) type Table = Arc<Vec<Arc<Value>>>;

#[derive(Default)]
pub struct Tasks {
    pub entries: Vec<Value>,
    pub cursor: Option<String>,
    pub batch: HashSet<String>,
    pub table: Table,
    changed: HashSet<String>,
    reorder: bool,
    instance: String,
    watermark: u64,
    selected_shape: Option<(String, Value)>,
}
pub fn terminal(row: &Value) -> bool {
    matches!(text(&row["status"]), "done" | "cancelled" | "failed")
}
pub(crate) fn cancelling(row: &Value) -> bool {
    row["status"] == "running" && row["cancelling"] == true && row["saving"] != true
}
pub(crate) fn can_cancel(row: &Value) -> bool {
    matches!(text(&row["status"]), "queued" | "running")
        && !cancelling(row)
        && row["saving"] != true
}
pub fn by_id<'a>(entries: &'a [Value], id: &Value) -> Option<&'a Value> {
    entries.iter().find(|item| item["id"] == *id)
}
fn filename(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
}
fn short_date(v: &Value) -> String {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    let stamp = ((v.as_f64().unwrap_or_default() + 11644473600.) * 1e7) as u64;
    let file = FILETIME {
        dwLowDateTime: stamp as u32,
        dwHighDateTime: (stamp >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
        {
            return String::new();
        }
    }
    format!(
        "{:02}-{:02} {:02}:{:02}",
        local.wMonth, local.wDay, local.wHour, local.wMinute
    )
}
fn display(task: &Value) -> Value {
    let name = text(&task["filename"]);
    let title = Path::new(name)
        .file_stem()
        .and_then(|x| x.to_str())
        .unwrap_or(name);
    let opts = &task["options"];
    let status = text(&task["status"]);
    let unsaved = rows(&task["unsaved_kinds"]);
    let cancelling = cancelling(task);
    let stage = if cancelling {
        "正在取消并回收工作进程…"
    } else {
        text(&task["stage"])
    };
    let label = match status {
        "queued" => "等待中",
        "running" if cancelling => "正在取消",
        "running" if task["saving"] == true => "保存中",
        "running" => "翻译中",
        "done" if !unsaved.is_empty() && !rows(&task["saved_paths"]).is_empty() => "部分保存",
        "done" if !text(&task["export_error"]).is_empty() => "保存未完成",
        "done" if !rows(&task["saved_paths"]).is_empty() => "已保存",
        "done" => "待保存",
        "cancelled" => "已取消",
        "failed" => "失败",
        _ => status,
    };
    let outputs = task["outputs"]
        .as_object()
        .map(|x| x.keys().collect::<Vec<_>>())
        .unwrap_or_default();
    let saved: Vec<_> = rows(&task["saved_paths"])
        .iter()
        .filter_map(Value::as_str)
        .map(|s| {
            let format = if s.to_lowercase().ends_with(".pdf") {
                "PDF 文档"
            } else {
                "术语文件"
            };
            json!({"filename":filename(s),"fullPath":s,"format":format})
        })
        .collect();
    let staged: Vec<_> = [
        "dual",
        "mono",
        "dual_no_watermark",
        "mono_no_watermark",
        "glossary",
    ]
    .iter()
    .filter_map(|kind| {
        let path = task["outputs"][*kind].as_str()?;
        Some(json!({"kind":kind,"fullPath":path,"filename":filename(path)}))
    })
    .collect();
    json!({"id":task["id"],"revision":task["revision"],"filename":name,"status":status,"phase":text(&task["phase"]),"statusLabel":label,
        "parentTaskId":task["parent_task_id"],"unsavedKinds":unsaved,
        "legacyWeb":legacy_web(task), "hasSource":text(&task["file_sha256"]).len()==64,
        "stagedFiles":staged, "saveError":text(&task["export_error"]), "saving":task["saving"]==true,
        "requestedDirectory":text(&opts["export_dir"]),
        "peakRssBytes":task["peak_rss_bytes"].as_u64(),"totalSeconds":task["total_seconds"].as_f64(),
        "layoutCacheHits":task["layout_cache_hits"].as_u64(),"skippedScans":task["skipped_scans"].as_u64(),
        "extractionComplete":task["extraction_complete"].as_bool(),
        "mainTokens":task["token_usage"]["main"]["total"].as_u64(),
        "termTokens":task["token_usage"]["term"]["total"].as_u64(),
        "unplacedLines":task["unplaced_lines"].as_u64().unwrap_or_default(), "glossaryReused":task["glossary_reused"]==true,"glossaryScope":text(&task["glossary_scope"]),
        "stage":stage,"cancelling":cancelling,"error":text(&task["error"]),"progress":task["progress"],"terminal":terminal(task),
        "articleKey":format!("{}|{name}",text(&opts["source_directory"])),"articleTitle":title,
        "createdLabel":short_date(&task["created_at"]),"channelName":opts["channel_name"].as_str().unwrap_or("历史配置"),
        "languages":format!("{} → {}",text(&task["lang_in"]),text(&task["lang_out"])),"kinds":outputs,"savedFiles":saved})
}

pub fn legacy_web(task: &Value) -> bool {
    task["legacy_web"] == true || task["stage"] == "已迁移的历史"
}

pub fn export_kinds(state: &Value) -> Vec<&'static str> {
    [
        ("dual", "exportDual", "hasDualOutput"),
        ("mono", "exportMono", "hasMonoOutput"),
        ("dual_no_watermark", "exportDualClean", "hasDualClean"),
        ("mono_no_watermark", "exportMonoClean", "hasMonoClean"),
        ("glossary", "exportGlossary", "hasGlossaryOutput"),
    ]
    .into_iter()
    .filter_map(|(kind, key, has)| (state[key] == true && state[has] == true).then_some(kind))
    .collect()
}

impl Tasks {
    pub fn active(&self) -> bool {
        self.entries.iter().any(|v| !terminal(v))
    }
    fn accepts(current: &Value, next: &Value) -> bool {
        if terminal(current) && !terminal(next) {
            return false;
        }
        match next["revision"].as_u64().cmp(&current["revision"].as_u64()) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            // Legacy rows can lack a revision. A fresh event may also carry
            // corrected metadata without advancing the task revision.
            std::cmp::Ordering::Equal => current != next,
        }
    }

    pub fn merge(&mut self, new: Value) {
        // A pending export or translation receipt may outlive the row.
        if new["history_cleared"] == true {
            return;
        }
        let id = text(&new["id"]);
        if let Some(row) = self.entries.iter_mut().find(|v| v["id"] == id) {
            if !Self::accepts(row, &new) {
                return;
            }
            self.reorder |=
                terminal(row) != terminal(&new) || row["created_at"] != new["created_at"];
            self.changed.insert(id.to_owned());
            *row = new;
        } else {
            self.reorder = true;
            self.changed.insert(id.to_owned());
            self.entries.push(new);
        }
    }
    pub fn apply(&mut self, event: &Value) -> bool {
        let instance = text(&event["instance_id"]);
        let seq = event["event_id"].as_u64().unwrap_or_default();
        let data = &event["data"];
        let kind = text(&event["type"]);
        if kind == "snapshot" {
            if instance == self.instance && seq < self.watermark {
                return false;
            }
            // A snapshot replaces membership. Keep newer HTTP responses
            // already received from the same instance, in one linear pass.
            let mut previous = HashMap::new();
            if instance == self.instance {
                previous.reserve(self.entries.len());
                for old in self.entries.drain(..) {
                    previous.insert(text(&old["id"]).to_owned(), old);
                }
            } else {
                self.entries.clear();
            }
            self.reorder = true;
            for row in rows(&data["tasks"]) {
                let id = text(&row["id"]);
                if let Some(old) = previous.remove(id)
                    && !Self::accepts(&old, row)
                {
                    self.entries.push(old);
                } else {
                    self.changed.insert(id.to_owned());
                    self.entries.push(row.clone());
                }
            }
            self.cursor = data["next_cursor"].as_str().map(String::from);
            self.instance = instance.to_string();
        } else {
            if instance != self.instance || seq <= self.watermark {
                return false;
            }
            if kind.starts_with("task.") {
                self.merge(data.clone());
            }
        }
        self.watermark = seq;
        true
    }

    fn refresh_table(&mut self) {
        if self.reorder || self.table.len() != self.entries.len() {
            self.entries.sort_by(|a, b| {
                terminal(a).cmp(&terminal(b)).then_with(|| {
                    b["created_at"]
                        .as_f64()
                        .partial_cmp(&a["created_at"].as_f64())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            });
            // A completion can move many other rows. Reuse their displays
            // by identity even if their indices changed.
            let previous: HashMap<_, _> = self.table.iter().map(|v| (text(&v["id"]), v)).collect();
            let table = self
                .entries
                .iter()
                .map(|task| {
                    let id = text(&task["id"]);
                    if !self.changed.contains(id)
                        && let Some(row) = previous.get(id)
                    {
                        Arc::clone(row)
                    } else {
                        Arc::new(display(task))
                    }
                })
                .collect();
            self.table = Arc::new(table);
            self.reorder = false;
        } else if !self.changed.is_empty() {
            // The common case is one progress row. Copy at most the vector
            // of references, never all of the task strings and file lists.
            let table = Arc::make_mut(&mut self.table);
            for (task, row) in self.entries.iter().zip(table) {
                if self.changed.contains(text(&task["id"])) {
                    *row = Arc::new(display(task));
                }
            }
        }
        self.changed.clear();
    }

    pub fn sync_view(&mut self, s: &mut Value) {
        // A field edit can publish before the next coalesced SSE flush.
        // Never pair new selection flags with an older row or batch count.
        if self.reorder || !self.changed.is_empty() {
            self.refresh(s);
        } else {
            self.selection(s);
        }
    }

    pub fn refresh(&mut self, s: &mut Value) {
        self.refresh_table();
        let (mut active, mut batch, mut done, mut running, mut queued, mut failed) =
            (0, 0, 0, 0, 0, 0);
        for row in &self.entries {
            if !terminal(row) {
                active += 1;
            }
            if self.batch.contains(text(&row["id"])) {
                batch += 1;
                match text(&row["status"]) {
                    "done" => done += 1,
                    "running" => running += 1,
                    "queued" => queued += 1,
                    "failed" | "cancelled" => failed += 1,
                    _ => {}
                }
            }
        }
        s["batchSummary"] = if batch == 0 {
            json!("支持一次选择多份 PDF，文档按队列逐份处理。")
        } else {
            json!(format!(
                "本批 {batch} 份，完成 {done}，进行中 {running}，等待 {queued}，失败或取消 {failed}"
            ))
        };
        s["summary"] = json!(format!(
            "{active} 项进行中 · {} 项历史",
            self.entries.len() - active
        ));
        s["moreHistory"] = json!(self.cursor.is_some());
        self.selection(s);
    }
    pub fn selection(&mut self, s: &mut Value) {
        let task = by_id(&self.entries, &s["selectedTask"]);
        if task.is_none() {
            s["selectedTask"] = Value::Null;
        }
        let shape = task.map(|v| {
            (
                text(&v["id"]).to_owned(),
                json!([v["outputs"], v["unsaved_kinds"]]),
            )
        });
        let t = task.unwrap_or(&Value::Null);
        let options = &t["options"];
        let src = text(&options["source_directory"]);
        s["hasSourceDirectory"] = json!(!src.is_empty());
        s["hasDualOutput"] = json!(t["outputs"]["dual"].is_string());
        s["hasMonoOutput"] = json!(t["outputs"]["mono"].is_string());
        s["hasDualClean"] = json!(t["outputs"]["dual_no_watermark"].is_string());
        s["hasMonoClean"] = json!(t["outputs"]["mono_no_watermark"].is_string());
        s["hasGlossaryOutput"] = json!(t["outputs"]["glossary"].is_string());
        if self.selected_shape != shape {
            // Preserve the chosen destination while saving a task in parts.
            if self.selected_shape.as_ref().map(|v| &v.0) != shape.as_ref().map(|v| &v.0) {
                s["exportDirectory"] = s["defaultDirectory"].clone();
                s["exportToSource"] = json!(s["savedToSource"] == true && !src.is_empty());
            }
            self.selected_shape = shape;
            let pending = rows(&t["unsaved_kinds"]);
            let select = |kind: &str| {
                json!(
                    t["outputs"][kind].is_string()
                        && (pending.is_empty() || pending.iter().any(|v| v == kind))
                )
            };
            s["exportDual"] = select("dual");
            s["exportMono"] = select("mono");
            s["exportDualClean"] = select("dual_no_watermark");
            s["exportMonoClean"] = select("mono_no_watermark");
            s["exportGlossary"] = select("glossary");
        }
        s["canExport"] = json!(t["status"] == "done" && !export_kinds(s).is_empty());
        s["canCancel"] = json!(can_cancel(t));
        s["canRetry"] =
            json!(!legacy_web(t) && matches!(text(&t["status"]), "failed" | "cancelled"));
        s["exportDestination"] = if s["exportToSource"] == true {
            json!(src)
        } else {
            s["exportDirectory"].clone()
        };
    }
    pub fn preview_url(&self, state: &Value, data: &Value) -> Result<String> {
        let page = data["page"].as_u64().unwrap_or(1).clamp(1, 200000);
        let output = data["output"] == true;
        let id = text(&data["identity"]);
        ensure!(
            !id.is_empty() && id.encode_utf16().count() <= 400,
            "预览标识无效"
        );
        let code = crate::escape(id);
        if state["selectedFile"].is_string() {
            ensure!(
                !output
                    && state["selectedFile"] == id
                    && by_id(rows(&state["files"]), &data["identity"]).is_some(),
                "预览目标已变更。"
            );
            return Ok(format!("api/files/{code}/preview?page={page}&width=1200"));
        }
        let task = by_id(&self.entries, &state["selectedTask"]);
        ensure!(state["selectedTask"] == id && task.is_some(), "任务已变更");
        if output {
            let task = task.unwrap();
            ensure!(task["status"] == "done", "请等待翻译完成");
            let kind = if task["outputs"]["dual"].is_string() {
                "dual"
            } else {
                "mono"
            };
            Ok(format!(
                "api/tasks/{code}/preview?kind={kind}&page={page}&width=1200"
            ))
        } else {
            Ok(format!(
                "api/tasks/{code}/source-preview?page={page}&width=1200"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancel_acknowledgement_does_not_hide_a_fast_terminal_event_or_saving() {
        let mut tasks = Tasks::default();
        let mut state = json!({"selectedTask":"job"});
        let running = json!({"id":"job","status":"running","progress":64,"revision":1});
        tasks.merge(running);
        tasks.sync_view(&mut state);
        assert_eq!(state["canCancel"], true);
        let pending = json!({"id":"job","status":"running","progress":64,
            "cancelling":true,"stage":"翻译第 3 页","revision":2});
        tasks.merge(pending.clone());
        tasks.sync_view(&mut state);
        assert_eq!(state["canCancel"], false);
        assert_eq!(tasks.table[0]["statusLabel"], "正在取消");
        assert_eq!(tasks.table[0]["stage"], "正在取消并回收工作进程…");
        assert_eq!(tasks.table[0]["progress"], 64);
        assert!(tasks.active());
        tasks.merge(json!({"id":"job","status":"cancelled","revision":3}));
        tasks.merge(pending);
        tasks.sync_view(&mut state);
        assert_eq!(tasks.table[0]["statusLabel"], "已取消");
        assert_eq!(tasks.table[0]["cancelling"], false);
        assert_eq!(state["canRetry"], true);
        assert!(!tasks.active());

        state["selectedTask"] = json!("next");
        tasks.merge(json!({"id":"next","status":"running","saving":true,"progress":99}));
        tasks.sync_view(&mut state);
        assert_eq!(tasks.table[0]["statusLabel"], "保存中");
        assert_eq!(state["canCancel"], false);
    }

    #[test]
    fn glossary_only_save_leaves_pdf_selected_at_the_chosen_destination() {
        let mut tasks = Tasks::default();
        let mut state = json!({"selectedTask":"paper","defaultDirectory":"default"});
        let mut task = json!({"id":"paper","revision":1,"status":"done",
            "outputs":{"mono":"out.pdf","glossary":"terms.csv"},
            "unsaved_kinds":["mono","glossary"],"saved_paths":[]});
        tasks.merge(task.clone());
        tasks.refresh(&mut state);
        assert_eq!(export_kinds(&state), vec!["mono", "glossary"]);
        state["exportDirectory"] = json!("chosen");
        task["saved_paths"] = json!(["chosen/terms.csv"]);
        task["unsaved_kinds"] = json!(["mono"]);
        task["revision"] = json!(2);
        tasks.merge(task);
        tasks.refresh(&mut state);
        assert_eq!(tasks.table[0]["statusLabel"], "部分保存");
        assert_eq!(tasks.table[0]["unsavedKinds"], json!(["mono"]));
        assert_eq!(export_kinds(&state), vec!["mono"]);
        assert_eq!(state["exportDirectory"], "chosen");
    }

    #[test]
    fn receipt_does_not_reinsert_cleared_jobs() {
        let mut tasks = Tasks::default();
        tasks.merge(json!({"id":"old","status":"done","history_cleared":true}));
        assert!(tasks.entries.is_empty());
        tasks.merge(json!({"id":"current","status":"running"}));
        assert_eq!(tasks.entries.len(), 1);
    }

    #[test]
    fn batch_progress_only_rebuilds_changed_displays_even_after_sorting() {
        let mut tasks = Tasks::default();
        let mut state = json!({"selectedTask":"task50","defaultDirectory":"folder"});
        for i in 0..500 {
            let id = format!("task{i}");
            tasks.batch.insert(id.clone());
            tasks.merge(
                json!({"id":id,"revision":1,"created_at":500-i,"filename":"example.pdf",
                "status":if i==50 {"running"}else{"queued"},"outputs":{},"progress":0}),
            );
        }
        tasks.refresh(&mut state);
        let old = tasks.table.clone();
        assert_eq!(
            state["batchSummary"],
            "本批 500 份，完成 0，进行中 1，等待 499，失败或取消 0"
        );
        let mut progress = tasks.entries[50].clone();
        progress["progress"] = json!(62);
        progress["revision"] = json!(2);
        tasks.merge(progress.clone());
        tasks.refresh(&mut state);
        assert_eq!(tasks.table[50]["progress"], 62);
        assert_eq!(old[50]["progress"], 0);
        assert_eq!(
            old.iter()
                .zip(tasks.table.iter())
                .filter(|(a, b)| Arc::ptr_eq(a, b))
                .count(),
            499
        );
        let current = tasks.table.clone();
        tasks.merge(progress.clone());
        tasks.refresh(&mut state);
        assert!(Arc::ptr_eq(&current, &tasks.table));
        progress["status"] = json!("done");
        progress["revision"] = json!(3);
        progress["outputs"]["dual"] = json!("result.pdf");
        tasks.merge(progress);
        tasks.refresh(&mut state);
        assert_eq!(tasks.table.last().unwrap()["id"], "task50");
        assert!(Arc::ptr_eq(&old[51], &tasks.table[50]));
        assert_eq!(
            state["batchSummary"],
            "本批 500 份，完成 1，进行中 0，等待 499，失败或取消 0"
        );
        assert_eq!(state["canExport"], true);
        assert_eq!(state["canCancel"], false);
    }

    #[test]
    fn resync_keeps_newer_replies_and_refreshes_equal_revision_content() {
        let mut tasks = Tasks::default();
        let mut state = json!({"selectedTask":"b"});
        let a = json!({"id":"a","status":"done","revision":12,"saved_paths":["A.pdf"]});
        let b = json!({"id":"b","status":"failed"});
        let snapshot = |instance: &str, seq: u64, rows: Value| {
            json!({"type":"snapshot",
            "instance_id":instance,"event_id":seq,"data":{"tasks":rows}})
        };
        assert!(tasks.apply(&snapshot("first", 2, json!([a, b]))));
        tasks.refresh(&mut state);
        let mut saved = a.clone();
        saved["revision"] = json!(13);
        saved["saved_paths"] = json!(["A.pdf", "B.pdf"]);
        tasks.merge(saved.clone());
        // A delayed snapshot lacks the export that the HTTP call just returned.
        assert!(tasks.apply(&snapshot("first", 3, json!([a]))));
        tasks.refresh(&mut state);
        assert_eq!(tasks.table.len(), 1);
        assert_eq!(tasks.table[0]["savedFiles"].as_array().unwrap().len(), 2);
        assert!(state["selectedTask"].is_null());
        saved["export_error"] = json!("missing");
        assert!(tasks.apply(&snapshot("first", 4, json!([saved]))));
        tasks.refresh(&mut state);
        assert_eq!(tasks.table[0]["saveError"], "missing");
        // Fresh service instances can reuse IDs and revisions.
        saved["status"] = json!("running");
        assert!(tasks.apply(&snapshot("other", 0, json!([saved, b]))));
        tasks.refresh(&mut state);
        assert_eq!(tasks.table[0]["status"], "running");
        let mut legacy = b;
        legacy["error"] = json!("legacy update");
        tasks.merge(legacy);
        tasks.refresh(&mut state);
        assert_eq!(tasks.table[1]["error"], "legacy update");
    }

    #[test]
    fn stale_events_do_not_revive_finished_tasks() {
        let mut tasks = Tasks::default();
        assert!(tasks.apply(&json!({"type":"snapshot","instance_id":"A","event_id":8,"data":{"tasks":[{"id":"a","status":"done","revision":3}]}})));
        tasks.merge(json!({"id":"a","status":"running","revision":4}));
        assert!(!tasks.active());
        assert!(!tasks.apply(&json!({"type":"snapshot","instance_id":"A","event_id":7})));
        assert!(!tasks.apply(&json!({"type":"task.progress","instance_id":"B","event_id":99})));
        assert_eq!(tasks.entries.len(), 1);
    }
    #[test]
    fn migrated_web_sources_can_be_loaded_but_not_retried_as_snapshots() {
        let mut tasks = Tasks::default();
        tasks.entries.push(json!({
            "id":"old","legacy_web":true,"file_sha256":"a".repeat(64),
            "status":"failed","options":{},"filename":"paper.pdf","outputs":{}
        }));
        let mut state = json!({"selectedTask":"old"});
        tasks.refresh(&mut state);
        assert_eq!(state["canRetry"], false);
        assert_eq!(tasks.table[0]["legacyWeb"], true);
        assert_eq!(tasks.table[0]["hasSource"], true);
    }
    #[test]
    fn preview_is_bound_to_selected_pdf() {
        let id = format!("12345678__{}.pdf", "长".repeat(176));
        let state = json!({"selectedFile":id,"files":[{"id":id}]});
        let tasks = Tasks::default();
        assert!(
            tasks
                .preview_url(&state, &json!({"identity":id,"page":7}))
                .unwrap()
                .contains("page=7")
        );
        assert!(
            tasks
                .preview_url(&state, &json!({"identity":"another"}))
                .is_err()
        );
    }
}
