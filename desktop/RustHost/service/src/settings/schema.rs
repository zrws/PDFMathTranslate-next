//! The original config.v3.toml is also the CLI interchange format.
//! defaults.json contains the shared sections of CLIEnvSettingsModel and the
//! engine defaults in TRANSLATION_ENGINE_METADATA order (config/model.py and
//! config/translate_engine_model.py). Term sections use the same schema.
use anyhow::{Context, Result, bail, ensure};
use brayer::engine::formula_rule::{FormulaRule, RuleError};
use regex::Regex;
use serde_json::{Value, json};
use std::{fs, path::Path, sync::LazyLock};

pub(super) const MAX_TOML: u64 = 8 * 1024 * 1024;
const TYPE: &str = "translate_engine_type";
static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("defaults.json")).expect("invalid built-in configuration")
});

pub(super) struct Engine {
    pub name: &'static str,
    pub flag: String,
    pub section: String,
    pub defaults: &'static Value,
    pub llm: bool,
    pub key: Option<&'static str>,
    pub url: Option<&'static str>,
    pub model: Option<&'static str>,
    pub default_url: &'static str,
    pub probe: bool,
}

impl Engine {
    fn from(detail: &'static Value) -> Self {
        let name = detail[TYPE].as_str().unwrap();
        let flag = name.to_ascii_lowercase();
        let field = |suffix: &str| {
            detail
                .as_object()
                .unwrap()
                .keys()
                .find(|s| s.ends_with(suffix))
                .map(String::as_str)
        };
        let key = match name {
            "DeepL" => Some("deepl_auth_key"),
            "AnythingLLM" | "Dify" => field("_apikey"),
            "TencentMechineTranslation" => Some("tencentcloud_secret_key"),
            _ => field("_api_key"),
        };
        let url = match name {
            "Ollama" | "Xinference" => field("_host"),
            "AnythingLLM" | "Dify" => field("_url"),
            "Azure" => Some("azure_endpoint"),
            _ => field("_base_url"),
        };
        let default_url = match name {
            "OpenAI" => "https://api.openai.com/v1",
            "DeepSeek" => "https://api.deepseek.com/v1",
            "Groq" => "https://api.groq.com/openai/v1",
            "Grok" => "https://api.x.ai/v1",
            "Ollama" => "http://127.0.0.1:11434",
            "ModelScope" => "https://api-inference.modelscope.cn/v1",
            "Zhipu" => "https://open.bigmodel.cn/api/paas/v4",
            "Gemini" => "https://generativelanguage.googleapis.com/v1beta/openai",
            _ => url.and_then(|k| detail[k].as_str()).unwrap_or_default(),
        };
        let probe = matches!(
            name,
            "OpenAI"
                | "DeepSeek"
                | "SiliconFlow"
                | "Groq"
                | "Grok"
                | "Ollama"
                | "AliyunDashScope"
                | "QwenMt"
                | "OpenAICompatible"
                | "ModelScope"
                | "Zhipu"
                | "Gemini"
        );
        Self {
            name,
            section: format!("{flag}_detail"),
            flag,
            defaults: detail,
            llm: detail["support_llm"] == "yes",
            key,
            url,
            model: field("_model"),
            default_url,
            probe,
        }
    }

    pub fn detail(&self, config: &Value, term: bool) -> Result<Value> {
        let section = if term {
            format!("term_{}", self.section)
        } else {
            self.section.clone()
        };
        let mut result = self.defaults.clone();
        for (name, field) in result.as_object_mut().unwrap() {
            if matches!(name.as_str(), TYPE | "support_llm") {
                continue;
            }
            let key = if term {
                format!("term_{name}")
            } else {
                name.clone()
            };
            if let Some(value) = config[&section].get(&key) {
                *field = typed(&key, field, value)?;
                if let Some(s) = field.as_str() {
                    *field = json!(s.trim());
                }
            }
        }
        Ok(result)
    }
}

