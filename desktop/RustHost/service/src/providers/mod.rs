//! Rust adapter for PDFMathTranslate's main and optional terminology channels.
//! Brayer calls a synchronous backend from its worker pool. Async network and
//! CLI jobs share two I/O threads, regardless of page count or user QPS.
mod budget;
mod cache;
mod language;
mod local;
mod network;
pub mod pipe;
mod reply;
mod tencent;

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow, ensure};
use brayer::engine::{
    errors::{EngineError, home_dir},
    glossary::Glossary,
    own_engine::{glossary_prompt, reusable_reply_for},
    protocol::Emit,
    translator::{
        ResponseHook, TokenUsage, TranslatorBackend, format_plain_prompt, notify_dispatched,
    },
};
use regex::Regex;
use serde_json::{Value, json};

use budget::{Budget, Kind};
use cache::{Cache, digest};
use local::Program;
use network::Network;
pub(crate) use network::{probe_client, probe_reply, rejection_status};
use reply::{Failure, Reply};

const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;
// The assembled result of a segmented machine translation can contain
// many individually valid HTTP replies. Bound it independently too.
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
type Translation = Result<String, EngineError>;

#[derive(Clone)]
struct Cancel {
    root: Arc<AtomicBool>,
    session: Arc<AtomicBool>,
}

impl Cancel {
    fn cancelled(&self) -> bool {
        self.root.load(Ordering::Relaxed) || self.session.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), EngineError> {
        if self.cancelled() {
            Err(Failure::Cancelled.error())
        } else {
            Ok(())
        }
    }

    async fn wait(&self) {
        while !self.cancelled() {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

/// A separate runtime avoids blocking a caller's Tokio runtime with block_on.
/// Dropping the future cancels the socket or kills the spawned CLI child.
fn run_io<T: Send + 'static>(
    cancel: &Cancel,
    operation: impl Future<Output = Result<T, Failure>> + Send + 'static,
) -> Result<T, Failure> {
    static RUNTIME: OnceLock<std::io::Result<tokio::runtime::Runtime>> = OnceLock::new();
    let runtime = RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("pdf2zh-provider")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|_| Failure::Network)?;
    let cancel = cancel.clone();
    let (sender, receiver) = mpsc::sync_channel(1);
    runtime.spawn(async move {
        let result = tokio::select! {
            biased;
            _ = cancel.wait() => Err(Failure::Cancelled),
            result = operation => result,
        };
        let _ = sender.send(result);
    });
    receiver.recv().unwrap_or(Err(Failure::Network))
}

struct Input {
    system: Option<String>,
    user: String,
    num_predict: Option<u64>,
    json_mode: bool,
    // Translating a plain string through the terminology provider still
    // expects a translation, not the extractor's array of source/target pairs.
    term_extraction: bool,
    fast: bool,
}

impl Input {
    fn combined(&self) -> Cow<'_, str> {
        match &self.system {
            Some(system) => Cow::Owned(format!("{system}\n\n{}", self.user)),
            None => Cow::Borrowed(&self.user),
        }
    }
}

enum Transport {
    Http(Box<Network>),
    Local(Program),
}

struct Channel {
    transport: Transport,
    models: Vec<String>,
    stopped: OnceLock<Failure>,
    scope: String,
    supports_prompt: bool,
    needs_prompt: bool,
    max_chars: usize,
}

