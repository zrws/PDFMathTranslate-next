//! Built as a separate bin of the pinned Brayer checkout. No config files or
//! credentials on the command line. The controller owns publishing and retries.
mod navigation;
use brayer::engine::{config, document, engines, protocol::Emit};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

fn send(nonce: &str, event: Value) {
    let _ = writeln!(io::stdout().lock(), "PDF2ZH_EVENT {nonce} {event}");
}
fn field(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().filter(|s| !s.is_empty()).map(String::from)
}
fn translate(
    boot: &Value,
    nonce: &str,
    cancel: &AtomicBool,
    failure: &mut Option<String>,
) -> Option<Value> {
    let settings = &boot["settings"];
    let tr = &settings["translation"];
    let pdf = &settings["pdf"];
    let t = &settings["translate_engine_settings"];
    let policy = &boot["policy"];
    let src = PathBuf::from(field(boot, "file")?);
    let out = PathBuf::from(field(tr, "output")?);
    let mono = !pdf["no_mono"].as_bool()?;
    let dual = !pdf["no_dual"].as_bool()?;
    if !src.is_absolute()
        || !out.is_absolute()
        || !(mono || dual)
        || pdf["pages"].as_str().is_some_and(|s| !s.is_empty())
        || tr["lang_in"] != "en"
        || tr["lang_out"] != "zh-CN"
        || t["translate_engine_type"] != "OpenAICompatible"
    {
        return None;
    }
    let endpoint = field(t, "openai_compatible_base_url")?;
    let url = reqwest::Url::parse(&endpoint).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || !(url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))))
    {
        return None;
    }
    let engine = engines::resolve(engines::by_flag("openaicompatible")?, t.as_object()?).ok()?;
    if engine.base_url.as_deref()?.trim_end_matches('/') != endpoint.trim_end_matches('/')
        || engine.api_key.is_empty()
    {
        return None;
    }
    let extract = !tr["no_auto_extract_glossary"].as_bool()?;
    let glossary = field(tr, "glossaries");
    if let Some(ref csv) = glossary {
        let path = PathBuf::from(csv);
        if extract
            || path != out.join("auto_extracted_glossary.csv")
            || !path.is_file()
            || path.is_symlink()
            || csv.contains([',', ';'])
        {
            return None;
        }
    }
    let min_text_length = tr["min_text_length"].as_i64().filter(|&n| n >= 0)?;
    let ignore = tr["ignore_cache"].as_bool()?;
    let qps = tr["qps"]
        .as_i64()?
        .min(policy["api_qps_cap"].as_i64()?)
        .clamp(1, 64);
    let workers = policy["api_inflight_limit"].as_i64()?.clamp(1, 128);
    let config = config::Settings {
        basic: Default::default(),
        configured_engine: "openaicompatible".into(),
        config_file: PathBuf::new(),
        engine,
        translation: config::TranslationSettings {
            lang_in: "en".into(),
            lang_out: "zh-CN".into(),
            qps,
            pool_max_workers: Some(
                tr["pool_max_workers"]
                    .as_i64()
                    .unwrap_or(workers)
                    .clamp(1, workers),
            ),
            ignore_cache: ignore,
            min_text_length,
            glossaries: glossary,
            no_auto_extract_glossary: !extract,
        },
        pdf: config::PdfSettings {
            no_mono: true,
            no_dual: false,
            watermark_output_mode: "no_watermark".into(),
            translate_table_text: pdf["translate_table_text"].as_bool()?,
            ..Default::default()
        },
    };
    let options = document::Options {
        output_dir: Some(out.clone()),
        ignore_cache: ignore,
        resume: false,
        repair_rounds: 0,
        ..Default::default()
    };
    let key = nonce.to_owned();
    let emit: Emit = Arc::new(move |v| {
        if let Some(n) = v["overall_progress"].as_f64() {
            let stage = match v["stage"].as_str() {
                Some("Read Text Pages") => "Parse PDF",
                Some("Typeset Text Pages") => "Typeset",
                _ => "Translate",
            };
            send(
                &key,
                json!({"type":"progress_update","overall_progress":n,"stage":stage}),
            );
        }
    });
    send(
        nonce,
        json!({"type":"progress_start","stage":"Parse PDF","overall_progress":0}),
    );
    brayer::engine::translator::DESKTOP_MONO.set(mono).ok()?;
    let source = brayer::pdf::Document::load(&src).ok()?;
    if navigation::preflight(&source).is_none() {
        if nonce == "native" {
            send(
                nonce,
                json!({"type":"error","error":"当前原生引擎无法保留文档中的批注、链接或书签。请改用兼容引擎。"}),
            );
        }
        return None;
    }
    let result = match document::run_document(
        &src,
        &config,
        &out.join("brayer-work"),
        &options,
        &emit,
        cancel,
    ) {
        Ok(result) => result,
        // Only forward our own location diagnostic. Other errors may contain provider data.
        Err(brayer::engine::errors::BridgeError::Engine(err))
            if err.error_type == "MissingTextReply" || err.error_type == "ParagraphLedger" =>
        {
            *failure = Some(err.message);
            return None;
        }
        Err(_) => return None,
    };
    let report = &result.report;
    if report["unplaced_lines"].as_u64().is_some_and(|n| n > 0) {
        *failure = Some("部分译文无法排入页面，未发布文件。".into());
        return None;
    }
    if report["checked"] != true
        || report["chunks"].as_array()?.is_empty()
        || report["chunks"]
            .as_array()?
            .iter()
            .any(|chunk| chunk["engine"] == "native" && chunk["placeholder_errors"] != 0)
        || report["action"] != "ok"
        || report["mangled_identifiers"] != 0
        || report["duplicated"] != 0
        || report["picture_lines"] != 0
        || report["bad_pages"].as_array()?.len() != 0
        || report["notdef_glyphs"] != 0
        || report["unplaced_lines"] != 0
        || result.deliverable.parent() != Some(out.as_path())
        || !result.deliverable.is_file()
    {
        return None;
    }
    let mut outputs = json!({});
    if dual {
        let target = out.join("translated.dual.pdf");
        navigation::finish(&source, &result.deliverable, &target, true)?;
        outputs["dual"] = json!(target);
    }
    if mono {
        use brayer::engine::pdf_ops::Pages;
        let path = PathBuf::from(report["run_dir"].as_str()?).join("merged.mono.pdf");
        let mut single = Pages::open_with_lines(&path, false).ok()?;
        let mut paired = Pages::open_with_lines(&result.deliverable, false).ok()?;
        if single.is_empty() || single.len() != paired.len() {
            return None;
        }
        for page in 1..=single.len() {
            let a = single.rect(page);
            let b = paired.rect(page);
            if !(a[2] > a[0]
                && a[3] > a[1]
                && (2. * (a[2] - a[0]) - (b[2] - b[0])).abs() < 0.01
                && (a[3] - a[1] - (b[3] - b[1])).abs() < 0.01)
            {
                return None;
            }
        }
        let target = out.join("translated.mono.pdf");
        navigation::finish(&source, &path, &target, false)?;
        outputs["mono"] = json!(target);
    }
    if extract {
        let term_file = PathBuf::from(report["run_dir"].as_str()?).join("terms.csv");
        if term_file.is_file() {
            let target = out.join("auto_extracted_glossary.csv");
            let data = std::fs::read(term_file).ok()?;
            let mut file = std::fs::File::create_new(&target).ok()?;
            file.write_all(&data).ok()?;
            file.sync_all().ok()?;
            outputs["glossary"] = json!(target);
        }
    }
    Some(outputs)
}
// The CLI shares the desktop translation path but needs no Python controller.
// Input: one JSON object on stdin. Keep provider credentials off argv.
fn standalone(failure: &mut Option<String>) -> Option<Value> {
    let mut line = String::new();
    io::stdin().read_line(&mut line).ok()?;
    let options: Value = serde_json::from_str(&line).ok()?;
    if options.as_object()?.keys().any(|k| {
        !matches!(
            k.as_str(),
            "input" | "output" | "mode" | "base_url" | "model" | "api_key" | "min_text_length"
        )
    }) {
        return None;
    }
    let src = PathBuf::from(field(&options, "input")?)
        .canonicalize()
        .ok()?;
    let dest = PathBuf::from(field(&options, "output")?);
    let mode = field(&options, "mode")?;
    if !src.is_file() || !dest.is_absolute() || !matches!(mode.as_str(), "dual" | "mono" | "both") {
        return None;
    }
    let min_text_length = match options.get("min_text_length") {
        None => 5,
        Some(value) => value.as_i64().filter(|&n| n >= 0)?,
    };
    let endpoint = field(&options, "base_url")?;
    let model = field(&options, "model")?;
    let key = field(&options, "api_key")?;
    // Reserve a fresh working directory. On failure no result is published.
    std::fs::create_dir(&dest).ok()?;
    let work = dest.join("work");
    std::fs::create_dir(&work).ok()?;
    let nonce = "native";
    let boot = json!({
        "file": src,
        "policy": {"api_qps_cap": 4, "api_inflight_limit": 4},
        "settings": {
            "translate_engine_settings": {
                "translate_engine_type": "OpenAICompatible",
                "openai_compatible_api_key": key,
                "openai_compatible_base_url": endpoint,
                "openai_compatible_model": model
            },
            "translation": {
                "output": work, "lang_in":"en", "lang_out":"zh-CN",
                "qps":4, "min_text_length":min_text_length, "no_auto_extract_glossary":true,
                "ignore_cache":true
            },
            "pdf": {"no_mono":mode=="dual", "no_dual":mode=="mono", "translate_table_text":true}
        }
    });
    brayer::engine::translator::DESKTOP_NONCE
        .set(nonce.into())
        .ok()?;
    let mut outputs = translate(&boot, nonce, &AtomicBool::new(false), failure)?;
    let stage = dest.join("staging");
    let published = dest.join("result");
    std::fs::create_dir(&stage).ok()?;
    for kind in ["mono", "dual"] {
        if let Some(path) = outputs[kind].as_str() {
            let name = format!("{kind}.pdf");
            std::fs::rename(path, stage.join(&name)).ok()?;
            outputs[kind] = json!(published.join(name));
        }
    }
    std::fs::rename(stage, published).ok()?;
    Some(outputs)
}

