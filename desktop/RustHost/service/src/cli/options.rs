//! One schema is shared by --help, argument parsing, PDF2ZH_* and TOML.
use crate::settings;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

// Keep the whole banner as one literal. The optional Python launcher looks
// for it to distinguish this binary from legacy pdf2zh scripts on PATH.
pub(super) fn version() -> Result<()> {
    super::output(format_args!(concat!(
        "pdf2zh-next ",
        env!("CARGO_PKG_VERSION"),
        " (Rust)"
    )))
}

// A CLI flag with a nullable bool has argparse's store_false action in v3.
// Explicit --flag=true and --flag=false also work for all legacy switches.
#[derive(Debug)]
struct Field {
    section: String,
    default: Value,
}
impl Field {
    fn switch(&self) -> bool {
        self.default == false
    }
    fn in_layer<'a>(&self, layer: &'a Value, key: &str) -> Option<&'a Value> {
        if self.section.is_empty() {
            layer.get(key)
        } else {
            layer[&self.section].get(key)
        }
    }
}
type Fields = BTreeMap<String, Field>;
fn fields() -> Fields {
    let mut fields = Fields::new();
    for (name, value) in settings::defaults().as_object().unwrap() {
        if let Some(obj) = value.as_object() {
            for (key, default) in obj {
                if !matches!(key.as_str(), "translate_engine_type" | "support_llm") {
                    fields.insert(
                        key.clone(),
                        Field {
                            section: name.clone(),
                            default: default.clone(),
                        },
                    );
                }
            }
        } else {
            fields.insert(
                name.clone(),
                Field {
                    section: String::new(),
                    default: value.clone(),
                },
            );
        }
    }
    fields
}

fn help(schema: &Fields) -> Result<()> {
    super::output(format_args!(
        r#"pdf2zh {} · Rust
用法  pdf2zh [选项] 文件.pdf [文件或目录 …]
      pdf2zh --gui [--server-port 7860]
      pdf2zh --warmup [--ocr]
      pdf2zh --generate-offline-assets 目录
      pdf2zh --restore-offline-assets 压缩包.zip
      pdf2zh --import-legacy-history 旧版绝对目录   退出所有版本后，向未使用的工作区单独导入历史

示例  pdf2zh paper.pdf --pages 1,3-5 --lang-in en --lang-out zh-CN --no-mono
      pdf2zh --config-file config.v3.toml --watermark-output-mode both paper.pdf

--resource-tier eco|balanced|performance   限制本地线程、页分组和并发
--ocr                                    准备扫描识别模型并启用自动 OCR
--json                                   每行一个进度事件，结束时输出文件路径
--debug                                  保留进度日志和含文档内容的中间 PDF
--gui / --webui                          启动本地 Web 界面
--version / -V                           显示版本
--help / -h                              查看全部选项

命令行优先于 PDF2ZH_* 环境变量及 TOML。参数名中的连字符在环境变量中改为下划线。
API 密钥请用环境变量或本机已保存的渠道。布尔开关沿用旧版语义，也支持 =true 或 =false。
标注 (=false) 的开关不带值时会关闭。文件名以 - 开头时请在文件名前加 --。
--share 仅支持显式启用，须配合 --gui、认证文件及已配置的反向代理或隧道。"#,
        env!("CARGO_PKG_VERSION")
    ))?;
    let mut grouped = BTreeMap::<&str, Vec<String>>::new();
    for (name, field) in schema {
        if name == "input_files" {
            continue;
        }
        let kind = settings::field_type(name);
        let value = match kind {
            "bool" if !field.switch() => " (=false)",
            "bool" => "",
            "int" => " <整数>",
            "float" => " <数值>",
            _ => " <文本>",
        };
        grouped
            .entry(&field.section)
            .or_default()
            .push(format!("--{}{value}", name.replace('_', "-")));
    }
    for (section, flags) in grouped {
        super::output(format_args!(
            "\n[{}]\n  {}",
            if section.is_empty() {
                "渠道与配置"
            } else {
                section
            },
            flags.join("  ")
        ))?;
    }
    Ok(())
}