impl Channel {
    fn new(detail: &Value, source: &str, target: &str) -> Result<Arc<Self>> {
        let service = detail["translate_engine_type"]
            .as_str()
            .ok_or_else(|| anyhow!("请选择翻译渠道。"))?;
        let (transport, models, supports_prompt, needs_prompt, max_chars) = match service {
            "ClaudeCode" => {
                let model = detail["claude_code_model"]
                    .as_str()
                    .unwrap_or("sonnet")
                    .trim();
                let program = Program::claude(detail, model)?;
                (
                    Transport::Local(program),
                    vec![model.to_owned()],
                    false,
                    true,
                    usize::MAX,
                )
            }
            "CLITranslator" => {
                let program = Program::cli(detail)?;
                (
                    Transport::Local(program),
                    vec![String::new()],
                    false,
                    false,
                    usize::MAX,
                )
            }
            _ => {
                let (net, models) = Network::new(service, detail, source, target)?;
                let (llm, wrap, max) = (net.supports_prompt(), net.needs_prompt(), net.max_chars());
                (Transport::Http(Box::new(net)), models, llm, wrap, max)
            }
        };
        // Keep ordinary key rotation cache-neutral. Dify credentials also
        // select the workflow at a shared /v1/workflows/run endpoint.
        let options = match &transport {
            Transport::Local(program) => program.scope(),
            Transport::Http(network) => {
                let mut options = detail.clone();
                if let Some(scope) = &network.account_scope {
                    options["openai_account_scope"] = json!(scope);
                }
                if service == "Dify"
                    && let Some(key) = detail["dify_apikey"].as_str()
                {
                    options["dify_workflow_scope"] =
                        json!(digest(&["dify-workflow-v1", key.trim()]));
                }
                if let Some(fields) = options.as_object_mut() {
                    fields.retain(|name, _| {
                        ![
                            "_api_key",
                            "_apikey",
                            "_auth_key",
                            "_secret_id",
                            "_secret_key",
                        ]
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
                    });
                }
                options.sort_all_objects();
                options.to_string()
            }
        };
        // The final request already contains the active glossary. A previous
        // job's extracted terms may come from a CSV next time, with exactly
        // the same prompt. Keep v1's empty slot to preserve no-CSV cache keys.
        let scope = digest(&["pdfmath-rust-v1", service, source, target, "", &options]);
        Ok(Arc::new(Self {
            transport,
            models,
            stopped: OnceLock::new(),
            scope,
            supports_prompt,
            needs_prompt,
            max_chars,
        }))
    }

    fn num_predict(&self, source: &str) -> Option<u64> {
        match &self.transport {
            Transport::Http(net) => net.num_predict(source),
            Transport::Local(_) => None,
        }
    }

    async fn translate(&self, model: usize, input: &Input) -> Result<Reply, Failure> {
        match &self.transport {
            Transport::Http(net) => net.translate(&self.models[model], input).await,
            Transport::Local(program) => program.translate(&input.combined()).await,
        }
    }
}

struct Backend {
    main: Arc<Channel>,
    terms: Option<Arc<Channel>>,
    source: String,
    target: String,
    custom: Option<String>,
    glossary_paths: Vec<PathBuf>,
    direct_glossaries: OnceLock<Result<Vec<Glossary>, EngineError>>,
    cache: Option<Cache>,
    budget: Budget,
    root: Arc<AtomicBool>,
    session: RwLock<Arc<AtomicBool>>,
    hook: RwLock<Option<ResponseHook>>,
    usage: Mutex<[TokenUsage; 2]>,
    emit: Emit,
}

