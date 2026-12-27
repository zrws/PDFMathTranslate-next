//! Short, bounded requests used by the channel editor. Never forward a remote
//! error body, URL, challenge or response headers to UI, logs or call history.
use super::{profile::base_url, schema::engine};
use crate::providers::{probe_client, probe_reply, rejection_status};
use anyhow::{Context, Result, anyhow, ensure};
use reqwest::{Response, Url};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

const MAX_RESPONSE: usize = 512 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

fn timed_out(event: &mut Value) -> anyhow::Error {
    event["code"] = json!("timeout");
    anyhow!("渠道连接超时，请检查地址、代理或网络。")
}

fn network(event: &mut Value, e: reqwest::Error) -> anyhow::Error {
    if e.is_timeout() {
        return timed_out(event);
    }
    event["code"] = json!("network");
    anyhow!("无法连接渠道，请检查地址、证书和网络。")
}

fn http_error(event: &mut Value, code: u16) -> anyhow::Error {
    event["code"] = json!(format!("http_{code}"));
    let message = match code {
        401 => "密钥认证失败",
        402 => "渠道余额或额度不足",
        403 => "渠道拒绝访问",
        404 => "接口或模型不存在",
        429 => "请求受限，请稍后重试",
        _ => "渠道返回错误",
    };
    anyhow!("{message}（HTTP {code}）。")
}

async fn read_json(mut response: Response, event: &mut Value) -> Result<Value> {
    let mut bytes = Vec::new();
    const TOO_LARGE: &str = "渠道响应超过大小限制，请手动填写模型。";
    ensure!(
        response.content_length().unwrap_or(0) <= MAX_RESPONSE as u64,
        TOO_LARGE
    );
    while let Some(chunk) = response.chunk().await.map_err(|e| network(event, e))? {
        ensure!(chunk.len() <= MAX_RESPONSE - bytes.len(), TOO_LARGE);
        bytes.extend(chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("渠道没有返回有效的 API JSON，请核对地址。"))
}

async fn request(draft: &Value, models: bool, event: &mut Value) -> Result<Value> {
    let service = draft["service"].as_str().unwrap_or_default();
    let e = engine(service)?;
    ensure!(e.probe, "该引擎没有兼容的探测接口。");
    let base = base_url(e, draft["base_url"].as_str().unwrap_or_default())?;
    ensure!(!base.is_empty(), "请先填写该渠道的 API 地址。");
    let key = draft["api_key"].as_str().unwrap_or_default().trim();
    // Public model lists are useful before entering a key. Testing a model
    // must instead require the same credentials as activating the profile.
    ensure!(
        models || e.key.is_none() || !key.is_empty(),
        "该翻译引擎需要 API 密钥。"
    );
    let ollama = service == "Ollama";
    let client = probe_client(service, &Url::parse(&base)?)?
        .connect_timeout(Duration::from_secs(5))
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| network(event, e))?;
    let mut body = Value::Null;
    let url = if models {
        base + if ollama { "/api/tags" } else { "/models" }
    } else {
        let model = draft["model"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("请先选择模型。")?;
        body = json!({"model":model,"stream":false,
            "messages":[{"role":"user","content":"Please reply only OK."}]});
        if ollama {
            body["options"] = json!({"num_predict":16});
        } else if service == "QwenMt" {
            body["messages"][0]["content"] = json!("Hello");
            body["translation_options"] = json!({"source_lang":"English","target_lang":"Chinese"});
        } else if matches!(service, "OpenAI" | "OpenAICompatible") {
            // Reasoning tokens also count towards this limit.
            body["max_completion_tokens"] = json!(256);
        } else {
            body["max_tokens"] = json!(16);
        }
        base + if ollama {
            "/api/chat"
        } else {
            "/chat/completions"
        }
    };
    let send = |body: &Value| {
        let mut request = if models {
            client.get(&url)
        } else {
            client.post(&url).json(body)
        };
        if !key.is_empty() {
            request = request.bearer_auth(key);
        }
        request.send()
    };
    let mut response = send(&body).await.map_err(|e| network(event, e))?;
    // A legacy gateway may reject the new field. Only retry a structured
    // unsupported-parameter error, never a generic error or a billed reply.
    let status = response.status().as_u16();
    if matches!(status, 400 | 422) && body.get("max_completion_tokens").is_some() {
        let error = read_json(response, event)
            .await
            .map_err(|_| http_error(event, status))?;
        if let Some(code) = rejection_status(&error) {
            return Err(http_error(event, code));
        }
        if error["error"]["param"] != "max_completion_tokens"
            || !matches!(
                error["error"]["code"].as_str(),
                Some("unsupported_parameter" | "unknown_parameter")
            )
            || !error["usage"].is_null()
        {
            return Err(http_error(event, status));
        }
        body.as_object_mut()
            .unwrap()
            .remove("max_completion_tokens");
        body["max_tokens"] = json!(16);
        response = send(&body).await.map_err(|e| network(event, e))?;
    }
    if !response.status().is_success() {
        let status = response.status().as_u16();
        if matches!(status, 400 | 429)
            && let Ok(data) = read_json(response, event).await
            && let Some(code) = rejection_status(&data)
        {
            return Err(http_error(event, code));
        }
        return Err(http_error(event, status));
    }
    let data = read_json(response, event).await?;
    if let Some(code) = rejection_status(&data) {
        return Err(http_error(event, code));
    }
    ensure!(
        data["error"].is_null(),
        "渠道拒绝了测试请求，请检查服务和模型。"
    );
    if models {
        let (field, id) = if ollama {
            ("models", "name")
        } else {
            ("data", "id")
        };
        let rows = data[field]
            .as_array()
            .context("该地址没有返回兼容的模型列表，请手动填写模型。")?;
        let ids: Vec<_> = rows
            .iter()
            .filter_map(|r| r[id].as_str())
            .filter(|v| {
                !v.trim().is_empty()
                    && (service != "QwenMt" || v.contains("qwen-mt"))
                    && v.chars().count() <= 256
                    && !v.chars().any(char::is_control)
                    && (key.is_empty() || !v.contains(key))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .take(500)
            .collect();
        ensure!(
            service != "QwenMt" || !ids.is_empty(),
            "当前账号未返回 Qwen-MT 模型，请检查模型权限或手动填写模型 ID。"
        );
        ensure!(
            !ids.is_empty(),
            "渠道没有提供可用模型，请手动填写模型或检查权限。"
        );
        return Ok(json!({"models":ids,"message":format!("已发现 {} 个模型。",ids.len())}));
    }
    let (valid, input, output) = probe_reply(&data, ollama);
    for (name, value) in [("input_tokens", input), ("output_tokens", output)] {
        if let Some(n) = value {
            event[name] = json!(n);
        }
    }
    ensure!(valid, "渠道未返回完整有效的文本，请检查模型和输出限制。");
    Ok(json!({"message":"渠道与所选模型测试成功。"}))
}

pub async fn probe(draft: &Value, models: bool) -> (Result<Value>, Value) {
    let timer = Instant::now();
    let mut event =
        json!({"started":crate::control::now(),"status":"error","code":"invalid_response"});
    let mut result = tokio::time::timeout(TIMEOUT, request(draft, models, &mut event))
        .await
        .unwrap_or_else(|_| Err(timed_out(&mut event)));
    event["duration"] = json!(timer.elapsed().as_millis() as u64);
    if let Ok(value) = result.as_mut() {
        value["latency_ms"] = event["duration"].clone();
        event["status"] = json!("ok");
        event["code"] = json!("");
    }
    (result, event)
}
