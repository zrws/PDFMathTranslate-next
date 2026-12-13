//! Built as a separate bin of the pinned Brayer checkout. No config files or
//! credentials on the command line. The controller owns publishing and retries.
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
fn translate(boot: &Value, nonce: &str, cancel: &AtomicBool) -> Option<Value> {
    let settings = &boot["settings"];
    let tr = &settings["translation"];
    let pdf = &settings["pdf"];
    let t = &settings["translate_engine_settings"];
    let policy = &boot["policy"];
    let src = PathBuf::from(field(boot, "file")?);
    let out = PathBuf::from(field(tr, "output")?);
    if !src.is_absolute()
        || !out.is_absolute()
        || pdf["no_mono"] != true
        || pdf["no_dual"] != false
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
            min_text_length: tr["min_text_length"].as_i64()?,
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
    let result = document::run_document(
        &src,
        &config,
        &out.join("brayer-work"),
        &options,
        &emit,
        cancel,
    )
    .ok()?;
    let report = &result.report;
    if report["checked"] != true
        || report["bad_pages"].as_array()?.len() != 0
        || report["notdef_glyphs"] != 0
        || report["unplaced_lines"] != 0
        || result.deliverable.parent() != Some(out.as_path())
        || !result.deliverable.is_file()
    {
        return None;
    }
    let mut outputs = json!({"dual":result.deliverable});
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
fn main() {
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
    let event = match translate(&boot, &nonce, &cancel) {
        Some(outputs) => json!({"type":"finish","outputs":outputs,
            "extraction_complete":!brayer::engine::translator::INCOMPLETE_TERMS.load(std::sync::atomic::Ordering::Relaxed)}),
        None => {
            json!({"type":"error","error":"Rust 排版未通过检查，未自动保存。请使用兼容引擎重试。"})
        }
    };
    send(&nonce, event);
    send(&nonce, Value::Null);
    std::process::exit(0);
}
