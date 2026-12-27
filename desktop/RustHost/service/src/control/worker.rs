//! FIFO scheduler. Only this consumer starts workers, even across a burst of
//! simultaneous submissions. Credentials live with queued work, never in the
//! event journal, desktop-state.json, command line, or inherited environment.
use super::{
    ApiError, ApiResult, App, Store, child, documents, now, paper::Paper,
    process_tree::ProcessTree, store::transition, text,
};
use crate::{files, settings};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, ChildStdout},
    sync::Notify,
    time::{Instant, timeout, timeout_at},
};
use tokio_util::{
    codec::{FramedRead, LinesCodec},
    sync::CancellationToken,
};
use uuid::Uuid;

struct Job {
    id: String,
    settings: Value,
}

#[derive(Default)]
struct Jobs {
    pending: VecDeque<Job>,
    active: Option<(String, CancellationToken)>,
}
#[derive(Clone, Default)]
pub(super) struct Queue {
    jobs: Arc<Mutex<Jobs>>,
    wake: Arc<Notify>,
}
impl Queue {
    fn push(&self, job: Job) {
        self.jobs.lock().unwrap().pending.push_back(job);
        self.wake.notify_one();
    }
    fn pop(&self) -> Option<(Job, CancellationToken)> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.pending.pop_front()?;
        let token = CancellationToken::new();
        jobs.active = Some((job.id.clone(), token.clone()));
        Some((job, token))
    }
    fn discard(&self, id: &str) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some((active, cancel)) = &jobs.active
            && active == id
        {
            cancel.cancel();
        } else {
            jobs.pending.retain(|job| job.id != id);
        }
    }
}

pub(super) const PDF_OPTIONS: &[&str] = &[
    "use_alternating_pages_dual",
    "dual_translate_first",
    "only_include_translated_page",
    "translate_table_text",
    "auto_enable_ocr_workaround",
    "disable_rich_text_translate",
    "split_short_lines",
    "ignore_cache",
    "min_text_length",
    "skip_clean",
    "enhance_compatibility",
    "short_line_split_factor",
    "skip_scanned_detection",
    "ocr_workaround",
    "max_pages_per_part",
    "formular_font_pattern",
    "formular_char_pattern",
    "no_merge_alternating_line_numbers",
    "no_remove_non_formula_lines",
    "non_formula_line_iou_threshold",
    "figure_table_protection_threshold",
    "skip_formula_offset_calculation",
    "term_qps",
    "term_pool_max_workers",
    "save_auto_extracted_glossary",
];

fn request_hash(payload: &Value, sha: &Value, parent: Option<&str>) -> String {
    let mut values = json!({});
    for key in [
        "lang_in",
        "lang_out",
        "pages",
        "no_dual",
        "no_mono",
        "auto_term_extraction",
        "watermark_output_mode",
        "export_dir",
        "save_mode",
        "channel_id",
        "channel_revision",
        "auto_export",
    ]
    .into_iter()
    .chain(PDF_OPTIONS.iter().copied())
    {
        if let Some(v) = payload.get(key) {
            values[key] = match key {
                "lang_in" | "lang_out" if v.is_string() => json!(settings::normalize_lang(text(v))),
                "pages" if v.is_string() => json!(text(v).split_whitespace().collect::<String>()),
                _ => v.clone(),
            };
        }
    }
    files::fingerprint(&json!({"file_sha256":sha,"values":values,"parent_task_id":parent}))
}

pub(super) fn source(home: &Path, task: &Value) -> ApiResult<PathBuf> {
    let unavailable = || ApiError::conflict("原文件不可用，请重新导入 PDF。");
    let path = Path::new(text(&task["file_path"]));
    let id = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(unavailable)?;
    let checked = documents::upload_path(home, id).map_err(|_| unavailable())?;
    if checked != path {
        return Err(unavailable());
    }
    Ok(checked)
}

pub(super) fn submit(
    app: &App,
    payload: &Value,
    key: &str,
    parent: Option<&str>,
) -> ApiResult<Value> {
    submit_inner(app, payload, key, parent, true, |_| Ok(()))
}

fn namespace(key: &str, parent: Option<&str>) -> String {
    parent.map_or_else(|| format!("create:{key}"), |id| format!("retry:{id}:{key}"))
}