// Accept JSON plus the Python list/set syntax used by PDF2ZH_INPUT_FILES.
// Parse only quoted path literals. No code execution, and quoted commas and
// escaped Windows path separators stay part of a single input file.
fn list(raw: &str) -> Result<Value> {
    const ERROR: &str = "PDF2ZH_INPUT_FILES 应为文件路径、JSON 数组或 Python 路径列表。";
    let s = raw.trim();
    if s.is_empty() || matches!(s, "None" | "set()") {
        return Ok(json!([]));
    }
    if let Ok(files) = serde_json::from_str::<Vec<String>>(s) {
        return Ok(json!(files));
    }
    let inner = match s.as_bytes().first() {
        Some(b'[') => s
            .strip_prefix('[')
            .unwrap()
            .strip_suffix(']')
            .context(ERROR)?,
        Some(b'{') => s
            .strip_prefix('{')
            .unwrap()
            .strip_suffix('}')
            .context(ERROR)?,
        _ => return Ok(json!([raw])),
    };
    let mut iter = inner.chars().peekable();
    let mut entries = Vec::new();
    let space = |iter: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        while iter.next_if(|c| c.is_whitespace()).is_some() {}
    };
    loop {
        space(&mut iter);
        if iter.peek().is_none() {
            break;
        }
        let literal = iter.next_if(|c| matches!(c, 'r' | 'R')).is_some();
        let quote = iter
            .next()
            .filter(|c| matches!(c, '\'' | '"'))
            .context(ERROR)?;
        let mut path = String::new();
        loop {
            let c = iter.next().context(ERROR)?;
            if c == quote {
                break;
            }
            if c == '\\' && !literal {
                let escaped = iter.next().context(ERROR)?;
                match escaped {
                    '\'' | '"' | '\\' => path.push(escaped),
                    'r' => path.push('\r'),
                    't' => path.push('\t'),
                    'n' => path.push('\n'),
                    'x' | 'u' | 'U' => {
                        let count = match escaped {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let mut value = 0;
                        for _ in 0..count {
                            value = value * 16
                                + iter.next().and_then(|c| c.to_digit(16)).context(ERROR)?;
                        }
                        path.push(char::from_u32(value).context(ERROR)?);
                    }
                    _ => {
                        path.push('\\');
                        path.push(escaped);
                    }
                }
            } else {
                path.push(c);
            }
        }
        entries.push(Value::String(path));
        space(&mut iter);
        if iter.peek().is_none() {
            break;
        }
        ensure!(iter.next() == Some(','), ERROR);
    }
    Ok(Value::Array(entries))
}

fn assign(layer: &mut Value, field: &Field, key: &str, value: &str) -> Result<()> {
    let invalid = || format!("参数 --{} 的类型不正确。", key.replace('_', "-"));
    let item = match settings::field_type(key) {
        "bool" => json!(parse_bool(key, value)?),
        "int" => json!(value.trim().parse::<i64>().ok().with_context(invalid)?),
        "float" => json!(
            value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .with_context(invalid)?
        ),
        "list" => list(value)?,
        _ => json!(value),
    };
    if field.section.is_empty() {
        layer[key] = item;
    } else {
        if layer[&field.section].is_null() {
            layer[&field.section] = json!({})
        }
        layer[&field.section][key] = item;
    }
    Ok(())
}

fn merge(lower: &mut Value, higher: &Value) {
    if let (Some(dst), Some(src)) = (lower.as_object_mut(), higher.as_object()) {
        for (key, value) in src {
            if let Some(existing) = dst.get_mut(key) {
                merge(existing, value);
            } else {
                dst.insert(key.clone(), value.clone());
            }
        }
    } else {
        *lower = higher.clone();
    }
}

fn engine_flags(schema: &Fields) -> [Vec<String>; 2] {
    let services = settings::services();
    ["", "term_"].map(|prefix| {
        services
            .iter()
            .map(|s| format!("{prefix}{}", s.to_ascii_lowercase()))
            .filter(|key| schema.contains_key(key))
            .collect()
    })
}

fn overlay(mut lower: Value, higher: &Value, flags: &[Vec<String>; 2]) -> Value {
    // ConfigManager.merge_settings picks the first true service in the
    // highest layer that selects one, independently for the two channels.
    // A full v3 TOML often contains false for every service. Merging those
    // first would drop a local selection and silently choose the free API.
    let winners = flags.each_ref().map(|group| {
        [higher, &lower]
            .into_iter()
            .find_map(|layer| group.iter().position(|key| layer[key] == true))
    });
    for (section, detail) in higher
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.ends_with("_detail"))
    {
        let changed = detail.as_object().into_iter().flatten().any(|(key, url)| {
            if !["_url", "_host", "_endpoint"]
                .iter()
                .any(|suffix| key.ends_with(suffix))
            {
                return false;
            }
            // An unbound key explicitly supplied via env may be paired with
            // its base URL on the command line. TOML layers always have a URL
            // field from defaults, including null for an unspecified host.
            let Some(previous) = lower[section].get(key) else {
                return false;
            };
            if previous == url {
                return false;
            }
            let origin = |v: &Value| {
                reqwest::Url::parse(v.as_str()?.trim())
                    .ok()
                    .map(|u| u.origin())
            };
            origin(previous)
                .zip(origin(url))
                .is_none_or(|(a, b)| a != b)
        });
        if changed && let Some(fields) = lower[section].as_object_mut() {
            for (name, value) in fields {
                if ["_key", "_secret_id", "_apikey", "_token"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
                {
                    *value = json!("");
                }
            }
        }
    }
    merge(&mut lower, higher);
    for (group, winner) in flags.iter().zip(winners) {
        if let Some(selected) = winner {
            for (i, key) in group.iter().enumerate() {
                if let Some(v) = lower.get_mut(key) {
                    *v = Value::Bool(i == selected);
                }
            }
        }
    }
    lower
}

fn custom_channel(layer: &Value, flags: &[Vec<String>; 2]) -> bool {
    flags.iter().flatten().any(|key| layer[key] == true)
        || layer
            .as_object()
            .is_some_and(|obj| obj.keys().any(|key| key.ends_with("_detail")))
}

