use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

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
    fn visit_map<A: MapAccess<'de>>(self, mut source: A) -> Result<Value, A::Error> {
        let mut result = Map::new();
        while let Some(name) = source.next_key::<String>()? {
            let value = match self {
                Layer::State => {
                    // A second tasks section could invalidate an earlier
                    // decision to discard a snapshot. Never rewrite such data.
                    if result.contains_key(&name) {
                        return Err(de::Error::custom("duplicate desktop state section"));
                    }
                    if name == "keys"
                        && let Some(tasks) = result.get("tasks")
                    {
                        source.next_value_seed(Layer::Keys(tasks))?
                    } else {
                        source.next_value()?
                    }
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
