use crate::{rows, storage, tasks::by_id, text, window};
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

pub fn initial(home: &Path, stable: Option<&str>) -> Value {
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
    let version = stable
        .map(|v| format!("版本 {v}"))
        .unwrap_or_else(|| "Rust 开发预览 · 正式更新源已停用".to_string());
    let mut s = json!({
        "host":"rust","ready":false,"assetsReady":false,"assetsState":"资源尚未检查","assetsProgress":0,
        "serviceState":"正在启动本机翻译服务…","syncState":"等待服务","notice":"导入 PDF，确认语言和保存目录后开始翻译。",
        "effectivePolicy":"生效值将在服务就绪后显示","versionDescription":version,"canSubmit":false,
        "importBusy":false,"submitLabel":"开始翻译","batchSummary":"","languageSummary":"","workSaveDestination":"",
        "pages":"","allPages":true,"dual":true,"mono":true,"autoTerms":false,"saveDirectory":"","defaultDirectory":"","taskDirectory":"","useSourceDirectory":false,"defaultToSource":false,"savedToSource":false,
        "source":"en","target":"zh-CN","languages":languages,"targets":rows(&languages)[1..],
        "channels":[],"selectedChannel":null,"activeChannelName":"等待服务","activeModel":"","activeChannelId":"","channelGuides":{},
        "channelName":"","channelState":"","service":"","services":[],"baseUrl":"","model":"","detectedModels":[],"apiKeyState":"","clearChannelKey":false,"keyReset":0,
        "qps":"4","tiers":choices(&[("eco","节能"),("balanced","均衡（默认）"),("performance","性能")]),"tier":"balanced",
        "autoCheckUpdates":true,"updateState":if stable.is_some(){"尚未检查更新"}else{"开发预览，正式更新源已停用"},
        "canDownloadUpdate":false,"canInstallUpdate":false,"dark":false,"reduceMotion":appearance["reduce_motion"]==true,"theme":theme,
        "themes":choices(&[("light","浅色"),("dark","深色"),("system","跟随系统")]),"selectedFile":null,"files":[],"tasks":[],
        "selectedTask":null,"summary":"","moreHistory":false,"exportDirectory":"","exportDestination":"","exportToSource":false,"exportDual":false,
        "exportMono":false,"exportGlossary":false,"hasSourceDirectory":false,"hasDualOutput":false,"hasMonoOutput":false,"hasGlossaryOutput":false,
        "canExport":false,"canCancel":false,"canRetry":false,"dataDirectory":home,"glossaryRows":[]
    });
    derived(&mut s);
    s
}
// Only the selected failed preview is eligible. An explicit import always wins.
fn resubmit_file(s: &Value) -> Option<&Value> {
    if !rows(&s["files"]).is_empty()
        || s["selectedFile"].is_string()
        || !s["selectedTask"].is_string()
        || text(&s["activeChannelId"]).is_empty()
    {
        return None;
    }
    let task = by_id(rows(&s["tasks"]), &s["selectedTask"])?;
    (matches!(text(&task["status"]), "failed" | "cancelled") && !text(&task["fileId"]).is_empty())
        .then_some(&task["fileId"])
}

pub fn submission(s: &Value, revision: u64) -> Result<(Value, Vec<Value>)> {
    ensure!(s["canSubmit"] == true, "请确认文件、语言、资源和输出选项。");
    let ids: Vec<Value> = match resubmit_file(s) {
        Some(id) => vec![id.clone()],
        None => rows(&s["files"]).iter().map(|f| f["id"].clone()).collect(),
    };
    ensure!(!ids.is_empty(), "请先导入 PDF。");
    let pages = if s["allPages"] == true {
        ""
    } else {
        let range = text(&s["pages"]).trim();
        ensure!(!range.is_empty(), "请输入页码范围，或选择全部页面。");
        range
    };
    let mut payload = json!({"lang_in":s["source"],"lang_out":s["target"],"pages":pages,"no_dual":s["dual"]!=true,
            "no_mono":s["mono"]!=true,"auto_term_extraction":s["autoTerms"],"export_dir":destination(s),
            "auto_export":true,"save_mode":mode(&s["useSourceDirectory"]),"channel_id":s["activeChannelId"],"channel_revision":revision});
    if s["hasRustLayout"] == true
        && s["rustLayout"] == true
        && s["dual"] == true
        && s["mono"] == false
        && s["allPages"] == true
        && s["source"] == "en"
        && s["target"] == "zh-CN"
    {
        payload["watermark_output_mode"] = json!("no_watermark");
    }
    Ok((payload, ids))
}

