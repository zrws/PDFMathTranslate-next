//! Native, one-document worker for both desktop and CLI. The only credential
//! channel is the initial stdin frame. stdout carries nonce-bound JSON events.
mod events;
mod layout;
mod navigation;
mod output;
mod source_counts;
use crate::{files, pages, providers};
use anyhow::{Context, Result, ensure};
use brayer::engine::{
    config, desktop, engines,
    errors::BridgeError,
    ocr_engine::OcrChunkDriver,
    own_engine::{self, Sessions},
    pdf_ops,
    protocol::Emit,
    shared::{ChunkDriver, Group},
    text_engine::TextChunkDriver,
    translator::INCOMPLETE_TERMS,
};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    fmt, fs,
    io::{self, BufRead, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug)]
struct Public(&'static str);
impl fmt::Display for Public {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Public {}

fn has_ocr() -> bool {
    static VERIFIED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VERIFIED.get_or_init(|| {
        std::env::var_os("PDF2ZH_HOME").is_some_and(|p| crate::assets::has_ocr(Path::new(&p)))
    })
}

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), Public("任务已取消。"));
    Ok(())
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn configure(
    settings: &Value,
    policy: &Value,
    can_prompt: bool,
    cancel: Arc<AtomicBool>,
) -> Result<config::Settings> {
    let tr = &settings["translation"];
    let pdf = &settings["pdf"];
    let qps = tr["qps"]
        .as_i64()
        .unwrap_or(4)
        .clamp(1, policy["api_qps_cap"].as_i64().unwrap_or(4).clamp(1, 128));
    let inflight = policy["api_inflight_limit"]
        .as_i64()
        .unwrap_or(8)
        .clamp(1, 128);
    let workers = tr["pool_max_workers"]
        .as_i64()
        .unwrap_or(inflight)
        .clamp(1, inflight);
    let independent = settings["term_extraction_engine_settings"].is_object()
        && settings["term_extraction_engine_settings"] != settings["translate_engine_settings"];
    let extract = tr["no_auto_extract_glossary"] != true && (can_prompt || independent);
    let lang_in = tr["lang_in"].as_str().unwrap_or("en").to_owned();
    let lang_out = tr["lang_out"].as_str().unwrap_or("zh-CN").to_owned();
    let min_length = tr["min_text_length"].as_i64().unwrap_or(5).max(0);
    let tables = pdf["translate_table_text"] != false;
    let scan = pdf["auto_enable_ocr_workaround"] == true;
    let workaround = !scan && pdf["ocr_workaround"] == true;
    let compatible = pdf["enhance_compatibility"] == true;
    let pattern = |key: &str| -> Result<Option<Regex>> {
        pdf[key]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(Regex::new)
            .transpose()
            .context(Public("公式匹配规则无效，请检查正则表达式。"))
    };
    let job = desktop::Options {
        predict: (tr["ignore_cache"] != true).then_some(layout::cached),
        threads: policy["local_compute_threads"]
            .as_u64()
            .unwrap_or(2)
            .clamp(1, 32) as usize,
        lang_in: lang_in.clone(),
        min_length: min_length as usize,
        primary_font: text(&tr["primary_font_family"]).to_owned(),
        tables,
        rich_text: pdf["disable_rich_text_translate"] != true && !compatible && !workaround,
        image_ocr: (scan || workaround) && has_ocr(),
        ocr_workaround: workaround,
        formula_font: pattern("formular_font_pattern")?,
        formula_char: pattern("formular_char_pattern")?,
        short_line_factor: (pdf["split_short_lines"] == true)
            .then(|| pdf["short_line_split_factor"].as_f64().unwrap_or(0.8) as f32),
        merge_line_numbers: pdf["no_merge_alternating_line_numbers"] != true,
        remove_lines: !workaround && pdf["no_remove_non_formula_lines"] != true,
        line_threshold: pdf["non_formula_line_iou_threshold"]
            .as_f64()
            .unwrap_or(0.9) as f32,
        figure_threshold: pdf["figure_table_protection_threshold"]
            .as_f64()
            .unwrap_or(0.9) as f32,
        formula_offset: pdf["skip_formula_offset_calculation"] != true,
        extract_terms: extract,
        cancel,
        layout_rpc: tr["rpc_doclayout"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(brayer::engine::layout_rpc::LayoutRpc::new)
            .transpose()
            .context(Public("请检查远程排版服务地址。"))?,
    };
    ensure!(desktop::JOB.set(job).is_ok(), "重复的任务");
    let kind = text(&settings["translate_engine_settings"]["translate_engine_type"]).to_owned();
    Ok(config::Settings {
        basic: Default::default(),
        config_file: Default::default(),
        configured_engine: kind.clone(),
        // The real service is injected into Sessions. No credentials, endpoint
        // or provider-specific request data need to enter the typesetter.
        engine: engines::OpenAIEngine {
            model: kind,
            api_key: String::new(),
            base_url: None,
            timeout: None,
            temperature: None,
            reasoning_effort: None,
            enable_json_mode: false,
            extra_body: Default::default(),
        },
        translation: config::TranslationSettings {
            lang_in,
            lang_out,
            qps,
            pool_max_workers: Some(workers),
            min_text_length: min_length,
            ignore_cache: tr["ignore_cache"] == true,
            glossaries: tr["glossaries"].as_str().map(str::to_string),
            no_auto_extract_glossary: !extract,
        },
        pdf: config::PdfSettings {
            no_mono: pdf["no_mono"] == true,
            no_dual: pdf["no_dual"] == true,
            translate_table_text: tables,
            skip_scanned_detection: !scan && (workaround || pdf["skip_scanned_detection"] == true),
            auto_enable_ocr_workaround: scan,
            enhance_compatibility: compatible,
            watermark_output_mode: text(&pdf["watermark_output_mode"]).to_string(),
        },
    })
}

fn groups(selected: &[usize], max_pages: usize, mut ocr: impl FnMut(usize) -> bool) -> Vec<Group> {
    let mut result = Vec::<Group>::new();
    for &page in selected {
        let engine = if ocr(page) { "ocr" } else { "native" };
        if result
            .last()
            .is_none_or(|g| g.pages.len() >= max_pages || g.engine != engine)
        {
            result.push(Group {
                engine: engine.to_owned(),
                pages: Vec::new(),
                target: Default::default(),
                context: Default::default(),
                reused: None,
                revision: Default::default(),
            });
        }
        result.last_mut().unwrap().pages.push(page);
    }
    result
}

// Resident high-water mark of this document process, excluding the UI and
// separately hosted translation services. Use bytes on every supported OS.
#[cfg(windows)]
fn peak_rss() -> Option<u64> {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counts = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: counts is initialized, the buffer size is correct, and the
    // current-process pseudo handle is valid for the whole call.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counts, size) };
    (ok != 0).then_some(counts.PeakWorkingSetSize as u64)
}

#[cfg(target_os = "linux")]
fn high_water_mark(status: &str) -> Option<u64> {
    let mut fields = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?
        .split_ascii_whitespace();
    let kb = fields.next()?.parse::<u64>().ok()?;
    if fields.next()? != "kB" || kb == 0 {
        return None;
    }
    kb.checked_mul(1024)
}

#[cfg(unix)]
fn peak_rss() -> Option<u64> {
    // On Linux ru_maxrss can include the parent's resident set between
    // fork and exec. VmHWM is specific to the current address space.
    #[cfg(target_os = "linux")]
    if let Some(bytes) = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| high_water_mark(&status))
    {
        return Some(bytes);
    }
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage initializes all fields on success, the pointer is
    // writable and we check the return value before accessing the struct.
    let usage = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        usage.assume_init()
    };
    let bytes = if cfg!(target_os = "macos") { 1 } else { 1024 };
    u64::try_from(usage.ru_maxrss).ok()?.checked_mul(bytes)
}

