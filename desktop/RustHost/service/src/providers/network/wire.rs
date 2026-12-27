//! Wire protocols. Bound the size of every response, including HTML,
//! discovery and chunked responses, before handing it to a parser.
use std::{sync::OnceLock, time::Duration};

use brayer::engine::translator::parse_retry_after;
use regex::Regex;
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{Value, json};

use super::{FreeEndpoint, Network, Protocol};
use crate::providers::{
    Cancel, Input, MAX_REPLY_BYTES,
    budget::Budget,
    reply::{Failure, Reply},
    run_io, tencent,
};

/// Some gateways return HTTP 200 on a rejected request. OpenAI's 429
/// can also mean a depleted quota. Only use documented machine-readable
/// codes, never untrusted human-readable messages or translation content.
fn rejection(data: &Value) -> Option<Failure> {
    if let Some(code) = data["Response"]["Error"]["Code"].as_str() {
        let status = match code.split('.').next()? {
            "AuthFailure" => 401,
            "UnauthorizedOperation" => 403,
            "RequestLimitExceeded" => 429,
            "FailedOperation" if code == "FailedOperation.ArrearsError" => 402,
            _ => return None,
        };
        return Some(Failure::Http(status, None));
    }
    for field in ["code", "type"] {
        let status = match data["error"][field].as_str() {
            Some("insufficient_quota" | "billing_hard_limit_reached" | "insufficient_balance") => {
                402
            }
            Some("invalid_api_key" | "authentication_error") => 401,
            Some("permission_denied" | "account_deactivated") => 403,
            Some("model_not_found") => 404,
            _ => continue,
        };
        return Some(Failure::Http(status, None));
    }
    None
}

async fn body(response: &mut reqwest::Response, limit: usize) -> Result<Vec<u8>, Failure> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Failure::Invalid);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > limit {
            return Err(Failure::Invalid);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

async fn read(req: RequestBuilder) -> Result<Vec<u8>, Failure> {
    let mut response = req.send().await?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let delay = parse_retry_after(response.headers()).map(Duration::from_secs_f64);
        if matches!(status, 400 | 429)
            && let Ok(data) = body(&mut response, 64 * 1024).await
            && let Ok(value) = serde_json::from_slice(&data)
            && let Some(error @ Failure::Http(401..=404, _)) = rejection(&value)
        {
            return Err(error);
        }
        return Err(Failure::Http(status, delay));
    }
    body(&mut response, MAX_REPLY_BYTES).await
}

async fn request(req: RequestBuilder) -> Result<Value, Failure> {
    let data = serde_json::from_slice(&read(req).await?).map_err(|_| Failure::Invalid)?;
    if let Some(error) = rejection(&data) {
        return Err(error);
    }
    Ok(data)
}
fn text(value: &Value) -> Result<&str, Failure> {
    value.as_str().ok_or(Failure::Invalid)
}

fn visible(content: &str) -> Result<&str, Failure> {
    match content.trim_start().strip_prefix("<think>") {
        Some(after) => after
            .split_once("</think>")
            .map(|(_, text)| text)
            .ok_or(Failure::Invalid),
        None => Ok(content),
    }
}

fn choice(data: &Value, xinference: bool) -> Reply {
    let choice = &data["choices"][0];
    // Some compatible gateways serialize the optional refusal as an
    // empty string or false even for successful text completions.
    let refused = match &choice["message"]["refusal"] {
        Value::Null | Value::Bool(false) => false,
        Value::String(reason) => !reason.trim().is_empty(),
        _ => true,
    };
    if refused
        || matches!(
            choice["finish_reason"].as_str(),
            Some("length" | "content_filter" | "tool_calls" | "function_call")
        )
    {
        return Reply::observed(Err(Failure::Invalid), data);
    }
    let content = text(&choice["message"]["content"]);
    if xinference && let Ok(content) = content {
        return Reply::observed(visible(&content.replace("<end_of_turn>", "")), data);
    }
    Reply::observed(content.and_then(visible), data)
}

