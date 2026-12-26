use crate::{rows, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Default)]
pub struct Tasks {
    pub entries: Vec<Value>,
    pub cursor: Option<String>,
    pub batch: Vec<String>,
    instance: String,
    watermark: u64,
    selected_shape: Option<(String, Value)>,
}
pub fn terminal(row: &Value) -> bool {
    matches!(text(&row["status"]), "done" | "cancelled" | "failed")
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
    let label = match status {
        "queued" => "等待中",
        "running" => "翻译中",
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
        "stagedFiles":staged, "saveError":text(&task["export_error"]), "saving":task["saving"]==true,
        "requestedDirectory":text(&opts["export_dir"]),
        "peakRssBytes":task["peak_rss_bytes"].as_u64(),"totalSeconds":task["total_seconds"].as_f64(),
        "layoutCacheHits":task["layout_cache_hits"].as_u64(),"skippedScans":task["skipped_scans"].as_u64(),
        "mainTokens":task["token_usage"]["main"]["total"].as_u64(),
        "termTokens":task["token_usage"]["term"]["total"].as_u64(),
        "unplacedLines":task["unplaced_lines"].as_u64().unwrap_or_default(), "glossaryReused":task["glossary_reused"]==true,"glossaryScope":text(&task["glossary_scope"]),
        "stage":text(&task["stage"]),"error":text(&task["error"]),"progress":task["progress"],"terminal":terminal(task),
        "articleKey":format!("{}|{name}",text(&opts["source_directory"])),"articleTitle":title,
        "createdLabel":short_date(&task["created_at"]),"channelName":opts["channel_name"].as_str().unwrap_or("历史配置"),
        "languages":format!("{} → {}",text(&task["lang_in"]),text(&task["lang_out"])),"kinds":outputs,"savedFiles":saved})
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
    pub fn merge(&mut self, new: Value) {
        if let Some(row) = self.entries.iter_mut().find(|v| v["id"] == new["id"]) {
            if new["revision"].as_u64() <= row["revision"].as_u64()
                || terminal(row) && !terminal(&new)
            {
                return;
            }
            *row = new;
        } else {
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
            if instance != self.instance {
                self.entries.clear();
            }
            self.entries
                .retain(|old| by_id(rows(&data["tasks"]), &old["id"]).is_some());
            for row in rows(&data["tasks"]) {
                self.merge(row.clone());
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
    pub fn refresh(&mut self, s: &mut Value) {
        self.entries.sort_by(|a, b| {
            terminal(a).cmp(&terminal(b)).then_with(|| {
                b["created_at"]
                    .as_f64()
                    .partial_cmp(&a["created_at"].as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        let active = self.entries.iter().filter(|v| !terminal(v)).count();
        let batch: Vec<_> = self
            .entries
            .iter()
            .filter(|v| self.batch.iter().any(|id| v["id"] == *id))
            .collect();
        let count = |status: &str| batch.iter().filter(|v| v["status"] == status).count();
        s["batchSummary"] = if batch.is_empty() {
            json!("支持一次选择多份 PDF，文档按队列逐份处理。")
        } else {
            json!(format!(
                "本批 {} 份，完成 {}，进行中 {}，等待 {}，失败或取消 {}",
                batch.len(),
                count("done"),
                count("running"),
                count("queued"),
                count("failed") + count("cancelled")
            ))
        };
        s["summary"] = json!(format!(
            "{active} 项进行中 · {} 项历史",
            self.entries.len() - active
        ));
        s["moreHistory"] = json!(self.cursor.is_some());
        s["tasks"] = Value::Array(self.entries.iter().map(display).collect());
        self.selection(s);
    }
    pub fn selection(&mut self, s: &mut Value) {
        let task = by_id(&self.entries, &s["selectedTask"]);
        if task.is_none() {
            s["selectedTask"] = Value::Null;
        }
        let shape = task.map(|v| (text(&v["id"]).to_owned(), v["outputs"].clone()));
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
            self.selected_shape = shape;
            // Previous exports keep their original paths. A new copy starts at the
            // current saved preference, never the task's historical destination.
            s["exportDirectory"] = s["defaultDirectory"].clone();
            s["exportToSource"] = json!(s["savedToSource"] == true && !src.is_empty());
            s["exportDual"] = s["hasDualOutput"].clone();
            s["exportMono"] = s["hasMonoOutput"].clone();
            s["exportDualClean"] = s["hasDualClean"].clone();
            s["exportMonoClean"] = s["hasMonoClean"].clone();
            s["exportGlossary"] = s["hasGlossaryOutput"].clone();
        }
        s["canExport"] = json!(t["status"] == "done" && !export_kinds(s).is_empty());
        s["canCancel"] = json!(task.is_some() && !terminal(t) && t["saving"] != true);
        s["canRetry"] = json!(matches!(text(&t["status"]), "failed" | "cancelled"));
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
