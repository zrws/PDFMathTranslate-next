//! A queued job freezes its non-secret inputs. On retry only credentials are
//! taken from the current channel and the separate term extractor. A remote
//! layout destination also needs to be authorized by the current settings.
use super::{Conflict, apply_common, config, effective, profile, schema, terms, vault};
use crate::{
    control::Store,
    files::{directory, fingerprint},
    pages,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

const MAIN: &str = "translate_engine_settings";
const TERM: &str = "term_extraction_engine_settings";
const INVALID: Conflict = Conflict("原任务的配置快照已损坏或不完整，请重新导入 PDF。");
const MOVED: Conflict =
    Conflict("渠道地址已变更，无法用当前密钥重试旧地址。请使用当前渠道创建新任务。");
const CHANGED: Conflict = Conflict("原渠道的引擎类型已改变，请恢复该渠道或重新导入 PDF。");
const LAYOUT_CHANGED: Conflict =
    Conflict("远程排版地址已变更或无效。请确认排版设置后，使用当前设置创建新任务。");

fn validate_pages(file: &Value, spec: &str) -> Result<()> {
    let total = file["page_count"]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .context("文档页数无效。")?;
    pages::select(spec, total)?;
    Ok(())
}

fn destination(store: &Store, payload: &Value, file: &Value) -> Result<(Value, Value)> {
    let prefs = &super::live(store)["prefs"];
    let mode = payload
        .get("save_mode")
        .or_else(|| prefs.get("save_mode"))
        .and_then(Value::as_str)
        .unwrap_or("custom");
    let path = if mode == "source" {
        file["source_directory"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("无法确定源文件目录，请重新从本地导入 PDF。")?
    } else {
        ensure!(mode == "custom", "请选择有效的保存方式。");
        let selected = payload
            .get("export_dir")
            .map(|v| v.as_str().context("保存目录无效。"))
            .transpose()?;
        selected
            .filter(|v| !v.is_empty())
            .or_else(|| prefs["download_dir"].as_str())
            .context("请选择有效的保存目录。")?
    };
    Ok((json!(mode), json!(directory(path)?)))
}

fn freeze(home: &Path, mut options: Value, mut model: Value) -> Result<(Value, Value)> {
    super::strip_launch_paths(&mut model);
    model["translation"]["output"] = Value::Null;
    options["glossary_fingerprints"] = terms::freeze(home, &mut model)?;
    let mut snapshot = model.clone();
    options["credential_fields"] = vault::scrub(&mut snapshot, true).into();
    options["settings_fingerprint"] = json!(fingerprint(&snapshot));
    options["settings_snapshot"] = snapshot;
    Ok((options, model))
}

fn restore_engine(
    cfg: &Value,
    snapshot: &mut Value,
    fields: &[Value],
    section: &str,
    e: &schema::Engine,
) -> Result<()> {
    let fresh = e.detail(cfg, section == TERM)?;
    let frozen = &mut snapshot[section];
    ensure!(frozen["translate_engine_type"] == e.name, CHANGED);
    if let Some(field) = e.url
        && e.key.is_some()
    {
        let origin = |detail: &Value| json!({"service":e.name,"base_url":detail[field]});
        ensure!(
            profile::same_origin(&origin(frozen), &origin(&fresh))?,
            MOVED
        );
    }
    // Never follow arbitrary credential paths from history. Only the engine's
    // own secret fields may be restored. Executables come from local TOML.
    for name in e.defaults.as_object().unwrap().keys() {
        if vault::secret(name) {
            ensure!(
                fields.contains(&json!([section, name])) && frozen[name].is_null(),
                INVALID
            );
            frozen[name] = fresh[name].clone();
        } else if matches!(
            name.as_str(),
            "clitranslator_command" | "clitranslator_postprocess_command" | "claude_code_path"
        ) {
            frozen[name] = fresh[name].clone();
        }
    }
    Ok(())
}

fn restore(store: &Store, file: &Value, options: &Value) -> Result<(Value, Value)> {
    let mut snapshot = options["settings_snapshot"].clone();
    ensure!(
        snapshot.is_object() && options["settings_fingerprint"] == fingerprint(&snapshot),
        INVALID
    );
    let fields = options["credential_fields"].as_array().context(INVALID)?;
    let selected = &options["engine"];
    let e = schema::engine(selected["service"].as_str().context(INVALID)?)?;
    let data = &super::live(store)["channels"];
    let row = profile::find(data, options["channel_id"].as_str().context(INVALID)?)?;
    ensure!(row["service"] == e.name, CHANGED);
    if row["secret"].as_str().is_some_and(|s| !s.is_empty()) {
        ensure!(profile::same_origin(row, selected)?, MOVED);
    }
    let mut cfg = config(store)?;
    if let Some(previous) = schema::layout_address(&snapshot["translation"]["rpc_doclayout"])
        .map_err(|_| LAYOUT_CHANGED)?
    {
        let current = schema::layout_address(&cfg["translation"]["rpc_doclayout"])
            .map_err(|_| LAYOUT_CHANGED)?;
        ensure!(current == Some(previous), LAYOUT_CHANGED);
    }
    profile::bind(&store.home, &mut cfg, data, row)?;
    restore_engine(&cfg, &mut snapshot, fields, MAIN, e)?;
    if !snapshot[TERM].is_null() {
        let term = schema::engine(
            options["term_credential_provider"]
                .as_str()
                .context(INVALID)?,
        )?;
        ensure!(term.llm, INVALID);
        restore_engine(&cfg, &mut snapshot, fields, TERM, term)?;
    }
    ensure!(
        snapshot["translation"].is_object()
            && snapshot["basic"].is_object()
            && snapshot["pdf"].is_object(),
        INVALID
    );
    validate_pages(file, snapshot["pdf"]["pages"].as_str().unwrap_or_default())?;
    terms::verify(&store.home, options)?;
    schema::validate(&mut snapshot)?;
    Ok((options.clone(), snapshot))
}

pub fn task(
    store: &Store,
    file: &Value,
    payload: &Value,
    original: Option<&Value>,
) -> Result<(Value, Value)> {
    ensure!(
        payload.get("rpc_doclayout").is_none(),
        "仅可在本机设置中更改远程排版地址。"
    );
    if let Some(old) = original {
        return restore(store, file, &old["options"]);
    }
    let mut cfg = config(store)?;
    apply_common(&mut cfg, payload)?;
    let channels = &super::live(store)["channels"];
    let channel_id = payload
        .get("channel_id")
        .map(|v| v.as_str().context("渠道标识无效。"))
        .transpose()?;
    let row = match channel_id.filter(|s| !s.is_empty()) {
        Some(id) => profile::find(channels, id)?,
        None => profile::active(channels)?,
    };
    let revision = row["revision"].as_u64().unwrap_or(1);
    if let Some(expected) = payload.get("channel_revision") {
        ensure!(
            expected.as_u64() == Some(revision),
            Conflict("渠道配置已改变，其余文件仍保留，请核对后重新提交。")
        );
    }
    let pages = payload
        .get("pages")
        .map(|v| v.as_str().context("页码范围需为文本，留空表示全部页面。"))
        .transpose()?
        .unwrap_or_default();
    validate_pages(file, pages)?;
    let (mode, directory) = destination(store, payload, file)?;
    cfg["pdf"]["pages"] = if pages.trim().is_empty() {
        Value::Null
    } else {
        json!(pages)
    };
    profile::bind(&store.home, &mut cfg, channels, row)?;
    let model = schema::model(&cfg)?;
    let tr = &model["translation"];
    let mut options = json!({
        "lang_in":tr["lang_in"],"lang_out":tr["lang_out"],"pages":pages,
        "no_dual":model["pdf"]["no_dual"],"no_mono":model["pdf"]["no_mono"],
        "auto_term_extraction":tr["no_auto_extract_glossary"]!=true,
        "watermark_output_mode":model["pdf"]["watermark_output_mode"],
        "save_mode":mode,"source_directory":file["source_directory"].as_str().unwrap_or_default(),
        "auto_export":payload["auto_export"]==true,"export_dir":directory,
        "resource_policy":effective(&super::live(store)["prefs"])?,
        "engine":{"service":row["service"],"base_url":row["base_url"],"model":row["model"]},
        "channel_id":row["id"],"channel_name":row["name"],"channel_revision":revision,
        "term_credential_provider":model[TERM]["translate_engine_type"],
    });
    super::task_fields(&model, &mut options);
    freeze(&store.home, options, model)
}
