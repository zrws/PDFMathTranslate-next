//! Channel identity, draft validation, and secret injection. The URL and
//! provider are part of the credential boundary. Retry uses the same check.
use super::{
    Conflict, migrate,
    schema::{self, ENGINES, Engine, engine},
    vault,
};
use crate::{control::Store, files::owned};
use anyhow::{Context, Result, ensure};
use reqwest::Url;
use serde_json::{Value, json};
use std::{fs::File, io::BufReader, path::Path};
use uuid::Uuid;

const MSG: &str = "API 地址需为 HTTP(S) 地址，不能含密钥、空格、查询参数或片段。";

pub(super) fn http_endpoint(base: &str) -> Result<Url> {
    ensure!(
        base.len() <= 2048
            && !base.contains(['\\', '?', '#'])
            && !base.chars().any(|c| c.is_control() || c.is_whitespace()),
        MSG
    );
    let url = Url::parse(base).ok().context(MSG)?;
    let authority = base
        .split_once("://")
        .and_then(|(_, u)| u.split('/').next())
        .context(MSG)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && !authority.is_empty()
            && !authority.contains('@')
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        MSG
    );
    Ok(url)
}

pub(super) fn base_url(e: &Engine, raw: &str) -> Result<String> {
    ensure!(raw.len() <= 2048, MSG);
    let mut base = raw.trim_end_matches('/');
    if e.probe || e.name == "Xinference" {
        let suffixes: &[&str] = if e.name == "Ollama" {
            &["/api/chat", "/api/tags", "/v1"]
        } else {
            &["/chat/completions", "/models"]
        };
        for suffix in suffixes {
            if let Some(clean) = base.strip_suffix(suffix) {
                base = clean.trim_end_matches('/');
                break;
            }
        }
        if e.name == "Xinference" {
            base = base.strip_suffix("/v1").unwrap_or(base);
        }
    }
    if base.is_empty() {
        ensure!(raw.is_empty(), MSG);
        return Ok(e.default_url.to_owned());
    }
    // ollama.Client accepts a bare host, bracketed IPv6 or :port. Only
    // scheme-less addresses default to port 11434. Keep explicit :80 and
    // paths intact and pass the result through the normal URL checks.
    let expanded;
    if e.name == "Ollama" && !base.contains("://") {
        let (authority, path) = base.split_at(base.find('/').unwrap_or(base.len()));
        ensure!(!authority.is_empty(), MSG);
        let host = if authority.starts_with(':') {
            "127.0.0.1"
        } else {
            ""
        };
        let port = if !authority.contains(':') || authority.ends_with(']') {
            ":11434"
        } else {
            ensure!(
                authority
                    .rsplit_once(':')
                    .is_some_and(|(_, port)| { port.parse::<u16>().is_ok_and(|n| n > 0) }),
                MSG
            );
            ""
        };
        expanded = format!("http://{host}{authority}{port}{path}");
        base = &expanded;
    }
    let url = http_endpoint(base)?;
    let normalized = url.as_str().trim_end_matches('/');
    ensure!(
        e.url.is_some() || normalized == e.default_url,
        "此引擎使用固定服务地址。自定义网关请选择「OpenAI 兼容服务」。"
    );
    Ok(normalized.to_owned())
}

pub(super) fn same_origin(a: &Value, b: &Value) -> Result<bool> {
    if a["service"] != b["service"] {
        return Ok(false);
    }
    let e = engine(a["service"].as_str().unwrap_or_default())?;
    let origin = |row: &Value| -> Result<_> {
        let url = base_url(e, row["base_url"].as_str().unwrap_or_default())?;
        Ok(Url::parse(&url).ok().map(|v| v.origin()))
    };
    Ok(origin(a)? == origin(b)?)
}

fn profiles(data: &Value) -> Result<&Vec<Value>> {
    data["profiles"]
        .as_array()
        .context("渠道配置损坏，原配置已保留。")
}

pub(super) fn find<'a>(data: &'a Value, id: &str) -> Result<&'a Value> {
    profiles(data)?
        .iter()
        .find(|r| r["id"] == id)
        .context(Conflict("渠道不存在，请重新选择。"))
}

pub(super) fn active(data: &Value) -> Result<&Value> {
    find(data, data["active_id"].as_str().context("当前渠道无效。")?)
}

fn clear_key(home: &Path, row: &Value) -> Result<String> {
    match row["secret"].as_str().filter(|s| !s.is_empty()) {
        Some(token) => vault::open(home, token),
        None => Ok(String::new()),
    }
}