pub fn derived(s: &mut Value) {
    s["dark"] = json!(s["theme"] == "dark" || s["theme"] == "system" && window::system_dark());
    let n = rows(&s["files"]).len();
    let resubmit = resubmit_file(s).is_some();
    s["submitLabel"] = if resubmit {
        json!("用当前渠道重新翻译")
    } else if n > 1 {
        json!(format!("翻译全部 {n} 份"))
    } else {
        json!("开始翻译")
    };
    s["canSubmit"] = json!(
        (n > 0 || resubmit)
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
pub fn settings(s: &mut Value, v: &Value) {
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
pub fn assets(s: &mut Value, v: &Value) {
    let total = v["total_bytes"].as_f64().unwrap_or_default();
    let done = v["completed_bytes"].as_f64().unwrap_or_default();
    s["assetsReady"] = json!(v["state"] == "ready");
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
    s["apiKeyState"] = json!(if p["apiKeySet"] == true {
        "已保存此渠道密钥，留空保留"
    } else {
        "此渠道尚未保存密钥"
    });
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
    s["activeModel"] = json!(text(&active["model"]));
    select(s, key, id)?;
    Ok(active["revision"].as_u64().unwrap_or(1))
}
pub fn channel_dirty(s: &Value, key: &str) -> bool {
    let Some(p) = by_id(rows(&s["channels"]), &s["selectedChannel"]) else {
        return !key.is_empty()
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
        "dual" | "mono" | "autoTerms" | "rustLayout" | "allPages" | "useSourceDirectory"
        | "defaultToSource" | "exportToSource" | "exportDual" | "exportMono" | "exportGlossary"
        | "clearChannelKey" | "reduceMotion" | "autoCheckUpdates" => 0,
        "pages" => 4000,
        "channelName" => 80,
        "service" => 100,
        "model" => 256,
        "baseUrl" => 4096,
        "apiKey" => 8192,
        "qps" => 8,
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
        *key = text(v).to_owned();
        s["detectedModels"] = json!([]);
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
        "clearChannelKey" => s["detectedModels"] = json!([]),
        _ => {}
    }
    s[name] = v.clone();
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
    fn failed_preview_can_submit_after_channel_switch() -> Result<()> {
        let mut s = initial(&std::env::temp_dir(), None);
        s["ready"] = json!(true);
        s["assetsReady"] = json!(true);
        s["selectedTask"] = json!("old");
        let mut tasks = crate::tasks::Tasks::default();
        tasks.entries.push(json!({
            "id":"old","status":"failed","filename":"paper.pdf","file_id":"12345678__paper.pdf",
            "options":{"channel_id":"A","channel_revision":1}
        }));
        tasks.refresh(&mut s);
        let revision = channels(
            &mut s,
            &mut String::new(),
            &json!({
                "active_id":"B","profiles":[{"id":"B","revision":7,"name":"备用","service":"OpenAI"}]
            }),
        )?;
        derived(&mut s);
        assert_eq!(s["canSubmit"], true);
        assert_eq!(s["submitLabel"], "用当前渠道重新翻译");
        let (payload, ids) = submission(&s, revision)?;
        assert_eq!(ids, vec![json!("12345678__paper.pdf")]);
        assert_eq!(payload["channel_id"], "B");
        assert_eq!(payload["channel_revision"], 7);
        assert_eq!(tasks.entries[0]["options"]["channel_id"], "A");
        assert_eq!(s["canRetry"], true);

        for (name, value) in [
            ("ready", json!(false)),
            ("assetsReady", json!(false)),
            ("submitting", json!(true)),
            ("importBusy", json!(true)),
            ("selectedTask", json!("removed")),
            ("activeChannelId", json!("")),
        ] {
            let mut blocked = s.clone();
            blocked[name] = value;
            derived(&mut blocked);
            assert!(submission(&blocked, revision).is_err(), "{name}");
        }
        for status in ["running", "queued", "done", "cancelled"] {
            tasks.entries[0]["status"] = json!(status);
            tasks.refresh(&mut s);
            derived(&mut s);
            assert_eq!(s["canSubmit"], status == "cancelled");
        }
        s["files"] = json!([{"id":"new1"},{"id":"new2"}]);
        derived(&mut s);
        assert_eq!(
            submission(&s, revision)?.1,
            vec![json!("new1"), json!("new2")]
        );
        s["files"] = json!([]);
        s["dual"] = json!(false);
        s["mono"] = json!(false);
        derived(&mut s);
        assert!(submission(&s, revision).is_err());
        s["mono"] = json!(true);
        tasks.entries[0]["file_id"] = Value::Null;
        tasks.refresh(&mut s);
        derived(&mut s);
        assert!(!s["canSubmit"].as_bool().unwrap());
        Ok(())
    }

    #[test]
    fn credentials_never_return_to_the_view() -> Result<()> {
        let home = std::env::temp_dir().join("pdfmathtranslate-test-state");
        let mut s = initial(&home, None);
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