pub(super) static ENGINES: LazyLock<Vec<Engine>> = LazyLock::new(|| {
    SCHEMA["engines"]
        .as_array()
        .unwrap()
        .iter()
        .map(Engine::from)
        .collect()
});

pub fn services() -> Vec<&'static str> {
    ENGINES.iter().map(|e| e.name).collect()
}

pub(super) fn engine(service: &str) -> Result<&'static Engine> {
    ENGINES
        .iter()
        .find(|e| e.name == service)
        .context("请选择有效的翻译引擎。")
}

pub(super) fn selected(config: &Value) -> &'static Engine {
    ENGINES
        .iter()
        .find(|e| config[&e.flag] == true)
        .unwrap_or(&ENGINES[0])
}

pub(super) fn term_engine(config: &Value) -> Option<&'static Engine> {
    ENGINES
        .iter()
        .find(|e| e.llm && config[format!("term_{}", e.flag)] == true)
}

pub fn defaults() -> Value {
    let mut value = SCHEMA.clone();
    value.as_object_mut().unwrap().remove("engines");
    for e in ENGINES.iter() {
        value[&e.flag] = json!(false);
        if e.defaults.as_object().unwrap().len() > 1 {
            value[&e.section] = e.defaults.clone();
        }
        if e.llm {
            value[format!("term_{}", e.flag)] = json!(false);
            let mut detail = json!({});
            for (k, v) in e.defaults.as_object().unwrap() {
                let key = match k.as_str() {
                    TYPE | "support_llm" => k.clone(),
                    _ => format!("term_{k}"),
                };
                detail[key] = v.clone();
            }
            value[format!("term_{}", e.section)] = detail;
        }
    }
    value
}

fn kind(key: &str, default: &Value) -> &'static str {
    match default {
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::Array(_) => "list",
        _ if matches!(
            key,
            "pool_max_workers" | "term_qps" | "term_pool_max_workers" | "max_pages_per_part"
        ) =>
        {
            "int"
        }
        _ if [
            "_enable_json_mode",
            "_send_temprature",
            "_send_temperature",
            "_send_reasoning_effort",
        ]
        .iter()
        .any(|suffix| key.ends_with(suffix)) =>
        {
            "bool"
        }
        _ => "str",
    }
}

pub fn field_type(key: &str) -> &'static str {
    static FIELDS: LazyLock<std::collections::HashMap<String, &'static str>> =
        LazyLock::new(|| {
            let mut fields = std::collections::HashMap::new();
            for (k, v) in defaults().as_object().unwrap() {
                if let Some(children) = v.as_object() {
                    for (field, d) in children {
                        fields.insert(field.clone(), kind(field, d));
                    }
                } else {
                    fields.insert(k.clone(), kind(k, v));
                }
            }
            fields
        });
    FIELDS.get(key).copied().unwrap_or("str")
}

fn typed(name: &str, default: &Value, value: &Value) -> Result<Value> {
    let base_name = name.strip_prefix("term_").unwrap_or(name);
    if value.is_null()
        && (default.is_null()
            || matches!(
                base_name,
                "num_predict"
                    | "ui_lang"
                    | "ollama_host"
                    | "azure_endpoint"
                    | "ali_domains"
                    | "aliyun_dashscope_timeout"
                    | "aliyun_dashscope_temperature"
            )
            || name.ends_with("_base_url")
            || name.ends_with("_enable_json_mode")
            || base_name.starts_with("siliconflow_") && base_name.contains("thinking"))
    {
        return Ok(Value::Null);
    }
    let parsed = match kind(name, default) {
        "int" => value
            .as_i64()
            .or_else(|| value.as_str()?.trim().parse().ok())
            .map(Value::from),
        "float" => value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())
            .filter(|x| x.is_finite())
            .map(Value::from),
        "bool" => value
            .as_bool()
            .or_else(|| match value.as_i64() {
                Some(1) => Some(true),
                Some(0) => Some(false),
                _ => None,
            })
            .or_else(
                || match value.as_str()?.trim().to_ascii_lowercase().as_str() {
                    "true" | "on" | "yes" | "1" | "y" | "t" => Some(true),
                    "false" | "off" | "no" | "0" | "n" | "f" => Some(false),
                    _ => None,
                },
            )
            .map(Value::from),
        "list" => value
            .as_array()
            .filter(|v| v.iter().all(Value::is_string))
            .map(|v| Value::Array(v.clone())),
        _ => value.as_str().map(Value::from),
    };
    let parsed = parsed.with_context(|| format!("配置字段 {name} 类型不正确。"))?;
    // Legacy CLI/TOML settings use zero to disable PageCountStrategy.
    // The settings form represents the same choice with a null field.
    if name == "max_pages_per_part" && parsed.as_u64() == Some(0) {
        return Ok(Value::Null);
    }
    Ok(parsed)
}

