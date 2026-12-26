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
    formula_rule::FormulaRule,
    glossary::GlossaryEntry,
    ocr_engine::OcrChunkDriver,
    own_engine::{self, Sessions},
    pdf_ops,
    protocol::Emit,
    shared::{ChunkDriver, Group},
    text_engine::TextChunkDriver,
    translator::INCOMPLETE_TERMS,
};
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

/// DetectScannedFile uses the selected pages and an inclusive 80%
/// threshold. Without optional OCR models a cover should not block the
/// rest of a paper. Count preserved image pages in the final warning.
fn use_ocr(
    selected: usize,
    images: usize,
    skip: bool,
    requested: bool,
    available: impl FnOnce() -> bool,
) -> Result<bool> {
    if images == 0 || skip && !requested {
        return Ok(false);
    }
    if available() {
        return Ok(true);
    }
    ensure!(
        !requested && images * 5 < selected * 4,
        Public("所选页面包含扫描图像，请先准备 OCR 资源，或明确跳过扫描页识别。")
    );
    Ok(false)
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
    let pattern = |key: &str| -> Result<Option<FormulaRule>> {
        pdf[key]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(FormulaRule::new)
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
        lang_out: lang_out.clone(),
        min_length: min_length as usize,
        primary_font: text(&tr["primary_font_family"]).to_owned(),
        tables,
        rich_text: pdf["disable_rich_text_translate"] != true && !compatible && !workaround,
        image_ocr: (scan || workaround) && has_ocr(),
        // Keep the user-supplied role and its established prompts unchanged.
        title_context: can_prompt && text(&tr["custom_system_prompt"]).trim().is_empty(),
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

/// PageCountStrategy splits the original document before applying the page
/// selection. A part keeps its number even if earlier parts have no work.
/// The engine sees only one bounded, homogeneous group at a time.
#[derive(Debug, Clone, Copy)]
struct Position {
    part: usize,
    group: usize,
    before: usize,
    selected: usize,
}

impl Position {
    fn overall(self, total_parts: usize, count: usize, progress: f64) -> f64 {
        // Each logical part has equal weight, including a short last part.
        // Keep a little room for the document-wide preflight and final save.
        let start = if self.part == 1 { 2. } else { 0. };
        let end = if self.part == total_parts { 96. } else { 100. };
        let done = self.before as f64 + count as f64 * progress.clamp(0., 100.) / 100.;
        let within = start + (end - start) * done / self.selected as f64;
        (100. * (self.part - 1) as f64 + within) / total_parts as f64
    }
}

fn part_width(page_count: usize, requested: Option<u64>) -> usize {
    requested
        .filter(|&n| n != 0)
        .unwrap_or(page_count as u64)
        .min(page_count as u64) as usize
}

fn groups(
    selected: &[usize],
    part_size: usize,
    limit: usize,
    mut ocr: impl FnMut(usize) -> bool,
) -> Vec<(Position, Group)> {
    let mut result = Vec::<(Position, Group)>::new();
    let part = |page: usize| (page - 1) / part_size + 1;
    for pages in selected.chunk_by(|&a, &b| part(a) == part(b)) {
        let first = result.len();
        for (before, &page) in pages.iter().enumerate() {
            let engine = if ocr(page) { "ocr" } else { "native" };
            if before == 0
                || result
                    .last()
                    .is_none_or(|(_, g)| g.pages.len() >= limit || g.engine != engine)
            {
                result.push((
                    Position {
                        part: part(page),
                        group: result.len() - first + 1,
                        before,
                        selected: pages.len(),
                    },
                    Group {
                        engine: engine.to_owned(),
                        pages: Vec::new(),
                        target: Default::default(),
                        context: Default::default(),
                        reused: None,
                        revision: Default::default(),
                    },
                ));
            }
            result.last_mut().unwrap().1.pages.push(page);
        }
    }
    result
}

// Later native groups may contain labels read by OCR. Keep the shared
// deduplication tables through the last such group, including sparse ranges.
fn last_recognition(pieces: &[(Position, Group)], last_picture: Option<usize>) -> Option<usize> {
    pieces.iter().rposition(|(_, group)| {
        group.engine == "ocr" || last_picture.is_some_and(|page| group.pages.contains(&page))
    })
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

/// Keep the CSV private until all requested PDFs have been written. Dropping
/// a pending file on cancellation or error removes it without replacing any
/// previous export. csv::Writer buffers the records itself.
fn stage_glossary(
    out: &Path,
    batches: Vec<Arc<Vec<GlossaryEntry>>>,
    cancel: &AtomicBool,
) -> Result<Option<tempfile::NamedTempFile>> {
    if batches.is_empty() {
        return Ok(None);
    }
    check(cancel)?;
    let mut tmp = tempfile::NamedTempFile::new_in(out)?;
    {
        // Match BabelDOC's utf-8-sig files so Windows spreadsheet readers
        // recognize multilingual entries when opened directly.
        tmp.write_all(b"\xef\xbb\xbf")?;
        let mut writer = csv::Writer::from_writer(tmp.as_file_mut());
        writer.write_record(["source", "target", "tgt_lng"])?;
        for rows in batches {
            for entry in rows.iter() {
                check(cancel)?;
                writer.write_record([
                    entry.source.as_str(),
                    entry.target.as_str(),
                    entry.target_language.as_deref().unwrap_or(""),
                ])?;
            }
        }
        writer.flush()?;
    }
    tmp.as_file().sync_all()?;
    Ok(Some(tmp))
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

    let mut doc =
        pdf_ops::load_pdf(src).context(Public("无法解析 PDF，请检查是否加密或文件已损坏。"))?;
    let page_count = doc.get_pages().len();
    ensure!(
        page_count <= brayer::pdf::edit::MAX_DUAL_PAGES,
        Public("命令行和 API 支持最多 100,000 页的 PDF。")
    );
    let selected = pages::select_for_translation(text(&pdf["pages"]), page_count)
        .context(Public("所选页码无效或超出 PDF 范围。"))?;
    let part_size = part_width(page_count, pdf["max_pages_per_part"].as_u64());
    let total_parts = page_count.div_ceil(part_size);
    let percent = 1.0 / total_parts as f64;
    emit(
        json!({"type":"progress_start","stage":"Parse PDF","overall_progress":0,
        "stage_progress":0,"stage_current":0,"stage_total":1,"part_index":1,"total_parts":total_parts}),
    );
    let (scan, counts) =
        source_counts::prepare(&mut doc, &selected, boot["count_source_text"] == true)
            .context(Public("无法读取所选 PDF 页面的内容。"))?;
    let doc = Arc::new(doc);
    check(&cancel)?;
    let image_pages = scan.image_pages.len();
    let ocr = use_ocr(
        selected.len(),
        image_pages,
        conf.pdf.skip_scanned_detection,
        pdf["ocr_workaround"] == true || conf.pdf.auto_enable_ocr_workaround,
        has_ocr,
    )?;
    let skipped_scans = if ocr { 0 } else { image_pages };
    let limit = match text(&policy["tier"]) {
        "eco" => 2,
        "performance" => 8,
        _ => 4,
    };
    let pieces = groups(&selected, part_size, limit, |n| {
        ocr && scan.image_pages.contains(&n)
    });
    let last_ocr = last_recognition(&pieces, scan.last_picture_page);
    let last_extraction = if !conf.translation.no_auto_extract_glossary {
        emit(
            json!({"type":"progress_update","stage":"Extract Terms","overall_progress":percent,
            "stage_progress":0,"stage_current":0,"stage_total":1,"part_index":1,"total_parts":total_parts}),
        );
        let filtered = desktop::terms_after_layout();
        let native = if filtered {
            // Load the user glossary and worker budget, but no unfiltered
            // source. Later groups share terms from earlier groups.
            Vec::new()
        } else {
            pieces
                .iter()
                .filter(|(_, g)| g.engine == "native")
                .flat_map(|(_, g)| g.pages.iter().copied())
                .collect()
        };
        let inflight = policy["api_inflight_limit"]
            .as_u64()
            .unwrap_or(8)
            .clamp(1, 128);
        let term_workers = term_concurrency(tr, workers, inflight);
        sessions.warm_for_pages(Arc::clone(&doc), native, term_workers);
        if filtered {
            pieces.len().checked_sub(1)
        } else {
            // Warmup covers native prose. On text-only files release its
            // fingerprints after the first group as soon as warmup finishes.
            Some(last_ocr.unwrap_or(0))
        }
    } else {
        sessions.warm();
        None
    };
    let mut result = output::Pages::new(
        Arc::clone(&doc),
        pdf["only_include_translated_page"] == true,
        scan.turns,
    );
    let source = pdf_ops::IndexedSource::new(doc, scan.code_fonts);
    let last_group = pieces.len().checked_sub(1);
    let mut left_in_source = 0usize;
    for (index, (position, mut group)) in pieces.into_iter().enumerate() {
        check(&cancel)?;
        group.target = work.path().join(format!("c{index}.pdf"));
        let count = group.pages.len();
        let send = emit.clone();
        let forward: Emit = Arc::new(move |event| {
            if let Some(n) = event["overall_progress"].as_f64() {
                let pct = position.overall(total_parts, count, n);
                let stage = match text(&event["stage"]) {
                    "Read Text Pages" => "Page Layout",
                    "OCR Image Pages" => "Scanned OCR",
                    "Typeset Text Pages" | "Render Image Pages" => "Typeset",
                    _ => "Translate",
                };
                send(
                    json!({"type":"progress_update","overall_progress":pct,"stage":stage,
                    "part_index":position.part,"total_parts":total_parts,"group_index":position.group,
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
        let mut chunks = own_engine::run_groups_with_read_complete(
            &sessions,
            std::slice::from_ref(&group),
            &mut make,
            ignore,
            &cancel,
            &forward,
            &mut || {
                // Inference sessions are process-local. Release their weights
                // before waiting for the last model replies and writing PDFs.
                if last_ocr == Some(index) {
                    brayer::engine::ocr_engine::shutdown();
                }
                if last_group == Some(index) {
                    brayer::engine::shared::shutdown();
                }
            },
        )?;
        if last_extraction == Some(index)
            && let Some(session) = sessions.session()
        {
            session.finish_term_extraction();
        }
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
            trace.group(position.part, position.group, translated)?;
        }
        for (number, rows) in chunk.link_placements {
            result.note_links(number, rows);
        }
        result.append(&group.pages, translated)?;
    }
    check(&cancel)?;
    emit(
        json!({"type":"progress_update","stage":"Save PDF","overall_progress":100.0 - 3.0 * percent,
        "part_index":total_parts,"total_parts":total_parts,"stage_current":0,"stage_total":1,"stage_progress":0}),
    );
    drop(source);
    let batches = if tr["save_auto_extracted_glossary"] == true {
        sessions
            .session()
            .map(|session| session.extracted_glossary_batches())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    // Release the provider's SQLite pages, HTTP clients and glossary indexes
    // before assembling the output PDFs. Only the term rows survive this drop.
    drop(sessions);
    let glossary = stage_glossary(out, batches, &cancel)
        .context(Public("无法写入术语表，请检查输出目录和磁盘空间。"))?;
    let mut outputs = result
        .finish(out, pdf, &cancel)
        .context(Public("无法写入 PDF，请检查输出目录和磁盘空间。"))?;
    if let Some(csv) = glossary {
        let path = out.join("auto_extracted_glossary.csv");
        files::persist_staged(csv, &path)
            .context(Public("无法发布术语表，请检查文件占用和目录权限。"))?;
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

/// The parent normally owns and reaps the worker process group. SIGKILL
/// bypasses its Drop impl on Unix. A closed stdin alone is not enough to
/// infer this: the normal shutdown handshake also closes that pipe.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct SupervisedGroup {
    parent: libc::pid_t,
    group: libc::pid_t,
}

#[cfg(unix)]
impl SupervisedGroup {
    fn from_request(boot: &Value) -> Result<Option<Self>> {
        let Some(parent) = boot["supervisor_pid"].as_u64() else {
            // A manually invoked worker may share a shell pipeline.
            return Ok(None);
        };
        let parent = libc::pid_t::try_from(parent)?;
        // SAFETY: these calls only query this process and take no pointers.
        let (actual, group) = unsafe { (libc::getppid(), libc::getpgrp()) };
        ensure!(parent > 0 && parent == actual, "上级进程已退出");
        ensure!(
            group > 1 && group as u32 == std::process::id(),
            "无法确认工作进程组"
        );
        Ok(Some(Self { parent, group }))
    }

    fn reap_if_orphaned(self) {
        // SAFETY: only signal our own dedicated group, while we are
        // still its live leader. No PID can be recycled underneath us.
        unsafe {
            if libc::getppid() != self.parent && libc::getpgrp() == self.group {
                libc::kill(-self.group, libc::SIGKILL);
            }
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
    #[cfg(unix)]
    let supervised = SupervisedGroup::from_request(&boot)?;
    let signal = cancel.clone();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0]);
        // Closing the last writer can precede reparenting. Keep checking
        // until the worker exits, even when blocked in a native library.
        // No polling during normal translation.
        signal.store(true, Ordering::Relaxed);
        #[cfg(unix)]
        if let Some(group) = supervised {
            loop {
                group.reap_if_orphaned();
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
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
                    "FormulaRuleLimit" => {
                        "公式规则匹配超出安全限制，请简化自定义字体或字符规则后重试。"
                    }
                    "MissingGlyph" => "当前字体无法完整显示译文，请检查目标语言或更换主字体。",
                    "AssetMissing" => "缺少排版资源，请先准备资源。",
                    #[cfg(windows)]
                    "RuntimeLoadError" => {
                        "无法加载 ONNX Runtime。请完整解压或重新安装程序，并安装或修复 Microsoft Visual C++ x64 运行库。"
                    }
                    #[cfg(not(windows))]
                    "RuntimeLoadError" => {
                        "无法加载 ONNX Runtime。请检查随包动态库是否完整、是否与系统兼容，以及 PDF2ZH_ORT_DYLIB 设置。"
                    }
                    "RemoteLayoutError" => {
                        "远程版面分析失败。请检查服务地址和状态，或清空远程版面分析地址后使用本地模型。"
                    }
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
    #[cfg(unix)]
    if let Some(group) = supervised {
        group.reap_if_orphaned();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glossary_export_is_streamed_in_order_and_only_published_after_success() -> Result<()> {
        use brayer::engine::glossary::Glossary;

        let folder = tempfile::tempdir()?;
        let out = folder.path();
        let path = out.join("auto_extracted_glossary.csv");
        fs::write(&path, "previous")?;
        let cancel = AtomicBool::new(false);
        assert!(stage_glossary(out, Vec::new(), &cancel)?.is_none());
        assert_eq!(fs::read_dir(out)?.count(), 1);

        let native = GlossaryEntry::new("Gauss, Carl", "姓名含有\"引号\"", None);
        let ocr = GlossaryEntry::new("OCR", "两行\n文字", Some("zh-CN".into()));
        let glossary = Glossary::new("export", [native.clone(), ocr.clone()]);
        let expected = format!("\u{feff}{}", glossary.to_csv());
        let batches = || vec![Arc::new(vec![native.clone()]), Arc::new(vec![ocr.clone()])];
        let pending = stage_glossary(out, batches(), &cancel)?.unwrap();
        assert_eq!(pending.path().parent(), Some(out));
        assert_eq!(fs::read_to_string(pending.path())?, expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                pending.as_file().metadata()?.permissions().mode() & 0o077,
                0
            );
        }
        assert_eq!(fs::read_to_string(&path)?, "previous");
        drop(pending); // The PDF stage failed.
        assert!(stage_glossary(out, batches(), &AtomicBool::new(true)).is_err());
        assert_eq!(fs::read_dir(out)?.count(), 1);
        assert_eq!(fs::read_to_string(&path)?, "previous");

        let pending = stage_glossary(out, batches(), &cancel)?.unwrap();
        files::persist_staged(pending, &path)?;
        assert_eq!(fs::read_to_string(&path)?, expected);
        assert!(pdfmath_core::jobs::valid(expected.as_bytes(), "zh-CN"));
        assert_eq!(
            Glossary::for_matching(&path, "zh-CN")?.entries,
            glossary.entries
        );
        assert_eq!(fs::read_dir(out)?.count(), 1);
        Ok(())
    }

    #[test]
    fn failed_glossary_publish_removes_the_staged_file() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let target = folder.path().join("auto_extracted_glossary.csv");
        fs::create_dir(&target)?;
        let rows = Arc::new(vec![GlossaryEntry::new("value", "数值", None)]);
        let pending = stage_glossary(folder.path(), vec![rows], &AtomicBool::new(false))?.unwrap();
        let tmp = pending.path().to_owned();
        assert!(files::persist_staged(pending, &target).is_err());
        assert!(!tmp.exists());
        assert!(target.is_dir());
        Ok(())
    }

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
    fn optional_ocr_observes_the_legacy_scanned_page_threshold() -> Result<()> {
        assert!(!use_ocr(1, 0, false, false, || unreachable!())?);
        assert!(!use_ocr(2, 1, false, false, || false)?);
        assert!(!use_ocr(4, 3, false, false, || false)?);
        assert!(use_ocr(5, 4, false, false, || false).is_err());
        assert!(use_ocr(1, 1, false, false, || false).is_err());
        assert!(use_ocr(20, 1, false, true, || false).is_err());
        assert!(use_ocr(3, 1, false, false, || true)?);
        assert!(use_ocr(3, 1, true, true, || true)?);
        assert!(!use_ocr(1, 1, true, false, || unreachable!())?);
        Ok(())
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
    fn image_term_state_covers_late_native_labels_and_interleaved_scans() {
        let mixed = groups(&[1, 2, 4, 5, 8, 9, 10], 10, 2, |n| n == 4 || n == 5);
        assert_eq!(last_recognition(&mixed, None), Some(1));
        assert_eq!(last_recognition(&mixed, Some(1)), Some(1));
        assert_eq!(last_recognition(&mixed, Some(8)), Some(2));
        let native = groups(&[1, 8, 10], 3, 2, |_| false);
        assert_eq!(last_recognition(&native, None), None);
        assert_eq!(last_recognition(&native, Some(8)), Some(1));
    }

    #[test]
    fn bounded_chunks_keep_original_order() {
        let chunks = groups(&[1, 2, 4, 5, 8, 9, 10], 10, 2, |n| n == 4 || n == 5);
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].1.pages, [1, 2]);
        assert_eq!(chunks[1].1.engine, "ocr");
        assert_eq!(chunks[2].1.pages, [8, 9]);
        assert_eq!(chunks[3].1.pages, [10]);
        // A single logical part still reports progress between groups.
        let mut previous = 0.;
        for (i, (position, group)) in chunks.iter().enumerate() {
            assert_eq!(position.part, 1);
            assert_eq!(position.group, i + 1);
            for step in [25., 100.] {
                let next = position.overall(1, group.pages.len(), step);
                assert!(next > previous && next < 100.);
                previous = next;
            }
        }
        assert_eq!(previous, 96.);
    }

    #[test]
    fn page_count_strategy_is_independent_of_the_memory_limit() {
        let pages: Vec<_> = (1..=101).collect();
        for (requested, total) in [
            (None, 1),
            (Some(0), 1),
            (Some(1), 101),
            (Some(50), 3),
            (Some(100), 2),
            (Some(u64::MAX), 1),
        ] {
            let width = part_width(pages.len(), requested);
            assert_eq!(pages.len().div_ceil(width), total);
            for limit in [2, 4, 8] {
                let pieces = groups(&pages, width, limit, |_| false);
                let mut all = vec![];
                for (position, group) in pieces {
                    assert!(group.pages.len() <= limit);
                    for &page in &group.pages {
                        assert_eq!((page - 1) / width + 1, position.part);
                        all.push(page);
                    }
                    if position.before + group.pages.len() == position.selected {
                        let end = position.overall(total, group.pages.len(), 100.);
                        let expected = if position.part == total {
                            100. - 4. / total as f64
                        } else {
                            100. * position.part as f64 / total as f64
                        };
                        assert!((end - expected).abs() < 1e-8);
                    }
                }
                assert_eq!(all, pages);
            }
        }
    }

    #[test]
    fn sparse_pages_and_ocr_switches_keep_original_part_numbers() {
        let pages = [41, 42, 48, 49, 50, 101];
        let batches = groups(&pages, 50, 4, |n| n == 48);
        let positions: Vec<_> = batches
            .iter()
            .map(|(p, g)| (p.part, p.group, p.before, p.selected, g.pages.clone()))
            .collect();
        assert_eq!(
            positions,
            [
                (1, 1, 0, 5, vec![41, 42]),
                (1, 2, 2, 5, vec![48]),
                (1, 3, 3, 5, vec![49, 50]),
                (3, 1, 0, 1, vec![101]),
            ]
        );
        assert_eq!(batches[2].0.overall(3, 2, 100.), 100. / 3.);
        assert_eq!(batches[3].0.overall(3, 1, 0.), 200. / 3.);
    }
}
