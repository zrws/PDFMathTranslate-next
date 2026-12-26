//! Keep long requests alive independently of visible UI updates. Only
//! explicitly enabled diagnostics may retain intermediate translated pages.
use super::{Emit, Public, peak_rss};
use crate::{cli, files};
use anyhow::{Context, Result};
use brayer::pdf::Document;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Use the same filter for CLI, desktop and browser clients, so the pipe
/// never queues a burst of redundant full-page progress updates.
pub(super) fn with_progress<T>(
    output: Emit,
    interval: f64,
    period: Duration,
    run: impl FnOnce(Emit) -> T,
) -> T {
    let start = Instant::now();
    let last = Arc::new(AtomicU64::new(0));
    let sent = Arc::clone(&last);
    let publish = Arc::clone(&output);
    let progress = Mutex::new(cli::Progress::default());
    let send: Emit = Arc::new(move |event| {
        let now = Instant::now();
        if event["type"] == "progress_update"
            && !progress.lock().unwrap().visible(&event, now, interval)
        {
            return;
        }
        sent.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        publish(event);
    });
    let (stop, tick) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = tick.recv_timeout(period) {
                let idle = start
                    .elapsed()
                    .saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)));
                if idle >= period {
                    output(json!({"type":"heartbeat"}));
                }
            }
        });
        let result = run(send);
        drop(stop);
        result
    })
}

pub(super) struct Trace {
    pub folder: PathBuf,
    file: Mutex<File>,
    start: Instant,
}

impl Trace {
    pub fn create(home: &Path) -> Result<Self> {
        let parent = files::owned(home, &home.join(".cache/babeldoc/working"))?;
        fs::create_dir_all(&parent)?;
        let folder = tempfile::Builder::new()
            .prefix("rust-")
            .tempdir_in(parent)?;
        let file = File::create_new(folder.path().join("progress.jsonl"))?;
        Ok(Self {
            folder: folder.keep(),
            file: Mutex::new(file),
            start: Instant::now(),
        })
    }
    pub fn record(&self, event: &Value) {
        // Never log raw responses, prompt text, URLs, file paths, options,
        // or provider credentials, not even on a failed request.
        let Some(kind @ ("progress_start" | "progress_update" | "progress_end")) =
            event["type"].as_str()
        else {
            return;
        };
        let mut line = json!({
            "type":kind, "elapsed_ms":self.start.elapsed().as_millis() as u64,
            "peak_rss_bytes":peak_rss(),
        });
        if let Some(
            stage @ ("Parse PDF" | "Extract Terms" | "Page Layout" | "Scanned OCR" | "Typeset"
            | "Translate" | "Save PDF"),
        ) = event["stage"].as_str()
        {
            line["stage"] = json!(stage);
        }
        for key in [
            "part_index",
            "total_parts",
            "stage_current",
            "stage_total",
            "stage_progress",
            "overall_progress",
        ] {
            if event[key].is_number() {
                line[key] = event[key].clone();
            }
        }
        let _ = writeln!(self.file.lock().unwrap(), "{line}");
    }

    pub fn group(&self, index: usize, document: &Document) -> Result<()> {
        document
            .save_compact(self.folder.join(format!("part-{:05}.pdf", index + 1)))
            .context(Public("无法保存调试文件，请检查数据目录权限和剩余空间。"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_traces_only_keep_numeric_diagnostics_and_known_stages() -> Result<()> {
        let home = tempfile::tempdir()?;
        let trace = Trace::create(home.path())?;
        trace.record(&json!({"type":"progress_update","stage":"Parse PDF","part_index":1,"stage_progress":0,"api_key":"secret"}));
        trace.record(&json!({"type":"progress_update","stage":"secret","part_index":"secret"}));
        trace.record(&json!({"type":"provider","text":"secret"}));
        let data = fs::read_to_string(trace.folder.join("progress.jsonl"))?;
        assert!(!data.contains("secret"));
        assert!(data.contains("Parse PDF"));
        assert_eq!(data.lines().count(), 2);
        Ok(())
    }

    #[test]
    fn heartbeat_keeps_quiet_stages_alive_without_a_progress_flood() {
        let (tx, rx) = mpsc::channel();
        let output: Emit = Arc::new(move |event| tx.send(event).unwrap());
        with_progress(output, 30., Duration::from_millis(25), |send| {
            let update = json!({"type":"progress_update","stage":"Translate","part_index":1,"stage_progress":12});
            send(update.clone());
            send(update);
            let mut progress = 0;
            loop {
                let msg = rx.recv_timeout(Duration::from_secs(5)).unwrap();
                if msg["type"] == "heartbeat" {
                    break;
                }
                progress += 1;
            }
            assert_eq!(progress, 1);
            send(json!({"type":"progress_end","overall_progress":100}));
        });
        assert!(rx.try_iter().any(|ev| ev["type"] == "progress_end"));
    }
}