/// Looking up a pending desktop operation must never enqueue it. A request
/// without a live receipt could be an accepted operation older than 24h.
pub(super) fn task_receipt(
    store: &Store,
    payload: &Value,
    key: &str,
    parent: Option<&str>,
) -> ApiResult<Option<Value>> {
    let Some((record, task)) = store.lookup(&namespace(key, parent)) else {
        return Ok(None);
    };
    let file_id = text(&payload["file_id"]);
    let same_file = Path::new(text(&task["file_path"]))
        .file_name()
        .and_then(|s| s.to_str())
        == Some(file_id);
    let hash = if parent.is_some() || same_file {
        request_hash(payload, &task["file_sha256"], parent)
    } else {
        request_hash(
            payload,
            &documents::metadata(&store.home, file_id)?["sha256"],
            parent,
        )
    };
    if record["request_hash"] != hash {
        return Err(ApiError::conflict(
            "同一请求标识的内容已改变，请确认任务后重新提交。",
        ));
    }
    Ok(Some(Store::public(task)))
}

pub(super) fn submit_checked(
    app: &App,
    payload: &Value,
    key: &str,
    parent: Option<&str>,
    check: impl FnOnce(&mut Value) -> ApiResult<()>,
) -> ApiResult<Value> {
    submit_inner(app, payload, key, parent, false, check)
}

fn submit_inner(
    app: &App,
    payload: &Value,
    key: &str,
    parent: Option<&str>,
    desktop: bool,
    check: impl FnOnce(&mut Value) -> ApiResult<()>,
) -> ApiResult<Value> {
    let mut store = app.store();
    if let Some(task) = task_receipt(&store, payload, key, parent)? {
        return Ok(task);
    }
    let original = parent
        .map(|id| {
            let row = store.state["tasks"]
                .get(id)
                .ok_or_else(|| ApiError::missing("任务不存在。"))?;
            if !matches!(text(&row["status"]), "failed" | "cancelled") {
                return Err(ApiError::conflict("只能重试失败或已取消的任务。"));
            }
            if super::migration::legacy(row) {
                return Err(ApiError::conflict(
                    "旧 Web 任务没有完整配置快照，请载入原文并核对当前设置后再提交。",
                ));
            }
            Ok(row)
        })
        .transpose()?;
    if desktop && let (Some(id), Some(row)) = (parent, original) {
        let hash = request_hash(payload, &row["file_sha256"], parent);
        if let Some(task) = store.reuse_retry(&namespace(key, parent), id, hash)? {
            return Ok(task);
        }
    }
    let original = parent.and_then(|id| store.state["tasks"].get(id));
    if app.assets.status()["state"] != "ready" {
        return Err(ApiError::conflict(
            "排版资源尚未就绪，请先在「资源与设置」中完成准备。",
        ));
    }
    if app.stop.is_cancelled() {
        return Err(ApiError::conflict("服务正在停止，请稍后重试。"));
    }
    let file = match original {
        Some(row) => {
            json!({"filename":row["filename"],"path":source(&app.home,row)?,"sha256":row["file_sha256"],
            "page_count":row["page_count"],"source_directory":row["options"]["source_directory"]})
        }
        None => documents::metadata(&app.home, text(&payload["file_id"]))?,
    };
    let (mut options, settings) = settings::task(&store, &file, payload, original)?;
    check(&mut options)?;
    let hash = request_hash(payload, &file["sha256"], parent);
    let response = store.create(&namespace(key, parent), &file, options, parent, hash)?;
    app.queue.push(Job {
        id: text(&response["id"]).to_owned(),
        settings,
    });
    Ok(response)
}

pub(super) fn cancel(app: &App, id: &str) -> ApiResult<Value> {
    let mut store = app.store();
    let task = store.state["tasks"]
        .get(id)
        .ok_or_else(|| ApiError::missing("任务不存在。"))?;
    let changes = match transition(2, task, false) {
        2 => {
            json!({"status":"cancelled","stage":"已取消","message":"未启动翻译","finished_at":now(),"cancel_requested":true})
        }
        3 => json!({"cancel_requested":true,"message":"正在取消并回收工作进程…"}),
        _ => return Ok(Store::public(task)),
    };
    let task = store.update(id, changes, true)?;
    app.queue.discard(id);
    Ok(Store::public(&task))
}

pub(super) async fn run(app: App) {
    loop {
        if app.stop.is_cancelled() {
            // Serialise with submissions before draining queued credentials.
            let mut store = app.store();
            let jobs = std::mem::take(&mut app.queue.jobs.lock().unwrap().pending);
            for job in jobs {
                store.fail(&job.id, "服务已停止，任务未启动，请重试。");
            }
            return;
        }
        let Some((job, cancel)) = app.queue.pop() else {
            tokio::select! {
                _=app.stop.cancelled()=>(),
                _=app.queue.wake.notified()=>(),
            }
            continue;
        };
        let id = job.id.clone();
        if !matches!(
            tokio::spawn(execute(app.clone(), job, cancel)).await,
            Ok(Ok(()))
        ) {
            app.store().fail(
                &id,
                "无法完成翻译或保存任务状态，请检查磁盘空间、资源与服务配置。",
            );
        }
        app.queue.jobs.lock().unwrap().active = None;
    }
}

