//! Task handles never contain prompts, paths or credentials. One consumer
//! owns the document slot until publication finishes.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    slice,
    sync::{Condvar, Mutex},
};

#[derive(Default)]
struct State {
    pending: VecDeque<u64>,
    active: Option<u64>,
    closed: bool,
}
#[derive(Default)]
pub struct Jobs(Mutex<State>, Condvar);

#[unsafe(no_mangle)]
pub extern "C" fn jobs_create_v1() -> *mut Jobs {
    Box::into_raw(Box::new(Jobs::default()))
}

/// # Safety
/// The caller owns a live handle and joins the waiting consumer before freeing it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jobs_op_v1(ptr: *mut Jobs, op: u32, id: u64) -> u64 {
    let Some(q) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    let mut state = q.0.lock().unwrap_or_else(|e| e.into_inner());
    match op {
        1 if id != 0
            && !state.closed
            && state.active != Some(id)
            && !state.pending.contains(&id) =>
        {
            state.pending.push_back(id);
            q.1.notify_one();
        }
        2 => {
            while !state.closed && (state.active.is_some() || state.pending.is_empty()) {
                state = q.1.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            if state.closed {
                return 0;
            }
            state.active = state.pending.pop_front();
            return state.active.unwrap_or(0);
        }
        3 if state.active == Some(id) => {
            state.active = None;
            q.1.notify_one();
        }
        4 => {
            let Some(i) = state.pending.iter().position(|x| *x == id) else {
                return 0;
            };
            state.pending.remove(i);
        }
        5 => {
            state.closed = true;
            state.pending.clear();
            q.1.notify_all();
        }
        _ => return 0,
    }
    1
}
/// # Safety
/// Once only, after shutdown and all calls have returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jobs_free_v1(ptr: *mut Jobs) {
    if !ptr.is_null() {
        drop(unsafe { Box::from_raw(ptr) });
    }
}

// Actions: start, cancel, finish. Results: ignore, run, cancel queued,
// request cancellation, cancelled, failed, save, done.
#[unsafe(no_mangle)]
pub extern "C" fn job_transition_v1(action: u32, state: u32, flags: u32) -> u32 {
    let cancelled = flags & 1 != 0;
    let saving = flags & 2 != 0;
    match (action, state) {
        (1, 1) if !cancelled => 1,
        (2, 1) => 2,
        (2, 2) if !saving => 3,
        (3, 2) if cancelled => 4,
        (3, 2) if flags & 4 == 0 => 5,
        (3, 2) if flags & 8 != 0 => 6,
        (3, 2) => 7,
        _ => 0,
    }
}

// The csv reader accepts unterminated quoted fields and text after a closing
// quote. Match csv.DictReader(strict=True) before accepting automatic terms.
fn complete_fields(data: &[u8]) -> bool {
    enum State {
        Start,
        Plain,
        Quoted,
        Closed,
    }
    use State::*;
    let mut state = Start;
    for &b in data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data) {
        state = match (state, b) {
            (Quoted, b'"') => Closed,
            (Quoted, _) => Quoted,
            (Closed | Start, b'"') => Quoted,
            (_, b',' | b'\n' | b'\r') => Start,
            (Closed, _) => return false,
            _ => Plain,
        };
    }
    !matches!(state, Quoted)
}