fn ollama_choice(data: &Value) -> Reply {
    let content = if data["done_reason"] == "length" || data["done"] == false {
        Err(Failure::Invalid)
    } else {
        text(&data["message"]["content"]).and_then(visible)
    };
    Reply::observed(content, data)
}

pub(crate) fn rejection_status(data: &Value) -> Option<u16> {
    match rejection(data) {
        Some(Failure::Http(status, _)) => Some(status),
        _ => None,
    }
}

// A probe should never accept a reply the worker would reject or return the
// provider's text to the UI. Retain billed token counts even on invalid text.
pub(crate) fn probe_reply(data: &Value, ollama: bool) -> (bool, Option<u64>, Option<u64>) {
    let reply = if ollama {
        ollama_choice(data)
    } else {
        choice(data, false)
    };
    (reply.text.is_ok(), reply.input, reply.output)
}

impl Input {
    fn messages(&self) -> Vec<Value> {
        let mut result = Vec::with_capacity(2);
        if let Some(system) = &self.system {
            result.push(json!({"role":"system","content":system}));
        }
        result.push(json!({"role":"user","content":self.user}));
        result
    }
}

impl Network {
    pub(in crate::providers) fn prepare(
        &self,
        budget: &Budget,
        cancel: &Cancel,
    ) -> Result<(), Failure> {
        if let Protocol::Free {
            alternate,
            selected,
            ..
        } = &self.protocol
        {
            if selected.get().is_none() {
                let client = self.client.clone();
                let urls = [self.url.clone(), alternate.clone()];
                let ready = selected.clone();
                // A cancelled discovery must not disable a later pass.
                run_io(cancel, async move {
                    ready
                        .get_or_try_init(|| discover(client, urls))
                        .await
                        .map(|_| ())
                })?;
            }
            let selected = selected.get().ok_or(Failure::Network)?;
            budget.constrain(selected.qps, selected.workers);
        }
        Ok(())
    }

    pub(in crate::providers) async fn translate(
        &self,
        model: &str,
        input: &Input,
    ) -> Result<Reply, Failure> {
        let mut reply = self.send(model, input).await?;
        // A misconfigured reverse proxy may return a reflected request as
        // its answer. Never write a credential into a PDF or the cache.
        if self.key.len() >= 8
            && reply
                .text
                .as_ref()
                .is_ok_and(|text| text.contains(self.key.as_str()))
        {
            reply.text = Err(Failure::Invalid);
        }
        Ok(reply)
    }

