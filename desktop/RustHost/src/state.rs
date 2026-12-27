use crate::{rows, storage, tasks::by_id, text, update::Release, window};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

fn choices(list: &[(&str, &str)]) -> Value {
    Value::Array(
        list.iter()
            .map(|(code, label)| json!({"code":code,"label":label}))
            .collect(),
    )
}

pub fn initial(home: &Path, release: &Release) -> Value {
    let languages = choices(&[
        ("auto", "自动检测"),
        ("en", "英语"),
        ("zh-CN", "简体中文"),
        ("zh-TW", "繁体中文"),
        ("ja", "日语"),
        ("ko", "韩语"),
        ("de", "德语"),
        ("fr", "法语"),
        ("es", "西班牙语"),
        ("ru", "俄语"),
        ("pt", "葡萄牙语"),
        ("it", "意大利语"),
        ("ar", "阿拉伯语"),
        ("vi", "越南语"),
        ("id", "印度尼西亚语"),
    ]);
    let appearance =
        storage::read(&home.join("desktop/appearance.json"), 65536).unwrap_or_default();
    let theme = match text(&appearance["theme"]) {
        "dark" => "dark",
        "system" => "system",
        _ => "light",
    };
    let version = match release {
        Release::Preview => "Rust 开发预览 · 正式更新源已停用".to_owned(),
        Release::Portable(v) => format!("便携版 {v}"),
        Release::Installed(v) => format!("版本 {v}"),
    };
    let mut s = json!({
        "host":"rust","ready":false,"assetsReady":false,"assetsState":"资源尚未检查","assetsProgress":0,
        "serviceState":"正在启动本机翻译服务…","syncState":"等待服务","notice":"导入 PDF，确认语言和保存目录后开始翻译。",
        "effectivePolicy":"生效值将在服务就绪后显示","versionDescription":version,"canSubmit":false,
        "importBusy":false,"submitLabel":"开始翻译","batchSummary":"","languageSummary":"","workSaveDestination":"",
        "ocrReady":false,"watermarkMode":"watermarked","alternatePages":false,"translationFirst":false,
        "selectedPagesOnly":false,"translateTables":true,"imageOcr":false,"plainText":false,"splitShortLines":false,
        "ignoreCache":false,"primaryFont":"auto","customPrompt":"","poolSize":"",
        "exportDualClean":false,"exportMonoClean":false,"hasDualClean":false,"hasMonoClean":false,
        "pages":"","allPages":true,"dual":true,"mono":true,"autoTerms":false,"saveDirectory":"","defaultDirectory":"","taskDirectory":"","useSourceDirectory":false,"defaultToSource":false,"savedToSource":false,
        "source":"en","target":"zh-CN","languages":languages,"targets":rows(&languages)[1..],
        "channels":[],"selectedChannel":null,"activeChannelName":"等待服务","activeModel":"","activeChannelId":"","channelGuides":{},
        "channelName":"","channelState":"","channelProbeResult":false,"service":"","services":[],"baseUrl":"","model":"","detectedModels":[],"apiKeyState":"","clearChannelKey":false,"keyReset":0,
        "qps":"4","tiers":choices(&[("eco","节能"),("balanced","均衡（默认）"),("performance","性能")]),"tier":"balanced",
        "autoCheckUpdates":true,"updateState":release.status(),"supportsUpdates":release.can_update(),
        "canDownloadUpdate":false,"canInstallUpdate":false,"dark":false,"reduceMotion":appearance["reduce_motion"]==true,"theme":theme,
        "themes":choices(&[("light","浅色"),("dark","深色"),("system","跟随系统")]),"selectedFile":null,"files":[],
        "selectedTask":null,"summary":"","moreHistory":false,"exportDirectory":"","exportDestination":"","exportToSource":false,"exportDual":false,
        "exportMono":false,"exportGlossary":false,"hasSourceDirectory":false,"hasDualOutput":false,"hasMonoOutput":false,"hasGlossaryOutput":false,
        "canExport":false,"canCancel":false,"canRetry":false,"dataDirectory":home,"glossaryRows":[],
        "glossaryOffset":0, "glossaryTotal":0, "glossaryQuery":"", "glossaryPageSize":crate::GLOSSARY_PAGE_SIZE
    });
    derived(&mut s);
    s
}
pub fn derived(s: &mut Value) {
    s["dark"] = json!(s["theme"] == "dark" || s["theme"] == "system" && window::system_dark());
    s["canExtractTerms"] = json!(can_extract_terms(s));
    let n = rows(&s["files"]).len();
    if rows(&s["files"])
        .iter()
        .any(|file| file["legacyWeb"] == true)
    {
        // Web uploads have no trustworthy original directory. A preferences
        // refresh must not silently re-enable source-adjacent batch export.
        s["useSourceDirectory"] = json!(false);
    }
    s["submitLabel"] = if n > 1 {
        json!(format!("翻译全部 {n} 份"))
    } else {
        json!("开始翻译")
    };
    s["canSubmit"] = json!(
        s["selectedFile"].is_string()
            && by_id(rows(&s["files"]), &s["selectedFile"]).is_some()
            && s["ready"] == true
            && s["assetsReady"] == true
            && s["importBusy"] != true
            && s["submitting"] != true
            && s["source"].is_string()
            && s["target"].is_string()
            && (s["dual"] == true || s["mono"] == true)
    );
    s["workSaveDestination"] = if s["useSourceDirectory"] == true {
        json!("每份源 PDF 旁边")
    } else {
        destination(s).clone()
    };
    let label = |name: &str| {
        rows(&s["languages"])
            .iter()
            .find(|v| v["code"] == s[name])
            .map(|v| text(&v["label"]))
            .unwrap_or("请选择")
    };
    s["languageSummary"] = json!(format!("{} → {}", label("source"), label("target")));
}
pub fn destination(s: &Value) -> &Value {
    if text(&s["taskDirectory"]).trim().is_empty() {
        &s["defaultDirectory"]
    } else {
        &s["taskDirectory"]
    }
}
pub fn mode(v: &Value) -> &'static str {
    if v == true { "source" } else { "custom" }
}
const LAYOUT_FIELDS: &[(&str, &str)] = &[
    ("alternatePages", "use_alternating_pages_dual"),
    ("translationFirst", "dual_translate_first"),
    ("selectedPagesOnly", "only_include_translated_page"),
    ("translateTables", "translate_table_text"),
    ("imageOcr", "auto_enable_ocr_workaround"),
    ("plainText", "disable_rich_text_translate"),
    ("splitShortLines", "split_short_lines"),
    ("ignoreCache", "ignore_cache"),
];