struct Input {
    output: PathBuf,
    paper: Option<Paper>,
    reused: Option<(PathBuf, &'static str)>,
}

fn prepare(home: &Path, task: &Value) -> Result<Input> {
    // Check the queued snapshot again immediately before any provider can run.
    let source = source(home, task).map_err(|_| anyhow::anyhow!("原文件不可用。"))?;
    ensure!(
        files::identity(&source)?["sha256"] == task["file_sha256"],
        "原文件已改变。"
    );
    for glossary in task["options"]["glossary_fingerprints"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let path = files::owned(home, Path::new(text(&glossary["path"])))?;
        ensure!(
            path.parent() == Some(&home.join("work/glossary-snapshots")),
            "词表路径无效。"
        );
        let actual = files::identity(&path)?;
        ensure!(
            actual["size_bytes"] == glossary["size_bytes"]
                && actual["sha256"] == glossary["sha256"],
            "词表已改变。"
        );
    }
    let id = text(&task["id"]);
    let output = files::owned(home, &home.join("work/outputs").join(id))?;
    fs::create_dir(&output)?;
    // A previous queued job may just have populated the paper cache.
    let paper = Paper::new(home, task);
    let reused = paper.as_ref().and_then(|p| p.restore(id));
    Ok(Input {
        output,
        paper,
        reused,
    })
}

fn chinese_stage(label: &str) -> &'static str {
    let label = label.to_ascii_lowercase();
    [
        ("parse pdf", "解析 PDF"),
        ("scanned", "检查扫描页"),
        ("layout", "分析页面布局"),
        ("table", "分析表格"),
        ("paragraph", "整理段落"),
        ("formula", "识别公式与样式"),
        ("term", "提取术语"),
        ("translat", "翻译正文"),
        ("typeset", "排版译文"),
        ("font", "整理字体"),
        ("save", "生成 PDF"),
        ("create", "生成 PDF"),
        ("merge", "合并输出"),
    ]
    .into_iter()
    .find(|(token, _)| label.contains(token))
    .map_or("处理文档", |(_, stage)| stage)
}

struct Report {
    finish: Option<Value>,
    error: Option<String>,
    metrics: Value,
    exit: Option<i32>,
}

/// Copy only aggregate counters and the completion flag. Never pass through an arbitrary
/// provider response or an unknown field from a legacy token report.
pub(super) fn add_metrics(target: &mut Value, source: &Value) {
    if let Some(complete) = source["extraction_complete"].as_bool() {
        target["extraction_complete"] = json!(complete);
    }
    for name in [
        "peak_rss_bytes",
        "layout_cache_hits",
        "skipped_scans",
        "unplaced_lines",
    ] {
        if let Some(value) = source[name].as_u64() {
            target[name] = json!(value);
        }
    }
    if let Some(elapsed) = source["total_seconds"].as_f64().filter(|t| *t >= 0.) {
        target["total_seconds"] = json!(elapsed);
    }
    if source["token_usage"].is_object() {
        let mut usage = json!({});
        for channel in ["main", "term"] {
            for key in ["total", "prompt", "completion", "cache_hit_prompt"] {
                if let Some(n) = source["token_usage"][channel][key].as_u64() {
                    usage[channel][key] = json!(n);
                }
            }
        }
        target["token_usage"] = usage;
    }
}

impl Report {
    fn new() -> Self {
        Self {
            finish: None,
            error: None,
            metrics: json!({}),
            exit: None,
        }
    }

    // Individual attempts can fail and then succeed on retry. The worker
    // reports the actual outcome of every extraction batch, including OCR,
    // in its final frame. Missing or malformed legacy flags are a miss.
    fn terms_complete(&self) -> bool {
        self.metrics["extraction_complete"].as_bool() == Some(true)
    }

    fn event(&mut self, app: &App, task: &Value, mut event: Value) -> Result<()> {
        let id = text(&task["id"]);
        match text(&event["type"]) {
            "model_call" => {
                let options = &task["options"];
                let terms = event["kind"] == "terminology";
                let channel = if terms && !text(&options["term_credential_provider"]).is_empty() {
                    text(&options["term_credential_provider"])
                } else {
                    text(&options["channel_name"])
                };
                let model = if terms || !text(&event["model"]).is_empty() {
                    text(&event["model"])
                } else {
                    text(&options["engine"]["model"])
                };
                app.calls.append(
                    if terms { "terminology" } else { "translation" },
                    channel,
                    model,
                    &event,
                    task,
                );
            }
            "startup" => {
                let stage = text(&event["stage"]);
                app.store()
                    .update(id, json!({"stage":stage,"message":stage}), true)?;
            }
            "finish" => {
                ensure!(
                    self.finish.is_none() && event["outputs"].is_object(),
                    "工作进程返回了无效结果。"
                );
                add_metrics(&mut self.metrics, &event);
                self.finish = Some(event["outputs"].take());
            }
            "error" => {
                self.error = Some(
                    event["error"]
                        .as_str()
                        .unwrap_or("翻译失败，请检查设置。")
                        .to_owned(),
                );
            }
            "progress_start" | "progress_update" | "progress_end" => {
                let stage = chinese_stage(text(&event["stage"]));
                let phase = if matches!(stage, "生成 PDF" | "合并输出" | "整理字体" | "排版译文")
                {
                    "finalizing"
                } else {
                    "running"
                };
                let progress = event["overall_progress"]
                    .as_f64()
                    .unwrap_or_default()
                    .clamp(0., 99.);
                app.store().progress(id, phase, stage, progress)?;
            }
            _ => (),
        }
        Ok(())
    }
}