// Model-free native page inventory. Do not write document text to stdout.
fn inspect() -> Option<()> {
    let file = PathBuf::from(std::env::args_os().nth(2)?);
    let mut doc = brayer::engine::pdf_ops::Pages::open(&file).ok()?;
    if doc.is_empty() {
        return None;
    }
    for number in 1..=doc.len() {
        let rect = doc.rect(number);
        if !rect.iter().all(|v| v.is_finite()) || rect[2] <= rect[0] || rect[3] <= rect[1] {
            return None;
        }
        let chars = doc
            .text(number)
            .chars()
            .filter(|c| !c.is_whitespace())
            .count();
        let lines = doc.lines(number).len();
        println!(
            "{}",
            json!({"page":number,"rect":rect,"characters":chars,"lines":lines})
        );
    }
    Some(())
}

fn main() {
    let mut failure = None;
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--inspect")) {
        if inspect().is_none() {
            eprintln!("Could not inspect PDF");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--native")) {
        match standalone(&mut failure) {
            Some(outputs) => send("native", json!({"type":"finish","outputs":outputs})),
            None => {
                if let Some(message) = failure {
                    send("native", json!({"type":"error","error":message}));
                }
                eprintln!(
                    "Native translation failed. Check input, assets, provider and output directory."
                );
                std::process::exit(1);
            }
        }
        return;
    }
    let mut lines = io::stdin().lock().lines();
    let Some(boot) = lines
        .next()
        .and_then(Result::ok)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    else {
        return;
    };
    drop(lines);
    let Some(nonce) = field(&boot, "event_nonce")
        .filter(|n| n.len() == 48 && n.bytes().all(|x| x.is_ascii_hexdigit()))
    else {
        return;
    };
    brayer::engine::translator::DESKTOP_NONCE
        .set(nonce.clone())
        .ok();
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = cancel.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        signal.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    send(&nonce, json!({"type":"startup","stage":"Rust 解析与排版"}));
    let event = match translate(&boot, &nonce, &cancel, &mut failure) {
        Some(outputs) => json!({"type":"finish","outputs":outputs,
            "extraction_complete":!brayer::engine::translator::INCOMPLETE_TERMS.load(std::sync::atomic::Ordering::Relaxed)}),
        None => {
            json!({"type":"error","error":failure.as_deref().unwrap_or("Rust 排版未通过检查，未自动保存。请使用兼容引擎重试。")})
        }
    };
    send(&nonce, event);
    send(&nonce, Value::Null);
    std::process::exit(0);
}