// Normalise the documented TOML "null" sentinel at the file boundary only.
pub(super) fn parse(bytes: &[u8]) -> Result<Value> {
    ensure!(
        bytes.len() <= MAX_TOML as usize,
        "配置文件过大，原件已保留。"
    );
    let src = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .context("配置文件应使用 UTF-8 编码。")?;
    // Avoid forwarding parser diagnostics: toml errors may contain API keys.
    let mut val: Value = toml::from_str(src)
        .map_err(|_| anyhow::anyhow!("配置文件的 TOML 语法无效，原件已保留。"))?;
    fn nulls(node: &mut Value) {
        if let Some(children) = node.as_object_mut() {
            for v in children.values_mut() {
                nulls(v)
            }
        } else if node == "null" {
            *node = Value::Null;
        }
    }
    nulls(&mut val);
    ensure!(val.is_object(), "配置文件应为 TOML 表。");
    Ok(val)
}

pub fn read_config(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(json!({}));
    }
    ensure!(
        fs::metadata(path)?.len() <= MAX_TOML,
        "配置文件过大，原件已保留。"
    );
    parse(&fs::read(path)?)
}

pub(super) fn encode(config: &Value) -> Result<Vec<u8>> {
    fn fill(value: &mut Value) {
        match value {
            Value::Null => *value = json!("null"),
            Value::Object(map) => map.values_mut().for_each(fill),
            Value::Array(rows) => rows.iter_mut().for_each(fill),
            _ => (),
        }
    }
    let mut value = config.clone();
    fill(&mut value);
    let bytes = toml::to_string_pretty(&value)
        .context("配置无法保存为 TOML。")?
        .into_bytes();
    ensure!(bytes.len() <= MAX_TOML as usize, "配置文件超出大小限制。");
    Ok(bytes)
}

// Merge a partial TOML file, keeping extension fields on disk but excluding them
// from the model sent to the worker. Unknown data must not enter task history.
pub(super) fn complete(value: Value) -> Result<Value> {
    normalize(value, true)
}

/// Coerce partial TOML layers before engine selection. Adding missing defaults
/// here would accidentally override settings from a lower-priority file.
pub(crate) fn normalize_partial(value: Value) -> Result<Value> {
    normalize(value, false)
}

fn normalize(mut value: Value, fill: bool) -> Result<Value> {
    ensure!(value.is_object(), "配置文件格式错误。");
    for (k, base) in defaults().as_object().unwrap() {
        if !fill && value.get(k).is_none() {
            continue;
        }
        if let Some(object) = base.as_object() {
            if value.get(k).is_none() {
                value[k] = base.clone();
            } else {
                let section = value[k]
                    .as_object_mut()
                    .with_context(|| format!("配置节 {k} 必须是表。"))?;
                for (key, default) in object {
                    match section.get_mut(key) {
                        Some(v) => *v = typed(key, default, v)?,
                        None if fill => {
                            section.insert(key.clone(), default.clone());
                        }
                        None => (),
                    }
                }
            }
        } else {
            value[k] = typed(k, base, value.get(k).unwrap_or(base))?;
        }
    }
    Ok(value)
}