pub(super) struct Options {
    pub config: Value,
    pub json: bool,
    pub ocr: bool,
    pub tier: String,
    pub legacy_root: PathBuf,
}

// Original CLI names include vendor spellings which are part of the public
// contract. Accept documented alternate spellings without duplicating fields.
fn alias(key: &str) -> String {
    let (prefix, plain) = match key.strip_prefix("term_") {
        Some(k) => ("term_", k),
        None => ("", key),
    };
    let name = match plain {
        "openai_send_temperature" => "openai_send_temprature",
        "pool_max_worker" => "pool_max_workers",
        "tencent_machine_translation" | "tencentmachinetranslation" => "tencentmechinetranslation",
        "openai_compatible" => "openaicompatible",
        "siliconflow_free" => "siliconflowfree",
        "azure_openai" => "azureopenai",
        "aliyun_dashscope" => "aliyundashscope",
        "qwen_mt" => "qwenmt",
        "cli_translator" => "clitranslator",
        "claude_code" => "claudecode",
        "anything_llm" => "anythingllm",
        "webui" => "gui",
        other => other,
    };
    format!("{prefix}{name}")
}

fn resolve<'a>(schema: &'a Fields, key: &str) -> Result<(&'a str, &'a Field)> {
    if let Some((key, field)) = schema.get_key_value(key) {
        return Ok((key, field));
    }
    // argparse accepted unambiguous long prefixes. Never abbreviate an
    // instruction to open a public tunnel or a local executable setting.
    let mut matches = schema
        .iter()
        .filter(|(name, _)| name.starts_with(key) && *name != "input_files");
    if let Some((name, field)) = matches.next() {
        ensure!(
            matches.next().is_none(),
            "参数 --{} 有多种可能，请输入完整名称。",
            key.replace('_', "-")
        );
        if !matches!(
            name.as_str(),
            "share"
                | "clitranslator"
                | "claudecode"
                | "claude_code_path"
                | "clitranslator_command"
                | "clitranslator_postprocess_command"
        ) {
            return Ok((name, field));
        }
    }
    bail!(
        "未知参数 --{}，请用 --help 查看参数。",
        key.replace('_', "-")
    )
}

fn environment(vars: &BTreeMap<String, String>) -> BTreeMap<String, &str> {
    let mut normalized = BTreeMap::new();
    for (name, value) in vars {
        let k = name.to_ascii_lowercase().replace('-', "_");
        if let Some(field) = k.strip_prefix("pdf2zh_") {
            let k = alias(field);
            if name == &format!("PDF2ZH_{}", k.to_ascii_uppercase()) {
                normalized.insert(k, value.as_str());
            } else {
                normalized.entry(k).or_insert(value.as_str());
            }
        }
    }
    normalized
}

fn parse_bool(key: &str, value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" | "y" | "t" => Ok(true),
        "0" | "off" | "false" | "no" | "n" | "f" => Ok(false),
        _ => bail!("参数 --{} 应为布尔值。", key.replace('_', "-")),
    }
}