const PIPE_TIMEOUT: Duration = Duration::from_secs(120);
const EXIT_TIMEOUT: Duration = Duration::from_secs(30);

/// A heartbeat indicates a connected worker, not a completed unit of work.
/// Keep the pipe deadline independent from a stalled engine or provider.
struct Watchdog {
    pipe: Instant,
    stalled: Instant,
    idle_limit: Duration,
    last_step: Option<(String, u64, u64, f64)>,
    finishing: bool,
}
impl Watchdog {
    fn new(settings: &Value, start: Instant) -> Self {
        // A chat request may legally take ten minutes by default. Explicit
        // timeouts can be numbers or strings and may be as long as a day.
        let mut longest = 600_f64;
        for engine in [
            "translate_engine_settings",
            "term_extraction_engine_settings",
        ] {
            for (name, v) in settings[engine].as_object().into_iter().flatten() {
                if name.ends_with("_timeout")
                    && let Some(seconds) = v.as_f64().or_else(|| text(v).parse::<f64>().ok())
                    && seconds.is_finite()
                {
                    longest = longest.max(seconds);
                }
            }
        }
        let interval = settings["report_interval"]
            .as_f64()
            .unwrap_or_default()
            .clamp(0., 86400.);
        let idle_limit = Duration::from_secs((longest.min(86400.) + interval).ceil() as u64 + 300);
        Self {
            pipe: start + PIPE_TIMEOUT,
            stalled: start + idle_limit,
            idle_limit,
            last_step: None,
            finishing: false,
        }
    }

    fn deadline(&self) -> Instant {
        self.pipe.min(self.stalled)
    }

    fn observe(&mut self, event: &Value, at: Instant) {
        if self.finishing {
            return;
        }
        let advances = match text(&event["type"]) {
            "heartbeat" => false,
            "finish" | "error" => {
                self.finishing = true;
                self.pipe = at + EXIT_TIMEOUT;
                self.stalled = self.pipe;
                return;
            }
            "model_call" => true,
            "startup" | "progress_start" | "progress_update" | "progress_end" => {
                let step = (
                    text(&event["stage"]).to_owned(),
                    event["part_index"].as_u64().unwrap_or_default(),
                    event["stage_current"].as_u64().unwrap_or_default(),
                    event["overall_progress"].as_f64().unwrap_or_default(),
                );
                if self.last_step.as_ref() == Some(&step) {
                    false
                } else {
                    self.last_step = Some(step);
                    true
                }
            }
            _ => return,
        };
        self.pipe = at + PIPE_TIMEOUT;
        if advances {
            self.stalled = at + self.idle_limit;
        }
    }
}

async fn exchange(
    app: &App,
    task: &Value,
    settings: Value,
    input: &mut ChildStdin,
    output: ChildStdout,
    report: &mut Report,
) -> Result<()> {
    let nonce = format!(
        "{}{}",
        Uuid::new_v4().simple(),
        &Uuid::new_v4().simple().to_string()[..16]
    );
    let prefix = format!("PDF2ZH_EVENT {nonce} ");
    let mut watchdog = Watchdog::new(&settings, Instant::now());
    let mut request = json!({"file":task["file_path"],"policy":task["options"]["resource_policy"],"event_nonce":nonce,"supervisor_pid":std::process::id()});
    request["settings"] = settings;
    let mut boot = serde_json::to_vec(&request)?;
    drop(request);
    boot.push(b'\n');
    timeout_at(watchdog.deadline(), input.write_all(&boot)).await??;
    drop(boot);
    let mut lines = FramedRead::new(output, LinesCodec::new_with_max_length(65536));
    loop {
        let Some(line) = timeout_at(watchdog.deadline(), lines.next()).await? else {
            return Ok(());
        };
        let line = line?;
        let Some(payload) = line.strip_prefix(&prefix) else {
            continue;
        };
        let event: Value = serde_json::from_str(payload)?;
        if event.is_null() {
            return Ok(());
        }
        watchdog.observe(&event, Instant::now());
        report.event(app, task, event)?;
    }
}

