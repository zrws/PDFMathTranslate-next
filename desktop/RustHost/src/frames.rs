//! The dispatcher and WebView2 run on different threads. Queue complete,
//! immutable snapshots, and compute patches only against the last state sent
//! to the renderer. Coalescing or minimizing can then skip any number of frames.
use crate::tasks::Table;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Arc};

pub(crate) struct Snapshot {
    pub fields: Arc<Value>,
    pub tasks: Table,
}

impl Snapshot {
    pub(crate) fn busy(&self) -> bool {
        self.fields["submitting"] == true || self.tasks.iter().any(|v| v["terminal"] == false)
    }
}

pub(crate) enum Frame {
    State(Snapshot),
    Message(Value),
}

#[derive(Default)]
pub(crate) struct Queue {
    fields: Arc<Value>,
    pending: VecDeque<Frame>,
}

impl Queue {
    /// Only the first item needs to wake the window. Never coalesce across a
    /// reply: callers must observe the matching state before its acknowledgement.
    pub(crate) fn state(&mut self, fields: &Value, tasks: &Table) -> bool {
        let notify = self.pending.is_empty();
        if matches!(self.pending.back(), Some(Frame::State(_))) {
            self.pending.pop_back();
        }
        // Progress normally changes no other fields. Share the languages,
        // glossary page, preferences and file list with the outstanding frame.
        if self.fields.as_ref() != fields {
            self.fields = Arc::new(fields.clone());
        }
        self.pending.push_back(Frame::State(Snapshot {
            fields: self.fields.clone(),
            tasks: tasks.clone(),
        }));
        notify
    }

    pub(crate) fn message(&mut self, value: Value) -> bool {
        let notify = self.pending.is_empty();
        self.pending.push_back(Frame::Message(value));
        notify
    }

    pub(crate) fn take(&mut self) -> VecDeque<Frame> {
        std::mem::take(&mut self.pending)
    }
}

#[derive(Default)]
pub(crate) struct Frames {
    last: Option<Snapshot>,
}