fn add_usage(total: &mut Value, delta: &Value) {
    for channel in ["main", "term"] {
        if !delta[channel].is_object() {
            continue;
        }
        for key in ["total", "prompt", "completion", "cache_hit_prompt"] {
            let next = total[channel][key]
                .as_u64()
                .unwrap_or(0)
                .saturating_add(delta[channel][key].as_u64().unwrap_or(0));
            total[channel][key] = json!(next);
        }
    }
}

fn term_concurrency(translation: &Value, body_workers: usize, cap: u64) -> usize {
    // The Python config uses zero for "same pool size as body translations".
    translation["term_pool_max_workers"]
        .as_u64()
        .filter(|&n| n != 0)
        .unwrap_or(body_workers as u64)
        .clamp(1, cap.max(1)) as usize
}

fn translate(boot: &Value, emit: Emit, cancel: Arc<AtomicBool>) -> Result<Value> {
    let started = std::time::Instant::now();
    let mut usage = json!({});
    let settings = &boot["settings"];
    let trace = if settings["basic"]["debug"] == true {
        Some(Arc::new(
            events::Trace::create(&crate::cli::home()?)
                .context(Public("无法创建调试目录，请检查权限。"))?,
        ))
    } else {
        None
    };
    let emit: Emit = match trace.clone() {
        Some(diag) => Arc::new(move |event| {
            diag.record(&event);
            emit(event);
        }),
        None => emit,
    };
    let policy = &boot["policy"];
    let pdf = &settings["pdf"];
    let tr = &settings["translation"];
    let src = Path::new(text(&boot["file"]));
    let out = Path::new(text(&tr["output"]));
    ensure!(
        src.is_absolute() && src.is_file() && out.is_absolute(),
        Public("请使用有效的输入文件和输出目录。")
    );
    fs::create_dir_all(out)?;
    let work = tempfile::Builder::new().prefix(".lay-").tempdir_in(out)?;
    let failure = Arc::new(std::sync::OnceLock::<&'static str>::new());
    let failed = failure.clone();
    let send = emit.clone();
    let calls: Emit = Arc::new(move |event| {
        if event["kind"] == "translation" {
            let msg = match text(&event["code"]) {
                "http_401" | "http_403" => Some("翻译渠道拒绝访问，请检查 API 密钥和模型权限。"),
                "http_402" => Some("翻译渠道余额或额度不足。"),
                "http_404" => Some("翻译接口或模型不存在，请检查服务地址和模型名称。"),
                "http_429" => Some("翻译请求过于频繁，请调低 QPS 后重试。"),
                _ => None,
            };
            if let Some(msg) = msg {
                let _ = failed.set(msg);
            }
        }
        send(event);
    });
    let backend = providers::build(settings, policy, calls, cancel.clone()).context(Public(
        "无法初始化翻译渠道，请检查渠道配置、凭据和术语文件。",
    ))?;
    let conf = configure(settings, policy, backend.supports_prompt(), cancel.clone())?;
    let ignore = conf.translation.ignore_cache;
    let workers = conf.translation.pool_max_workers.unwrap() as usize;
    let sessions = Sessions::with_translator(conf.clone(), backend, workers, ignore, "");

    emit(
        json!({"type":"progress_start","stage":"Parse PDF","overall_progress":0,
        "stage_progress":0,"stage_current":0,"stage_total":1,"part_index":1,"total_parts":1}),
    );
    let mut doc =
        pdf_ops::load_pdf(src).context(Public("无法解析 PDF，请检查是否加密或文件已损坏。"))?;
    let selected = pages::select(text(&pdf["pages"]), doc.get_pages().len())
        .context(Public("所选页码无效或超出 PDF 范围。"))?;
    let (scan, counts) =
        source_counts::prepare(&mut doc, &selected, boot["count_source_text"] == true)
            .context(Public("无法读取所选 PDF 页面的内容。"))?;
    let doc = Arc::new(doc);
    check(&cancel)?;
    let detect = !conf.pdf.skip_scanned_detection
        || pdf["ocr_workaround"] == true
        || conf.pdf.auto_enable_ocr_workaround;
    let ocr = detect && !scan.image_pages.is_empty() && has_ocr();
    if detect && !scan.image_pages.is_empty() {
        ensure!(
            ocr,
            Public("所选页面包含扫描图像，请先准备 OCR 资源，或明确跳过扫描页识别。")
        );
    }
    let skipped_scans = if detect { 0 } else { scan.image_pages.len() };
    let limit = match text(&policy["tier"]) {
        "eco" => 2,
        "performance" => 8,
        _ => 4,
    };
    let max_pages = pdf["max_pages_per_part"]
        .as_u64()
        .unwrap_or(limit)
        .clamp(1, limit) as usize;
    let pieces = groups(&selected, max_pages, |n| {
        ocr && scan.image_pages.contains(&n)
    });
    let total_parts = pieces.len();
    if !conf.translation.no_auto_extract_glossary {
        emit(
            json!({"type":"progress_update","stage":"Extract Terms","overall_progress":1,
            "stage_progress":0,"stage_current":0,"stage_total":1,"part_index":1,"total_parts":total_parts}),
        );
        let native: Vec<_> = pieces
            .iter()
            .filter(|g| g.engine == "native")
            .flat_map(|g| g.pages.iter().copied())
            .collect();
        let inflight = policy["api_inflight_limit"]
            .as_u64()
            .unwrap_or(8)
            .clamp(1, 128);
        let term_workers = term_concurrency(tr, workers, inflight);
        sessions.warm_for_pages(Arc::clone(&doc), native, term_workers);
    } else {
        sessions.warm();
    }
    let mut result = output::Pages::new(
        Arc::clone(&doc),
        pdf["only_include_translated_page"] == true,
        scan.turns,
    );
    let source = pdf_ops::IndexedSource::new(doc, scan.code_fonts);
    let mut done = 0;
    let total = selected.len();
    let mut left_in_source = 0usize;
    for (index, mut group) in pieces.into_iter().enumerate() {
        check(&cancel)?;
        group.target = work.path().join(format!("c{index}.pdf"));
        let count = group.pages.len();
        let send = emit.clone();
        let forward: Emit = Arc::new(move |event| {
            if let Some(n) = event["overall_progress"].as_f64() {
                let pct = 2.
                    + 94. * (done as f64 + count as f64 * n.clamp(0., 100.) / 100.)
                        / (total as f64);
                let stage = match text(&event["stage"]) {
                    "Read Text Pages" => "Page Layout",
                    "OCR Image Pages" => "Scanned OCR",
                    "Typeset Text Pages" | "Render Image Pages" => "Typeset",
                    _ => "Translate",
                };
                send(
                    json!({"type":"progress_update","overall_progress":pct,"stage":stage,
                    "part_index":index+1,"total_parts":total_parts,
                    "stage_progress":event["stage_progress"].as_f64().unwrap_or(n),
                    "stage_current":event["stage_current"].as_u64().unwrap_or(0),
                    "stage_total":event["stage_total"].as_u64().unwrap_or(1)}),
                );
            }
        });
        let mut make = |g: &Group| -> Result<Box<dyn ChunkDriver>, BridgeError> {
            if g.engine == "ocr" {
                Ok(Box::new(OcrChunkDriver::from_indexed(
                    &conf,
                    &source,
                    g.clone(),
                )?))
            } else {
                Ok(Box::new(TextChunkDriver::from_indexed(
                    &conf,
                    &source,
                    g.clone(),
                )?))
            }
        };
        let mut chunks = own_engine::run_groups(
            &sessions,
            std::slice::from_ref(&group),
            &mut make,
            ignore,
            &cancel,
            &forward,
        )?;
        let chunk = chunks.pop().context("丢失排版分组")?;
        if let Some(delta) = chunk.extra.get("token_usage") {
            add_usage(&mut usage, delta);
        }
        let stat = |name: &str| chunk.extra.get(name).and_then(Value::as_u64).unwrap_or(0);
        ensure!(
            stat("failed_paragraphs") == 0,
            Public(
                failure
                    .get()
                    .copied()
                    .unwrap_or("部分段落未取得有效译文，请检查渠道和模型调用记录后重试。")
            )
        );
        ensure!(
            stat("lost_placeholders") == 0,
            Public("译文缺少公式占位符，未发布不完整的 PDF，请重试或更换模型。")
        );
        left_in_source += chunk.unplaced.values().map(|v| v.len()).sum::<usize>();
        let translated = chunk.doc.as_deref().context("缺少已排版页面")?;
        if let Some(trace) = &trace {
            trace.group(index, translated)?;
        }
        result.append(&group.pages, translated)?;
        done += count;
    }
    check(&cancel)?;
    emit(
        json!({"type":"progress_update","stage":"Save PDF","overall_progress":97,
        "part_index":total_parts,"total_parts":total_parts,"stage_current":0,"stage_total":1,"stage_progress":0}),
    );
    drop(source);
    let mut outputs = result
        .finish(out, pdf, &cancel)
        .context(Public("无法写入 PDF，请检查输出目录和磁盘空间。"))?;
    if tr["save_auto_extracted_glossary"] == true
        && let Some(session) = sessions.session()
        && let Some(csv) = session.extracted_glossary_csv()
    {
        let path = out.join("auto_extracted_glossary.csv");
        files::atomic_bytes(&path, csv.as_bytes())?;
        outputs["glossary"] = json!(path);
    }
    emit(
        json!({"type":"progress_end","stage":"Save PDF","overall_progress":100,
        "part_index":total_parts,"total_parts":total_parts,"stage_current":1,"stage_total":1,"stage_progress":100}),
    );
    Ok(
        json!({"type":"finish","outputs":outputs,"extraction_complete":!INCOMPLETE_TERMS.load(Ordering::Relaxed),
        "unplaced_lines":left_in_source,"skipped_scans":skipped_scans,"token_usage":usage,
        "debug_dir":trace.as_ref().map(|d| &d.folder),
        "total_valid_character_count":counts.map(|v|v.0),
        "total_valid_text_token_count":counts.map(|v|v.1),
        "layout_cache_hits":layout::hits(),"peak_rss_bytes":peak_rss(),"total_seconds":started.elapsed().as_secs_f64()}),
    )
}

/// Limit retained scratch memory between layout/OCR calls in this dedicated
/// process. With the adaptive glibc thresholds several short-lived prefetch
/// threads can each leave a 64 MiB heap behind after their pages are done.
/// Preserve explicit tuning (including inherited application-wide settings).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_worker_heap() {
    if std::env::var("GLIBC_TUNABLES").is_ok_and(|v| v.contains("glibc.malloc.")) {
        return;
    }
    for (name, option, value) in [
        ("MALLOC_ARENA_MAX", libc::M_ARENA_MAX, 2),
        (
            "MALLOC_MMAP_THRESHOLD_",
            libc::M_MMAP_THRESHOLD,
            1024 * 1024,
        ),
        (
            "MALLOC_TRIM_THRESHOLD_",
            libc::M_TRIM_THRESHOLD,
            2 * 1024 * 1024,
        ),
    ] {
        if std::env::var_os(name).is_none() {
            // SAFETY: The standalone worker is still single-threaded. All
            // arguments are supported glibc integer constants and sizes. A
            // rejected tuning hint leaves the corresponding system default.
            unsafe { libc::mallopt(option, value) };
        }
    }
}