pub(super) fn parse(
    home: &Path,
    args: Vec<String>,
    vars: &BTreeMap<String, String>,
) -> Result<Option<Options>> {
    let schema = fields();
    let mut cli = json!({});
    let mut files = Vec::new();
    let mut args = args.into_iter();
    let mut tier = None;
    let mut extra = json!({});
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                help(&schema)?;
                return Ok(None);
            }
            "-V" | "--version" => {
                version()?;
                return Ok(None);
            }
            "--" => {
                files.extend(args);
                break;
            }
            _ if !arg.starts_with('-') => {
                files.push(arg);
                continue;
            }
            _ => (),
        }
        let s = arg
            .strip_prefix("--")
            .context("未知短选项，请用 --help 查看参数。")?;
        let (name, given) = s.split_once('=').map_or((s, None), |(k, v)| (k, Some(v)));
        let key = alias(&name.replace('-', "_"));
        ensure!(!key.is_empty(), "缺少选项名称。");
        let next = |args: &mut std::vec::IntoIter<String>| -> Result<String> {
            given
                .map(str::to_owned)
                .or_else(|| {
                    args.next()
                        .filter(|s| !s.starts_with("--") && !matches!(s.as_str(), "-V" | "-h"))
                })
                .with_context(|| format!("--{} 缺少参数。", name))
        };
        match key.as_str() {
            "ocr" | "json" => {
                extra[&key] = json!(parse_bool(&key, given.unwrap_or("true"))?);
                continue;
            }
            "resource_tier" => {
                tier = Some(next(&mut args)?);
                continue;
            }
            _ => (),
        }
        let (key, field) = resolve(&schema, &key)?;
        let value = if given.is_none() && settings::field_type(key) == "bool" {
            field.switch().to_string()
        } else {
            next(&mut args)?
        };
        assign(&mut cli, field, key, &value)?;
    }
    if !files.is_empty() {
        ensure!(
            cli["basic"].get("input_files").is_none(),
            "输入文件请使用位置参数或 --input-files 中的一种方式。"
        );
        cli["basic"]["input_files"] = json!(files);
    }
    let flags = engine_flags(&schema);
    let overlay = |low, high: &Value| overlay(low, high, &flags);
    // The Rust CLI additionally accepts --service=false. Inspect the
    // effective selection before disabling a channel, including when its
    // lower-priority true value came from an environment variable.
    let disabled: Vec<_> = flags
        .iter()
        .flatten()
        .filter(|key| cli[*key] == false)
        .collect();
    for key in &disabled {
        cli.as_object_mut().unwrap().remove(*key);
    }
    let vars = environment(vars);
    let mut from_env = json!({});
    for (key, field) in &schema {
        if let Some(value) = vars.get(key)
            && field.in_layer(&cli, key).is_none()
        {
            assign(&mut from_env, field, key, value)?;
        }
    }
    let extra_bool = |key: &str| match extra[key].as_bool() {
        Some(value) => Ok(value),
        None => vars.get(key).map_or(Ok(false), |raw| parse_bool(key, raw)),
    };
    let ocr = extra_bool("ocr")?;
    let json = extra_bool("json")?;
    let tier = tier
        .or_else(|| vars.get("resource_tier").map(|v| (*v).to_string()))
        .unwrap_or_default();
    ensure!(
        matches!(tier.as_str(), "" | "eco" | "balanced" | "performance"),
        "资源档位应为 eco、balanced 或 performance。"
    );
    if ocr {
        cli["pdf"]["auto_enable_ocr_workaround"] = json!(true);
    }
    let share = cli["gui_settings"]["share"] == true;
    let supplied = overlay(from_env, &cli);
    let config_file = supplied["config_file"]
        .as_str()
        .map(|path| expand(home, path));
    let active = config_file.is_none() && !custom_channel(&supplied, &flags);
    // The initial session and the locked migration must use the same root.
    // Otherwise a settings save on first launch could replace the imported
    // active channel with defaults from the pre-migration configuration.
    let legacy_root = match vars.get("legacy_root") {
        Some(root) => PathBuf::from(root),
        None => program_root()?,
    };
    let first_import =
        if supplied["basic"]["gui"] == true && supplied["gui_settings"]["share"] != true {
            ensure!(
                legacy_root.is_absolute(),
                "PDF2ZH_LEGACY_ROOT 应为绝对路径。"
            );
            settings::legacy_web_config(home, &legacy_root, active)?
        } else {
            None
        };
    let mut base = if let Some(cfg) = first_import {
        cfg
    } else if active
        && (supplied["basic"]["gui"] == true
            || supplied["basic"]["input_files"]
                .as_array()
                .is_some_and(|a| !a.is_empty()))
    {
        settings::active_config(home)?
    } else {
        settings::normalize_partial(settings::read_local_config(home)?)?
    };
    let mut language_override = supplied["gui_settings"].get("ui_lang").is_some();
    base = overlay(settings::defaults(), &base);
    if let Some(path) = &config_file {
        let supplied_file = settings::read_custom(home, path)?;
        language_override |= supplied_file["gui_settings"].get("ui_lang").is_some();
        base = overlay(base, &supplied_file);
    }
    let mut config = overlay(base, &supplied);
    if !disabled.is_empty() {
        let [body, terms] = flags.each_ref().map(|group| {
            group
                .iter()
                .find(|key| config[*key] == true)
                .map(String::as_str)
        });
        let body = body.unwrap_or("siliconflowfree");
        ensure!(
            !disabled.iter().any(|key| key.as_str() == body),
            "不能只关闭当前正文渠道，请同时明确选择其他翻译渠道。"
        );
        let follows = format!("term_{body}");
        let term = terms.unwrap_or(&follows);
        if disabled.iter().any(|key| key.as_str() == term) {
            ensure!(
                config["translation"]["no_auto_extract_glossary"] == true,
                "不能只关闭当前提词渠道，请同时选择其他提词渠道或使用 --no-auto-extract-glossary。"
            );
            config[term] = Value::Bool(false);
        }
    }
    // A TOML key must never redirect the GUI's write target. Only a locally
    // supplied argument or environment variable may select an alternate file.
    config["config_file"] = json!(config_file.as_ref().map(std::path::absolute).transpose()?);
    if !tier.is_empty() {
        config["resource_tier"] = json!(tier);
    }
    let basic = &config["basic"];
    let package = |key: &str| -> Result<bool> {
        if basic[key].is_null() {
            return Ok(false);
        }
        ensure!(
            basic[key].as_str().is_some_and(|v| !v.trim().is_empty()),
            "离线资源路径不能为空。"
        );
        Ok(true)
    };
    let generate = package("generate_offline_assets")?;
    let restore = package("restore_offline_assets")?;
    ensure!(!(generate && restore), "不能同时生成和导入离线资源。");
    let gui = basic["gui"] == true;
    ensure!(!share || gui, "请将 --share 与 --gui 或 --webui 一同使用。");
    config.as_object_mut().unwrap().remove("web_ui_language");
    if gui {
        ensure!(
            legacy_root.is_absolute(),
            "PDF2ZH_LEGACY_ROOT 应为绝对路径。"
        );
        if language_override
            && config["gui_settings"]["ui_lang"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        {
            config["web_ui_language"] = config["gui_settings"]["ui_lang"].clone();
        }
        let web = &mut config["gui_settings"];
        ensure!(
            share || web["share"] != true,
            "公开共享需在命令行显式指定 --share，本机模式请使用 --share=false。"
        );
        ensure!(
            web["server_port"].as_u64().is_some_and(|v| v <= 65535),
            "Web 端口应为 0–65535 的整数。"
        );
        for key in ["auth_file", "welcome_page"] {
            if let Some(path) = web[key].as_str().filter(|s| !s.is_empty()) {
                web[key] = json!(expand(home, path));
            }
        }
    } else if supplied["basic"].get("input_files").is_none() {
        // Python's empty positional argument list shadowed saved inputs.
        // Reusing settings must never resubmit last session's documents.
        // Explicit CLI options and PDF2ZH_INPUT_FILES still take precedence.
        config["basic"]["input_files"] = json!([]);
    }
    Ok(Some(Options {
        config,
        json,
        ocr,
        tier,
        legacy_root,
    }))
}

