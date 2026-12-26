//! Local call log. Only the columns below cross the process boundary. Never
//! persist an HTTP body, a complete provider event, a URL, or a credential.
use super::{now, text};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const KEEP: i64 = 2_000;

#[derive(Deserialize)]
#[serde(default)]
pub(super) struct Filter {
    task_id: String,
    before: i64,
    limit: usize,
    failures: bool,
    grouped: bool,
    document: String,
}
impl Filter {
    pub(super) fn by_document(&self) -> bool {
        self.grouped && self.task_id.is_empty()
    }
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            task_id: String::new(),
            before: 0,
            limit: 100,
            failures: false,
            grouped: false,
            document: String::new(),
        }
    }
}

fn count(value: &Value) -> Option<i64> {
    value.as_i64().filter(|n| (0..(1 << 53)).contains(n))
}

fn code(value: &str) -> &str {
    match value {
        "" | "timeout" | "network" | "engine" | "invalid_response" | "cancelled" => value,
        s if s
            .strip_prefix("http_")
            .is_some_and(|n| n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit())) =>
        {
            value
        }
        _ => "engine",
    }
}

pub(super) struct Calls {
    path: PathBuf,
    db: Mutex<Option<Connection>>,
}

impl Calls {
    pub(super) fn new(home: &Path) -> Self {
        Self {
            path: home.join("config/model-calls.sqlite3"),
            db: Mutex::new(None),
        }
    }

