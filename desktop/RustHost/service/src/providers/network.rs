//! Resolve the original per-engine settings to one pooled HTTP client and
//! immutable wire options per channel. No traffic is sent during validation.
use std::{net::IpAddr, sync::Arc, time::Duration};

use anyhow::{Result, anyhow, bail, ensure};
use brayer::engine::engines::{PROVIDERS, resolve};
use reqwest::{
    Client, Url,
    header::{HeaderMap, HeaderValue},
    redirect::Policy,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::language;
use tokio::sync::OnceCell;

mod wire;
pub(crate) use wire::{probe_reply, rejection_status};

const FREE_1: &str = "https://api1.pdf2zh-next.com/chatproxy";
const FREE_2: &str = "https://api2.pdf2zh-next.com/chatproxy";
const DASH_SCOPE: &str = "https://dashscope.aliyuncs.com/compatible-mode/v1";
const QWEN_DOMAIN: &str = "This sentence is extracted from a scientific paper. When translating, please pay close attention to the use of specialized troubleshooting terminologies and adhere to scientific sentence structures to maintain the technical rigor and precision of the original text.";

pub(super) struct Network {
    client: Client,
    url: Url,
    protocol: Protocol,
    pub(super) account_scope: Option<String>,
    key: String,
    from: String,
    to: String,
}

struct FreeEndpoint {
    url: Url,
    qps: u64,
    workers: u64,
}

enum Protocol {
    Chat {
        options: Value,
        json_mode: bool,
        azure: bool,
        xinference: bool,
        session: Option<String>,
    },
    Free {
        json_mode: bool,
        alternate: Url,
        selected: Arc<OnceCell<FreeEndpoint>>,
    },
    Ollama {
        num_predict: u64,
    },
    QwenMt {
        domains: Value,
    },
    Google,
    Bing,
    Azure,
    DeepL,
    Tencent {
        id: String,
    },
    AnythingLlm,
    Dify,
}

impl Protocol {
    fn timeout_seconds(&self, configured: Option<f64>) -> f64 {
        configured.unwrap_or(match self {
            // Match the OpenAI SDK default. Local CPU inference on Ollama
            // can also take minutes and still needs a cancellable deadline.
            Self::Chat {
                xinference: false, ..
            }
            | Self::QwenMt { .. }
            | Self::Ollama { .. } => 600.0,
            Self::Free { .. } => 100.0,
            _ => 60.0,
        })
    }
}

fn field<'a>(detail: &'a Value, key: &str, default: &'a str) -> &'a str {
    detail[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
}

fn required(detail: &Value, key: &str) -> Result<String> {
    let value = field(detail, key, "");
    ensure!(!value.is_empty(), "请填写渠道参数 {key}。");
    Ok(value.to_owned())
}

fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow!("请填写有效的翻译接口地址。"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && !raw.contains(['\\', '?', '#'])
            && !raw.contains(|c: char| c.is_control() || c.is_whitespace()),
        "翻译接口地址应为 HTTP(S) 地址，不能包含账号、查询参数或片段。"
    );
    Ok(url)
}

fn api_url(base: &str, path: &str) -> Result<Url> {
    let base = base.trim_end_matches('/');
    let base = base.strip_suffix(path).unwrap_or(base);
    endpoint(&format!("{base}{path}"))
}

/// Honor the SDK's optional billing context only on the official HTTPS
/// origin. In particular, an OpenAI base URL override must never send
/// account metadata to a local model, gateway, or alternate port.
fn openai_identity(
    service: &str,
    url: &Url,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<(HeaderMap, Option<String>)> {
    let mut headers = HeaderMap::new();
    if service != "OpenAI"
        || url.scheme() != "https"
        || url.host_str() != Some("api.openai.com")
        || url.port_or_known_default() != Some(443)
    {
        return Ok((headers, None));
    }
    let organization = lookup("OPENAI_ORG_ID").unwrap_or_default();
    let project = lookup("OPENAI_PROJECT_ID").unwrap_or_default();
    for (name, value) in [
        ("openai-organization", organization.as_str()),
        ("openai-project", project.as_str()),
    ] {
        if value.is_empty() {
            continue;
        }
        ensure!(
            value.len() <= 512 && value.bytes().all(|b| b.is_ascii_graphic()),
            "请检查 OpenAI 组织或项目标识。"
        );
        let mut value =
            HeaderValue::from_str(value).map_err(|_| anyhow!("请检查 OpenAI 组织或项目标识。"))?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    let scope = (!headers.is_empty()).then(|| super::digest(&["openai", &organization, &project]));
    Ok((headers, scope))
}

fn client_builder(url: &Url, headers: HeaderMap) -> reqwest::ClientBuilder {
    // Authorization headers include service-specific names unknown to
    // reqwest. Never forward a credential or source paragraph on redirects.
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .default_headers(headers);
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    if host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    {
        builder = builder.no_proxy();
    }
    builder
}

// Discovery must not forward local model credentials through a system proxy.
// Use exactly the same redirect, origin and account restrictions as the worker.
pub(crate) fn probe_client(service: &str, url: &Url) -> Result<reqwest::ClientBuilder> {
    let (headers, _) = openai_identity(service, url, |name| std::env::var(name).ok())?;
    Ok(client_builder(url, headers))
}

fn client(url: &Url, seconds: f64, headers: HeaderMap) -> Result<Client> {
    let timeout = Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|d| !d.is_zero() && d.as_secs() <= 86_400)
        .ok_or_else(|| anyhow!("请检查翻译超时设置。"))?;
    client_builder(url, headers)
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .pool_max_idle_per_host(8)
        .build()
        .map_err(|_| anyhow!("无法初始化翻译网络客户端。"))
}

impl Network {
    pub(super) fn new(
        service: &str,
        detail: &Value,
        source: &str,
        target: &str,
    ) -> Result<(Self, Vec<String>)> {
        let from = language::map(service, source, false)?;
        let to = language::map(service, target, true)?;
        let mut models = vec![String::new()];
        let mut key = String::new();
        let mut timeout = None;
        let (url, protocol) =
            if let Some(provider) = PROVIDERS.iter().find(|p| p.provider_type == service) {
                let engine = resolve(
                    provider,
                    detail
                        .as_object()
                        .ok_or_else(|| anyhow!("缺少渠道配置。"))?,
                )
                .map_err(|e| anyhow!(e))?;
                let base = match (service, engine.base_url.as_deref()) {
                    (_, Some(url)) => url,
                    ("OpenAI", None) => "https://api.openai.com/v1",
                    ("AliyunDashScope", None) => DASH_SCOPE,
                    _ => bail!("请填写翻译渠道的接口地址。"),
                };
                let url = api_url(base, "/chat/completions")?;
                let session = (url.host_str() == Some("opencode.ai"))
                    .then(|| format!("pdfmathtranslate-{}", Uuid::new_v4().simple()));
                key = engine.api_key;
                timeout = engine.timeout;
                ensure!(!engine.model.is_empty(), "请选择翻译模型。");
                models[0] = engine.model;
                let mut options = Value::Object(engine.extra_body);
                if let Some(t) = engine.temperature {
                    options["temperature"] = json!(t);
                }
                if let Some(effort) = engine.reasoning_effort {
                    options["reasoning_effort"] = json!(effort);
                }
                (
                    url,
                    Protocol::Chat {
                        options,
                        json_mode: engine.enable_json_mode,
                        azure: false,
                        xinference: false,
                        session,
                    },
                )
            } else {
                match service {
                    "AzureOpenAI" => {
                        key = required(detail, "azure_openai_api_key")?;
                        let base = required(detail, "azure_openai_base_url")?;
                        models[0] = field(detail, "azure_openai_model", "gpt-4o-mini").to_owned();
                        let model = models[0].as_str();
                        ensure!(!matches!(model, "." | ".."), "请检查 Azure 部署名称。");
                        let mut url = api_url(&base, "/openai")?;
                        url.path_segments_mut()
                            .map_err(|_| anyhow!("请检查 Azure 接口地址。"))?
                            .extend(["deployments", model, "chat", "completions"]);
                        url.query_pairs_mut().append_pair(
                            "api-version",
                            field(detail, "azure_openai_api_version", "2024-06-01"),
                        );
                        (
                            url,
                            Protocol::Chat {
                                options: json!({"temperature":0}),
                                json_mode: false,
                                azure: true,
                                xinference: false,
                                session: None,
                            },
                        )
                    }
                    "SiliconFlow" => {
                        key = required(detail, "siliconflow_api_key")?;
                        models[0] = field(detail, "siliconflow_model", "Qwen/Qwen2.5-7B-Instruct")
                            .to_owned();
                        let url = api_url(
                            field(
                                detail,
                                "siliconflow_base_url",
                                "https://api.siliconflow.cn/v1",
                            ),
                            "/chat/completions",
                        )?;
                        let mut options = json!({"temperature":0});
                        if detail["siliconflow_send_enable_thinking_param"] == true {
                            options["enable_thinking"] =
                                json!(detail["siliconflow_enable_thinking"] == true);
                        }
                        if detail["siliconflow_enable_json_mode"] == true {
                            options["response_format"] = json!({"type":"json_object"});
                        }
                        (
                            url,
                            Protocol::Chat {
                                options,
                                json_mode: false,
                                azure: false,
                                xinference: false,
                                session: None,
                            },
                        )
                    }
                    "SiliconFlowFree" => {
                        let json_mode = detail["siliconflow_free_enable_json_mode"] == true;
                        (
                            endpoint(FREE_1)?,
                            Protocol::Free {
                                json_mode,
                                alternate: endpoint(FREE_2)?,
                                selected: Arc::new(OnceCell::new()),
                            },
                        )
                    }
                    "Xinference" => {
                        models = field(detail, "xinference_model", "gemma-2-it")
                            .split(';')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect();
                        ensure!(!models.is_empty(), "请选择 Xinference 模型。");
                        let base = required(detail, "xinference_host")?;
                        let url = api_url(api_url(&base, "/v1")?.as_str(), "/chat/completions")?;
                        (
                            url,
                            Protocol::Chat {
                                options: json!({"temperature":0}),
                                json_mode: false,
                                azure: false,
                                xinference: true,
                                session: None,
                            },
                        )
                    }
                    "Ollama" => {
                        models[0] = field(detail, "ollama_model", "gemma2").to_owned();
                        let url = api_url(
                            field(detail, "ollama_host", "http://localhost:11434"),
                            "/api/chat",
                        )?;
                        (
                            url,
                            Protocol::Ollama {
                                // The legacy adapter raises negative values
                                // to the per-input minimum (5 × characters).
                                num_predict: detail["num_predict"]
                                    .as_i64()
                                    .map(|n| n.max(0) as u64)
                                    .unwrap_or(2000),
                            },
                        )
                    }
                    "QwenMt" => {
                        key = required(detail, "qwenmt_api_key")?;
                        models[0] = field(detail, "qwenmt_model", "qwen-mt-plus").to_owned();
                        ensure!(models[0].contains("qwen-mt"), "请选择 Qwen-MT 模型。");
                        let url = api_url(
                            field(detail, "qwenmt_base_url", DASH_SCOPE),
                            "/chat/completions",
                        )?;
                        let domains = detail
                            .get("ali_domains")
                            .cloned()
                            .unwrap_or_else(|| json!(QWEN_DOMAIN));
                        (url, Protocol::QwenMt { domains })
                    }
                    "Google" => (
                        endpoint("https://translate.google.com/m")?,
                        Protocol::Google,
                    ),
                    "Bing" => (endpoint("https://www.bing.com/translator")?, Protocol::Bing),
                    "Azure" => {
                        key = required(detail, "azure_api_key")?;
                        let url = api_url(
                            field(detail, "azure_endpoint", "https://api.translator.azure.cn"),
                            "/translate",
                        )?;
                        (url, Protocol::Azure)
                    }
                    "DeepL" => {
                        key = required(detail, "deepl_auth_key")?;
                        let host = if key.ends_with(":fx") {
                            "https://api-free.deepl.com"
                        } else {
                            "https://api.deepl.com"
                        };
                        (api_url(host, "/v2/translate")?, Protocol::DeepL)
                    }
                    "TencentMechineTranslation" => {
                        let id = required(detail, "tencentcloud_secret_id")?;
                        key = required(detail, "tencentcloud_secret_key")?;
                        ensure!(
                            id.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
                            "请检查腾讯云 SecretId。"
                        );
                        (
                            endpoint("https://tmt.tencentcloudapi.com/")?,
                            Protocol::Tencent { id },
                        )
                    }
                    "AnythingLLM" => {
                        key = required(detail, "anythingllm_apikey")?;
                        (
                            endpoint(&required(detail, "anythingllm_url")?)?,
                            Protocol::AnythingLlm,
                        )
                    }
                    "Dify" => {
                        key = required(detail, "dify_apikey")?;
                        (endpoint(&required(detail, "dify_url")?)?, Protocol::Dify)
                    }
                    _ => bail!("不支持的翻译渠道。"),
                }
            };
        ensure!(
            HeaderValue::from_str(&key).is_ok() && !key.contains(char::is_control),
            "请检查翻译密钥。"
        );
        ensure!(
            models.iter().all(|m| !m.contains(char::is_control)
                && !m.contains("://")
                && (key.is_empty() || m != &key)
                && (key.len() < 8 || !m.contains(&key))),
            "请检查模型名称。"
        );
        let (headers, account_scope) =
            openai_identity(service, &url, |name| std::env::var(name).ok())?;
        let client = client(&url, protocol.timeout_seconds(timeout), headers)?;
        Ok((
            Self {
                client,
                url,
                protocol,
                account_scope,
                key,
                from,
                to,
            },
            models,
        ))
    }

    pub(super) fn supports_prompt(&self) -> bool {
        matches!(
            self.protocol,
            Protocol::Chat { .. } | Protocol::Ollama { .. } | Protocol::Free { .. }
        )
    }

    pub(super) fn num_predict(&self, source: &str) -> Option<u64> {
        let Protocol::Ollama { num_predict } = &self.protocol else {
            return None;
        };
        Some((*num_predict).max((source.chars().count() as u64).saturating_mul(5)))
    }

    pub(super) fn needs_prompt(&self) -> bool {
        self.supports_prompt() || matches!(self.protocol, Protocol::AnythingLlm)
    }

    pub(super) fn max_chars(&self) -> usize {
        match self.protocol {
            Protocol::Google => 5000,
            Protocol::Bing => 1000,
            _ => usize::MAX,
        }
    }
}

#[cfg(test)]
mod tests;