impl Frames {
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }

    pub(crate) fn next(&mut self, state: Snapshot) -> Value {
        let old = self.last.replace(state);
        let current = self.last.as_ref().unwrap();
        let fields = current.fields.as_object().unwrap();
        // Object spread cannot delete a key. Send a full state after a
        // schema change, renderer restart, or unsuccessful WebView2 post.
        let previous = old.as_ref().filter(|old| {
            Arc::ptr_eq(&old.fields, &current.fields)
                || old
                    .fields
                    .as_object()
                    .unwrap()
                    .keys()
                    .all(|key| fields.contains_key(key))
        });
        let mut data = match previous {
            None => current.fields.as_ref().clone(),
            Some(old) if Arc::ptr_eq(&old.fields, &current.fields) => json!({}),
            Some(old) => Value::Object(
                fields
                    .iter()
                    .filter(|(key, value)| old.fields.get(key.as_str()) != Some(*value))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
        };
        let mut frame = json!({"type":if previous.is_some() {"patch"} else {"state"}});
        let tasks = &current.tasks;
        match previous {
            Some(old) if Arc::ptr_eq(&old.tasks, tasks) => {}
            Some(old)
                if old.tasks.len() == tasks.len()
                    && old
                        .tasks
                        .iter()
                        .zip(tasks.iter())
                        .all(|(a, b)| Arc::ptr_eq(a, b) || a["id"] == b["id"]) =>
            {
                let mut changed = vec![];
                for (index, (before, after)) in old.tasks.iter().zip(tasks.iter()).enumerate() {
                    if !Arc::ptr_eq(before, after) {
                        changed.push(Value::Array(vec![json!(index), after.as_ref().clone()]));
                    }
                }
                if !changed.is_empty() {
                    frame["changedTasks"] = Value::Array(changed);
                }
            }
            // A changed index invalidates the browser's previous row map.
            _ => {
                data["tasks"] = Value::Array(tasks.iter().map(|row| row.as_ref().clone()).collect())
            }
        }
        frame["data"] = data;
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(queue: &mut Queue, fields: &Value, tasks: &Table) -> Snapshot {
        assert!(queue.state(fields, tasks));
        let Some(Frame::State(state)) = queue.take().pop_back() else {
            panic!()
        };
        state
    }

    #[test]
    fn coalesced_patches_include_every_row_since_last_delivery() {
        let mut queue = Queue::default();
        let mut frames = Frames::default();
        let mut fields = json!({"selectedTask":"a"});
        let mut tasks = Arc::new(vec![
            Arc::new(json!({"id":"a","progress":0})),
            Arc::new(json!({"id":"b","progress":0})),
        ]);
        frames.next(capture(&mut queue, &fields, &tasks));
        // Three updates reach the worker while the window is in a dialog.
        fields["selectedTask"] = json!("b");
        Arc::make_mut(&mut tasks)[0] = Arc::new(json!({"id":"a","progress":25}));
        assert!(queue.state(&fields, &tasks));
        Arc::make_mut(&mut tasks)[1] = Arc::new(json!({"id":"b","progress":15}));
        assert!(!queue.state(&fields, &tasks));
        assert!(!queue.message(json!({"type":"reply","id":17})));
        Arc::make_mut(&mut tasks)[0] = Arc::new(json!({"id":"a","progress":50}));
        assert!(!queue.state(&fields, &tasks));
        let mut items = queue.take();
        assert_eq!(items.len(), 3);
        let Some(Frame::State(first)) = items.pop_front() else {
            panic!()
        };
        let Some(Frame::Message(reply)) = items.pop_front() else {
            panic!()
        };
        let Some(Frame::State(last)) = items.pop_front() else {
            panic!()
        };
        assert_eq!(
            frames.next(first),
            json!({"type":"patch","data":{"selectedTask":"b"},"changedTasks":[
                [0,{"id":"a","progress":25}], [1,{"id":"b","progress":15}]
            ]})
        );
        assert_eq!(reply["id"], 17);
        assert_eq!(
            frames.next(last),
            json!({"type":"patch","data":{},"changedTasks":[[0,{"id":"a","progress":50}]]})
        );
        assert!(queue.take().is_empty());
    }

    #[test]
    fn suspended_window_keeps_the_latest_complete_snapshot_and_all_replies() {
        let mut queue = Queue::default();
        let mut frames = Frames::default();
        let mut tasks = Arc::new(vec![Arc::new(
            json!({"id":"a","terminal":false,"progress":0}),
        )]);
        let mut fields = json!({"submitting":false,"notice":"","glossaryRows":[1]});
        frames.next(capture(&mut queue, &fields, &tasks));
        // The hidden WebView can discard the previous snapshot. Updates
        // still reach the native close guard and must not retain old rows.
        frames.reset();
        let old = Arc::downgrade(&tasks[0]);
        let mut last = None;
        let mut replies = vec![];
        for index in 1..=100 {
            Arc::make_mut(&mut tasks)[0] =
                Arc::new(json!({"id":"a","terminal":index==100,"progress":index}));
            if index == 50 {
                fields["glossaryRows"] = json!([2]);
            }
            if index == 99 {
                fields["notice"] = json!("saved");
            }
            queue.state(&fields, &tasks);
            if index % 20 == 0 {
                queue.message(json!({"type":"reply","id":index}));
            }
            if index % 10 == 0 {
                for frame in queue.take() {
                    match frame {
                        Frame::State(view) => {
                            assert_eq!(view.busy(), index < 100);
                            last = Some(view);
                        }
                        Frame::Message(reply) => replies.push(reply["id"].as_u64().unwrap()),
                    }
                }
            }
        }
        assert!(old.upgrade().is_none());
        assert_eq!(replies, [20, 40, 60, 80, 100]);
        let restored = frames.next(last.unwrap());
        assert_eq!(restored["type"], "state");
        assert_eq!(restored["data"]["tasks"][0]["progress"], 100);
        assert_eq!(restored["data"]["notice"], "saved");
        assert_eq!(restored["data"]["glossaryRows"], json!([2]));
        fields["submitting"] = json!(true);
        let submit = capture(&mut queue, &fields, &tasks);
        assert!(submit.busy());
        assert_eq!(
            frames.next(submit),
            json!({"type":"patch","data":{"submitting":true}})
        );
    }

    #[test]
    fn progress_uses_shared_rows_and_handles_same_revision_metadata() {
        let mut queue = Queue::default();
        let mut frames = Frames::default();
        let mut data = json!({"glossaryRows":["词表内容".repeat(5000)],"languages":["en","zh-CN"],"selectedTask":"a"});
        let mut tasks = Arc::new(vec![
            Arc::new(json!({"id":"a","revision":1})),
            Arc::new(json!({"id":"b","revision":2})),
        ]);
        let initial = capture(&mut queue, &data, &tasks);
        let shared = initial.fields.clone();
        let first = frames.next(initial);
        assert_eq!(first["type"], "state");
        assert_eq!(first["data"]["tasks"].as_array().unwrap().len(), 2);
        Arc::make_mut(&mut tasks)[1] = Arc::new(json!({"id":"b","revision":2,"stage":"已保存"}));
        let next = capture(&mut queue, &data, &tasks);
        assert!(Arc::ptr_eq(&shared, &next.fields));
        let patch = frames.next(next);
        assert_eq!(
            patch,
            json!({"type":"patch","data":{},"changedTasks":[[1,{"id":"b","revision":2,"stage":"已保存"}]]})
        );
        data["selectedTask"] = json!("b");
        assert_eq!(
            frames.next(capture(&mut queue, &data, &tasks)),
            json!({"type":"patch","data":{"selectedTask":"b"}})
        );
        Arc::make_mut(&mut tasks).swap(0, 1);
        let reordered = frames.next(capture(&mut queue, &data, &tasks));
        assert_eq!(reordered["data"]["tasks"][0]["id"], "b");
        assert!(reordered.get("changedTasks").is_none());
        data.as_object_mut().unwrap().remove("selectedTask");
        assert_eq!(
            frames.next(capture(&mut queue, &data, &tasks))["type"],
            "state"
        );
        frames.reset();
        let restored = frames.next(capture(&mut queue, &data, &tasks));
        assert_eq!(restored["type"], "state");
        assert_eq!(restored["data"]["glossaryRows"], data["glossaryRows"]);
    }
}
