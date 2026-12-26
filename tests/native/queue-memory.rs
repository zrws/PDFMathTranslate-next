//! Isolated queue allocation experiment built by rust-queue-memory.py.
#![allow(dead_code)]
mod frames;
#[path = "model.rs"]
mod tasks;
use serde_json::{Value, json};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn escape(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}
struct Count;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static HIGH: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);
fn count(n: usize) {
    TOTAL.fetch_add(n, Relaxed);
    CALLS.fetch_add(1, Relaxed);
    let live = LIVE.fetch_add(n, Relaxed) + n;
    HIGH.fetch_max(live, Relaxed);
}
// SAFETY: Forward the allocator contract, layout and pointer unchanged
// to System. The counters themselves do not allocate. A failed realloc
// leaves the original block and its contribution to LIVE in place.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            count(l.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            count(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let p = unsafe { System.realloc(p, l, n) };
        if !p.is_null() {
            LIVE.fetch_sub(l.size(), Relaxed);
            count(n)
        }
        p
    }
}
#[global_allocator]
static HEAP: Count = Count;
// Measure steady-state queue refreshes. Initial loading, the first full
// frame and the final restore are outside the measured update interval.
fn run(batch: usize, visible: bool) {
    let mut tasks = tasks::Tasks::default();
    let mut frame = frames::Frames::default();
    #[cfg(after)]
    let mut queue = frames::Queue::default();
    let mut s = json!({"catalogRevision":8,"glossaryRevision":4,
   "languages":["en","auto","zh-CN"],"files":[],"submitting":false,
   "glossaryRows":(0..25).map(|i|json!({"source":format!("alpha-{i}"),"target":"词条".repeat(32)})).collect::<Vec<_>>(),
   "selectedTask":"id0","defaultDirectory":"D:\\Downloads","savedToSource":false});
    let mut entries = vec![];
    for i in 0..batch + 50 {
        let id = format!("id{i}");
        let name = format!("测试论文{i}.pdf");
        let mut row = json!({"id":id,"revision":1,"filename":name,"created_at":batch as f64-i as f64+500.0,
    "status": if i==0{"running"}else if i>=batch{"done"}else{"queued"},
    "stage":"准备排版","lang_in":"en","lang_out":"zh-CN","file_sha256":"f".repeat(64),
    "options":{"channel_name":"本地服务","source_directory":"D:\\Papers","export_dir":"D:\\Downloads"},
    "progress":0,"outputs":{},"saved_paths":[]});
        if i >= batch {
            row["saved_paths"] = json!([
                format!("D:\\Downloads\\{name}"),
                format!("D:\\Downloads\\dual-{name}")
            ]);
            row["outputs"] = json!({"mono":format!("D:\\staging\\{id}\\{name}"),"dual":format!("D:\\staging\\{id}\\dual-{name}")});
        }
        entries.push(row);
    }
    tasks.batch.extend((0..batch).map(|i| format!("id{i}")));
    let initial =
        json!({"type":"snapshot","event_id":1,"instance_id":"A","data":{"tasks":entries}});
    tasks.apply(&initial);
    let mut event = json!({"type":"task.updated","event_id":2,"instance_id":"A","data":entries[0]});
    drop(entries);
    drop(initial);
    tasks.refresh(&mut s);
    #[cfg(before)]
    let first = json!({"type":"state","data":s});
    #[cfg(after)]
    let first = {
        queue.state(&s, &tasks.table);
        let frames::Frame::State(v) = queue.take().pop_front().unwrap() else {
            panic!()
        };
        v
    };
    assert_eq!(
        frame.next(first)["data"]["tasks"].as_array().unwrap().len(),
        batch + 50
    );
    #[cfg(after)]
    if !visible {
        frame.reset();
    }
    let mut hidden = None;
    let mut wire = 0;
    let start = LIVE.load(Relaxed);
    HIGH.store(start, Relaxed);
    TOTAL.store(0, Relaxed);
    CALLS.store(0, Relaxed);
    for i in 1..=40 {
        event["data"]["revision"] = json!(i + 1);
        event["event_id"] = json!(i + 1);
        event["data"]["stage"] = json!(format!("翻译第 {i} 页"));
        event["data"]["progress"] = json!(i);
        assert!(tasks.apply(&event));
        tasks.refresh(&mut s);
        tasks.selection(&mut s);
        #[cfg(before)]
        let snapshot = json!({"type":"state","data":s});
        #[cfg(after)]
        let snapshot = {
            queue.state(&s, &tasks.table);
            let frames::Frame::State(v) = queue.take().pop_front().unwrap() else {
                panic!()
            };
            v
        };
        if visible {
            let patch = frame.next(snapshot);
            assert_eq!(patch["changedTasks"].as_array().unwrap().len(), 1);
            assert_eq!(patch["changedTasks"][0][1]["progress"], i);
            wire += serde_json::to_vec(&patch).unwrap().len();
        } else {
            hidden = Some(snapshot)
        }
    }
    let (alloc, bytes, high, end) = (
        CALLS.load(Relaxed),
        TOTAL.load(Relaxed),
        HIGH.load(Relaxed),
        LIVE.load(Relaxed),
    );
    if let Some(last) = hidden {
        let view = frame.next(last);
        #[cfg(after)]
        assert_eq!(view["data"]["tasks"][0]["progress"], 40);
        #[cfg(before)]
        assert_eq!(view["changedTasks"][0][1]["progress"], 40);
    }
    println!(
        "{}",
        json!({"active":batch,"completed":50,"updates":40,"visible":visible,
  "allocation_calls":alloc,"requested_bytes":bytes,"heap_before":start,"heap_after":end,"heap_peak":high,
  "heap_extra_peak":high-start,"wire_bytes":wire})
    );
}
fn main() {
    for n in [50, 500] {
        for visible in [false, true] {
            run(n, visible);
        }
    }
}