pub(super) fn public(row: &Value) -> Value {
    json!({
        "id":row["id"], "name":row["name"],"service":row["service"],
        "model":row["model"].as_str().unwrap_or_default(),
        "base_url":row["base_url"].as_str().unwrap_or_default(),
        "api_key_set":row["secret"].as_str().is_some_and(|v|!v.is_empty()),
        "revision":row["revision"].as_u64().unwrap_or(1),
    })
}

pub fn channels(store: &Store) -> Value {
    let data = &super::live(store)["channels"];
    let profiles = data["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(public)
        .collect::<Vec<_>>();
    json!({"active_id":data["active_id"],"profiles":profiles})
}

pub(super) fn valid_field(s: &str, max: usize) -> bool {
    s.chars().count() <= max && !s.chars().any(char::is_control)
}

fn draft(data: &Value, payload: &Value, probe: bool) -> Result<Value> {
    let e = engine(payload["service"].as_str().unwrap_or_default())?;
    let old = if payload["id"].is_null() {
        None
    } else {
        Some(find(
            data,
            payload["id"].as_str().context("渠道标识无效。")?,
        )?)
    };
    let rows = profiles(data)?;
    ensure!(
        probe || old.is_some() || rows.len() < 64,
        "最多保存 64 个渠道，请先删除不用的渠道。"
    );
    let name = payload["name"].as_str().unwrap_or_default().trim();
    let name = if probe && name.is_empty() {
        "临时测试"
    } else {
        name
    };
    ensure!(
        valid_field(name, 80) && !name.is_empty(),
        "渠道名称需为 1–80 个可见字符。"
    );
    let folded = name.to_lowercase();
    ensure!(
        probe
            || !rows.iter().any(|p| p["id"] != payload["id"]
                && p["name"]
                    .as_str()
                    .is_some_and(|s| s.to_lowercase() == folded)),
        Conflict("该渠道名称已存在，请换一个名称。")
    );
    let value = |key: &str| {
        payload
            .get(key)
            .map_or(Ok(""), |v| v.as_str().context("渠道输入格式无效。"))
    };
    let model = value("model")?.trim();
    ensure!(valid_field(model, 256), "模型名称无效。");
    let base = base_url(e, value("base_url")?)?;
    let id = old.map_or_else(
        || json!(Uuid::new_v4().simple().to_string()),
        |v| v["id"].clone(),
    );
    let revision = old
        .map_or(0, |r| r["revision"].as_u64().unwrap_or(1))
        .checked_add(1)
        .context("渠道版本无效。")?;
    let row = json!({"id":id, "name":name, "service":e.name, "model":model,
       "base_url":base, "revision":revision,"secret":old.and_then(|p|p["secret"].as_str()).unwrap_or_default()});
    if let Some(k) = payload.get("api_key") {
        ensure!(
            k.as_str().is_some_and(|v| valid_field(v, 8192)),
            "API 密钥格式无效。"
        );
    } else if let Some(previous) = old {
        ensure!(
            row["secret"] == "" || same_origin(previous, &row)?,
            Conflict("服务商或主机已改变，请重新输入该服务的密钥，或明确清除已存密钥。")
        );
    }
    Ok(row)
}

pub fn draft_probe(store: &Store, payload: &Value) -> Result<Value> {
    let mut row = draft(&super::live(store)["channels"], payload, true)?;
    let e = engine(row["service"].as_str().unwrap_or_default())?;
    ensure!(
        e.probe,
        "该引擎没有 OpenAI 兼容的探测接口，请手动填写模型。"
    );
    ensure!(row["base_url"] != "", "请先填写该渠道的 API 地址。");
    ensure!(
        payload["action"] == "models" || row["model"] != "",
        "请先探测并选择模型，或手动填写模型名称。"
    );
    let key = if let Some(key) = payload.get("api_key") {
        key.clone()
    } else {
        json!(clear_key(&store.home, &row)?)
    };
    row.as_object_mut().unwrap().remove("secret");
    row["api_key"] = key;
    Ok(row)
}

// Replace fields exposed by the channel editor; preserve provider-specific
// runtime options. Executable paths and CLI commands are local TOML only.
pub(super) fn apply(cfg: &mut Value, row: &Value, key: &str) -> Result<()> {
    let e = engine(row["service"].as_str().context("渠道服务无效。")?)?;
    for entry in ENGINES.iter() {
        cfg[&entry.flag] = json!(entry.name == e.name);
    }
    if e.url.is_none() && e.model.is_none() && e.key.is_none() {
        return Ok(());
    }
    let section = &mut cfg[&e.section];
    if let Some(field) = e.url {
        section[field] = json!(base_url(e, row["base_url"].as_str().unwrap_or_default())?);
    }
    if let Some(field) = e.model {
        section[field] = row["model"].clone();
    }
    if let Some(field) = e.key {
        if e.name == "TencentMechineTranslation" {
            let (user, token) = key.split_once(':').unwrap_or_default();
            section["tencentcloud_secret_id"] = json!(user);
            section[field] = json!(token);
        } else {
            section[field] = json!(key);
        }
    }
    Ok(())
}

pub(super) fn bind(home: &Path, cfg: &mut Value, data: &Value, row: &Value) -> Result<()> {
    vault::inject_legacy(home, data, cfg)?;
    apply(cfg, row, &clear_key(home, row)?)
}

pub(crate) fn read_local_config(home: &Path) -> Result<Value> {
    let mut cfg = schema::read_config(&migrate::config_path(home)?)?;
    super::terms::relocate_uploads(home, &mut cfg)?;
    Ok(cfg)
}

pub fn active_config(home: &Path) -> Result<Value> {
    let mut cfg = schema::complete(read_local_config(home)?)?;
    let state_path = owned(home, &home.join("config/desktop-state.json"))?;
    if state_path.try_exists()? {
        // CLI invocations only need profiles, not every past task and export.
        #[derive(serde::Deserialize)]
        struct StoredChannels {
            channels: Option<Value>,
        }
        let state: StoredChannels =
            serde_json::from_reader(BufReader::new(File::open(&state_path)?))?;
        if let Some(data) = state.channels.as_ref() {
            bind(home, &mut cfg, data, active(data)?)?;
        }
    }
    Ok(cfg)
}

pub(super) fn migrated_profile(home: &Path, cfg: &Value, e: &Engine) -> Result<Value> {
    let detail = e.detail(cfg, false)?;
    let get = |field: Option<&str>| field.and_then(|k| detail[k].as_str()).unwrap_or_default();
    let mut key = get(e.key).to_string();
    if e.name == "TencentMechineTranslation" && !key.is_empty() {
        key = format!("{}:{key}", get(Some("tencentcloud_secret_id")));
    }
    let secret = if key.is_empty() {
        String::new()
    } else {
        vault::seal(home, &key)?
    };
    Ok(json!({
        "service":e.name, "model":get(e.model),"base_url":base_url(e,get(e.url))?, "secret":secret
    }))
}

fn initial(home: &Path, cfg: &Value) -> Result<Value> {
    let mut row = migrated_profile(home, cfg, schema::selected(cfg))?;
    let id = Uuid::new_v4().simple().to_string();
    row["id"] = json!(id);
    row["revision"] = json!(1);
    row["name"] = json!("原有配置");
    Ok(json!({"active_id":id,"profiles":[row]}))
}

// Python's channel form only recognized *_api_key, *_base_url and
// ollama_host. Other providers' encrypted values were kept in legacy_secrets,
// while the corresponding named channel had an empty URL or key.
fn upgrade_channels(home: &Path, cfg: &Value, data: &mut Value) -> Result<()> {
    let mut original = cfg.clone();
    vault::inject_legacy(home, data, &mut original)?;
    let rows = data["profiles"].as_array_mut().context("渠道配置损坏。")?;
    for row in rows {
        let e = engine(row["service"].as_str().unwrap_or_default())?;
        let missing_url = matches!(e.name, "Azure" | "AnythingLLM" | "Dify" | "Xinference")
            && row["base_url"] == "";
        let missing_key = matches!(
            e.name,
            "DeepL" | "TencentMechineTranslation" | "AnythingLLM" | "Dify"
        ) && row["secret"].as_str().is_none_or(str::is_empty);
        if !missing_url && !missing_key {
            continue;
        }
        let previous = migrated_profile(home, &original, e)?;
        if missing_url {
            row["base_url"] = previous["base_url"].clone();
        }
        if missing_key && same_origin(&previous, row)? {
            row["secret"] = previous["secret"].clone();
        }
    }
    Ok(())
}

pub fn initialize(store: &mut Store) -> Result<()> {
    let path = migrate::config_path(&store.home)?;
    let mut raw = schema::read_config(&path)?;
    let mut channels = super::live(store)["channels"].clone();
    let new = channels.is_null();
    if new {
        raw = migrate::bootstrap(&store.home, raw)?
    }
    let mut cfg = schema::complete(raw)?;
    let moved = super::terms::relocate_uploads(&store.home, &mut cfg)?;
    if new {
        channels = initial(&store.home, &cfg)?;
    }
    let upgrade = !new && channels.get("legacy_origins").is_none();
    if upgrade {
        upgrade_channels(&store.home, &cfg, &mut channels)?;
    }
    let active_row = active(&channels)?.clone();
    for channel in profiles(&channels)? {
        let e = engine(channel["service"].as_str().unwrap_or_default())?;
        base_url(e, channel["base_url"].as_str().unwrap_or_default())?;
        ensure!(
            channel["id"].as_str().is_some_and(|id| !id.is_empty()
                && id.len() <= 80
                && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')),
            "渠道标识无效。"
        );
    }
    let present = vault::scrub(&mut cfg.clone(), false);
    if !present.is_empty() {
        if !vault::scrub(&mut schema::read_config(&path)?, false).is_empty() {
            migrate::archive_current(&store.home)?;
        }
        if !new {
            vault::inject_legacy(&store.home, &channels, &mut cfg)?;
        }
        let entries = vault::scrub(&mut cfg, false);
        channels["legacy_secrets"] =
            json!(vault::seal(&store.home, &serde_json::to_string(&entries)?)?);
    }
    let refresh_channels = new || upgrade || !present.is_empty();
    if refresh_channels {
        channels["legacy_origins"] = vault::origins(&cfg);
        apply(&mut cfg, &active_row, "")?;
        cfg["basic"]["input_files"] = json!([]);
    }
    // Moving files must never re-authorize a stored key for a changed URL.
    if refresh_channels || moved {
        migrate::commit(store, cfg, super::live(store)["prefs"].clone(), channels)?;
    }
    Ok(())
}

pub(super) fn edit(home: &Path, channels: &mut Value, payload: &Value) -> Result<Value> {
    let mut row = draft(channels, payload, false)?;
    if let Some(key) = payload["api_key"].as_str() {
        row["secret"] = if key.is_empty() {
            json!("")
        } else {
            json!(vault::seal(home, key)?)
        };
    }
    let rows = channels["profiles"]
        .as_array_mut()
        .context("渠道配置无效。")?;
    if let Some(previous) = rows.iter_mut().find(|p| p["id"] == row["id"]) {
        *previous = row.clone();
    } else {
        rows.push(row.clone());
    }
    Ok(row)
}

fn save(store: &mut Store, mut data: Value, selected: Option<&Value>) -> Result<Value> {
    let mut cfg = super::config(store)?;
    if let Some(row) = selected {
        bind(&store.home, &mut cfg, &data, row)?;
        schema::model(&cfg)?;
        data["active_id"] = row["id"].clone();
    }
    migrate::commit(store, cfg, super::live(store)["prefs"].clone(), data)?;
    store.emit("settings.updated", json!({"changed":true}));
    Ok(channels(store))
}

pub fn save_channel(store: &mut Store, payload: &Value) -> Result<Value> {
    ensure!(
        payload.get("activate").is_none_or(Value::is_boolean),
        "渠道切换标记无效。"
    );
    let mut data = super::live(store)["channels"].clone();
    let row = edit(&store.home, &mut data, payload)?;
    if payload["activate"] == false && data["active_id"] != row["id"] {
        let mut value = save(store, data, None)?;
        value["saved_id"] = row["id"].clone();
        Ok(value)
    } else {
        save(store, data, Some(&row))
    }
}

pub fn activate(store: &mut Store, id: &str) -> Result<Value> {
    let data = super::live(store)["channels"].clone();
    let row = find(&data, id)?.clone();
    save(store, data, Some(&row))
}

pub fn delete_channel(store: &mut Store, id: &str) -> Result<Value> {
    let mut data = super::live(store)["channels"].clone();
    find(&data, id)?;
    ensure!(
        data["active_id"] != id,
        "请先使用另一个渠道，再删除当前渠道。"
    );
    if let Some(tasks) = store.state["tasks"].as_object() {
        ensure!(
            !tasks
                .values()
                .any(|task| task["options"]["channel_id"] == id
                    && !matches!(
                        task["status"].as_str(),
                        Some("done" | "failed" | "cancelled")
                    )),
            Conflict("仍有任务引用该渠道，请等待任务结束。")
        );
    }
    data["profiles"]
        .as_array_mut()
        .context("渠道配置无效。")?
        .retain(|row| row["id"] != id);
    save(store, data, None)
}
