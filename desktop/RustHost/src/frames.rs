//! Drop unchanged, large fields at the final WebView2 boundary. Internally
//! the queue still carries complete snapshots, so it can coalesce progress
//! during file dialogs or minimization without losing any intermediate edits.

use super::{rows, text};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Frames {
    last: Option<Stamp>,
}

struct Stamp {
    catalog: u64,
    glossary: u64,
    tasks: Vec<(String, Option<u64>)>,
}

impl Stamp {
    fn new(state: &Value) -> Self {
        Self {
            catalog: state["catalogRevision"].as_u64().unwrap_or(0),
            glossary: state["glossaryRevision"].as_u64().unwrap_or(0),
            tasks: rows(&state["tasks"])
                .iter()
                .map(|t| (text(&t["id"]).to_owned(), t["revision"].as_u64()))
                .collect(),
        }
    }
}

impl Frames {
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }

    pub(crate) fn next(&mut self, mut message: Value) -> Value {
        if message["type"] != "state" {
            return message;
        }
        let stamp = Stamp::new(&message["data"]);
        let previous = self.last.replace(stamp);
        let Some(previous) = previous else {
            return message;
        };
        let stamp = self.last.as_ref().unwrap();
        let state = message["data"].as_object_mut().unwrap();
        if stamp.catalog == previous.catalog {
            for field in [
                "languages",
                "targets",
                "services",
                "channelGuides",
                "themes",
                "tiers",
            ] {
                state.remove(field);
            }
        }
        if stamp.glossary == previous.glossary {
            state.remove("glossaryRows");
        }
        // Revision numbers are monotone per task. Additions, deletions,
        // sorting and server restarts can change indices: send a full table.
        let same_order = stamp.catalog == previous.catalog
            && stamp.tasks.len() == previous.tasks.len()
            && stamp
                .tasks
                .iter()
                .zip(&previous.tasks)
                .all(|(a, b)| a.0 == b.0);
        let mut changed = vec![];
        if same_order && let Some(Value::Array(tasks)) = state.remove("tasks") {
            for (index, task) in tasks.into_iter().enumerate() {
                let revision = stamp.tasks[index].1;
                if revision.is_none() || revision != previous.tasks[index].1 {
                    changed.push((index, task));
                }
            }
        }
        message["type"] = json!("patch");
        if !changed.is_empty() {
            message["changedTasks"] = Value::Array(
                changed
                    .into_iter()
                    .map(|(index, task)| Value::Array(vec![json!(index), task]))
                    .collect(),
            );
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_resend_changed_rows_and_force_full_state_on_reconnect() {
        let initial = json!({"type":"state","data":{
            "catalogRevision":1,"glossaryRevision":2,"languages":["en","zh-CN"],
            "glossaryRows":["词表内容".repeat(5000)],
            "tasks":[{"id":"a","revision":1},{"id":"b","revision":2}]}});
        let mut f = Frames::default();
        assert_eq!(f.next(initial.clone()), initial);
        let mut event = initial.clone();
        event["data"]["tasks"][1]["revision"] = json!(5);
        let patch = f.next(event.clone());
        assert_eq!(patch["changedTasks"], json!([[1,{"id":"b","revision":5}]]));
        assert!(patch.to_string().len() < 200);
        assert_eq!(f.next(json!({"type":"reply"})), json!({"type":"reply"}));
        event["data"]["catalogRevision"] = json!(2);
        event["data"]["glossaryRevision"] = json!(3);
        event["data"]["tasks"].as_array_mut().unwrap().swap(0, 1);
        let update = f.next(event.clone());
        assert_eq!(update["data"], event["data"]);
        assert!(f.next(event.clone())["data"].get("tasks").is_none());
        f.reset();
        assert_eq!(f.next(event.clone()), event);
    }
}
