//! Local NDJSON interface used by clients which only need a translator.
//! Credentials live in the first input frame, never in argv or diagnostics.
use std::{
    collections::VecDeque,
    io::{self, BufRead, Read, Write},
    path::Path,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use anyhow::{Result, anyhow, ensure};
use brayer::engine::translator::TranslatorBackend;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Backend, Kind, Translation};
use crate::{cli, settings};

const MAX_FRAME: usize = super::MAX_TEXT_BYTES;
const MAX_PENDING: usize = 128;
const BOOT_ERROR: &str = "无法初始化翻译服务，请检查设置、凭据及术语表。";
const IO_ERROR: &str = "本地翻译通信中断。";
const SIZE_ERROR: &str = "单行 JSON 不得超过 16 MiB。";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Init {
    settings: Value,
    #[serde(default)]
    cancel_on_eof: bool,
    #[serde(default)]
    resource_tier: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Text,
    Prompt,
    Term,
    TermText,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    kind: Mode,
    text: String,
    #[serde(default)]
    ignore_cache: bool,
    #[serde(default)]
    json_mode: bool,
    #[serde(default)]
    cache_scope: Option<String>,
}

impl Request {
    fn translate(self, backend: &Backend) -> Translation {
        let kind = match self.kind {
            Mode::Text => {
                return backend.translate_text(
                    Kind::Body,
                    &self.text,
                    self.ignore_cache,
                    self.json_mode,
                );
            }
            Mode::TermText => {
                return backend.translate_text(
                    Kind::Terms,
                    &self.text,
                    self.ignore_cache,
                    self.json_mode,
                );
            }
            Mode::Prompt => Kind::Body,
            Mode::Term => Kind::Terms,
        };
        backend.llm(
            kind,
            None,
            self.text,
            self.ignore_cache,
            self.json_mode,
            false,
        )
    }
}

fn read_frame(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((MAX_FRAME + 1) as u64)
        .read_until(b'\n', &mut bytes)?;
    Ok(bytes)
}

fn initialize(bytes: &[u8], home: &Path) -> Result<(Backend, usize, bool)> {
    ensure!(bytes.len() <= MAX_FRAME, SIZE_ERROR);
    let mut init = serde_json::from_slice::<Init>(bytes)?;
    settings::validate_model(&mut init.settings)?;
    settings::strip_launch_paths(&mut init.settings);
    let policy = cli::local_policy(&mut init.settings, &init.resource_tier, 16)?;
    let workers = policy["api_inflight_limit"]
        .as_u64()
        .unwrap_or(1)
        .clamp(1, 16) as usize;
    let backend = Backend::new(
        &init.settings,
        &policy,
        Arc::new(|_| ()),
        Arc::new(AtomicBool::new(false)),
        home,
    )?;
    Ok((backend, workers, init.cancel_on_eof))
}

// Bound both count and bytes, including the texts currently being translated.
// Clients that bind lifetime to stdin need a responsive reader even at capacity.
#[derive(Default)]
struct Pending {
    items: VecDeque<Request>,
    reserved: usize,
    closed: bool,
}
#[derive(Default)]
struct Queue {
    state: Mutex<Pending>,
    changed: Condvar,
}
impl Queue {
    fn submit(&self, request: Request, on_eof: bool) -> bool {
        let mut queue = self.state.lock().unwrap();
        let size = request.text.len();
        while queue.items.len() >= MAX_PENDING || queue.reserved + size > MAX_FRAME * 2 {
            if on_eof || queue.closed {
                return false;
            }
            queue = self.changed.wait(queue).unwrap();
        }
        if queue.closed {
            return false;
        }
        queue.reserved += size;
        queue.items.push_back(request);
        self.changed.notify_one();
        true
    }
    fn take(&self) -> Option<Request> {
        let mut queue = self.state.lock().unwrap();
        while queue.items.is_empty() && !queue.closed {
            queue = self.changed.wait(queue).unwrap();
        }
        queue.items.pop_front()
    }
    fn release(&self, size: usize) {
        self.state.lock().unwrap().reserved -= size;
        self.changed.notify_all();
    }
    fn close(&self, cancel: bool) {
        let mut queue = self.state.lock().unwrap();
        queue.closed = true;
        if cancel {
            queue.items.clear();
        }
        self.changed.notify_all();
    }
}

// Escaping control characters may expand the UTF-8 payload up to sixfold.
// Bound serialization itself, not just the length of a completed Vec.
struct Frame(Vec<u8>);
impl Write for Frame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() >= MAX_FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Replies<W>(Mutex<W>);
impl<W: Write> Replies<W> {
    fn send(&self, mut frame: Value, backend: Option<&Backend>) -> io::Result<()> {
        let mut writer = self.0.lock().unwrap();
        if let Some(backend) = backend {
            // Sample under the output lock so cumulative readings never go
            // backwards when parallel requests finish out of order.
            let [main, term] = *backend.usage.lock().unwrap();
            frame["token_usage"] = json!({"main":main.as_json(), "term":term.as_json()});
        }
        let mut line = Frame(Vec::new());
        if serde_json::to_writer(&mut line, &frame).is_err() {
            line.0.clear();
            serde_json::to_writer(&mut line, &json!({"id":frame["id"],"error":SIZE_ERROR}))?;
        }
        line.0.push(b'\n');
        writer.write_all(&line.0)?;
        writer.flush()
    }
}