async fn translate(
    app: &App,
    task: &Value,
    settings: Value,
    cancel: &CancellationToken,
) -> Result<Report> {
    let mut report = Report::new();
    let mut command = child(&app.home, "worker")?;
    command.stdin(Stdio::piped());
    let (mut worker, tree) = ProcessTree::spawn(&mut command)?;
    let mut input = worker.stdin.take().context("工作进程输入不可用。")?;
    let output = worker.stdout.take().context("工作进程输出不可用。")?;
    let result = tokio::select! {
        biased;
        _=app.stop.cancelled()=>None,
        _=cancel.cancelled()=>None,
        value=exchange(app,task,settings,&mut input,output,&mut report)=>Some(value),
    };
    if let Some(Err(error)) = &result {
        report.error = Some(
            if error.is::<tokio::time::error::Elapsed>() {
                "引擎启动或响应超时，请检查服务设置后重试。"
            } else {
                "翻译工作进程通信中断，请检查服务与可用磁盘空间。"
            }
            .to_owned(),
        );
    }
    if !matches!(result, Some(Ok(()))) {
        let _ = timeout(Duration::from_millis(100), input.write_all(b"cancel\n")).await;
    }
    drop(input);
    // Drain the exit after the last frame. Completion is valid only with an
    // explicit finish and exit code zero, in either order.
    let end = if matches!(result, Some(Ok(()))) {
        tokio::select! {
            _=app.stop.cancelled()=>None,
            _=cancel.cancelled()=>None,
            exit=timeout(EXIT_TIMEOUT,worker.wait())=>match exit{
                Ok(value)=>Some(value?),
                Err(_)=>{
                    report.error=Some("工作进程结束超时，暂存产物已保留，请重试。".to_owned());
                    None
                }
            }
        }
    } else {
        None
    };
    let status = if let Some(exit) = end {
        exit
    } else {
        let grace = if app.stop.is_cancelled() {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(2)
        };
        match timeout(grace, worker.wait()).await {
            Ok(exit) => exit?,
            Err(_) => {
                drop(tree);
                let _ = worker.start_kill();
                worker.wait().await?
            }
        }
    };
    report.exit = status.code();
    Ok(report)
}

fn outputs(home: &Path, input: &Input, options: &Value, mut files: Value) -> Result<Value> {
    if let Some((path, _)) = &input.reused {
        files["glossary"] = json!(path);
    }
    let mut identities = json!({});
    let both = options["watermark_output_mode"] == "both";
    let mut required = Vec::new();
    for (kind, extra, disabled) in [
        ("mono", "mono_no_watermark", "no_mono"),
        ("dual", "dual_no_watermark", "no_dual"),
    ] {
        if options[disabled] != true {
            required.push(kind);
            if both {
                required.push(extra);
            }
        }
    }
    ensure!(!required.is_empty(), "没有选择输出。");
    for (kind, value) in files.as_object().context("工作进程输出缺失。")? {
        match kind.as_str() {
            "mono" | "dual" | "mono_no_watermark" | "dual_no_watermark" => {
                if !required.contains(&kind.as_str()) {
                    continue;
                }
            }
            "glossary" => {
                if options["auto_term_extraction"] != true {
                    continue;
                }
            }
            _ => anyhow::bail!("工作进程返回未知输出类型。"),
        }
        let path = files::owned(home, Path::new(text(value)))?;
        ensure!(
            path.starts_with(&input.output) && path.is_file(),
            "引擎输出路径无效。"
        );
        if kind != "glossary" {
            let mut signature = [0u8; 5];
            fs::File::open(&path)?.read_exact(&mut signature)?;
            ensure!(&signature == b"%PDF-", "译文文件不是 PDF。");
        }
        let mut result = files::identity(&path)?;
        ensure!(result["size_bytes"] != 0, "引擎生成空文件。");
        result["path"] = json!(path);
        result["output_revision"] = json!(1);
        identities[kind] = result;
    }
    ensure!(
        required.iter().all(|name| identities[*name].is_object()),
        "缺少勾选的 PDF 类型。"
    );
    Ok(identities)
}