pub fn valid(data: &[u8], language: &str) -> bool {
    if data.is_empty()
        || data.len() > 8 * 1024 * 1024
        || data.contains(&0)
        || !complete_fields(data)
    {
        return false;
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(data);
    let Ok(header) = reader.headers() else {
        return false;
    };
    let columns = header.len();
    if !(header.iter().eq(["source", "target"])
        || header.iter().eq(["source", "target", "tgt_lng"]))
    {
        return false;
    }
    let normalize = |s: &str| s.trim().to_lowercase().replace('_', "-");
    let lang = normalize(language);
    let mut found = false;
    for item in reader.records() {
        let Ok(row) = item else { return false };
        if row.len() < 2
            || row.len() > columns
            || row[0].trim().is_empty()
            || row[1].trim().is_empty()
            || row[0].chars().count() >= 100
        {
            return false;
        }
        let target = normalize(row.get(2).unwrap_or(""));
        if !target.is_empty() && target != lang {
            return false;
        }
        found = true;
    }
    found
}
pub fn restore(record: &[u8], key: &str, language: &str) -> Option<String> {
    let mut entry: Value = serde_json::from_slice(record).ok()?;
    if entry.get("key")?.as_str()? != key {
        return None;
    }
    let Value::String(text) = entry.get_mut("csv")?.take() else {
        return None;
    };
    if !valid(text.as_bytes(), language)
        || entry.get("sha256")?.as_str()? != format!("{:x}", Sha256::digest(text.as_bytes()))
    {
        return None;
    }
    Some(text)
}
/// # Safety
/// Input, key and language are readable for the specified lengths, output is
/// disjoint and writable for len bytes. Decoding JSON cannot expand UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn glossary_restore_v1(
    data: *const u8,
    len: usize,
    key: *const u8,
    lang: *const u8,
    n: usize,
    out: *mut u8,
) -> usize {
    if data.is_null()
        || key.is_null()
        || lang.is_null()
        || out.is_null()
        || len > 16 * 1024 * 1024
        || n > 128
    {
        return 0;
    }
    let (record, key, lang) = unsafe {
        (
            slice::from_raw_parts(data, len),
            slice::from_raw_parts(key, 64),
            slice::from_raw_parts(lang, n),
        )
    };
    let (Ok(key), Ok(lang)) = (str::from_utf8(key), str::from_utf8(lang)) else {
        return 0;
    };
    let Some(text) = restore(record, key, lang) else {
        return 0;
    };
    if text.len() > len {
        return 0;
    }
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, text.len()) };
    text.len()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fifo_cancel_and_close() {
        let q = jobs_create_v1();
        unsafe {
            for id in [2, 1, 3] {
                assert_eq!(jobs_op_v1(q, 1, id), 1);
            }
            assert_eq!(jobs_op_v1(q, 1, 2), 0);
            assert_eq!(jobs_op_v1(q, 4, 1), 1);
            assert_eq!(jobs_op_v1(q, 2, 0), 2);
            assert_eq!(jobs_op_v1(q, 3, 3), 0);
            assert_eq!(jobs_op_v1(q, 3, 2), 1);
            assert_eq!(jobs_op_v1(q, 2, 0), 3);
            jobs_op_v1(q, 5, 0);
            assert_eq!(jobs_op_v1(q, 1, 4), 0);
            assert_eq!(jobs_op_v1(q, 2, 0), 0);
            jobs_free_v1(q);
        }
    }
    #[test]
    fn publication_and_cancel() {
        assert_eq!(job_transition_v1(2, 2, 2), 0);
        assert_eq!(job_transition_v1(3, 2, 13), 4);
        assert_eq!(job_transition_v1(3, 2, 12), 6);
        assert_eq!(job_transition_v1(3, 2, 4), 7);
        assert_eq!(job_transition_v1(3, 3, 4), 0);
    }
    #[test]
    fn quoted_terms_match_strict_reader() {
        assert!(valid(b"source,target\nx,\"one\n\"\"two\"\"\"\n", "en"));
        assert!(!valid(b"source,target\nx,\"truncated", "en"));
        assert!(!valid(b"source,target\nx,\"right\"junk", "en"));
        assert!(!valid(b"source,target\nx,\"right\" ", "en"));
        assert!(valid(b"source,target\nx,1\" diameter", "en"));
    }
    #[test]
    fn paper_scope_and_integrity() {
        let s = "\u{feff}source,target,tgt_lng\r\n\"a,b\",术语,zh_CN\r\n";
        let mut entry = serde_json::json!({"csv":s,"key":"key","sha256":format!("{:x}",Sha256::digest(s.as_bytes()))});
        assert_eq!(
            restore(entry.to_string().as_bytes(), "key", "zh-CN").as_deref(),
            Some(s)
        );
        assert!(!valid(s.as_bytes(), "ja"));
        assert!(restore(entry.to_string().as_bytes(), "other", "zh-CN").is_none());
        entry["csv"] = "source,target\nx,y".into();
        assert!(restore(entry.to_string().as_bytes(), "key", "zh-CN").is_none());
    }
}