pub fn run() -> Result<()> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    tune_worker_heap();
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut data = Vec::new();
    io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_until(b'\n', &mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "工作进程请求过大");
    let boot: Value = serde_json::from_slice(&data)?;
    drop(data);
    let nonce = text(&boot["event_nonce"]);
    ensure!(
        nonce.len() == 48 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "缺少事件令牌"
    );
    let prefix = format!("PDF2ZH_EVENT {nonce} ");
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = cancel.clone();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0]);
        signal.store(true, Ordering::Relaxed);
    });
    let signal = cancel.clone();
    let emit: Emit = Arc::new(move |event| {
        let mut out = io::stdout().lock();
        if writeln!(out, "{prefix}{event}")
            .and_then(|_| out.flush())
            .is_err()
        {
            signal.store(true, Ordering::Relaxed);
        }
    });
    emit(json!({"type":"startup","stage":"Rust 解析与排版"}));
    let interval = boot["settings"]["report_interval"].as_f64().unwrap_or(0.1);
    let result = events::with_progress(
        emit.clone(),
        interval,
        std::time::Duration::from_secs(20),
        |send| translate(&boot, send, cancel.clone()),
    );
    match result {
        Ok(finish) => emit(finish),
        Err(error) => {
            let message = if cancel.load(Ordering::Relaxed) {
                "任务已取消。"
            } else if let Some(msg) = error.downcast_ref::<Public>() {
                msg.0
            } else if let Some(cause) = error.downcast_ref::<BridgeError>() {
                match cause.error_type() {
                    "MissingGlyph" => "当前字体无法完整显示译文，请检查目标语言或更换主字体。",
                    "AssetMissing" => "缺少排版资源，请先准备资源。",
                    "OSError" => "读写 PDF 或排版资源失败，请检查目录权限和磁盘空间。",
                    _ => "翻译引擎执行失败，请检查排版资源、翻译服务和输入文件。",
                }
            } else {
                "翻译引擎执行失败，请检查排版资源、翻译服务和输入文件。"
            };
            emit(json!({"type":"error","error":message}));
        }
    }
    emit(Value::Null);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn worker_peak_is_resident_bytes_since_exec() {
        assert_eq!(
            high_water_mark("VmSize: 987 kB\nVmHWM:\t120 kB\nVmRSS: 76 kB"),
            Some(122880)
        );
        assert_eq!(high_water_mark("VmHWM: 20 MB"), None);
        assert_eq!(high_water_mark("VmRSS: 90 kB"), None);
        assert_eq!(high_water_mark("VmHWM: 18446744073709551615 kB"), None);
    }

    #[test]
    fn usage_is_summed_per_channel_over_all_chunks() {
        let mut value = json!({});
        add_usage(
            &mut value,
            &json!({"main":{"prompt":9, "total":10}, "term":{"total":7}}),
        );
        add_usage(&mut value, &json!({"main":{"prompt":30, "total":34}}));
        assert_eq!(value["main"]["total"], 44);
        assert_eq!(value["term"]["total"], 7);
        assert_eq!(value["main"]["prompt"], 39);
        assert_eq!(value["term"]["completion"], 0);
    }
    #[test]
    fn zero_term_pool_inherits_body_pool_before_the_tier_cap() {
        for (raw, expected) in [
            (json!(null), 4),
            (json!(0), 4),
            (json!(1), 1),
            (json!(19), 8),
        ] {
            assert_eq!(
                term_concurrency(&json!({"term_pool_max_workers":raw}), 4, 8),
                expected
            );
        }
    }
    #[test]
    fn bounded_chunks_keep_original_order() {
        let chunks = groups(&[1, 2, 4, 5, 8, 9, 10], 2, |n| n == 4 || n == 5);
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].pages, [1, 2]);
        assert_eq!(chunks[1].engine, "ocr");
        assert_eq!(chunks[2].pages, [8, 9]);
        assert_eq!(chunks[3].pages, [10]);
    }
}
