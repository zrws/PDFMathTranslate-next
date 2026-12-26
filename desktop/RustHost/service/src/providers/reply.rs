//! Only fixed error categories and usage counters cross the worker boundary.
//! Request URLs, response bodies and child stderr can contain credentials.
use std::time::Duration;

use brayer::engine::{errors::EngineError, translator::TokenUsage};
use serde_json::Value;

#[derive(Debug)]
pub(super) struct Reply {
    // A model can bill for a completion even when it refuses the request
    // or reaches a length limit. Account for that receipt before propagating
    // the content error. No rejected text is ever returned to the cache.
    pub text: Result<String, Failure>,
    pub input: Option<u64>,
    pub output: Option<u64>,
    cached: u64,
    total: Option<u64>,
}

fn count(value: &Value) -> Option<u64> {
    value.as_u64().filter(|v| *v < (1 << 53))
}

impl Reply {
    fn new(value: Result<&str, Failure>) -> Self {
        Self {
            text: value.and_then(|s| {
                let text = s.trim();
                if text.is_empty() {
                    Err(Failure::Invalid)
                } else {
                    Ok(text.to_owned())
                }
            }),
            input: None,
            output: None,
            cached: 0,
            total: None,
        }
    }

    pub fn text(value: &str) -> Self {
        Self::new(Ok(value))
    }

    pub fn observed(value: Result<&str, Failure>, data: &Value) -> Self {
        let mut reply = Self::new(value);
        let usage = &data["usage"];
        reply.input = count(&usage["prompt_tokens"])
            .or_else(|| count(&usage["input_tokens"]))
            .or_else(|| count(&data["prompt_eval_count"]));
        reply.output = count(&usage["completion_tokens"])
            .or_else(|| count(&usage["output_tokens"]))
            .or_else(|| count(&data["eval_count"]));
        reply.cached = count(&usage["prompt_cache_hit_tokens"])
            .or_else(|| count(&usage["prompt_tokens_details"]["cached_tokens"]))
            .or_else(|| count(&usage["input_tokens_details"]["cached_tokens"]))
            .or_else(|| count(&usage["cache_read_input_tokens"]))
            .unwrap_or(0);
        reply.total = count(&usage["total_tokens"]);
        reply
    }

    pub fn record(&self, usage: &mut TokenUsage) {
        let prompt = self.input.unwrap_or(0);
        let completion = self.output.unwrap_or(0);
        usage.prompt = usage.prompt.saturating_add(prompt);
        usage.completion = usage.completion.saturating_add(completion);
        usage.cached = usage.cached.saturating_add(self.cached);
        usage.total = usage
            .total
            .saturating_add(self.total.unwrap_or(prompt + completion));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Http(u16, Option<Duration>),
    Invalid,
    Timeout,
    Network,
    Connect,
    Command,
    Cancelled,
}

impl Failure {
    pub fn code(self) -> String {
        match self {
            Self::Http(status, _) => format!("http_{status}"),
            Self::Invalid => "invalid_response".into(),
            Self::Timeout => "timeout".into(),
            Self::Network | Self::Connect => "network".into(),
            Self::Command => "engine".into(),
            Self::Cancelled => "cancelled".into(),
        }
    }

    pub fn error(self) -> EngineError {
        let (kind, message) = match self {
            Self::Http(400 | 413 | 422, _) => ("BadRequestError", "翻译服务无法接受当前请求。"),
            Self::Http(401, _) => ("AuthenticationError", "翻译服务密钥无效。"),
            Self::Http(402, _) => ("PaymentRequiredError", "翻译服务余额不足或需要付费。"),
            Self::Http(403, _) => ("PermissionDeniedError", "该渠道拒绝访问，请检查权限。"),
            Self::Http(404, _) => ("NotFoundError", "翻译接口或模型不存在。"),
            Self::Http(429, _) => ("RateLimitError", "翻译服务请求过多，请稍后重试。"),
            Self::Http(status, _) => {
                return EngineError::new("APIStatusError", format!("翻译接口返回 HTTP {status}。"));
            }
            Self::Invalid => ("APIResponseError", "翻译服务未返回有效译文。"),
            Self::Timeout => ("APITimeoutError", "翻译服务响应超时。"),
            Self::Network | Self::Connect => {
                ("APIConnectionError", "无法连接翻译服务，请检查地址和网络。")
            }
            Self::Command => ("ProcessError", "外部翻译命令未正常运行，请检查程序及参数。"),
            Self::Cancelled => ("Cancelled", "翻译已取消。"),
        };
        EngineError::new(kind, message)
    }

    /// Retry explicit throttling and transient errors only. A timeout after a
    /// request was sent has an unknown billing outcome and is not replayed.
    pub fn retry_delay(self, attempt: u32) -> Option<Duration> {
        let header = match self {
            Self::Http(429, d) if attempt < 100 => d,
            Self::Http(408 | 500..=599, d) if attempt < 5 => d,
            Self::Connect if attempt < 5 => None,
            _ => return None,
        };
        Some(header.unwrap_or_else(|| Duration::from_secs((1 << (attempt - 1).min(4)).min(15))))
    }
}

impl From<reqwest::Error> for Failure {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_connect() {
            Self::Connect
        } else {
            Self::Network
        }
    }
}
