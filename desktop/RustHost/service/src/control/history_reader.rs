use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};
use std::{collections::HashMap, fmt};

/// Python serialized tasks first, then each task's original snapshot a second
/// time in its replay key. Discard live duplicates as each record arrives so
/// migration does not briefly allocate every snapshot twice.
pub(super) struct History(pub Value);

impl<'de> Deserialize<'de> for History {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Layer::State.deserialize(input).map(History)
    }
}

enum Layer<'a> {
    State,
    Keys(&'a Value),
    Saves(&'static str, &'a mut HashMap<String, Saved>),
}

/// One copy of the immutable output metadata per saved task. Keep the
/// original location in the JSON tree so older readers can still find it.
struct Saved {
    group: &'static str,
    key: String,
    task: Value,
}

/// Older releases copied the whole task, including accumulated paths,
/// for each file. Only merge an identical row or a strictly extended path
/// history with a matching revision order. Preserve divergent legacy data.
fn merge_paths(kept: &mut Value, other: &mut Value) -> bool {
    if other == kept {
        return true;
    }
    let (Some(a), Some(b)) = (kept.as_object(), other.as_object()) else {
        return false;
    };
    if a.len() != b.len()
        || a.iter().any(|(key, value)| {
            !matches!(key.as_str(), "saved_paths" | "revision") && b.get(key) != Some(value)
        })
    {
        return false;
    }
    let (Some(paths), Some(next), Some(rev), Some(next_rev)) = (
        kept["saved_paths"].as_array(),
        other["saved_paths"].as_array(),
        kept["revision"].as_u64(),
        other["revision"].as_u64(),
    ) else {
        return false;
    };
    if paths.starts_with(next) && rev >= next_rev {
        return true;
    }
    if next.starts_with(paths) && next_rev >= rev {
        *kept = other.take();
        return true;
    }
    false
}