// English labels from the legacy Gradio lang_map (source/pdf2zh_next/gui.py).
// Borrow the strings from the embedded file and allocate only its index.
static LANGUAGES: LazyLock<std::collections::HashMap<&'static str, &'static str>> =
    LazyLock::new(|| {
        serde_json::from_str(include_str!("languages.json"))
            .expect("invalid built-in language list")
    });

pub fn normalize_lang(s: &str) -> String {
    // Accept legacy locale separators, but publish a path-safe BCP 47 tag.
    let value = s.trim().replace('_', "-");
    let value = value.as_str();
    let key = value.to_lowercase();
    match key.as_str() {
        "zh" | "zh-cn" | "简体中文" | "chinese" => "zh-CN",
        "zh-tw" | "繁體中文" => "zh-TW",
        "zh-hk" => "zh-HK",
        "pt-br" => "pt-BR",
        "es-419" => "es-419",
        "日本語" => "ja",
        "한국어" => "ko",
        "deutsch" => "de",
        "arabic" => "ar",
        "hebrew" => "he",
        "persian" => "fa",
        "hindi" => "hi",
        "bengali" => "bn",
        "urdu" => "ur",
        "nepali" => "ne",
        "pashto" => "ps",
        "auto" | "自动检测" | "auto detect" => "auto",
        _ => LANGUAGES.get(key.as_str()).copied().unwrap_or(value),
    }
    .to_owned()
}

pub(super) fn font(name: &str) -> Result<Value> {
    Ok(match name.trim().to_ascii_lowercase().as_str() {
        "" | "默认" | "跟随默认" => Value::Null,
        "sans-serif"
        | "思源黑体 source han sans"
        | "思源黑体"
        | "noto sans sc"
        | "微软雅黑 microsoft yahei"
        | "微软雅黑" => json!("sans-serif"),
        "serif" | "宋体 simsun" | "宋体" | "noto serif cjk sc" => json!("serif"),
        "script" => json!("script"),
        _ => bail!("译文主字体应为 serif、sans-serif 或 script。"),
    })
}

pub(super) fn validate_engine(detail: &mut Value) -> Result<()> {
    let e = engine(detail[TYPE].as_str().context("缺少翻译引擎。")?)?;
    let has = |name: &str| detail[name].as_str().is_some_and(|s| !s.trim().is_empty());
    if let Some(field) = e.key {
        ensure!(has(field), "该翻译引擎需要 API 密钥。");
    }
    if let Some(field) = e.model {
        ensure!(has(field), "请先探测并选择模型，或手动填写模型名称。");
    }
    if e.name == "TencentMechineTranslation" {
        ensure!(
            has("tencentcloud_secret_id"),
            "腾讯翻译需要 SecretId 和 SecretKey。"
        );
    }
    if e.name == "ClaudeCode" {
        ensure!(has("claude_code_path"), "请配置 Claude Code 路径。");
    }
    if e.name == "CLITranslator" {
        for key in ["clitranslator_command", "clitranslator_postprocess_command"] {
            if key.ends_with("_postprocess_command") && detail[key].is_null() {
                continue;
            }
            ensure!(
                detail[key]
                    .as_str()
                    .and_then(shlex::split)
                    .is_some_and(|items| !items.is_empty()),
                "请在配置文件中设置有效的 CLI 翻译命令。"
            );
        }
        ensure!(
            detail["clitranslator_timeout"]
                .as_u64()
                .is_some_and(|n| (1..=300).contains(&n)),
            "CLI 超时时间应为 1–300 秒。"
        );
    }
    if e.name == "DeepSeek" {
        ensure!(
            detail["deepseek_thinking_mode"].is_null()
                || matches!(
                    detail["deepseek_thinking_mode"].as_str(),
                    Some("enabled" | "disabled")
                ),
            "DeepSeek 思考模式无效。"
        );
        ensure!(
            detail["deepseek_reasoning_effort"].is_null()
                || matches!(
                    detail["deepseek_reasoning_effort"].as_str(),
                    Some("" | "high" | "max")
                ),
            "DeepSeek 推理强度无效。"
        );
    }
    for prefix in ["openai", "openai_compatible", "aliyun_dashscope"] {
        if let Some(time) = detail[format!("{prefix}_timeout")].as_str() {
            ensure!(
                time.parse::<f64>().is_ok_and(|n| n.is_finite() && n > 0.),
                "超时时间应为正数。"
            );
        }
        if detail[format!("{prefix}_send_temperature")] == true
            || detail[format!("{prefix}_send_temprature")] == true
        {
            ensure!(
                detail[format!("{prefix}_temperature")]
                    .as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .is_some_and(f64::is_finite),
                "请填写有效的温度参数。"
            );
        }
        if detail[format!("{prefix}_send_reasoning_effort")] == true {
            ensure!(
                has(&format!("{prefix}_reasoning_effort")),
                "请填写推理强度。"
            );
        }
    }
    if let Some(field) = e.url {
        let base = super::profile::base_url(e, detail[field].as_str().unwrap_or_default())?;
        ensure!(!base.is_empty(), "请填写该渠道的 API 地址。");
        detail[field] = json!(base);
    }
    Ok(())
}