pub(super) fn expand(home: &Path, raw: &str) -> PathBuf {
    if let Some(p) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home.join(p)
    } else if raw == "~" {
        home.into()
    } else {
        raw.into()
    }
}

fn program_root() -> Result<PathBuf> {
    Ok(env::current_exe()?
        .parent()
        .context("程序路径无效")?
        .to_owned())
}

pub(crate) fn home() -> Result<PathBuf> {
    crate::data_dir::resolve(&program_root()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_provider_isolation_and_pages() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let config = home.join("custom.toml");
        std::fs::write(
            &config,
            "google=true\n[translation]\nqps=1\n[openai_detail]\nopenai_api_key='test-only'\nopenai_base_url='https://first.invalid/v1'\n",
        )?;
        let argv = [
            "--config-file",
            config.to_str().unwrap(),
            "--openai",
            "--openai-base-url=https://different.invalid/v1",
            "--pages",
            "-2",
            "--qps=3",
            "--translate-table-text",
            "a b.pdf",
            "2.pdf",
        ];
        let vars = BTreeMap::from([
            ("PDF2ZH_QPS".into(), "2".into()),
            ("PDF2ZH_BING".into(), "true".into()),
        ]);
        let out = parse(home, argv.into_iter().map(String::from).collect(), &vars)?
            .unwrap()
            .config;
        assert_eq!(out["openai"], true);
        assert_eq!(out["google"], false);
        assert_eq!(out["bing"], false);
        assert_eq!(out["openai_detail"]["openai_api_key"], "");
        assert_eq!(out["translation"]["qps"], 3);
        assert_eq!(out["pdf"]["pages"], "-2");
        assert_eq!(out["pdf"]["translate_table_text"], false);
        assert_eq!(out["basic"]["input_files"], json!(["a b.pdf", "2.pdf"]));
        Ok(())
    }
    #[test]
    fn environment_list_and_switches() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let vars = BTreeMap::from([
            ("PDF2ZH_INPUT_FILES".into(), "['a.pdf', 'b.pdf']".into()),
            ("PDF2ZH_GOOGLE".into(), "yes".into()),
        ]);
        let out = parse(
            tmp.path(),
            vec!["--no-mono=false".into(), "--ocr".into()],
            &vars,
        )?
        .unwrap();
        assert_eq!(
            out.config["basic"]["input_files"],
            json!(["a.pdf", "b.pdf"])
        );
        assert_eq!(out.config["pdf"]["no_mono"], false);
        assert_eq!(out.config["pdf"]["auto_enable_ocr_workaround"], true);
        Ok(())
    }

    fn options(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Options> {
        let vars = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        parse(home, args.iter().map(|v| v.to_string()).collect(), &vars)?.context("unexpected help")
    }

    #[test]
    fn cli_does_not_resubmit_documents_saved_in_toml() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let dir = home.join(".config/pdf2zh");
        std::fs::create_dir_all(&dir)?;
        let default = dir.join("config.v3.toml");
        let custom = home.join("custom.toml");
        std::fs::write(
            &default,
            "[basic]\ninput_files=['old.pdf']\n[translation]\nqps=3\n",
        )?;
        std::fs::write(
            &custom,
            "[basic]\ninput_files=['saved.pdf']\n[translation]\nqps=6\n",
        )?;
        let file = custom.to_str().unwrap();
        let cli = ["--config-file", file];
        let cfg = options(home, &[], &[])?.config;
        assert_eq!(cfg["basic"]["input_files"], json!([]));
        assert_eq!(cfg["translation"]["qps"], 3);
        let cfg = options(home, &cli, &[])?.config;
        assert_eq!(cfg["basic"]["input_files"], json!([]));
        assert_eq!(cfg["translation"]["qps"], 6);
        let cfg = options(home, &[], &[("PDF2ZH_CONFIG_FILE", file)])?.config;
        assert_eq!(cfg["basic"]["input_files"], json!([]));
        assert_eq!(cfg["translation"]["qps"], 6);

        let env = [("PDF2ZH_INPUT_FILES", "env.pdf")];
        let inputs = |args: &[&str]| -> Result<Value> {
            Ok(options(home, args, &env)?.config["basic"]["input_files"].clone())
        };
        assert_eq!(inputs(&[])?, json!(["env.pdf"]));
        assert_eq!(inputs(&cli)?, json!(["env.pdf"]));
        assert_eq!(inputs(&["a.pdf", "b.pdf"])?, json!(["a.pdf", "b.pdf"]));
        assert_eq!(
            inputs(&["--config-file", file, "--input-files", r#"["new.pdf"]"#])?,
            json!(["new.pdf"])
        );
        Ok(())
    }

    #[test]
    fn legacy_false_flags_preserve_both_channels_until_a_true_replacement() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let dir = home.join(".config/pdf2zh");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("config.v3.toml"),
            "ollama=true\nterm_ollama=true\n",
        )?;
        let extra = home.join("extra.toml");
        std::fs::write(
            &extra,
            "ollama=false\nterm_ollama=false\n[translation]\nqps=2\n",
        )?;
        let cli = ["--config-file", extra.to_str().unwrap()];
        let cfg = options(home, &cli, &[])?.config;
        let model = settings::model(&cfg)?;
        for key in [
            "translate_engine_settings",
            "term_extraction_engine_settings",
        ] {
            assert_eq!(model[key]["translate_engine_type"], "Ollama");
        }
        assert_eq!(model["translation"]["qps"], 2);
        let env = [("PDF2ZH_OLLAMA", "false"), ("PDF2ZH_TERM_OLLAMA", "false")];
        let cfg = options(home, &[], &env)?.config;
        assert_eq!(cfg["ollama"], true);
        assert_eq!(cfg["term_ollama"], true);
        // Unknown term selectors must not displace an eligible service.
        std::fs::write(&extra, "google=true\nbing=true\nterm_google=true\n")?;
        let cfg = options(home, &cli, &env)?.config;
        assert_eq!(cfg["google"], true);
        assert_eq!(cfg["bing"], false);
        assert_eq!(cfg["term_ollama"], true);
        let cfg = options(
            home,
            &cli,
            &[("PDF2ZH_BING", "true"), ("PDF2ZH_TERM_OPENAI", "true")],
        )?
        .config;
        assert_eq!(cfg["bing"], true);
        assert_eq!(cfg["google"], false);
        assert_eq!(cfg["term_openai"], true);
        assert_eq!(cfg["term_ollama"], false);
        Ok(())
    }

    #[test]
    fn disabling_an_active_cli_channel_requires_an_explicit_alternative() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let env = [("PDF2ZH_OLLAMA", "true"), ("PDF2ZH_TERM_OLLAMA", "true")];
        for flag in ["--ollama=false", "--term-ollama=false"] {
            assert!(options(home, &[flag], &env).is_err());
        }
        assert!(options(home, &["--siliconflow-free=false"], &[]).is_err());
        let cfg = options(home, &["--bing=false", "--term-openai=false"], &env)?.config;
        assert_eq!(cfg["ollama"], true);
        assert_eq!(cfg["term_ollama"], true);
        let cfg = options(
            home,
            &[
                "--ollama=false",
                "--google",
                "--term-ollama=false",
                "--term-openai",
            ],
            &env,
        )?
        .config;
        assert_eq!(cfg["google"], true);
        assert_eq!(cfg["ollama"], false);
        assert_eq!(cfg["term_openai"], true);
        assert_eq!(cfg["term_ollama"], false);
        let cfg = options(
            home,
            &["--term-ollama=false", "--no-auto-extract-glossary"],
            &env,
        )?
        .config;
        assert_eq!(cfg["term_ollama"], false);
        assert_eq!(cfg["translation"]["no_auto_extract_glossary"], true);
        Ok(())
    }

    #[test]
    fn original_python_argparse_field_types_and_switch_actions() {
        // Sorted "dest:type\n" from config.main.build_args_parser()._actions
        // at 800c09e. '+' = store_true, '-' = store_false and input_files
        // is the positional set. tests/native/rust-cli.py can regenerate it.
        let all = fields();
        assert_eq!(all.len(), 234);
        let mut lines = String::new();
        for (name, field) in &all {
            let kind = match settings::field_type(name) {
                "list" => "set",
                "bool" if field.switch() => "+",
                "bool" => "-",
                other => other,
            };
            lines.push_str(&format!("{name}:{kind}\n"));
        }
        assert_eq!(
            crate::files::digest(lines.as_bytes()),
            "4be2d476bb100717d50e89c6d198443a4e3c408f84ff2b493f340b53ea743d51"
        );
    }

    #[test]
    fn optional_switches_aliases_and_case_insensitive_environment() -> Result<()> {
        let home = tempfile::tempdir()?;
        let options = options(
            home.path(),
            &[
                "--pool-max-worker",
                "5",
                "--openai-send-temperature",
                "--term-openai-send-temprature=true",
                "--term-deepseek-thinking-mode",
                "disabled",
                "--lang-o",
                "ja",
                "--",
                "--prefixed.pdf",
            ],
            &[
                ("pdf2zh-debug", "y"),
                ("pdf2zh-LANG_in", "de"),
                ("PDF2ZH_LANG_OUT", "fr"),
                ("pdf2zh_pool_max_workers", "not an integer"),
                ("PDF2ZH_OPENAI_SEND_TEMPRATURE", "yes"),
                ("PDF2ZH_TERM_DEEPSEEK_THINKING_MODE", "enabled"),
                ("PDF2ZH_OCR", "1"),
                ("PDF2ZH_JSON", "on"),
            ],
        )?;
        let cfg = &options.config;
        assert_eq!(cfg["basic"]["debug"], true);
        assert_eq!(cfg["basic"]["input_files"], json!(["--prefixed.pdf"]));
        assert_eq!(cfg["openai_detail"]["openai_send_temprature"], false);
        assert_eq!(
            cfg["term_openai_detail"]["term_openai_send_temprature"],
            true
        );
        assert!(cfg["openai_detail"]["openai_enable_json_mode"].is_null());
        assert_eq!(
            cfg["term_deepseek_detail"]["term_deepseek_thinking_mode"],
            "disabled"
        );
        assert_eq!(cfg["translation"]["pool_max_workers"], 5);
        assert_eq!(cfg["translation"]["lang_in"], "de");
        assert_eq!(cfg["translation"]["lang_out"], "ja");
        assert!(options.json && options.ocr);
        Ok(())
    }

    #[test]
    fn independent_routes_and_same_origin_credentials() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        std::fs::create_dir_all(home.join(".config/pdf2zh"))?;
        std::fs::write(
            home.join(".config/pdf2zh/config.v3.toml"),
            "google='true'\nterm_openai=true\n[translation]\nqps=9\nlang_in='ja'\n",
        )?;
        let raw = home.join("another.toml");
        std::fs::write(
            &raw,
            "bing=true\nterm_openaicompatible=true\n[translation]\nqps=10\n[term_openaicompatible_detail]\nterm_openai_compatible_api_key='test-key'\nterm_openai_compatible_base_url='https://host.invalid/v1'\n",
        )?;
        let first = options(
            home,
            &[
                "--config-file",
                "~/another.toml",
                "--qps",
                "6",
                "--google",
                "--term-openai-compatible-base-url",
                "https://HOST.invalid:443/endpoint",
            ],
            &[("PDF2ZH_QPS", "4"), ("PDF2ZH_BING", "true")],
        )?;
        let cfg = first.config;
        assert_eq!(cfg["config_file"], json!(raw));
        assert_eq!(cfg["google"], true);
        assert_eq!(cfg["bing"], false);
        assert_eq!(cfg["term_openai"], false);
        assert_eq!(cfg["translation"]["qps"], 6);
        assert_eq!(cfg["translation"]["lang_in"], "ja");
        let model = settings::model(&cfg)?;
        assert_eq!(
            model["term_extraction_engine_settings"]["openai_compatible_api_key"],
            "test-key"
        );
        for endpoint in [
            "https://different.invalid/v1",
            "https://host.invalid:444/v1",
            "http://host.invalid/v1",
        ] {
            let changed = options(
                home,
                &["--term-openai-compatible-base-url", endpoint],
                &[("PDF2ZH_CONFIG_FILE", "~/another.toml")],
            )?;
            assert!(settings::model(&changed.config).is_err());
        }
        let command = options(
            home,
            &[
                "--openai-compatible",
                "--openai-compatible-base-url",
                "https://user.invalid",
                "--term-siliconflow-free",
            ],
            &[("PDF2ZH_OPENAI_COMPATIBLE_API_KEY", "from-env")],
        )?;
        let worker = settings::model(&command.config)?;
        assert_eq!(
            worker["translate_engine_settings"]["openai_compatible_api_key"],
            "from-env"
        );
        assert_eq!(
            worker["term_extraction_engine_settings"]["translate_engine_type"],
            "SiliconFlowFree"
        );
        Ok(())
    }

    #[test]
    fn paths_with_commas_and_python_set_literals() -> Result<()> {
        assert_eq!(
            list(r#"{r'C:\nested\paper, one.pdf', 'it\'s.pdf', '\u4e2d.pdf',}"#)?,
            json!([r"C:\nested\paper, one.pdf", "it's.pdf", "中.pdf"])
        );
        assert_eq!(
            list(r#"["a,b.pdf", "b.pdf"]"#)?,
            json!(["a,b.pdf", "b.pdf"])
        );
        assert_eq!(list("None")?, json!([]));
        for malformed in [
            "[unquoted]",
            "[1]",
            "['incomplete'",
            "['bad' 'list']",
            "['\\u000Z']",
            "{1:2}",
        ] {
            assert!(list(malformed).is_err(), "{malformed}");
        }
        Ok(())
    }

    #[test]
    fn web_sharing_requires_explicit_intent_and_valid_port() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let vars = [("PDF2ZH_SHARE", "true")];
        for invalid in [
            &["--gui"][..],
            &["--webui"],
            &["--gui", "--sha"],
            &["--share"],
            &["--gui", "--share", "--server-port=65536"],
        ] {
            assert!(options(home, invalid, &vars).is_err());
        }
        let a = options(home, &["--gui", "--share=false"], &vars)?;
        assert_eq!(a.config["gui_settings"]["share"], false);
        let b = options(
            home,
            &[
                "--webui",
                "--share",
                "--server-port=0",
                "--auth-file",
                "~/auth.txt",
            ],
            &[],
        )?;
        assert_eq!(b.config["gui_settings"]["share"], true);
        assert_eq!(
            b.config["gui_settings"]["auth_file"],
            json!(home.join("auth.txt"))
        );
        Ok(())
    }

    #[test]
    fn malformed_arguments_and_files_fail_without_disclosing_values() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        std::fs::write(home.join("broken.toml"), "openai_api_key='cli-secret")?;
        for args in [
            &["--missing-option=cli-secret"][..],
            &["--pool-max-workers", "cli-secret"],
            &["--deepseek-thinking-mode", "--debug"],
            &["--report-interval=NaN"],
            &["--lang", "de"],
            &["--openai-api-key", "-h"],
            &["--config-file", "~/broken.toml"],
            &["--config-file", "~/missing.toml"],
            &["--resource-tier", "slow"],
            &["--json=nope"],
            &["--no-mono=inappropriate"],
            &[
                "--generate-offline-assets",
                "~/generate",
                "--restore-offline-assets",
                "~/restore",
            ],
            &["--restore-offline-assets="],
            &["--input-files", "['a.pdf']", "b.pdf"],
        ] {
            let error = options(home, args, &[])
                .err()
                .with_context(|| format!("accepted {args:?}"))?;
            assert!(!error.to_string().contains("cli-secret"), "{args:?}");
        }
        Ok(())
    }

    #[test]
    fn explicit_legacy_root_first_local_web_session_is_read_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("new");
        let root = tmp.path().join("旧版 app");
        let file = root.join("home/.config/pdf2zh/config.v3.toml");
        let raw = r#"openai = true