fn save_once(saved: &mut HashMap<String, Saved>, group: &'static str, key: &str, row: &mut Value) {
    let Some(id) = row["task"]["id"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    if [&row["task_id"], &row["identity"]["task_id"]]
        .iter()
        .any(|value| !value.is_null() && *value != id)
    {
        return;
    }
    let id = id.to_owned();
    if let Some(previous) = saved.get_mut(&id) {
        if merge_paths(&mut previous.task, &mut row["task"]) {
            row.as_object_mut().unwrap().remove("task");
            row["task_id"] = Value::String(id);
        }
    } else {
        let task = row.as_object_mut().unwrap().remove("task").unwrap();
        saved.insert(
            id,
            Saved {
                group,
                key: key.to_owned(),
                task,
            },
        );
    }
}

impl<'de> DeserializeSeed<'de> for Layer<'_> {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<Value, D::Error> {
        input.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Layer<'_> {
    type Value = Value;
    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("a desktop state object")
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut source: A) -> Result<Value, A::Error> {
        let mut result = Map::new();
        let mut saved = HashMap::new();
        while let Some(name) = source.next_key::<String>()? {
            let value = match &mut self {
                Layer::State => {
                    // A second tasks section could invalidate an earlier
                    // decision to discard a snapshot. Never rewrite such data.
                    if result.contains_key(&name) {
                        return Err(de::Error::custom("duplicate desktop state section"));
                    }
                    if name == "exports" {
                        source.next_value_seed(Layer::Saves("exports", &mut saved))?
                    } else if name == "receipts" {
                        source.next_value_seed(Layer::Saves("receipts", &mut saved))?
                    } else if name == "keys"
                        && let Some(tasks) = result.get("tasks")
                    {
                        source.next_value_seed(Layer::Keys(tasks))?
                    } else {
                        source.next_value()?
                    }
                }
                Layer::Saves(group, copies) => {
                    if result.contains_key(&name) {
                        return Err(de::Error::custom("duplicate export or receipt key"));
                    }
                    let mut row: Value = source.next_value()?;
                    save_once(copies, group, &name, &mut row);
                    row
                }
                Layer::Keys(tasks) => {
                    let mut row: Value = source.next_value()?;
                    if let Some(id) = row["task_id"].as_str()
                        && tasks.get(id).is_some()
                    {
                        row["response"] = Value::Null;
                    }
                    row
                }
            };
            result.insert(name, value);
        }
        for item in saved.into_values() {
            result.get_mut(item.group).unwrap()[&item.key]["task"] = item.task;
        }
        Ok(Value::Object(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Store, now};
    use anyhow::Result;
    use serde_json::json;
    use std::fs;

    #[test]
    fn compact_recovery_copies_without_losing_versions_or_divergent_rows() -> Result<()> {
        let first = json!({"id":"a","status":"done","outputs":{"mono":{"size_bytes":7}},
            "revision":1,"saved_paths":[]});
        let mut next = first.clone();
        next["revision"] = json!(2);
        next["saved_paths"] = json!(["original.pdf"]);
        let mut divergent = next.clone();
        divergent["saved_paths"] = json!(["other.pdf"]);
        let mut changed = next.clone();
        changed["outputs"]["mono"]["size_bytes"] = json!(13);
        let exports = json!({"one":{"task":first,"fingerprint":"original"},
            "two":{"task":next,"files":{"mono":"original.pdf"}}});
        let receipts = json!({"external":{"task":next, "identity":{"task_id":"a","kind":"mono"}},
            "different":{"task":divergent},"version":{"task":changed},
            "unrelated":{"task":next,"identity":{"task_id":"b"}}});
        for export_first in [false, true] {
            let sections = if export_first {
                format!(r#""exports":{exports},"receipts":{receipts}"#)
            } else {
                format!(r#""receipts":{receipts},"exports":{exports}"#)
            };
            let data = format!(r#"{{{sections}}}"#);
            let state = serde_json::from_str::<History>(&data)?.0;
            assert_eq!(state["exports"]["one"]["fingerprint"], "original");
            assert_eq!(state["exports"]["two"]["files"]["mono"], "original.pdf");
            assert_eq!(state["receipts"]["external"]["identity"]["task_id"], "a");
            assert_eq!(state["receipts"]["version"]["task"], changed);
            assert_eq!(state["receipts"]["unrelated"]["task"], next);
            let roundtrip = serde_json::from_slice::<History>(&serde_json::to_vec(&state)?)?.0;
            let snapshots: Vec<_> = ["exports", "receipts"]
                .into_iter()
                .flat_map(|k| roundtrip[k].as_object().unwrap().values())
                .filter_map(|r| r.get("task"))
                .collect();
            assert!(snapshots.contains(&&divergent));
            assert!(snapshots.contains(&&next));
        }
        // Without a conflict the entire old chain compacts to one copy,
        // even if the receipt group appears before the exports.
        let input = format!(r#"{{"receipts":{{"r":{{"task":{next}}}}},"exports":{exports}}}"#);
        let value = serde_json::from_str::<History>(&input)?.0;
        assert_eq!(value["receipts"]["r"]["task"], next);
        for key in ["one", "two"] {
            assert!(value["exports"][key].get("task").is_none());
            assert_eq!(value["exports"][key]["task_id"], "a");
        }
        assert!(serde_json::from_str::<History>(r#"{"receipts":{"dup":{},"dup":{}}}"#).is_err());
        Ok(())
    }

    #[test]
    fn old_task_first_and_key_first_files_resume_and_replay_identically() -> Result<()> {
        let stamp = now().floor();
        let queued =
            json!({"id":"A","status":"queued","revision":1,"options":{"lang_out":"zh-CN"}});
        let removed = json!({"id":"B","status":"done","revision":3,"saved_paths":["history.pdf"]});
        let tasks = json!({"A":queued});
        let keys = json!({
            "create:active":{"ts":stamp,"task_id":"A","response":queued,"request_hash":"one","extra":17},
            "create:removed":{"ts":stamp,"task_id":"B","response":removed,"request_hash":"two"},
            "create:expired":{"ts":0,"task_id":"C","response":{"id":"C"}},
        });
        let rest = r#""prefs":{},"receipts":{},"exports":{},"extension":{"test":"保留"}"#;
        for tasks_first in [true, false] {
            let sections = if tasks_first {
                format!(r#""tasks":{tasks},"keys":{keys}"#)
            } else {
                format!(r#""keys":{keys},"tasks":{tasks}"#)
            };
            let data = format!("{{{sections},{rest}}}");
            let parsed = serde_json::from_str::<History>(&data)?.0;
            assert_eq!(
                parsed["keys"]["create:active"]["response"].is_null(),
                tasks_first
            );
            assert_eq!(parsed["keys"]["create:removed"]["response"], removed);
            let home = tempfile::tempdir()?;
            let path = home.path().join("config/desktop-state.json");
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, format!("\u{feff}{data}"))?;
            let mut store = Store::open(home.path(), home.path())?;
            assert_eq!(store.state["extension"]["test"], "保留");
            let (key, row) = store.lookup("create:active").unwrap();
            assert!(key["response"].is_null());
            assert_eq!(key["request_hash"], "one");
            assert_eq!(key["extra"], 17);
            assert_eq!(row["status"], "failed");
            assert_eq!(row["revision"], 2);
            assert_eq!(row["options"], queued["options"]);
            assert_eq!(*store.lookup("create:removed").unwrap().1, removed);
            assert!(store.state["keys"].get("create:expired").is_none());
            store.clear()?;
            let restarted = Store::open(home.path(), home.path())?;
            assert_eq!(restarted.state["tasks"], json!({}));
            assert_eq!(restarted.lookup("create:active").unwrap().1["revision"], 2);
            assert_eq!(restarted.retained("B").unwrap(), removed);
        }
        Ok(())
    }

    #[test]
    fn malformed_or_ambiguous_keys_do_not_replace_original_history() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("config/desktop-state.json");
        fs::create_dir_all(path.parent().unwrap())?;
        for bad in [
            r#"{"tasks":{},"keys":{"create:test":{"response":[}},"prefs":{},"exports":{},"receipts":{}}"#,
            r#"{"tasks":{},"keys":[],"prefs":{},"exports":{},"receipts":{}}"#,
            r#"{"keys":[],"tasks":{},"prefs":{},"exports":{},"receipts":{}}"#,
            r#"{"tasks":{},"keys":{},"tasks":{},"prefs":{},"exports":{},"receipts":{}}"#,
        ] {
            fs::write(&path, bad)?;
            assert!(Store::open(home.path(), home.path()).is_err());
            assert_eq!(fs::read_to_string(&path)?, bad);
        }
        Ok(())
    }
}
