//! Compatibility with config.v3.toml, desktop channels and task snapshots.
//! Only the worker model contains plaintext credentials. All API responses
//! are built from explicit fields, never from the raw config or channel data.
mod advanced;
mod custom;
mod jobs;
mod migrate;
mod probe;
mod profile;
mod schema;
mod terms;
mod vault;

use crate::{
    control::{Store, policy},
    files::directory,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::fmt;

pub(crate) use custom::read_custom;
pub use jobs::task;
pub(crate) use migrate::legacy_web_config;
pub use migrate::recover;
pub use probe::probe;
pub(crate) use profile::read_local_config;
pub use profile::{
    activate, active_config, channels, delete_channel, draft_probe, initialize, save_channel,
};
pub(crate) use schema::normalize_partial;
pub use schema::{
    defaults, field_type, model, normalize_lang, read_config, services, validate_model,
};
pub(crate) use terms::relocate_snapshot;
pub use terms::{
    delete_glossary, delete_glossary_page, delete_glossary_stream, glossary, glossary_page,
    glossary_search_page, glossary_stream, upload_glossary, upload_glossary_page,
    upload_glossary_stream,
};

/// The worker never opens the launcher configuration or browser login files.
/// Do not replicate these paths in every stdin frame and frozen task.
pub(crate) fn strip_launch_paths(model: &mut Value) {
    model["config_file"] = Value::Null;
    model["basic"]["input_files"] = json!([]);
    for key in ["generate_offline_assets", "restore_offline_assets"] {
        model["basic"][key] = Value::Null;
    }
    for key in ["auth_file", "welcome_page"] {
        model["gui_settings"][key] = Value::Null;
    }
}

/// Apply the current redaction rules even to snapshots from older services.
pub fn redact_snapshot(snapshot: &mut Value) {
    vault::scrub(snapshot, true);
    if schema::layout_address(&snapshot["translation"]["rpc_doclayout"]).is_err() {
        snapshot["translation"]["rpc_doclayout"] = Value::Null;
    }
}

#[derive(Debug)]
pub struct Conflict(pub &'static str);
impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Conflict {}

fn live(store: &Store) -> &Value {
    store.session.as_ref().unwrap_or(&store.state)
}

fn config(store: &Store) -> Result<Value> {
    if let Some(session) = &store.session {
        return Ok(session["config"].clone());
    }
    schema::complete(read_config(&migrate::config_path(&store.home)?)?)
}

/// A web launch may include one-off CLI arguments and credentials. Keep this
/// overlay separate from Store::state, which is periodically written to disk.
pub fn session(store: &mut Store, raw: &Value) -> Result<()> {
    let mut cfg = schema::complete(raw.clone())?;
    cfg.as_object_mut().unwrap().remove("web_ui_language");
    cfg["basic"]["input_files"] = json!([]);
    let active = profile::active(&store.state["channels"])?;
    let mut row = profile::migrated_profile(&store.home, &cfg, schema::selected(&cfg))?;
    for key in ["id", "name", "revision"] {
        row[key] = active[key].clone();
    }
    let entries = vault::scrub(&mut cfg, false);
    let secrets = if entries.is_empty() {
        String::new()
    } else {
        vault::seal(&store.home, &serde_json::to_string(&entries)?)?
    };
    let channels = json!({"profiles":[row],"active_id":active["id"],"legacy_secrets":secrets,"legacy_origins":vault::origins(&cfg)});
    let mut prefs = store.state["prefs"].clone();
    prefs["requested_qps"] = cfg["translation"]["qps"].clone();
    effective(&prefs)?;
    let external = custom::target(&store.home, &cfg)?;
    store.session =
        Some(json!({"config":cfg, "prefs":prefs,"channels":channels,"external":external}));
    Ok(())
}

fn effective(prefs: &Value) -> Result<Value> {
    let tier = prefs["resource_tier"]
        .as_str()
        .context("无效的资源档位。")?;
    let qps = prefs["requested_qps"]
        .as_u64()
        .filter(|n| (1..=1000).contains(n))
        .context("QPS 需为 1–1000 的整数。")?;
    policy(tier, qps)
}

const SWITCHES: [(&str, &str); 16] = [
    ("pdf", "use_alternating_pages_dual"),
    ("pdf", "dual_translate_first"),
    ("pdf", "only_include_translated_page"),
    ("pdf", "translate_table_text"),
    ("pdf", "auto_enable_ocr_workaround"),
    ("pdf", "disable_rich_text_translate"),
    ("pdf", "split_short_lines"),
    ("translation", "ignore_cache"),
    ("translation", "save_auto_extracted_glossary"),
    ("pdf", "skip_clean"),
    ("pdf", "enhance_compatibility"),
    ("pdf", "skip_scanned_detection"),
    ("pdf", "ocr_workaround"),
    ("pdf", "no_merge_alternating_line_numbers"),
    ("pdf", "no_remove_non_formula_lines"),
    ("pdf", "skip_formula_offset_calculation"),
];

const EXTRA_FIELDS: [(&str, &str); 9] = [
    ("translation", "min_text_length"),
    ("translation", "term_qps"),
    ("translation", "term_pool_max_workers"),
    ("pdf", "max_pages_per_part"),
    ("pdf", "short_line_split_factor"),
    ("pdf", "non_formula_line_iou_threshold"),
    ("pdf", "figure_table_protection_threshold"),
    ("pdf", "formular_font_pattern"),
    ("pdf", "formular_char_pattern"),
];

fn task_fields(cfg: &Value, dest: &mut Value) {
    for (section, field) in SWITCHES.into_iter().chain(EXTRA_FIELDS) {
        dest[field] = cfg[section][field].clone();
    }
}

pub fn get(store: &Store) -> Result<Value> {
    let cfg = config(store)?;
    let tr = &cfg["translation"];
    // An old URL containing credentials must remain editable (clear/replace)
    // without ever forwarding the unvalidated string to a client.
    let layout = schema::layout_address(&tr["rpc_doclayout"]);
    let layout_invalid = layout.is_err();
    let layout = layout.unwrap_or_default();
    let pdf = &cfg["pdf"];
    let prefs = &live(store)["prefs"];
    let selected = profile::public(profile::active(&live(store)["channels"])?);
    let mut guides = json!({});
    for e in schema::ENGINES.iter() {
        guides[e.name] = advanced::guide(e);
    }
    let mut value = json!({
        "version":env!("CARGO_PKG_VERSION"),"services":services(),"channel_guides":guides,
        "active_channel_id":selected["id"],"active_channel_name":selected["name"],
        "active_channel_revision":selected["revision"], "api_key_set":selected["api_key_set"],
        "service":selected["service"],"base_url":selected["base_url"],"model":selected["model"],
        "resource_tier":prefs["resource_tier"],"requested_qps":prefs["requested_qps"],
        "effective_policy":effective(prefs)?, "auto_update":prefs["auto_update"].as_bool().unwrap_or(true),
        "qps":tr["qps"],"pool_max_workers":tr["pool_max_workers"],
        "primary_font_family":tr["primary_font_family"].as_str().unwrap_or_default(),
        "custom_system_prompt":tr["custom_system_prompt"].as_str().unwrap_or_default(),
        "rpc_doclayout":layout.unwrap_or_default(),"rpc_doclayout_enabled":layout.is_some(),
        "rpc_doclayout_invalid":layout_invalid,
        "lang_in":normalize_lang(tr["lang_in"].as_str().unwrap_or_default()),
        "lang_out":normalize_lang(tr["lang_out"].as_str().unwrap_or_default()),
        "ui_lang":cfg["gui_settings"]["ui_lang"],
        "pages":pdf["pages"].as_str().unwrap_or_default(),"no_mono":pdf["no_mono"],"no_dual":pdf["no_dual"],
        "auto_term_extraction":tr["no_auto_extract_glossary"]!=true,
        "watermark_output_mode":pdf["watermark_output_mode"],
        "glossaries":tr["glossaries"].as_str().unwrap_or_default(),
    });
    task_fields(&cfg, &mut value);
    advanced::describe(&store.home, &live(store)["channels"], cfg, &mut value)?;
    Ok(value)
}

fn apply_common(cfg: &mut Value, payload: &Value) -> Result<()> {
    ensure!(payload.is_object(), "设置输入无效。");
    for (section, name) in SWITCHES {
        if let Some(value) = payload.get(name) {
            ensure!(value.is_boolean(), "设置 {name} 需为开关值。");
            cfg[section][name] = value.clone();
        }
    }
    for (section, name) in EXTRA_FIELDS {
        if let Some(value) = payload.get(name) {
            let valid = match name {
                "min_text_length" => value.is_u64(),
                "term_pool_max_workers" => value.is_null() || value.is_u64(),
                "term_qps" | "max_pages_per_part" => {
                    value.is_null() || value.as_u64().is_some_and(|n| n > 0)
                }
                "formular_font_pattern" | "formular_char_pattern" => {
                    value.is_null() || value.is_string()
                }
                _ => value.as_f64().is_some_and(|n| n >= 0.0),
            };
            ensure!(valid, "设置 {name} 格式或范围不正确。");
            cfg[section][name] = if value == "" {
                Value::Null
            } else {
                value.clone()
            };
        }
    }
    for name in ["lang_in", "lang_out"] {
        if let Some(value) = payload.get(name) {
            let code = normalize_lang(value.as_str().context("语言选项必须为文本。")?);
            if !code.is_empty() {
                cfg["translation"][name] = json!(code);
            }
        }
    }
    for name in ["no_dual", "no_mono", "auto_term_extraction", "auto_export"] {
        if let Some(value) = payload.get(name) {
            let flag = value.as_bool().context("输出与术语选项需为开关值。")?;
            match name {
                "auto_term_extraction" => {
                    cfg["translation"]["no_auto_extract_glossary"] = json!(!flag)
                }
                "auto_export" => (),
                _ => cfg["pdf"][name] = json!(flag),
            }
        }
    }
    if let Some(mode) = payload.get("watermark_output_mode") {
        ensure!(
            matches!(mode.as_str(), Some("watermarked" | "no_watermark" | "both")),
            "无效的水印模式。"
        );
        cfg["pdf"]["watermark_output_mode"] = mode.clone();
    }
    if let Some(mode) = payload.get("save_mode") {
        ensure!(
            matches!(mode.as_str(), Some("source" | "custom")),
            "请选择有效的保存方式。"
        );
    }
    Ok(())
}

fn apply_channels(store: &Store, payload: &Value, cfg: &mut Value) -> Result<Value> {
    let mut channels = live(store)["channels"].clone();
    let active = profile::active(&channels)?;
    let selected = if let Some(channel) = payload.get("channel") {
        ensure!(channel.is_object(), "渠道配置无效。");
        profile::edit(&store.home, &mut channels, channel)?
    } else if ["service", "model", "base_url", "api_key"]
        .iter()
        .any(|k| payload.get(*k).is_some())
    {
        // Compatibility with clients predating named channels.
        let mut draft = profile::public(active);
        if let Some(service) = payload.get("service")
            && service != &active["service"]
        {
            let e = schema::engine(service.as_str().unwrap_or_default())?;
            draft["service"] = service.clone();
            draft["model"] = json!(
                e.model
                    .and_then(|k| e.defaults[k].as_str())
                    .unwrap_or_default()
            );
            draft["base_url"] = json!(e.default_url);
        }
        for key in ["model", "base_url", "api_key"] {
            if let Some(v) = payload.get(key) {
                draft[key] = if v.is_null() { json!("") } else { v.clone() };
            }
        }
        profile::edit(&store.home, &mut channels, &draft)?
    } else {
        active.clone()
    };
    channels["active_id"] = selected["id"].clone();
    profile::bind(&store.home, cfg, &channels, &selected)?;
    Ok(channels)
}

pub fn put(store: &mut Store, payload: &Value) -> Result<Value> {
    if payload.get("expected_channel_id").is_some()
        || payload.get("expected_channel_revision").is_some()
    {
        let row = profile::active(&live(store)["channels"])?;
        ensure!(
            payload["expected_channel_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && row["id"] == id)
                && payload["expected_channel_revision"].as_u64()
                    == Some(row["revision"].as_u64().unwrap_or(1)),
            Conflict("当前渠道或配置版本已改变，请刷新设置后重新保存。")
        );
    }
    let mut cfg = config(store)?;
    apply_common(&mut cfg, payload)?;
    // This setting authorizes sending page images. Never accept it as a
    // per-document override in apply_common().
    if let Some(v) = payload.get("rpc_doclayout") {
        cfg["translation"]["rpc_doclayout"] = json!(schema::layout_address(v)?);
    }
    let mut prefs = live(store)["prefs"].clone();
    if let Some(v) = payload.get("qps") {
        prefs["requested_qps"] = v.clone();
        cfg["translation"]["qps"] = v.clone();
    }
    for key in ["resource_tier", "save_mode"] {
        if let Some(v) = payload.get(key) {
            prefs[key] = v.clone();
        }
    }
    effective(&prefs)?;
    if let Some(v) = payload.get("auto_update") {
        ensure!(v.is_boolean(), "自动更新偏好需为开关值。");
        prefs["auto_update"] = v.clone();
    }
    if let Some(v) = payload.get("download_dir") {
        let dir = directory(v.as_str().context("保存路径必须为文本。")?)?;
        ensure!(!dir.try_exists()? || dir.is_dir(), "保存位置必须是文件夹。");
        prefs["download_dir"] = json!(dir);
    }
    if let Some(v) = payload.get("pool_max_workers") {
        ensure!(
            v.is_null() || v.as_u64().is_some_and(|n| (1..=1024).contains(&n)),
            "并发线程数需在 1–1024 之间。"
        );
        cfg["translation"]["pool_max_workers"] = v.clone();
    }
    if let Some(v) = payload.get("primary_font_family") {
        cfg["translation"]["primary_font_family"] =
            schema::font(v.as_str().context("字体名称无效。")?)?;
    }
    for (section, key) in [
        ("translation", "custom_system_prompt"),
        ("gui_settings", "ui_lang"),
    ] {
        if let Some(v) = payload.get(key) {
            ensure!(v.is_string(), "设置 {key} 必须为文本。");
            cfg[section][key] = v.clone();
        }
    }
    let mut channels = apply_channels(store, payload, &mut cfg)?;
    advanced::apply(&store.home, &mut cfg, &mut channels, payload)?;
    model(&cfg)?;
    migrate::commit(store, cfg, prefs, channels)?;
    store.emit("settings.updated", json!({"changed":true}));
    get(store)
}

#[cfg(test)]
mod tests;
