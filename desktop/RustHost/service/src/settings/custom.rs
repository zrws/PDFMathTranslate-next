//! Explicit --config-file launches use their own TOML as the Web save target.
//! The encrypted field table is part of that file. An atomic replacement can
//! therefore never leave the keys and the new endpoints out of sync.
use super::{Conflict, migrate, profile, schema, vault};
use crate::files::{atomic_bytes, digest};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};

const PRIVATE: &str = "_pdf2zh_local_v1";
const INVALID: &str = "所选 TOML 的本机凭据无效，原件已保留。";
const MODIFIED: &str = "所选 TOML 已被其他程序修改，请重新启动 Web 界面后再保存。";

fn decode(home: &Path, mut raw: Value) -> Result<Value> {
    let Some(token) = raw.as_object_mut().context(INVALID)?.remove(PRIVATE) else {
        return Ok(raw);
    };
    let decoded = vault::open(home, token.as_str().context(INVALID)?)?;
    #[derive(serde::Deserialize)]
    struct Protected {
        entries: Vec<(Vec<Value>, String)>,
        origins: Value,
    }
    let saved: Protected = serde_json::from_str(&decoded).context(INVALID)?;
    let current = vault::origins(&raw);
    for (path, value) in saved.entries {
        let Some(field) = path.last().and_then(Value::as_str) else {
            continue;
        };
        let Some(section) = path.first().and_then(Value::as_str) else {
            continue;
        };
        if vault::secret(field)
            && saved.origins[section] == current[section]
            && let Some(entry) = path.iter().try_fold(&mut raw, |node, key| match key {
                Value::String(k) => node.get_mut(k),
                Value::Number(i) => node.get_mut(usize::try_from(i.as_u64()?).ok()?),
                _ => None,
            })
            && entry.as_str().is_none_or(str::is_empty)
        {
            *entry = Value::String(value);
        }
    }
    Ok(raw)
}

pub(crate) fn read_custom(home: &Path, path: &Path) -> Result<Value> {
    ensure!(path.is_file(), "找不到指定的 TOML 配置文件。");
    decode(home, schema::normalize_partial(schema::read_config(path)?)?)
}

fn checked_bytes(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        path.is_file() && fs::metadata(path)?.len() <= schema::MAX_TOML,
        "所选 TOML 不存在或过大。"
    );
    Ok(fs::read(path)?)
}

pub(super) fn target(home: &Path, cfg: &Value) -> Result<Value> {
    let Some(name) = cfg["config_file"].as_str() else {
        return Ok(Value::Null);
    };
    let path = Path::new(name);
    let default = migrate::config_path(home)?;
    if path == default || (default.is_file() && path.canonicalize()? == default.canonicalize()?) {
        return Ok(Value::Null);
    }
    ensure!(path.is_absolute(), "指定配置路径必须为绝对路径。");
    Ok(json!({"path":path,"sha256":digest(&checked_bytes(path)?)}))
}

pub(super) fn save(home: &Path, cfg: &Value, data: &Value, target: &mut Value) -> Result<()> {
    let path = Path::new(target["path"].as_str().context(INVALID)?);
    ensure!(!path.is_symlink(), "请直接指定原 TOML 文件后再保存。");
    let bytes = checked_bytes(path)?;
    let hash = digest(&bytes);
    ensure!(target["sha256"] == hash, Conflict(MODIFIED));
    let mut raw = schema::parse(&bytes)?;
    let has_plaintext = !vault::scrub(&mut raw.clone(), false).is_empty();
    raw = decode(home, raw)?;
    let mut bound = cfg.clone();
    profile::bind(home, &mut bound, data, profile::active(data)?)?;
    // Do not save CLI launch options, executables, hidden engines or other
    // desktop preferences into this configuration.
    let defaults = schema::defaults();
    for section in ["translation", "pdf"] {
        for field in defaults[section].as_object().unwrap().keys() {
            raw[section][field] = bound[section][field].clone();
        }
    }
    // The default "en" in the schema does not mean the user chose English.
    // Leave absent values absent so the browser can follow its own UI locale.
    if raw["gui_settings"].get("ui_lang").is_some()
        || bound["gui_settings"]["ui_lang"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s != "en")
    {
        raw["gui_settings"]["ui_lang"] = bound["gui_settings"]["ui_lang"].clone();
    }
    for engine in schema::ENGINES.iter() {
        for prefix in ["", "term_"] {
            if !prefix.is_empty() && !engine.llm {
                continue;
            }
            let flag = format!("{prefix}{}", engine.flag);
            raw[&flag] = bound[&flag].clone();
            if bound[&flag] != true {
                continue;
            }
            let section = format!("{prefix}{}", engine.section);
            for key in engine.defaults.as_object().unwrap().keys() {
                if matches!(
                    key.as_str(),
                    "translate_engine_type"
                        | "support_llm"
                        | "claude_code_path"
                        | "clitranslator_command"
                        | "clitranslator_postprocess_command"
                ) {
                    continue;
                }
                let field = format!("{prefix}{key}");
                raw[&section][&field] = bound[&section][&field].clone();
            }
        }
    }
    let origins = vault::origins(&raw);
    let entries = vault::scrub(&mut raw, false);
    if !entries.is_empty() {
        let protected = json!({"entries":entries,"origins":origins});
        raw[PRIVATE] = json!(vault::seal(home, &serde_json::to_string(&protected)?)?);
    }
    let output = schema::encode(&raw)?;
    if has_plaintext {
        let archive = migrate::local(home, &format!("config/legacy-backup/cli-{hash}.json"))?;
        migrate::archive(home, &archive, &bytes)?;
    }
    ensure!(checked_bytes(path)? == bytes, Conflict(MODIFIED));
    atomic_bytes(path, &output)?;
    target["sha256"] = json!(digest(&output));
    Ok(())
}