fn publish(app: &App, id: &str, report: &Report, outputs: Value) -> Result<bool> {
    let mut store = app.store();
    let Some(task) = store.state["tasks"].get(id) else {
        return Ok(false);
    };
    let success = report.exit == Some(0) && report.error.is_none() && outputs.is_object();
    let action = transition(3, task, success);
    let mut changes = if action == 4 || app.stop.is_cancelled() {
        json!({"status":"cancelled","stage":"已取消","message":"任务与工作进程已回收","finished_at":now()})
    } else {
        match action {
            5 => json!({"status":"failed","stage":"翻译失败","message":"可按原配置重试",
                "error":report.error.as_deref().unwrap_or("工作进程未正常完成，请检查服务、资源与 PDF 后重试。"),
                "worker_exit":report.exit,"worker_finish_received":report.finish.is_some(),"finished_at":now()}),
            6 => {
                json!({"phase":"finalizing","saving":true,"stage":"正在保存译文","message":"正在校验保存文件","progress":99,"outputs":outputs})
            }
            7 => {
                json!({"status":"done","phase":"finalizing","stage":"翻译完成 · 待保存","message":"产物已生成，请保存到所选目录","progress":100,"outputs":outputs,"finished_at":now()})
            }
            _ => return Ok(false),
        }
    };
    add_metrics(&mut changes, &report.metrics);
    let done = changes["status"] == "done";
    let saving = changes["saving"] == true;
    store.update(id, changes, true)?;
    drop(store);
    if saving {
        save(app, id)?;
    }
    Ok(done || saving)
}

fn save(app: &App, id: &str) -> Result<()> {
    let task = app.store().state["tasks"][id].clone();
    let options = &task["options"];
    let operation = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("pdfmathtranslate:auto:{id}").as_bytes(),
    );
    let result = app.exports.save(
        id,
        text(&options["export_dir"]),
        &operation.to_string(),
        options["save_mode"] == "source",
        None,
        true,
    );
    let (stage, message, error) = if result.is_ok() {
        ("已保存", "译文已保存", "")
    } else {
        let error = "自动保存未完成。请检查目录权限、路径长度和剩余空间，或更换目录保存。译文仍在暂存目录。";
        ("自动保存未完成", error, error)
    };
    app.store().update(id,json!({"status":"done","saving":false,"export_error":error,"stage":stage,"message":message,"progress":100,"finished_at":now()}),true)?;
    Ok(())
}

fn reuse_glossary(settings: &mut Value, path: &Path) {
    settings["translation"]["no_auto_extract_glossary"] = json!(true);
    // A separate terminology model can produce a downloadable CSV even
    // for a machine-translation backend. Only prompt-capable translators
    // can apply it to the body. outputs() publishes the CSV in either case.
    if settings["translate_engine_settings"]["support_llm"] == "yes" {
        settings["translation"]["glossaries"] = json!(path);
    }
}