pub fn build(
    settings: &Value,
    policy: &Value,
    emit: Emit,
    cancel: Arc<AtomicBool>,
) -> Result<Arc<dyn TranslatorBackend>> {
    let home = std::env::var_os("PDF2ZH_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(home_dir);
    Ok(Arc::new(Backend::new(
        settings, policy, emit, cancel, &home,
    )?))
}

impl Backend {
    fn new(
        settings: &Value,
        policy: &Value,
        emit: Emit,
        cancel: Arc<AtomicBool>,
        home: &Path,
    ) -> Result<Self> {
        let tr = &settings["translation"];
        let source = tr["lang_in"].as_str().unwrap_or("en").trim();
        let target = tr["lang_out"].as_str().unwrap_or("zh-CN").trim();
        ensure!(
            !source.is_empty() && !target.is_empty(),
            "请选择源语言和目标语言。"
        );
        let glossaries = tr["glossaries"].as_str().unwrap_or_default();
        let mut glossary_paths = Vec::new();
        for path in glossaries
            .split([';', ','])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let path = PathBuf::from(path);
            ensure!(
                path.is_file() && std::fs::File::open(&path).is_ok(),
                "请选择可读取的术语表文件。"
            );
            glossary_paths.push(path);
        }
        let main_detail = &settings["translate_engine_settings"];
        let main = Channel::new(main_detail, source, target)?;
        ensure!(
            glossary_paths.is_empty() || main.supports_prompt,
            "此翻译渠道不支持术语表，请选择支持大语言模型的渠道或移除术语表。"
        );
        let term_detail = &settings["term_extraction_engine_settings"];
        let terms = if tr["no_auto_extract_glossary"] == true {
            None
        } else if term_detail.is_null() || term_detail == main_detail {
            main.supports_prompt.then(|| Arc::clone(&main))
        } else {
            let terms = Channel::new(term_detail, source, target)?;
            ensure!(terms.supports_prompt, "术语提取需要支持大语言模型的渠道。");
            Some(terms)
        };
        let custom = tr["custom_system_prompt"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let cache = (tr["ignore_cache"] != true)
            .then(|| Cache::new(home))
            .transpose()?;
        Ok(Self {
            main,
            terms,
            source: source.to_owned(),
            target: target.to_owned(),
            custom,
            glossary_paths,
            direct_glossaries: OnceLock::new(),
            cache,
            budget: Budget::new(tr, policy),
            root: Arc::clone(&cancel),
            session: RwLock::new(cancel),
            hook: RwLock::new(None),
            usage: Mutex::default(),
            emit,
        })
    }

    fn system(&self, prefix: Option<&str>) -> Option<String> {
        let prefix = prefix.map(str::trim).filter(|s| !s.is_empty());
        match (self.custom.as_deref(), prefix) {
            (Some(a), Some(b)) if a != b => {
                // A custom translator role replaces BabelDOC's default role.
                // Preserve the entire JSON, formula and layout contract.
                const FOLLOW: &str = "Follow all rules strictly.";
                let rules = if b.starts_with("You are a professional ")
                    && let Some((_, rules)) = b.split_once(FOLLOW)
                {
                    if a.contains(FOLLOW) {
                        rules.trim_start().to_owned()
                    } else {
                        format!("{FOLLOW}{rules}")
                    }
                } else {
                    b.to_owned()
                };
                Some(format!("{a}\n\n{rules}"))
            }
            (_, Some(prefix)) => Some(prefix.to_owned()),
            _ => self.custom.clone(),
        }
    }

    fn cancellation(&self) -> Cancel {
        Cancel {
            root: Arc::clone(&self.root),
            session: Arc::clone(&self.session.read().unwrap()),
        }
    }

    fn call(&self, channel: &Arc<Channel>, kind: Kind, input: Input, ignore: bool) -> Translation {
        let cancel = self.cancellation();
        cancel.check()?;
        let Some(cache) = self.cache.as_ref().filter(|_| !ignore) else {
            return self.dispatch(channel, kind, Arc::new(input), &cancel);
        };
        // Ollama derives its completion limit from the unwrapped source.
        // Identical messages sent as text or a raw prompt can differ here.
        let mode = if input.fast { "fast" } else { "normal" };
        let dynamic = input.num_predict.map(|limit| format!("{mode}:{limit}"));
        let key = digest(&[
            &channel.scope,
            match kind {
                Kind::Terms if !input.term_extraction => "term-translation",
                _ => kind.name(),
            },
            input.system.as_deref().unwrap_or(""),
            &input.user,
            if input.json_mode { "json" } else { "text" },
            dynamic.as_deref().unwrap_or(mode),
        ]);
        let input = Arc::new(input);
        let result = cache.get_or_request(
            key,
            |reply| {
                reusable_reply_for(
                    &input.user,
                    reply,
                    input.json_mode,
                    input.term_extraction,
                    (&self.source, &self.target),
                    !channel.needs_prompt,
                )
            },
            || self.dispatch(channel, kind, Arc::clone(&input), &cancel),
        );
        cancel.check()?;
        result
    }

    fn dispatch(
        &self,
        channel: &Arc<Channel>,
        kind: Kind,
        input: Arc<Input>,
        cancel: &Cancel,
    ) -> Translation {
        if let Transport::Http(network) = &channel.transport {
            network
                .prepare(&self.budget, cancel)
                .map_err(Failure::error)?;
        }
        let mut index = 0;
        let mut attempt = 0;
        loop {
            let permit = self.budget.acquire(kind, cancel, &channel.stopped)?;
            attempt += 1;
            let started = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();
            let start = Instant::now();
            notify_dispatched(start);
            let active = Arc::clone(channel);
            let payload = Arc::clone(&input);
            let result = run_io(
                cancel,
                async move { active.translate(index, &payload).await },
            );
            let elapsed = start.elapsed().as_millis() as u64;
            let (input_tokens, output_tokens) = if let Ok(reply) = &result {
                reply.record(&mut self.usage.lock().unwrap()[kind as usize]);
                (reply.input, reply.output)
            } else {
                (None, None)
            };
            let result = result.and_then(|reply| reply.text);
            let error = result.as_ref().err().copied();
            // A bad credential or missing deployment is permanent for this
            // immutable channel. Stop queued calls, including Brayer's
            // per-paragraph fallback after a failed batch, before dispatch.
            if let Some(failure @ Failure::Http(status, _)) = error
                && (matches!(status, 401..=403) || (status == 404 && channel.models.len() == 1))
            {
                let _ = channel.stopped.set(failure);
            }
            let delay = error.and_then(|e| e.retry_delay(attempt));
            if let Some(wait) = delay {
                self.budget.pause(kind, wait);
            }
            drop(permit);
            let status = match error {
                None => "ok",
                Some(Failure::Cancelled) => "cancelled",
                _ => "error",
            };
            (self.emit)(json!({
                "type":"model_call", "kind":kind.name(), "model":channel.models[index],
                "status":status, "code":error.map(Failure::code).unwrap_or_default(),
                "started":started, "duration":elapsed,
                "input_tokens":input_tokens,
                "output_tokens":output_tokens,
            }));
            let hook = self.hook.read().unwrap().clone();
            if matches!(kind, Kind::Body)
                && let Some(hook) = hook
            {
                match error {
                    Some(Failure::Http(code, after)) => hook(code, after.map(|d| d.as_secs_f64())),
                    None => hook(200, None),
                    _ => {}
                }
            }
            match result {
                Ok(text) => return Ok(text),
                // Only Xinference has an ordered list of alternate models.
                Err(Failure::Http(400 | 404 | 422 | 500..=599, _) | Failure::Invalid)
                    if index + 1 < channel.models.len() =>
                {
                    index += 1;
                    attempt = 0;
                }
                Err(_) if delay.is_some() => {}
                Err(error) => return Err(error.error()),
            }
        }
    }

    fn channel(&self, kind: Kind) -> Result<&Arc<Channel>, EngineError> {
        match kind {
            Kind::Body => Ok(&self.main),
            Kind::Terms => self
                .terms
                .as_ref()
                .ok_or_else(|| EngineError::new("ConfigurationError", "未启用术语翻译渠道。")),
        }
    }

    fn llm(
        &self,
        kind: Kind,
        prefix: Option<&str>,
        user: impl Into<String>,
        ignore: bool,
        json_mode: bool,
        fast: bool,
    ) -> Translation {
        let channel = self.channel(kind)?;
        if !channel.supports_prompt {
            return Err(EngineError::new(
                "ConfigurationError",
                "此渠道未启用大语言模型。",
            ));
        }
        let user = user.into();
        self.call(
            channel,
            kind,
            Input {
                // A terminology prompt has its own role and output schema.
                system: match kind {
                    Kind::Body => self.system(prefix),
                    Kind::Terms => None,
                },
                num_predict: channel.num_predict(&user),
                user,
                json_mode,
                term_extraction: matches!(kind, Kind::Terms),
                fast,
            },
            ignore,
        )
    }

    fn translate_text(&self, kind: Kind, text: &str, ignore: bool, json_mode: bool) -> Translation {
        self.cancellation().check()?;
        let channel = self.channel(kind)?;
        if text.trim().is_empty() {
            return Ok(text.to_owned());
        }
        if channel.supports_prompt {
            self.plain(channel, kind, text, ignore, json_mode)
        } else {
            self.machine_translate(text, ignore)
        }
    }

    fn plain(
        &self,
        channel: &Arc<Channel>,
        kind: Kind,
        source: &str,
        ignore: bool,
        json_mode: bool,
    ) -> Translation {
        let (system, user) = if channel.needs_prompt {
            let prompt = format_plain_prompt(&self.target, source);
            let prompt = if self.glossary_paths.is_empty() {
                prompt
            } else {
                // Sessions already attach their active user + auto terms.
                // Resolve user CSV files lazily for direct Backend callers.
                let glossaries = self
                    .direct_glossaries
                    .get_or_init(|| {
                        self.glossary_paths
                            .iter()
                            .map(|path| {
                                Glossary::for_matching(path, &self.target).map_err(|_| {
                                    EngineError::new("ConfigurationError", "无法读取术语表。")
                                })
                            })
                            .collect()
                    })
                    .as_ref()
                    .map_err(Clone::clone)?;
                format!("{}{prompt}", glossary_prompt(glossaries, source))
            };
            (self.system(None), prompt)
        } else {
            (None, source.to_owned())
        };
        self.call(
            channel,
            kind,
            Input {
                system,
                user,
                num_predict: channel.num_predict(source),
                json_mode,
                term_extraction: false,
                fast: false,
            },
            ignore,
        )
    }

    /// Plain machine-translation services may localize formula numbers or
    /// delete format markers. Keep those spans local and preserve whitespace.
    fn machine_translate(&self, source: &str, ignore: bool) -> Translation {
        static MARKERS: OnceLock<Regex> = OnceLock::new();
        let markers = MARKERS.get_or_init(|| {
            Regex::new(concat!(
                r"\{\s*v\s*[0-9]+\s*\}|\{\{\s*[0-9]+\s*\}\}|<\s*/?\s*s\s*[0-9]+\s*>|",
                r#"<\s*style\s+id\s*=\s*['"]\s*[0-9]+\s*['"]\s*>|<\s*/\s*style\s*>|"#,
                r"[\u{e000}-\u{e8ff}]",
            ))
            .unwrap()
        });
        let mut translated = String::new();
        let mut start = 0;
        for marker in markers.find_iter(source) {
            self.segment(&source[start..marker.start()], ignore, &mut translated)?;
            if translated.len() + marker.as_str().len() > MAX_TEXT_BYTES {
                return Err(Failure::Invalid.error());
            }
            translated.push_str(marker.as_str());
            start = marker.end();
        }
        self.segment(&source[start..], ignore, &mut translated)?;
        Ok(translated)
    }

    fn segment(&self, mut text: &str, ignore: bool, out: &mut String) -> Result<(), EngineError> {
        while !text.is_empty() {
            let limit = self.main.max_chars;
            let split = if text.len() > limit
                && let Some((end, _)) = text.char_indices().nth(limit)
            {
                // Prefer a word boundary in the latter half of a chunk. Fall
                // back to a character boundary for unspaced CJK paragraphs.
                text[..end]
                    .rfind(char::is_whitespace)
                    .filter(|&p| p >= end / 2)
                    .unwrap_or(end)
            } else {
                text.len()
            };
            let (piece, rest) = text.split_at(split);
            let clean = piece.trim();
            if clean.chars().any(char::is_alphabetic) {
                let translation = self.plain(&self.main, Kind::Body, clean, ignore, false)?;
                if out.len() + piece.len() - clean.len() + translation.len() > MAX_TEXT_BYTES {
                    return Err(Failure::Invalid.error());
                }
                out.push_str(&piece[..piece.len() - piece.trim_start().len()]);
                out.push_str(&translation);
                out.push_str(&piece[piece.trim_end().len()..]);
            } else {
                if out.len() + piece.len() > MAX_TEXT_BYTES {
                    return Err(Failure::Invalid.error());
                }
                out.push_str(piece);
            }
            text = rest;
        }
        Ok(())
    }
}

impl TranslatorBackend for Backend {
    fn lang_out(&self) -> &str {
        &self.target
    }
    fn supports_prompt(&self) -> bool {
        self.main.supports_prompt
    }
    fn set_max_qps(&self, qps: u32) {
        self.budget.constrain(qps.into(), u64::MAX);
    }
    fn set_response_hook(&self, hook: ResponseHook) {
        *self.hook.write().unwrap() = Some(hook);
    }
    fn set_cancel(&self, cancel: Arc<AtomicBool>) {
        *self.session.write().unwrap() = cancel;
    }
    fn token_usage(&self) -> TokenUsage {
        let [main, term] = *self.usage.lock().unwrap();
        TokenUsage {
            prompt: main.prompt.saturating_add(term.prompt),
            completion: main.completion.saturating_add(term.completion),
            cached: main.cached.saturating_add(term.cached),
            total: main.total.saturating_add(term.total),
        }
    }
    fn translate(&self, text: &str, ignore: bool) -> Translation {
        self.translate_text(Kind::Body, text, ignore, false)
    }
    fn llm_translate(&self, prompt: &str, ignore: bool, json_mode: bool) -> Translation {
        self.llm(Kind::Body, None, prompt, ignore, json_mode, false)
    }
    fn llm_translate_messages(
        &self,
        system: Option<&str>,
        user: &str,
        ignore: bool,
        json_mode: bool,
    ) -> Translation {
        self.llm(Kind::Body, system, user, ignore, json_mode, false)
    }
    fn llm_translate_terms(&self, prompt: &str, ignore: bool) -> Translation {
        self.llm(Kind::Terms, None, prompt, ignore, true, false)
    }
    fn llm_translate_fast(&self, prompt: &str, ignore: bool, json_mode: bool) -> Translation {
        self.llm(Kind::Body, None, prompt, ignore, json_mode, true)
    }
}

#[cfg(test)]
mod tests;