config_file = "/legacy/other.toml"
[basic]
warmup = true
[translation]
lang_out = "ja"
qps = 3
[openai_detail]
openai_api_key = "test-only"
openai_model = "saved"
"#;
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, raw)?;
        let vars = [("PDF2ZH_LEGACY_ROOT", root.to_str().unwrap())];
        let first = options(&home, &["--gui", "--lang-out=de"], &vars)?;
        assert_eq!(first.legacy_root, root);
        assert_eq!(first.config["translation"]["lang_out"], "de");
        assert_eq!(first.config["translation"]["qps"], 3);
        assert_eq!(first.config["openai_detail"]["openai_model"], "saved");
        assert_eq!(first.config["openai_detail"]["openai_api_key"], "test-only");
        assert_eq!(first.config["basic"]["warmup"], false);
        assert!(first.config["config_file"].is_null());
        let supplied = options(&home, &["--webui", "--openai"], &vars)?;
        assert!(!supplied.config.to_string().contains("test-only"));
        for args in [&["--gui", "--share"][..], &["paper.pdf"]] {
            let ignored = options(&home, args, &vars)?;
            assert_eq!(ignored.config["openai"], false);
            assert!(!ignored.config.to_string().contains("test-only"));
        }
        let invalid = [("PDF2ZH_LEGACY_ROOT", "relative")];
        assert!(options(&home, &["--gui"], &invalid).is_err());
        assert!(!home.exists());
        std::fs::create_dir_all(home.join("config"))?;
        std::fs::write(home.join("config/migration-v1.json"), "{}")?;
        let after = options(&home, &["--gui"], &vars)?;
        assert_eq!(after.config["openai"], false);
        assert_eq!(std::fs::read_to_string(file)?, raw);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn first_import_never_reads_linked_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("legacy");
        let home = tmp.path().join("new");
        let external = tmp.path().join("external");
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(external.join(".config/pdf2zh"))?;
        let source = external.join(".config/pdf2zh/config.v3.toml");
        std::fs::write(&source, "google = true")?;
        std::os::unix::fs::symlink(&external, root.join("home"))?;
        let vars = [("PDF2ZH_LEGACY_ROOT", root.to_str().unwrap())];
        assert!(options(&home, &["--gui"], &vars).is_err());
        assert!(settings::recover(&home, &root).is_err());
        assert_eq!(std::fs::read_to_string(source)?, "google = true");
        Ok(())
    }

    #[test]
    fn web_language_distinguishes_implicit_english_from_explicit_preferences() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let cfg = options(home, &["--gui"], &[])?.config;
        assert!(cfg.get("web_ui_language").is_none());
        assert_eq!(cfg["gui_settings"]["ui_lang"], "en");
        let file = home.join("ui.toml");
        std::fs::write(
            file,
            "web_ui_language='invalid'\n[gui_settings]\nui_lang='ja'\n",
        )?;
        let args = ["--gui", "--config-file", "~/ui.toml"];
        assert_eq!(options(home, &args, &[])?.config["web_ui_language"], "ja");
        assert_eq!(
            options(home, &args, &[("PDF2ZH_UI_LANG", "en")])?.config["web_ui_language"],
            "en"
        );
        assert_eq!(
            options(home, &["--webui", "--ui-lang=en"], &[])?.config["web_ui_language"],
            "en"
        );
        Ok(())
    }
}