pub fn layout(s: &Value, payload: &mut Value) {
    for &(field, key) in LAYOUT_FIELDS {
        payload[key] = s[field].clone();
    }
    payload["watermark_output_mode"] = s["watermarkMode"].clone();
}

// Refresh the effective overrides without replacing unsaved layout preferences
// or putting the remote address and credentials in routine state updates.
pub fn advanced_effects(s: &mut Value, v: &Value) {
    s["enhanceCompatibility"] = json!(v["enhance_compatibility"] == true);
    s["termService"] = v["term_service"].clone();
    s["termServices"] = v["term_services"].clone();
    s["layoutMode"] = json!(if v["rpc_doclayout_invalid"] == true {
        "invalid"
    } else if v["rpc_doclayout_enabled"] == true {
        "remote"
    } else {
        "local"
    });
}

pub fn can_extract_terms(s: &Value) -> bool {
    let service = if text(&s["termService"]).is_empty() {
        &s["activeService"]
    } else {
        &s["termService"]
    };
    rows(&s["termServices"]).contains(service)
}

/// These controls affect new tasks only after PUT /api/settings. Page
/// selection and layout switches travel directly in each job's payload.
#[derive(Default)]
pub struct SavedJobOptions {
    required: Vec<(&'static str, Value)>,
    preferences: Vec<(&'static str, Value)>,
}

impl SavedJobOptions {
    pub fn capture(s: &Value) -> Self {
        Self {
            required: ["tier", "qps", "poolSize", "primaryFont", "customPrompt"]
                .into_iter()
                .map(|key| (key, s[key].clone()))
                .collect(),
            // Job-specific overrides may be submitted without saving them as defaults.
            preferences: LAYOUT_FIELDS
                .iter()
                .map(|&(key, _)| key)
                .chain(["source", "target", "watermarkMode", "autoCheckUpdates"])
                .map(|key| (key, s[key].clone()))
                .collect(),
        }
    }

    pub fn changed(&self, s: &Value) -> bool {
        self.required.iter().any(|(key, value)| s[*key] != *value)
    }

    pub fn unsaved(&self, s: &Value) -> bool {
        self.changed(s)
            || self
                .preferences
                .iter()
                .any(|(key, value)| s[*key] != *value)
            || s["saveDirectory"] != s["defaultDirectory"]
            || s["defaultToSource"] != s["savedToSource"]
    }

    pub fn restore(&self, s: &mut Value) {
        for (key, value) in &self.required {
            s[*key] = value.clone();
        }
    }
}

pub fn settings(s: &mut Value, v: &Value) {
    advanced_effects(s, v);
    for &(field, key) in LAYOUT_FIELDS {
        if v[key].is_boolean() {
            s[field] = v[key].clone();
        }
    }
    if matches!(
        text(&v["watermark_output_mode"]),
        "watermarked" | "no_watermark" | "both"
    ) {
        s["watermarkMode"] = v["watermark_output_mode"].clone();
    }
    s["customPrompt"] = json!(text(&v["custom_system_prompt"]));
    s["poolSize"] = json!(
        v["pool_max_workers"]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_default()
    );
    s["primaryFont"] = json!(match text(&v["primary_font_family"]) {
        "" => "auto",
        font => font,
    });
    s["catalogRevision"] = json!(s["catalogRevision"].as_u64().unwrap_or(0).wrapping_add(1));
    s["services"] = v["services"].clone();
    s["channelGuides"] = v["channel_guides"].clone();
    s["autoCheckUpdates"] = json!(v["auto_update"] != false);
    s["qps"] = json!(v["requested_qps"].to_string());
    s["tier"] = v["resource_tier"].clone();
    let p = &v["effective_policy"];
    s["effectivePolicy"] = json!(format!(
        "生效：同时 1 份文档 · 本地 {} 线程 · 远程 {} QPS / {} 并发 · CPU 模式",
        p["local_compute_threads"], p["api_qps_cap"], p["api_inflight_limit"]
    ));
    for (field, key) in [("source", "lang_in"), ("target", "lang_out")] {
        let code = text(&v[key]);
        if code.is_empty() || field == "target" && code == "auto" {
            s[field] = Value::Null;
            continue;
        }
        let languages = s["languages"].as_array_mut().unwrap();
        if let Some(item) = languages
            .iter()
            .find(|o| text(&o["code"]).eq_ignore_ascii_case(code))
        {
            s[field] = item["code"].clone();
        } else {
            languages.push(json!({"code":code,"label":code}));
            s[field] = json!(code);
        }
    }
    s["targets"] = json!(rows(&s["languages"])[1..]);
}
pub fn prefs(s: &mut Value, v: &Value) {
    s["saveDirectory"] = v["download_dir"].clone();
    s["defaultDirectory"] = v["download_dir"].clone();
    s["taskDirectory"] = json!("");
    let source = v["save_mode"] == "source";
    s["defaultToSource"] = json!(source);
    s["savedToSource"] = json!(source);
    s["useSourceDirectory"] = json!(source);
    s["exportDirectory"] = v["download_dir"].clone();
    s["exportToSource"] = json!(source && s["hasSourceDirectory"] == true);
}
/// Saving a rate limit or a font must not reset the batch and export paths.
/// Apply new defaults only if the persisted directory or mode changed.
pub fn refresh_prefs(s: &mut Value, v: &Value) {
    let source = v["save_mode"] == "source";
    if s["defaultDirectory"] != v["download_dir"] || s["savedToSource"] != source {
        prefs(s, v);
    } else {
        s["saveDirectory"] = v["download_dir"].clone();
        s["defaultToSource"] = json!(source);
    }
}
pub fn assets(s: &mut Value, v: &Value) {
    let total = v["total_bytes"].as_f64().unwrap_or_default();
    let done = v["completed_bytes"].as_f64().unwrap_or_default();
    s["assetsReady"] = json!(v["state"] == "ready");
    s["ocrReady"] = json!(v["ocr_ready"] == true);
    s["assetsState"] = json!(text(&v["message"]));
    s["assetsProgress"] = json!(if total > 0. {
        (done * 100. / total).clamp(0., 100.)
    } else {
        0.
    });
}
pub fn discard(s: &mut Value, key: &mut String) {
    key.clear();
    s["clearChannelKey"] = json!(false);
    s["keyReset"] = json!(s["keyReset"].as_u64().unwrap_or(0) + 1);
    s["detectedModels"] = json!([]);
}
fn credential_hint(s: &Value, key: &str) -> &'static str {
    if s["clearChannelKey"] == true {
        return "测试不会使用密钥，保存后将清除此渠道的密钥。";
    }
    if !key.is_empty() {
        return "已输入新密钥，保存后生效。";
    }
    let Some(profile) =
        by_id(rows(&s["channels"]), &s["selectedChannel"]).filter(|p| p["apiKeySet"] == true)
    else {
        return "此渠道尚未保存密钥";
    };
    let origin = |row: &Value| {
        let url = match text(&row["baseUrl"]) {
            "" => text(&s["channelGuides"][text(&row["service"])]["defaultUrl"]),
            url => url,
        };
        reqwest::Url::parse(url).ok().map(|url| url.origin())
    };
    if s["service"] != profile["service"]
        || (s["baseUrl"] != profile["baseUrl"]
            && (origin(s).is_none() || origin(s) != origin(profile)))
    {
        if s["channelGuides"][text(&s["service"])]["key"] == false {
            return "新引擎无需密钥，请勾选清除已存密钥后再保存。";
        }
        if s["selectedChannel"] == s["activeChannelId"] {
            return "服务或主机已更改，请重新输入密钥。";
        }
        return "服务或主机已更改，请重新输入密钥或清除已存密钥。";
    }
    "已保存此渠道密钥，留空保留"
}

fn connection_changed(s: &mut Value, key: &str) {
    s["apiKeyState"] = json!(credential_hint(s, key));
    if s["channelProbeResult"] == true {
        s["channelState"] = json!(
            if s["channelGuides"][text(&s["service"])]["probe"] == true {
                "连接配置已更改，请重新测试渠道。"
            } else {
                "连接配置已更改。"
            }
        );
    }
}
pub fn select(s: &mut Value, key: &mut String, id: &Value) -> Result<()> {
    let p = if id.is_null() {
        json!({"id":null,"name":"新渠道","service":"OpenAICompatible","baseUrl":"","model":"","apiKeySet":false})
    } else {
        by_id(rows(&s["channels"]), id)
            .context("渠道不存在")?
            .clone()
    };
    discard(s, key);
    s["selectedChannel"] = p["id"].clone();
    s["channelName"] = p["name"].clone();
    for field in ["service", "baseUrl", "model"] {
        s[field] = p[field].clone();
    }
    s["apiKeyState"] = json!(credential_hint(s, key));
    s["channelProbeResult"] = json!(false);
    s["channelState"] = json!(if id.is_null() {
        "新建渠道，保存后可在列表中恢复。".to_owned()
    } else {
        format!(
            "正在编辑「{}」，当前使用「{}」。",
            text(&p["name"]),
            text(&s["activeChannelName"])
        )
    });
    Ok(())
}
pub fn channels(s: &mut Value, key: &mut String, data: &Value) -> Result<u64> {
    let id = &data["active_id"];
    let profiles = rows(&data["profiles"]);
    let active = by_id(profiles, id).context("找不到当前渠道。")?;
    s["channels"]=Value::Array(profiles.iter().map(|p|{
        json!({"id":p["id"],"name":p["name"],"service":p["service"],"baseUrl":text(&p["base_url"]),"model":text(&p["model"]),"apiKeySet":p["api_key_set"]==true,
            "summary":format!("{} · {}",text(&p["service"]),text(&p["model"]))})
    }).collect());
    s["activeChannelName"] = active["name"].clone();
    s["activeChannelId"] = id.clone();
    s["activeService"] = active["service"].clone();
    s["activeModel"] = json!(text(&active["model"]));
    select(s, key, id)?;
    Ok(active["revision"].as_u64().unwrap_or(1))
}
pub fn channel_dirty(s: &Value, key: &str) -> bool {
    let Some(p) = by_id(rows(&s["channels"]), &s["selectedChannel"]) else {
        return !key.is_empty()
            || !matches!(text(&s["service"]), "" | "OpenAICompatible")
            || s["clearChannelKey"] == true
            || !text(&s["model"]).is_empty()
            || !text(&s["baseUrl"]).is_empty()
            || !matches!(text(&s["channelName"]), "" | "新渠道");
    };
    !key.is_empty()
        || s["clearChannelKey"] == true
        || s["channelName"] != p["name"]
        || ["service", "baseUrl", "model"]
            .iter()
            .any(|field| s[*field] != p[*field])
}
pub fn changing_engine_discards(s: &Value, key: &str, next: &Value) -> bool {
    s["service"] != *next
        && (!key.is_empty()
            || s["clearChannelKey"] == true
            || !text(&s["baseUrl"]).is_empty()
            || !text(&s["model"]).is_empty())
}

pub fn draft(s: &Value, key: &str) -> Value {
    let mut data = json!({"id":s["selectedChannel"],"name":s["channelName"],"service":s["service"],"base_url":s["baseUrl"],"model":s["model"]});
    if s["clearChannelKey"] == true {
        data["api_key"] = json!("");
    } else if !key.is_empty() {
        data["api_key"] = json!(key);
    }
    data
}
pub fn field(s: &mut Value, key: &mut String, home: &Path, name: &str, v: &Value) -> Result<()> {
    let limit = match name {
        "dual" | "mono" | "autoTerms" | "exportDualClean" | "exportMonoClean" | "allPages"
        | "useSourceDirectory" | "defaultToSource" | "exportToSource" | "exportDual"
        | "exportMono" | "exportGlossary" | "clearChannelKey" | "reduceMotion"
        | "autoCheckUpdates" => 0,
        "pages" => 4000,
        "channelName" => 80,
        "service" => 100,
        "model" => 256,
        "baseUrl" => 4096,
        "apiKey" => 8192,
        "qps" | "poolSize" => 8,
        "customPrompt" => 16384,
        "watermarkMode" => {
            ensure!(
                matches!(text(v), "watermarked" | "no_watermark" | "both"),
                "请选择水印模式。"
            );
            16
        }
        "primaryFont" => {
            ensure!(
                matches!(text(v), "auto" | "sans-serif" | "serif" | "script"),
                "请选择有效字体。"
            );
            16
        }
        _ if LAYOUT_FIELDS.iter().any(|&(field, _)| name == field) => 0,
        "taskDirectory" | "exportDirectory" | "saveDirectory" => 32767,
        "source" | "target" | "tier" | "theme" => {
            let list = match name {
                "source" => "languages",
                "target" => "targets",
                "tier" => "tiers",
                _ => "themes",
            };
            ensure!(
                rows(&s[list]).iter().any(|o| o["code"] == *v),
                "请选择有效选项。"
            );
            32
        }
        _ => bail!("未知的界面字段。"),
    };
    ensure!(
        limit == 0 && v.is_boolean()
            || limit > 0
                && v.as_str()
                    .is_some_and(|x| x.encode_utf16().count() <= limit && !x.contains('\0')),
        "输入无效或超出长度限制。"
    );
    if name == "apiKey" {
        ensure!(
            s["clearChannelKey"] != true,
            "请先关闭清除密钥选项，再填写新密钥。"
        );
        *key = text(v).to_owned();
        s["detectedModels"] = json!([]);
        connection_changed(s, key);
        return Ok(());
    }
    if s[name] == *v {
        return Ok(());
    }
    match name {
        "saveDirectory" => s["defaultToSource"] = json!(false),
        "taskDirectory" if !text(v).trim().is_empty() => s["useSourceDirectory"] = json!(false),
        "exportDirectory" if !text(v).trim().is_empty() => s["exportToSource"] = json!(false),
        "allPages" if *v == true => s["pages"] = json!(""),
        "service" => {
            ensure!(rows(&s["services"]).contains(v), "请选择有效服务。");
            discard(s, key);
            s["baseUrl"] = json!("");
            s["model"] = json!("");
        }
        "baseUrl" => {
            let origin = |url: &Value| reqwest::Url::parse(text(url)).ok().map(|u| u.origin());
            if !key.is_empty() && (origin(v).is_none() || origin(v) != origin(&s["baseUrl"])) {
                discard(s, key);
            }
            s["detectedModels"] = json!([]);
        }
        "clearChannelKey" => {
            ensure!(
                *v != true
                    || s["selectedChannel"] != s["activeChannelId"]
                    || s["channelGuides"][text(&s["service"])]["key"] != true,
                "当前使用的渠道需要密钥。请先切换到其他渠道，再清除已存密钥。"
            );
            discard(s, key);
        }
        _ => {}
    }
    s[name] = v.clone();
    if matches!(name, "service" | "baseUrl" | "model" | "clearChannelKey") {
        connection_changed(s, key);
    }
    if matches!(name, "theme" | "reduceMotion") {
        storage::save(
            &home.join("desktop/appearance.json"),
            &json!({"theme":s["theme"],"reduce_motion":s["reduceMotion"]}),
        )
        .context("外观偏好未能保存。")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_and_invalid_selections_cannot_submit_a_different_file() {
        let mut s = json!({"files":[{"id":"A"}], "selectedTask":"B", "ready":true,
            "source":"en","target":"zh-CN","assetsReady":true,"dual":true,"theme":"light"});
        for (id, expected) in [
            (Value::Null, false),
            (json!("B"), false),
            (json!("A"), true),
        ] {
            s["selectedFile"] = id;
            derived(&mut s);
            assert_eq!(s["canSubmit"], expected);
        }
        s["dual"] = json!(false);
        s["autoTerms"] = json!(true);
        derived(&mut s);
        assert_eq!(s["canSubmit"], false);
    }
    #[test]
    fn unrelated_settings_save_preserves_batch_and_export_destinations() {
        let mut s = json!({"hasSourceDirectory":true});
        let defaults = json!({"download_dir":"original","save_mode":"source"});
        prefs(&mut s, &defaults);
        s["useSourceDirectory"] = json!(false);
        s["taskDirectory"] = json!("batch");
        s["exportToSource"] = json!(false);
        s["exportDirectory"] = json!("export");
        refresh_prefs(&mut s, &defaults);
        assert_eq!(s["useSourceDirectory"], false);
        assert_eq!(destination(&s), "batch");
        assert_eq!(s["exportToSource"], false);
        assert_eq!(s["exportDirectory"], "export");
        refresh_prefs(
            &mut s,
            &json!({"download_dir":"original","save_mode":"custom"}),
        );
        assert_eq!(s["savedToSource"], false);
        assert_eq!(destination(&s), "original");
        refresh_prefs(
            &mut s,
            &json!({"download_dir":"different","save_mode":"custom"}),
        );
        assert_eq!(destination(&s), "different");
        assert_eq!(s["exportDirectory"], "different");
    }

    #[test]
    fn connection_changes_invalidate_probe_without_losing_the_model_list_on_selection() -> Result<()>
    {
        let home = Path::new(".");
        let mut s = initial(home, &Release::Preview);
        let mut key = String::new();
        s["services"] = json!(["OpenAICompatible", "Google"]);
        s["channelGuides"] = json!({"OpenAICompatible":{"probe":true},"Google":{"probe":false}});
        select(&mut s, &mut key, &Value::Null)?;
        let initial_status = s["channelState"].clone();
        field(&mut s, &mut key, home, "model", &json!("first"))?;
        assert_eq!(s["channelState"], initial_status);
        for (name, v) in [
            ("model", json!("second")),
            ("apiKey", json!("fake-key")),
            ("baseUrl", json!("https://example.test/v1")),
            ("clearChannelKey", json!(true)),
            ("service", json!("Google")),
        ] {
            s["channelProbeResult"] = json!(true);
            s["channelState"] = json!("stale probe");
            s["detectedModels"] = json!(["first", "second"]);
            field(&mut s, &mut key, home, name, &v)?;
            let status = text(&s["channelState"]);
            assert!(status.contains("已更改"), "{name}");
            assert_eq!(status.contains("重新测试"), name != "service");
            assert_eq!(rows(&s["detectedModels"]).is_empty(), name != "model");
        }
        select(&mut s, &mut key, &Value::Null)?;
        assert_eq!(s["channelProbeResult"], false);
        Ok(())
    }

    #[test]
    fn term_extraction_tracks_the_active_engine_and_restores_layout_preferences() {
        let mut s = json!({"activeService":"QwenMt","service":"OpenAI",
            "translationFirst":false,"plainText":false});
        let mut config = json!({"term_services":["OpenAI"],"term_service":"",
            "enhance_compatibility":true});
        advanced_effects(&mut s, &config);
        assert!(!can_extract_terms(&s));
        assert_eq!(s["enhanceCompatibility"], true);
        config["term_service"] = json!("OpenAI");
        config["enhance_compatibility"] = json!(false);
        advanced_effects(&mut s, &config);
        assert!(can_extract_terms(&s));
        assert_eq!(s["enhanceCompatibility"], false);
        assert_eq!(s["translationFirst"], false);
        assert_eq!(s["plainText"], false);
        config["term_service"] = json!("");
        advanced_effects(&mut s, &config);
        assert!(!can_extract_terms(&s));
        s["activeService"] = json!("OpenAI");
        assert!(can_extract_terms(&s));
    }

    #[test]
    fn clearing_a_saved_key_cannot_resurrect_or_overwrite_a_replacement() -> Result<()> {
        let home = Path::new(".");
        let mut s = initial(home, &Release::Preview);
        let mut key = String::new();
        channels(
            &mut s,
            &mut key,
            &json!({"active_id":"a","profiles":[{
                "id":"a","name":"demo","service":"OpenAICompatible",
                "api_key_set":true,"base_url":"https://one.test/v1","model":"m"
            }]}),
        )?;
        let reset = s["keyReset"].clone();
        field(&mut s, &mut key, home, "apiKey", &json!("fake-key"))?;
        assert!(changing_engine_discards(&s, &key, &json!("Google")));
        assert!(!changing_engine_discards(
            &s,
            &key,
            &json!("OpenAICompatible")
        ));
        s["channelGuides"]["OpenAICompatible"] = json!({"key":true});
        assert!(field(&mut s, &mut key, home, "clearChannelKey", &json!(true)).is_err());
        assert_eq!(key, "fake-key");
        s["activeChannelId"] = json!("other");
        field(&mut s, &mut key, home, "clearChannelKey", &json!(true))?;
        assert_ne!(s["keyReset"], reset);
        assert!(key.is_empty());
        assert!(field(&mut s, &mut key, home, "apiKey", &json!("late-event")).is_err());
        assert_eq!(draft(&s, &key)["api_key"], "");
        assert!(text(&s["apiKeyState"]).contains("清除"));
        field(&mut s, &mut key, home, "clearChannelKey", &json!(false))?;
        assert!(draft(&s, &key).get("api_key").is_none());
        assert!(text(&s["apiKeyState"]).contains("留空保留"));
        field(
            &mut s,
            &mut key,
            home,
            "baseUrl",
            &json!("https://one.test/v2"),
        )?;
        assert!(text(&s["apiKeyState"]).contains("留空保留"));
        field(
            &mut s,
            &mut key,
            home,
            "baseUrl",
            &json!("https://two.test/v1"),
        )?;
        assert!(text(&s["apiKeyState"]).contains("重新输入"));
        field(&mut s, &mut key, home, "apiKey", &json!("replacement-key"))?;
        assert_eq!(draft(&s, &key)["api_key"], "replacement-key");
        assert!(!s.to_string().contains("replacement-key"));
        Ok(())
    }

    #[test]
    fn restoring_job_options_never_overwrites_workbench_or_layout_values() {
        let mut s = json!({"tier":"balanced", "qps":"4", "poolSize":"", "primaryFont":"auto",
            "customPrompt":"rule", "translateTables":true, "pages":"1"});
        let saved = SavedJobOptions::capture(&s);
        s["translateTables"] = json!(false);
        s["pages"] = json!("2,5");
        assert!(!saved.changed(&s));
        for key in ["tier", "qps", "poolSize", "primaryFont", "customPrompt"] {
            s[key] = json!("unsaved");
            assert!(saved.changed(&s));
            saved.restore(&mut s);
            assert!(!saved.changed(&s));
            assert_eq!(s["pages"], "2,5");
            assert_eq!(s["translateTables"], false);
        }
    }

    #[test]
    fn credentials_never_return_to_the_view() -> Result<()> {
        let home = std::env::temp_dir().join("pdfmathtranslate-test-state");
        let mut s = initial(&home, &Release::Preview);
        let mut key = String::new();
        field(
            &mut s,
            &mut key,
            &home,
            "baseUrl",
            &json!("https://one.test/v1"),
        )?;
        field(
            &mut s,
            &mut key,
            &home,
            "apiKey",
            &json!("example-credential"),
        )?;
        assert!(!s.to_string().contains("example-credential"));
        assert_eq!(draft(&s, &key)["api_key"], "example-credential");
        field(
            &mut s,
            &mut key,
            &home,
            "baseUrl",
            &json!("https://two.test/v1"),
        )?;
        assert!(key.is_empty());
        assert!(field(&mut s, &mut key, &home, "ready", &json!(true)).is_err());
        assert!(field(&mut s, &mut key, &home, "target", &json!("auto")).is_err());
        Ok(())
    }
}