/// Validate before displaying an address as well as before sending any page.
/// Old configuration files and frozen tasks may predate these restrictions.
pub(super) fn layout_address(value: &Value) -> Result<Option<&str>> {
    if value.is_null() {
        return Ok(None);
    }
    let address = value.as_str().context("远程排版服务地址无效。")?.trim();
    if address.is_empty() {
        return Ok(None);
    }
    ensure!(!address.contains(';'), "远程排版服务地址无效。");
    super::profile::http_endpoint(address).context("远程排版服务地址无效。")?;
    Ok(Some(address))
}

pub(super) fn validate(settings: &mut Value) -> Result<()> {
    validate_engine(&mut settings["translate_engine_settings"])?;
    if !settings["term_extraction_engine_settings"].is_null() {
        let terms = &mut settings["term_extraction_engine_settings"];
        validate_engine(terms)?;
        ensure!(
            terms["support_llm"] == "yes",
            "提词服务需要支持大语言模型。"
        );
    } else if settings["translate_engine_settings"]["support_llm"] != "yes" {
        settings["translation"]["no_auto_extract_glossary"] = json!(true);
    }
    let tr = &mut settings["translation"];
    for key in [
        "qps",
        "term_qps",
        "pool_max_workers",
        "term_pool_max_workers",
        "min_text_length",
    ] {
        let min = if matches!(key, "term_pool_max_workers" | "min_text_length") {
            0
        } else {
            1
        };
        if !tr[key].is_null() {
            ensure!(
                tr[key].as_u64().is_some_and(|v| v >= min),
                "翻译配置 {key} 超出范围。"
            );
        }
    }
    tr["rpc_doclayout"] = json!(layout_address(&tr["rpc_doclayout"])?);
    if let Some(family) = tr["primary_font_family"].as_str() {
        tr["primary_font_family"] = font(family)?
    }
    // The target is also part of the output filename. Allow one script
    // plus one region, with no path characters, extensions or private tags.
    static LANG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A[a-zA-Z]{2,3}(?:-[a-zA-Z]{2,4}|-[a-zA-Z]{4}-[a-zA-Z]{2})?\z").unwrap()
    });
    for key in ["lang_in", "lang_out"] {
        let code = normalize_lang(tr[key].as_str().unwrap_or_default());
        ensure!(
            if code == "auto" {
                key == "lang_in"
            } else {
                // DeepL accepts Latin American Spanish as an output language.
                LANG.is_match(&code) || (key == "lang_out" && code == "es-419")
            },
            "请选择有效的源语言和明确的目标语言。"
        );
        tr[key] = json!(code);
    }
    let pdf = &mut settings["pdf"];
    ensure!(
        pdf["no_dual"] != true || pdf["no_mono"] != true,
        "至少保留一种输出。"
    );
    for key in ["formular_font_pattern", "formular_char_pattern"] {
        if let Some(s) = pdf[key].as_str() {
            match FormulaRule::new(s) {
                Ok(_) => {}
                Err(RuleError::Syntax) => bail!("公式规则 {key} 格式无效。"),
                Err(_) => bail!("公式规则 {key} 过长或过于复杂，请简化表达式。"),
            }
        }
    }
    if pdf["enhance_compatibility"] == true {
        pdf["skip_clean"] = json!(true);
        pdf["disable_rich_text_translate"] = json!(true);
    }
    if pdf["auto_enable_ocr_workaround"] == true {
        pdf["ocr_workaround"] = json!(false);
        pdf["skip_scanned_detection"] = json!(false);
    }
    if !pdf["max_pages_per_part"].is_null() {
        ensure!(
            pdf["max_pages_per_part"].as_u64().is_some_and(|n| n > 0),
            "分段页数必须大于 0。"
        );
    }
    pdf["watermark_output_mode"] = json!(match pdf["watermark_output_mode"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "nowatermark" | "no_watermark" => "no_watermark",
        "watermarked" => "watermarked",
        "both" => "both",
        _ => bail!("无效的水印模式。"),
    });
    if pdf["split_short_lines"] == true {
        ensure!(
            pdf["short_line_split_factor"]
                .as_f64()
                .is_some_and(|n| n >= 0.1),
            "断行阈值不能低于 0.1。"
        );
    }
    for key in [
        "non_formula_line_iou_threshold",
        "figure_table_protection_threshold",
    ] {
        ensure!(
            pdf[key].as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)),
            "保护阈值应在 0 到 1 之间。"
        );
    }
    ensure!(
        settings["report_interval"]
            .as_f64()
            .is_some_and(|v| v >= 0.05),
        "进度刷新间隔不能低于 0.05 秒。"
    );
    Ok(())
}