async fn execute(app: App, job: Job, cancel: CancellationToken) -> Result<()> {
    let Job { id, mut settings } = job;
    let task = {
        let mut store = app.store();
        let Some(task) = store.state["tasks"].get(&id) else {
            return Ok(());
        };
        if transition(1, task, false) != 1 {
            return Ok(());
        }
        store.update(&id,json!({"status":"running","phase":"preparing","stage":"准备翻译引擎","message":"按任务配置加载翻译引擎"}),true)?
    };
    let keep_glossary =
        app.store().session.is_none() || task["options"]["save_auto_extracted_glossary"] != false;
    let task = Arc::new(task);
    let input = {
        let home = app.home.clone();
        let task = task.clone();
        tokio::task::spawn_blocking(move || prepare(&home, &task)).await?
    };
    let mut report = Report::new();
    if let Ok(input) = &input {
        settings["translation"]["output"] = json!(input.output);
        // Desktop tasks keep generated terms for download and per-paper reuse.
        settings["translation"]["save_auto_extracted_glossary"] =
            json!(input.reused.is_none() && task["options"]["auto_term_extraction"] == true);
        if let Some((path, scope)) = &input.reused {
            reuse_glossary(&mut settings, path);
            app.store().update(&id,json!({"glossary_reused":true,"glossary_scope":scope,"stage":"复用论文术语表","message":"已加载本篇论文词表，跳过重复提取"}),true)?;
        }
        if !cancel.is_cancelled() && !app.stop.is_cancelled() {
            report = translate(&app, &task, settings, &cancel).await?;
        }
    } else {
        report.error =
            Some("原文件或术语快照已改变，或暂存目录不可用。请核对后重新导入。".to_owned());
    }
    tokio::task::spawn_blocking(move || {
        let mut verified = Value::Null;
        if let (Ok(input), Some(done)) = (&input, &report.finish)
            && report.exit == Some(0)
            && report.error.is_none()
            && !cancel.is_cancelled()
            && !app.stop.is_cancelled()
        {
            match outputs(&app.home, input, &task["options"], done.clone()) {
                Ok(files) => verified = files,
                Err(_) => {
                    report.error =
                        Some("译文输出不完整或校验失败，请检查剩余磁盘空间并重试。".to_owned())
                }
            }
        }
        let glossary = verified["glossary"].clone();
        if !keep_glossary && let Some(outputs) = verified.as_object_mut() {
            outputs.remove("glossary");
        }
        if publish(&app, &id, &report, verified)?
            && report.terms_complete()
            && glossary.is_object()
            && let Ok(Input {
                paper: Some(paper),
                reused: None,
                ..
            }) = &input
        {
            let _ = paper.remember(&glossary);
        }
        // Web users can opt out of a downloadable CSV. Preserve the paper
        // cache where enabled and remove only our own staging file.
        if !keep_glossary && let Ok(input) = &input {
            let path = input.output.join("auto_extracted_glossary.csv");
            if glossary["path"] == json!(path) && files::owned(&app.home, &path).is_ok() {
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heartbeat_permits_slow_requests_but_cannot_hide_a_stall() {
        let origin = Instant::now();
        let at = |seconds| origin + Duration::from_secs(seconds);
        let mut watch = Watchdog::new(
            &json!({
                "report_interval":10.,
                "translate_engine_settings":{"openai_timeout":"1800"},
                "term_extraction_engine_settings":{"openai_compatible_timeout":2400},
            }),
            origin,
        );
        assert_eq!(watch.deadline(), at(120));
        watch.observe(&json!({"type":"unknown"}), at(10));
        assert_eq!(watch.deadline(), at(120));
        let progress = json!({"type":"progress_update","stage":"Translate","stage_current":1});
        watch.observe(&progress, at(10));
        let heartbeat = json!({"type":"heartbeat"});
        for t in (20..=2700).step_by(20) {
            watch.observe(&heartbeat, at(t));
            assert!(watch.deadline() > at(t));
        }
        // Identical progress frames do not represent additional work.
        watch.observe(&progress, at(2710));
        assert_eq!(watch.deadline(), at(2720));
        watch.observe(&json!({"type":"model_call"}), at(2715));
        assert_eq!(watch.deadline(), at(2835));
        watch.observe(&json!({"type":"finish"}), at(2720));
        watch.observe(&heartbeat, at(2740));
        assert_eq!(watch.deadline(), at(2750));
        let standard = Watchdog::new(&json!({}), origin);
        assert!(standard.idle_limit > Duration::from_secs(600));
    }

    #[test]
    fn only_boolean_extraction_status_is_forwarded() {
        assert!(!Report::new().terms_complete());
        for value in [json!(true), json!(false)] {
            let mut report = Report::new();
            add_metrics(&mut report.metrics, &json!({"extraction_complete":value}));
            assert_eq!(report.metrics["extraction_complete"], value);
            assert_eq!(report.terms_complete(), value == true);
        }
        for value in [
            json!(1),
            json!("true"),
            Value::Null,
            json!({"key":"private"}),
        ] {
            let mut report = Report::new();
            add_metrics(&mut report.metrics, &json!({"extraction_complete":value}));
            assert_eq!(report.metrics, json!({}));
            assert!(!report.terms_complete());
        }
    }

    #[test]
    fn performance_counters_allow_numeric_fields_only() {
        let mut result = json!({"id":"job"});
        add_metrics(
            &mut result,
            &json!({
                "total_seconds":42.25, "peak_rss_bytes":36200000, "skipped_scans":2,
                "unplaced_lines":-3, "layout_cache_hits":7,
                "token_usage":{
                    "main":{"total":12,"prompt":7,"completion":5,"url":"private"},
                    "term":{"prompt":"private","cache_hit_prompt":2},
                    "other":{"key":"private"}
                }
            }),
        );
        assert_eq!(
            result,
            json!({
                "id":"job", "total_seconds":42.25, "peak_rss_bytes":36200000, "skipped_scans":2,
                "layout_cache_hits":7,
                "token_usage":{
                    "main":{"total":12,"prompt":7,"completion":5},
                    "term":{"cache_hit_prompt":2}
                }
            })
        );
        add_metrics(
            &mut result,
            &json!({"total_seconds":-10,"peak_rss_bytes":"private"}),
        );
        assert_eq!(result["total_seconds"], 42.25);
        assert_eq!(result["peak_rss_bytes"], 36200000);
    }

    #[test]
    fn payload_hash_preserves_old_keys_and_checks_every_new_switch() {
        let payload = json!({"file_id":"abc","lang_out":"zh","pages":"1 - 3, 5"});
        let sha = json!("paper");
        let legacy = files::fingerprint(
            &json!({"file_sha256":"paper","values":{"lang_out":"zh-CN","pages":"1-3,5"},"parent_task_id":null}),
        );
        assert_eq!(request_hash(&payload, &sha, None), legacy);
        assert_ne!(request_hash(&payload, &sha, Some("retry")), legacy);
        for &key in PDF_OPTIONS {
            let mut changed = payload.clone();
            changed[key] = json!(true);
            assert_ne!(request_hash(&changed, &sha, None), legacy);
            changed[key] = json!(false);
            assert_ne!(request_hash(&changed, &sha, None), legacy);
        }
    }

    #[test]
    fn verify_source_and_frozen_terms_before_worker_launch() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let source = home.join("work/uploads/12345678__input.pdf");
        let terms = home.join("work/glossary-snapshots/abc.csv");
        files::atomic_bytes(&source, b"%PDF-1.7")?;
        files::atomic_bytes(&terms, b"source,target\na,b\n")?;
        fs::create_dir_all(home.join("work/outputs"))?;
        let mut snapshot = files::identity(&terms)?;
        snapshot["path"] = json!(terms);
        let task = json!({"id":"job","file_path":source,"file_sha256":files::digest(b"%PDF-1.7"),
            "options":{"glossary_fingerprints":[snapshot]}});
        fs::write(&source, b"%PDF-1.5")?;
        assert!(prepare(home, &task).is_err());
        fs::write(&source, b"%PDF-1.7")?;
        fs::write(&terms, b"source,target\na,c\n")?;
        assert!(prepare(home, &task).is_err());
        fs::write(&terms, b"source,target\na,b\n")?;
        let input = prepare(home, &task)?;
        assert!(input.output.is_dir() && input.paper.is_none());
        assert!(
            prepare(home, &task).is_err(),
            "do not reuse an existing output directory"
        );
        Ok(())
    }

    #[test]
    fn restored_terms_are_only_applied_to_prompt_capable_channels() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("auto_extracted_glossary.csv");
        fs::write(&path, "source,target,tgt_lng\nanalysis,分析,zh-CN\n")?;
        let terms = json!({
            "translate_engine_type":"OpenAICompatible",
            "openai_compatible_model":"terminology",
            "openai_compatible_api_key":"test-only",
            "openai_compatible_base_url":"http://127.0.0.1:9/v1",
        });
        for (main, prompt) in [
            (
                json!({"translate_engine_type":"Google","support_llm":"yes"}),
                false,
            ),
            (
                json!({"translate_engine_type":"QwenMt","qwenmt_api_key":"test-only",
                "qwenmt_base_url":"http://127.0.0.1:9/v1"}),
                false,
            ),
            (terms.clone(), true),
        ] {
            let mut settings = json!({
                "translate_engine_settings":main,
                "term_extraction_engine_settings":terms,
                "translation":{"ignore_cache":true, "no_auto_extract_glossary":false}
            });
            // Use the real schema, including its canonical support_llm flag.
            settings::validate_model(&mut settings)?;
            assert_eq!(settings["translation"]["no_auto_extract_glossary"], false);
            reuse_glossary(&mut settings, &path);
            assert_eq!(settings["translation"]["no_auto_extract_glossary"], true);
            assert_eq!(settings["translation"]["glossaries"] == json!(path), prompt);
            let channel =
                crate::providers::build(&settings, &json!({}), Arc::new(|_| {}), Arc::default())?;
            assert_eq!(channel.supports_prompt(), prompt);
        }
        Ok(())
    }

    #[test]
    fn publish_only_verified_selected_outputs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let input = Input {
            output: home.join("work/outputs/job"),
            paper: None,
            reused: None,
        };
        let opts = json!({"no_dual":false,"no_mono":false,"watermark_output_mode":"both"});
        let mut files = json!({});
        for kind in ["mono", "dual", "mono_no_watermark", "dual_no_watermark"] {
            let path = input.output.join(format!("{kind}.pdf"));
            files::atomic_bytes(&path, b"%PDF-1.7")?;
            assert!(outputs(home, &input, &opts, files.clone()).is_err());
            files[kind] = json!(path);
        }
        assert_eq!(
            outputs(home, &input, &opts, files.clone())?["mono"]["sha256"],
            files::digest(b"%PDF-1.7")
        );
        fs::write(input.output.join("mono.pdf"), b"not pdf")?;
        assert!(outputs(home, &input, &opts, files.clone()).is_err());
        let other = home.join("work/outputs/other/dual.pdf");
        files::atomic_bytes(&other, b"%PDF-1.7")?;
        files["mono"] = json!(other);
        assert!(outputs(home, &input, &opts, files).is_err());
        Ok(())
    }

    #[test]
    fn cancellation_distinguishes_pending_and_active_jobs() {
        let queue = Queue::default();
        for name in ["one", "two", "three"] {
            queue.push(Job {
                id: name.to_owned(),
                settings: Value::Null,
            });
        }
        let (first, token) = queue.pop().unwrap();
        assert_eq!(first.id, "one");
        queue.discard("two");
        assert!(!token.is_cancelled());
        queue.discard("one");
        assert!(token.is_cancelled());
        assert_eq!(queue.pop().unwrap().0.id, "three");
        assert!(queue.pop().is_none());
    }
}
