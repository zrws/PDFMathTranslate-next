//! Web settings for the optional term service and engine-specific options.
//! The editable list is intentionally explicit. New engine fields, especially
//! executable arguments and endpoints, are never exposed by default.
use super::{
    Conflict, profile,
    schema::{self, ENGINES, Engine},
    vault,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

fn allowed(field: &str) -> bool {
    matches!(
        field,
        "num_predict"
            | "ali_domains"
            | "azure_openai_api_version"
            | "clitranslator_timeout"
            | "siliconflow_enable_thinking"
            | "siliconflow_send_enable_thinking_param"
            | "deepseek_thinking_mode"
            | "deepseek_reasoning_effort"
            | "openai_timeout"
            | "openai_temperature"
            | "openai_reasoning_effort"
            | "openai_send_temprature"
            | "openai_send_reasoning_effort"
            | "openai_compatible_timeout"
            | "openai_compatible_temperature"
            | "openai_compatible_reasoning_effort"
            | "openai_compatible_send_temperature"
            | "openai_compatible_send_reasoning_effort"
            | "aliyun_dashscope_temperature"
            | "aliyun_dashscope_send_temperature"
            | "aliyun_dashscope_timeout"
    ) || field.ends_with("_enable_json_mode")
}

fn options(detail: &Value) -> Value {
    let mut value = json!({});
    for (name, field) in detail.as_object().unwrap() {
        if allowed(name) {
            value[name] = field.clone();
        }
    }
    value
}

pub(super) fn guide(e: &Engine) -> Value {
    let defaults = options(e.defaults);
    let mut types = json!({});
    for key in defaults.as_object().unwrap().keys() {
        types[key] = json!(schema::field_type(key));
    }
    json!({
        "endpoint":e.url.is_some(),"model":e.model.is_some(),"key":e.key.is_some(),
        "probe":e.probe,"defaultUrl":e.default_url,"defaultModel":e.model.and_then(|f|e.defaults[f].as_str()).unwrap_or_default(),
        "defaults":defaults,"types":types,
    })
}

pub(super) fn describe(
    home: &Path,
    channels: &Value,
    mut cfg: Value,
    value: &mut Value,
) -> Result<()> {
    let main = schema::engine(value["service"].as_str().unwrap_or_default())?;
    value["provider_options"] = options(&main.detail(&cfg, false)?);
    value["term_services"] = ENGINES
        .iter()
        .filter(|e| e.llm)
        .map(|e| json!(e.name))
        .collect();
    let term = schema::term_engine(&cfg);
    value["term_service"] = json!(term.map(|e| e.name).unwrap_or_default());
    value["term_model"] = json!("");
    value["term_base_url"] = json!("");
    value["term_api_key_set"] = json!(false);
    value["term_provider_options"] = json!({});
    if let Some(e) = term {
        vault::inject_legacy(home, channels, &mut cfg)?;
        let detail = e.detail(&cfg, true)?;
        let get = |key: Option<&str>| key.and_then(|k| detail[k].as_str()).unwrap_or_default();
        value["term_model"] = json!(get(e.model));
        value["term_base_url"] = json!(profile::base_url(e, get(e.url))?);
        value["term_api_key_set"] = json!(!get(e.key).is_empty());
        value["term_provider_options"] = options(&detail);
    }
    Ok(())
}

fn update_fields(e: &Engine, cfg: &mut Value, term: bool, fields: &Value) -> Result<()> {
    let prefix = if term { "term_" } else { "" };
    for (key, value) in fields.as_object().context("引擎参数格式无效。")? {
        ensure!(
            allowed(key) && e.defaults.get(key).is_some(),
            "引擎参数不属于可编辑字段。"
        );
        let valid = match schema::field_type(key) {
            "int" => value.is_i64(),
            "bool" => value.is_boolean(),
            "str" => value.is_string(),
            _ => false,
        };
        ensure!(value.is_null() || valid, "引擎参数 {key} 类型无效。");
        cfg[format!("{prefix}{}", e.section)][format!("{prefix}{key}")] = if value.is_null() {
            e.defaults[key].clone()
        } else {
            value.clone()
        };
    }
    Ok(())
}

pub(super) fn apply(
    home: &Path,
    cfg: &mut Value,
    channels: &mut Value,
    payload: &Value,
) -> Result<()> {
    if let Some(fields) = payload.get("provider_options") {
        update_fields(schema::selected(cfg), cfg, false, fields)?;
    }
    if ![
        "term_service",
        "term_api_key",
        "term_base_url",
        "term_model",
        "term_provider_options",
    ]
    .iter()
    .any(|&k| payload.get(k).is_some())
    {
        return Ok(());
    }
    let old = schema::term_engine(cfg);
    let previous = old.map(|e| e.name).unwrap_or_default();
    let service = payload
        .get("term_service")
        .map_or(Ok(previous), |v| v.as_str().context("提词引擎无效。"))?;
    let key = payload
        .get("term_api_key")
        .map(|v| {
            v.as_str()
                .filter(|s| profile::valid_field(s, 8192))
                .context("提词密钥格式无效。")
        })
        .transpose()?;
    if service.is_empty() {
        ensure!(
            key.is_none_or(str::is_empty)
                && ["term_base_url", "term_model"]
                    .iter()
                    .all(|k| payload.get(*k).is_none_or(|v| v == ""))
                && payload
                    .get("term_provider_options")
                    .is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty())),
            "请先选择提词引擎。"
        );
        if key.is_some()
            && let Some(e) = old
        {
            vault::update_term(home, channels, cfg, e, "")?;
        }
        for engine in ENGINES.iter().filter(|e| e.llm) {
            cfg[format!("term_{}", engine.flag)] = json!(false);
        }
        return Ok(());
    }
    let e = schema::engine(service)?;
    ensure!(e.llm, "提词引擎必须支持大语言模型。");
    let detail = e.detail(cfg, true)?;
    let current = e.url.and_then(|u| detail[u].as_str()).unwrap_or_default();
    let raw = payload
        .get("term_base_url")
        .map_or(Ok(current), |v| v.as_str().context("提词地址无效。"))?;
    let base = profile::base_url(e, raw)?;
    let changed = !profile::same_origin(
        &json!({"service":service,"base_url":current}),
        &json!({"service":service,"base_url":base}),
    )?;
    let has_key = |e: &Engine| -> Result<bool> {
        let item = e.detail(cfg, true)?;
        Ok(e.key
            .is_some_and(|k| item[k].as_str().is_some_and(|s| !s.is_empty())))
    };
    if key.is_none() {
        let service_changed = previous != service && old.map(has_key).transpose()?.unwrap_or(false);
        ensure!(
            !service_changed && (!changed || !has_key(e)?),
            Conflict("提词服务商或主机已改变，请重新输入密钥或明确清除已存密钥。")
        );
    }
    for engine in ENGINES.iter().filter(|e| e.llm) {
        cfg[format!("term_{}", engine.flag)] = json!(engine.name == service);
    }
    let section = format!("term_{}", e.section);
    if let Some(field) = e.url {
        cfg[&section][format!("term_{field}")] = json!(base);
    }
    if let Some(v) = payload.get("term_model") {
        let name = v
            .as_str()
            .filter(|s| profile::valid_field(s, 256))
            .context("提词模型格式无效。")?;
        if let Some(field) = e.model {
            cfg[&section][format!("term_{field}")] = json!(name.trim());
        } else {
            ensure!(name.is_empty(), "此引擎不支持自定义提词模型。");
        }
    }
    if let Some(key) = key {
        vault::update_term(home, channels, cfg, e, key)?;
    }
    if let Some(fields) = payload.get("term_provider_options") {
        update_fields(e, cfg, true, fields)?;
    }
    Ok(())
}