    fn with_db<T>(&self, operation: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut db = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if db.is_none() {
            let conn = Connection::open(&self.path)?;
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS calls (
                   id INTEGER PRIMARY KEY AUTOINCREMENT, started REAL NOT NULL, kind TEXT NOT NULL,
                   channel TEXT NOT NULL, model TEXT NOT NULL, task_id TEXT NOT NULL, filename TEXT NOT NULL,
                   status TEXT NOT NULL, code TEXT NOT NULL, duration INTEGER NOT NULL,
                   input_tokens INTEGER, output_tokens INTEGER);
                 CREATE INDEX IF NOT EXISTS calls_by_task ON calls (task_id, id);
                 PRAGMA cache_size = -512;",
            )?;
            *db = Some(conn);
        }
        operation(db.as_mut().unwrap())
    }

    pub(super) fn append(
        &self,
        kind: &str,
        channel: &str,
        model: &str,
        event: &Value,
        task: &Value,
    ) {
        let result = self.with_db(|db| {
            let status = match text(&event["status"]) {
                "ok" => "ok",
                "cancelled" => "cancelled",
                _ => "error",
            };
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO calls (started, kind, channel, model, task_id, filename,
                    status, code, duration, input_tokens, output_tokens)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    event["started"].as_f64().unwrap_or_else(now),
                    kind,
                    channel.chars().take(80).collect::<String>(),
                    model.chars().take(256).collect::<String>(),
                    text(&task["id"]),
                    text(&task["filename"]),
                    status,
                    code(text(&event["code"])),
                    count(&event["duration"]).unwrap_or(0),
                    count(&event["input_tokens"]),
                    count(&event["output_tokens"])
                ],
            )?;
            tx.execute(
                "DELETE FROM calls WHERE id <= ?",
                [tx.last_insert_rowid() - KEEP],
            )?;
            tx.commit()?;
            Ok(())
        });
        if result.is_err() {
            let _ = writeln!(io::stderr().lock(), "无法写入本机模型调用记录");
        }
    }

    /// Group the entire bounded log, ordered by most recent call. A file name
    /// alone is never an identity. Deleted tasks form their own groups.
    pub(super) fn query(&self, filter: Filter, ids: &HashMap<String, String>) -> Result<Value> {
        ensure!(
            (1..=200).contains(&filter.limit)
                && filter.before >= 0
                && filter.task_id.len() <= 80
                && filter.document.len() <= 80,
            "调用记录查询范围无效。"
        );
        let grouped = filter.by_document();
        let summary = grouped && filter.document.is_empty();
        self.with_db(|db| {
            let mut stmt = db.prepare(
                "SELECT id, started, kind, channel, model, task_id, filename, status, code, duration, input_tokens, output_tokens
                 FROM calls WHERE (?1 = '' OR task_id = ?1) AND (?2 = 0 OR id < ?2)
                   AND (?3 = 0 OR status = 'error') ORDER BY id DESC LIMIT ?4",
            )?;
            let mut cursor = stmt.query(params![
                filter.task_id, if summary {0} else {filter.before}, filter.failures, KEEP
            ])?;
            let mut groups = Vec::<Value>::new();
            let mut indexes = HashMap::<String, (usize, HashSet<String>)>::new();
            let mut rows = Vec::<Value>::new();
            let mut next = Value::Null;
            while let Some(r) = cursor.next()? {
                let task = r.get::<_, String>(5)?;
                if grouped {
                    let key = if task.is_empty() {
                        "probes"
                    } else {
                        ids.get(&task).filter(|s| !s.is_empty()).unwrap_or(&task)
                    };
                    if summary {
                        let (index, tasks) = indexes.entry(key.into()).or_insert_with(|| (groups.len(), HashSet::new()));
                        if *index == groups.len() {
                            groups.push(json!({
                                "id": key,
                                "filename": if task.is_empty() {"渠道测试与模型探测".into()} else {r.get::<_,String>(6)?},
                                "started": r.get::<_,f64>(1)?, "channel": r.get::<_,String>(3)?,
                                "tasks":0, "count":0, "failures":0,
                            }));
                        }
                        let item = &mut groups[*index];
                        item["count"] = json!(item["count"].as_u64().unwrap()+1);
                        if r.get::<_,String>(7)? == "error" {
                            item["failures"] = json!(item["failures"].as_u64().unwrap()+1);
                        }
                        if !task.is_empty() && tasks.insert(task) {
                            item["tasks"] = json!(tasks.len());
                        }
                        continue;
                    }
                    if key != filter.document {
                        continue;
                    }
                }
                if rows.len() >= filter.limit {
                    next = rows[filter.limit - 1]["id"].clone();
                    break;
                }
                rows.push(json!({
                    "id": r.get::<_,i64>(0)?, "started": r.get::<_,f64>(1)?,
                    "kind": r.get::<_,String>(2)?, "channel": r.get::<_,String>(3)?,
                    "model": r.get::<_,String>(4)?, "task_id": task,
                    "filename": r.get::<_,String>(6)?, "status": r.get::<_,String>(7)?,
                    "code": r.get::<_,String>(8)?, "duration": r.get::<_,i64>(9)?,
                    "input_tokens": r.get::<_,Option<i64>>(10)?, "output_tokens": r.get::<_,Option<i64>>(11)?
                }));
            }
            let mut result = json!({"next":next});
            result["rows"] = Value::Array(rows);
            if summary {
                result["groups"] = Value::Array(groups);
            }
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_group_and_bound() -> Result<()> {
        let calls = Calls {
            path: ":memory:".into(),
            db: Mutex::new(None),
        };
        let ids = HashMap::from([
            ("a".into(), "file1".into()),
            ("b".into(), "file1".into()),
            ("c".into(), "file2".into()),
        ]);
        for id in ["a", "c", "", "b", "a"] {
            calls.append(if id.is_empty() { "test" } else { "translation" }, "渠道", "m",
                &json!({"status": if id == "b" {"error"} else {"ok"}, "code":"private", "key":"sensitive", "input_tokens":0, "duration":9}),
                &json!({"id":id, "filename":"同名.pdf"}));
        }
        let page = |doc: &str, before: i64, failures: bool| {
            calls.query(
                Filter {
                    grouped: true,
                    document: doc.into(),
                    limit: 2,
                    before,
                    failures,
                    ..Default::default()
                },
                &ids,
            )
        };
        let result = page("", 0, false)?;
        let groups = &result["groups"];
        assert_eq!(groups[0]["tasks"], 2);
        assert_eq!(groups[0]["count"], 3);
        assert_eq!(groups[0]["failures"], 1);
        assert_eq!(groups[1]["id"], "probes");
        assert_eq!(groups[2]["id"], "file2");
        let result = page("file1", 0, false)?;
        assert_eq!(result["rows"][0]["input_tokens"], 0);
        assert!(result["rows"][0]["output_tokens"].is_null());
        assert!(!result.to_string().contains("private"));
        assert!(!result.to_string().contains("sensitive"));
        assert_eq!(result["next"], 4);
        assert_eq!(page("file1", 4, false)?["rows"][0]["id"], 1);
        assert_eq!(page("file1", 0, true)?["rows"][0]["id"], 4);
        calls.with_db(|db| {
            db.execute("UPDATE sqlite_sequence SET seq=2003 WHERE name='calls'", [])?;
            Ok(())
        })?;
        calls.append("test", "", "", &json!({"status":"ok"}), &Value::Null);
        let result = calls.query(Filter::default(), &ids)?;
        assert_eq!(result["rows"].as_array().unwrap().len(), 2);
        assert_eq!(result["rows"][1]["id"], 5);
        Ok(())
    }
}