/// Convert a CLI or desktop configuration to the worker's private model.
/// Keep provider types intact. The Rust provider supplies each wire protocol.
pub fn model(config: &Value) -> Result<Value> {
    let config = complete(config.clone())?;
    let mut out = json!({});
    for (section, template) in SCHEMA.as_object().unwrap() {
        if section == "engines" {
            continue;
        }
        if let Some(fields) = template.as_object() {
            out[section] = json!({});
            for name in fields.keys() {
                out[section][name] = config[section][name].clone();
            }
        } else {
            out[section] = config[section].clone();
        }
    }
    out["translate_engine_settings"] = selected(&config).detail(&config, false)?;
    out["term_extraction_engine_settings"] = term_engine(&config)
        .map(|e| e.detail(&config, true))
        .transpose()?
        .unwrap_or(Value::Null);
    validate(&mut out)?;
    Ok(out)
}

/// Validate the public SettingsModel shape, whose two engine objects are direct
/// provider fields. Ignore unrelated CLI selectors and never trust support_llm.
pub fn validate_model(value: &mut Value) -> Result<()> {
    ensure!(value.is_object(), "翻译设置应为 JSON 对象。");
    let mut raw = json!({});
    for section in SCHEMA
        .as_object()
        .unwrap()
        .keys()
        .filter(|s| *s != "engines")
    {
        if let Some(cfg) = value.get(section) {
            raw[section] = cfg.clone();
        }
    }
    for (term, section) in [
        (false, "translate_engine_settings"),
        (true, "term_extraction_engine_settings"),
    ] {
        let detail = &value[section];
        if term && detail.is_null() {
            continue;
        }
        let e = engine(detail[TYPE].as_str().context("缺少翻译引擎。")?)?;
        ensure!(!term || e.llm, "提词服务需要支持大语言模型。");
        let prefix = if term { "term_" } else { "" };
        raw[format!("{prefix}{}", e.flag)] = json!(true);
        let target = format!("{prefix}{}", e.section);
        for name in e.defaults.as_object().unwrap().keys() {
            if !matches!(name.as_str(), TYPE | "support_llm")
                && let Some(field) = detail.get(name)
            {
                raw[&target][format!("{prefix}{name}")] = field.clone();
            }
        }
    }
    *value = model(&raw)?;
    Ok(())
}