fn handle<W: Write>(backend: &Backend, output: &Replies<W>, queue: &Queue) {
    while let Some(mut request) = queue.take() {
        let size = request.text.len();
        let mut response = json!({"id":request.id});
        let (result, hit, coalesced) =
            super::cache::with_hit_status(request.cache_scope.take(), || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    request.translate(backend)
                }))
            });
        response["cache_hit"] = Value::Bool(hit);
        response["coalesced"] = Value::Bool(coalesced);
        match result {
            Ok(Ok(text)) => response["output"] = Value::String(text),
            // The backend reduces all provider errors to public descriptions.
            Ok(Err(error)) => response["error"] = Value::String(error.message),
            Err(_) => response["error"] = json!("翻译请求失败。"),
        }
        if backend.root.load(Ordering::Relaxed) || output.send(response, Some(backend)).is_err() {
            backend.root.store(true, Ordering::Relaxed);
            queue.close(true);
            return;
        }
        queue.release(size);
    }
}

fn read_requests<W: Write>(
    input: &mut impl BufRead,
    output: &Replies<W>,
    backend: &Backend,
    queue: &Queue,
    on_eof: bool,
) -> io::Result<()> {
    #[derive(Deserialize)]
    struct Id {
        id: u64,
    }

    while !backend.root.load(Ordering::Relaxed) {
        let frame = read_frame(input)?;
        if frame.is_empty() {
            break;
        }
        if frame.len() > MAX_FRAME {
            output.send(json!({"id":null,"error":SIZE_ERROR}), None)?;
            if frame.last() != Some(&b'\n') {
                input.skip_until(b'\n')?;
            }
            continue;
        }
        let Ok(request) = serde_json::from_slice::<Request>(&frame) else {
            // A bad mode or field must not stall a client waiting for this id.
            let id = serde_json::from_slice::<Id>(&frame).ok().map(|v| v.id);
            output.send(json!({"id":id,"error":"无效的翻译请求。"}), None)?;
            continue;
        };
        drop(frame);
        let id = request.id;
        if request
            .cache_scope
            .as_ref()
            .is_some_and(|key| key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            output.send(json!({"id":id,"error":"无效的缓存参数摘要。"}), None)?;
            continue;
        }
        if !queue.submit(request, on_eof) {
            output.send(
                json!({"id":id,"error":"待处理请求过多，请减少并发或缩短文本。"}),
                None,
            )?;
        }
    }
    Ok(())
}

pub(super) fn serve(
    mut input: impl BufRead,
    writer: impl Write + Send,
    home: Option<&Path>,
) -> Result<()> {
    let output = Replies(Mutex::new(writer));
    let mut boot = || {
        let home = home.ok_or_else(|| anyhow!(BOOT_ERROR))?;
        initialize(&read_frame(&mut input)?, home)
    };
    let Ok((backend, workers, on_eof)) = boot() else {
        let _ = output.send(json!({"type":"error","error":BOOT_ERROR}), None);
        return Err(anyhow!(BOOT_ERROR));
    };

    let queue = Queue::default();
    thread::scope(|scope| -> Result<()> {
        let worker = || handle(&backend, &output, &queue);
        let mut started = 0;
        for _ in 0..workers {
            if thread::Builder::new()
                .name("translator".into())
                .spawn_scoped(scope, worker)
                .is_err()
            {
                break;
            }
            started += 1;
        }
        if started == 0 {
            let _ = output.send(json!({"type":"error","error":BOOT_ERROR}), None);
            return Err(anyhow!(BOOT_ERROR));
        }
        let result = output
            .send(
                json!({
                    "type":"ready",
                    "supports_prompt":backend.supports_prompt(),
                    "term_supports_prompt":backend.terms.is_some(),
                    "supports_term_text":backend.terms.is_some(),
                    "supports_cache_scope":true,
                }),
                None,
            )
            .and_then(|()| read_requests(&mut input, &output, &backend, &queue, on_eof));
        let cancel = on_eof || result.is_err();
        if cancel {
            backend.root.store(true, Ordering::Relaxed);
        }
        queue.close(cancel);
        result.map_err(|_| anyhow!(IO_ERROR))
    })
}

/// Run one persistent translator, with no saved credentials or HTTP listener.
pub fn run() -> Result<()> {
    let home = cli::home().ok();
    serve(io::stdin().lock(), io::stdout(), home.as_deref())
}