    async fn send(&self, model: &str, input: &Input) -> Result<Reply, Failure> {
        let post = || self.client.post(self.url.clone());
        let user = &input.user;
        match &self.protocol {
            Protocol::Chat {
                options,
                json_mode,
                azure,
                xinference,
                session,
            } => {
                let mut body = options.clone();
                body["model"] = json!(model);
                body["messages"] = Value::Array(input.messages());
                if *json_mode && input.json_mode {
                    body["response_format"] = json!({"type":"json_object"});
                }
                if input.fast {
                    if body.get("thinking").is_some() {
                        body["thinking"] = json!({"type":"disabled"});
                        if let Some(object) = body.as_object_mut() {
                            object.remove("reasoning_effort");
                        }
                    } else if body.get("reasoning_effort").is_some() {
                        body["reasoning_effort"] = json!("low");
                    }
                    if body.get("enable_thinking").is_some() {
                        body["enable_thinking"] = json!(false);
                    }
                }
                let mut req = post();
                if *azure {
                    req = req.header("api-key", &self.key);
                } else if !self.key.is_empty() {
                    req = req.bearer_auth(&self.key);
                }
                if let Some(id) = session {
                    req = req.header("x-opencode-session", id);
                }
                Ok(choice(&request(req.json(&body)).await?, *xinference))
            }
            Protocol::Ollama { .. } => {
                let size = input.num_predict.ok_or(Failure::Invalid)?;
                let body = json!({
                    "model":model,"messages":input.messages(),"stream":false,
                    "options":{"temperature":0,"num_predict":size},
                });
                let data = request(post().json(&body)).await?;
                Ok(ollama_choice(&data))
            }
            Protocol::Free {
                json_mode,
                selected,
                ..
            } => {
                let endpoint = selected.get().ok_or(Failure::Network)?;
                let mut body = json!({"text":input.combined()});
                if *json_mode && input.json_mode {
                    body["requestJsonMode"] = json!(true);
                }
                let data = request(self.client.post(endpoint.url.clone()).json(&body)).await?;
                Ok(Reply::observed(
                    text(&data["content"]).and_then(visible),
                    &data,
                ))
            }
            Protocol::QwenMt { domains } => {
                let data = request(post().bearer_auth(&self.key).json(&json!({
                    "messages":input.messages(), "model":model,"temperature":0,
                    "translation_options":{"source_lang":self.from,"target_lang":self.to,"domains":domains},
                }))).await?;
                Ok(choice(&data, false))
            }
            Protocol::Azure => {
                let mut req = post()
                    .header("Ocp-Apim-Subscription-Key", &self.key)
                    .header("Ocp-Apim-Subscription-Region", "chinaeast2")
                    .query(&[("api-version", "3.0"), ("to", &self.to)]);
                if !self.from.eq_ignore_ascii_case("auto") {
                    req = req.query(&[("from", &self.from)]);
                }
                let data = request(req.json(&json!([{"Text":user}]))).await?;
                Ok(Reply::text(text(&data[0]["translations"][0]["text"])?))
            }
            Protocol::DeepL => {
                let mut body = json!({"text":[user],"target_lang":self.to});
                if self.from != "auto" {
                    body["source_lang"] = json!(self.from);
                }
                let data = request(
                    post()
                        .header("Authorization", format!("DeepL-Auth-Key {}", self.key))
                        .json(&body),
                )
                .await
                .map_err(|failure| match failure {
                    Failure::Http(456, _) => Failure::Http(402, None),
                    other => other,
                })?;
                Ok(Reply::text(text(&data["translations"][0]["text"])?))
            }
            Protocol::Tencent { id } => {
                let body =
                    json!({"SourceText":user,"Source":self.from,"Target":self.to,"ProjectId":0});
                let data =
                    request(tencent::request(post(), id, &self.key, body.to_string())).await?;
                Ok(Reply::text(text(&data["Response"]["TargetText"])?))
            }
            Protocol::AnythingLlm => {
                let body = json!({"message":input.messages(), "mode":"chat","sessionId":"translation_expert"});
                let data = request(
                    post()
                        .bearer_auth(&self.key)
                        .header("accept", "application/json")
                        .json(&body),
                )
                .await?;
                Ok(Reply::text(text(&data["textResponse"])?))
            }
            Protocol::Dify => {
                let body = json!({"inputs":{"lang_out":self.to,"lang_in":self.from,"text":user},
                    "response_mode":"blocking","user":"translator-service"});
                let data = request(post().bearer_auth(&self.key).json(&body)).await?;
                Ok(Reply::text(text(&data["data"]["outputs"]["text"])?))
            }
            Protocol::Google => self.google(user).await,
            Protocol::Bing => self.bing(user).await,
        }
    }

    async fn google(&self, user: &str) -> Result<Reply, Failure> {
        static CONTAINER: OnceLock<Regex> = OnceLock::new();
        static CONTROL: OnceLock<Regex> = OnceLock::new();
        let req = self
            .client
            .get(self.url.clone())
            .header(
                "User-Agent",
                "Mozilla/4.0 (compatible; MSIE 6.0; Windows NT 5.1; SV1)",
            )
            .query(&[("tl", self.to.as_str()), ("sl", &self.from), ("q", user)]);
        let bytes = read(req).await?;
        let html = std::str::from_utf8(&bytes).map_err(|_| Failure::Invalid)?;
        let pattern = CONTAINER
            .get_or_init(|| Regex::new(r#"(?s)class="(?:t0|result-container)">(.*?)<"#).unwrap());
        let content = pattern
            .captures(html)
            .and_then(|c| c.get(1))
            .ok_or(Failure::Invalid)?
            .as_str();
        let decoded = html_escape::decode_html_entities(content);
        let control = CONTROL.get_or_init(|| Regex::new(r"\p{C}").unwrap());
        Ok(Reply::text(&control.replace_all(&decoded, "")))
    }

    async fn bing(&self, user: &str) -> Result<Reply, Failure> {
        const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
        static IG: OnceLock<Regex> = OnceLock::new();
        static IID: OnceLock<Regex> = OnceLock::new();
        static SESSION: OnceLock<Regex> = OnceLock::new();
        let bytes = read(
            self.client
                .get(self.url.clone())
                .header("User-Agent", AGENT),
        )
        .await?;
        let html = std::str::from_utf8(&bytes).map_err(|_| Failure::Invalid)?;
        let ig = IG
            .get_or_init(|| Regex::new(r#""ig"\s*:\s*"([^"]+)""#).unwrap())
            .captures(html)
            .ok_or(Failure::Invalid)?;
        let iid = IID
            .get_or_init(|| Regex::new(r#"data-iid="([^"]+)""#).unwrap())
            .captures_iter(html)
            .last()
            .ok_or(Failure::Invalid)?;
        let session = SESSION
            .get_or_init(|| {
                Regex::new(r#"params_AbusePreventionHelper\s*=\s*\[\s*(\d+)\s*,\s*"([^"]+)"\s*,"#)
                    .unwrap()
            })
            .captures(html)
            .ok_or(Failure::Invalid)?;
        let api = self
            .url
            .join("ttranslatev3")
            .map_err(|_| Failure::Invalid)?;
        let response = request(
            self.client
                .post(api)
                .header("User-Agent", AGENT)
                .query(&[("IG", &ig[1]), ("IID", &iid[1])])
                .form(&[
                    ("fromLang", self.from.as_str()),
                    ("to", &self.to),
                    ("text", user),
                    ("token", &session[2]),
                    ("key", &session[1]),
                ]),
        )
        .await?;
        Ok(Reply::text(text(&response[0]["translations"][0]["text"])?))
    }
}

// The free service publishes two independent endpoints. Require two healthy
// responses out of three checks. Stop waiting once one endpoint is healthy.
async fn healthy(client: &Client, url: &Url) -> bool {
    let mut ok = 0;
    for _ in 0..3 {
        let req = client
            .post(format!("{url}/check"))
            .timeout(Duration::from_secs(5));
        if request(req)
            .await
            .is_ok_and(|value| value["status"] == "ok")
        {
            ok += 1;
            if ok == 2 {
                return true;
            }
        }
    }
    false
}

async fn discover(client: Client, [first, other]: [Url; 2]) -> Result<FreeEndpoint, Failure> {
    let alternate = {
        let primary = healthy(&client, &first);
        let secondary = healthy(&client, &other);
        tokio::pin!(primary, secondary);
        tokio::select! {
            ok = &mut primary => !ok && secondary.await,
            ok = &mut secondary => ok,
        }
    };
    let url = if alternate { other } else { first };
    let mut result = FreeEndpoint {
        url,
        qps: 10,
        workers: 100,
    };
    let config = client
        .get(format!("{}/config", result.url))
        .timeout(Duration::from_secs(5));
    if let Ok(data) = request(config).await
        && data["status"] == "ok"
        && let (Some(qps), Some(workers)) = (data["qps"].as_u64(), data["max_pool_size"].as_u64())
        && qps > 0
        && workers > 0
    {
        result.qps = qps;
        result.workers = workers;
    }
    Ok(result)
}
