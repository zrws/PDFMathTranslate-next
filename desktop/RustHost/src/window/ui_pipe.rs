//! Test-only transport for the real Windows app loop. The production EXE has
//! no stdin/asset bridge. tests/native/rust-easyui.cjs drives Chromium over
//! these two private pipes using a fresh home and a single synthetic PDF.
use super::{
    Frame, Message, Output, PREVIEW, Request, end_preview, finish_preview, resource, text,
};
use crate::frames::Frames;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

fn emit(frame: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "\n@easyui {frame}")?;
    out.flush()?;
    Ok(())
}

fn input() -> mpsc::Receiver<Result<Value>> {
    let (tx, rx) = mpsc::channel(32);
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        loop {
            let mut line = Vec::new();
            let value = (|| -> Result<Value> {
                let n = stdin.by_ref().take(201_000).read_until(b'\n', &mut line)?;
                ensure!(n > 0 && line.last() == Some(&b'\n'), "missing UI frame");
                Ok(serde_json::from_slice(&line)?)
            })();
            let done = match &value {
                Ok(v) => v["kind"] == "end",
                Err(_) => true,
            };
            if tx.blocking_send(value).is_err() || done {
                break;
            }
        }
    });
    rx
}

fn allowed(action: &str, data: &Value, url: &str) -> bool {
    match action {
        "field" => match text(&data["field"]) {
            "baseUrl" => data["value"] == url,
            "apiKey" => data["value"] == "fixture-local",
            "qps" => data["value"] == "3" || data["value"] == "5",
            "service" => data["value"] == "OpenAICompatible",
            "clearChannelKey" => data["value"].is_boolean(),
            "channelName" | "model" | "dual" | "mono" | "autoTerms" => true,
            _ => false,
        },
        "command" => matches!(
            text(&data["name"]),
            "newChannel"
                | "toggleTheme"
                | "discoverModels"
                | "testChannel"
                | "saveProfile"
                | "activateChannel"
                | "saveChannel"
                | "restoreJobOptions"
                | "submit"
        ),
        "ready" | "cancelPreview" | "preview" | "previewTask" | "selectTask" | "selectFile"
        | "advancedDirty" | "loadGlossary" | "selectChannel" | "import" | "discardCredential"
        | "modelCalls" => true,
        "window" => data["op"] == "query",
        _ => false,
    }
}

async fn bridge(
    sandbox: &Path,
    tx: mpsc::Sender<Message>,
    output: Output,
    url: &str,
) -> Result<()> {
    let mut connected = false;
    let mut frames = Frames::default();
    let mut tick = tokio::time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut input = input();
    emit(json!({"type":"listening"}))?;
    loop {
        let mut frame = tokio::select! {
            _ = tick.tick() => {
                for update in output.take() {
                    let mut value = match update {
                        Frame::State(s) => frames.next(s),
                        Frame::Message(v) => v,
                    };
                    finish_preview(&mut value);
                    emit(value)?;
                }
                continue;
            }
            v = input.recv() => v.context("UI client quit unexpectedly")??,
        };
        if frame["kind"] == "end" {
            ensure!(connected, "the desktop never connected");
            return Ok(());
        }
        if frame["kind"] == "asset" {
            let key = text(&frame["url"]);
            let (mime, bytes) = resource(key).context("resource absent from compiled host")?;
            emit(json!({"type":"asset","url":key,"mime":mime,"content":STANDARD.encode(bytes)}))?;
            continue;
        }
        let action = text(&frame["action"]).to_owned();
        let id = frame["id"].as_u64().unwrap_or_default();
        let data = frame["data"].take();
        ensure!(
            allowed(&action, &data, url),
            "unexpected test action: {action}"
        );
        if action == "ready" {
            frames.reset();
            connected = true;
        } else {
            ensure!(connected && (1..=i32::MAX as u64).contains(&id));
        }
        if action == "window" {
            emit(json!({"type":"reply","id":id,"ok":true,"data":false}))?;
            continue;
        }
        if action == "cancelPreview" {
            end_preview(id);
            continue;
        }
        let preview_stop = if action == "preview" {
            let (stop, receiver) = oneshot::channel();
            PREVIEW.set(Some((id, stop)));
            Some(receiver)
        } else {
            None
        };
        let file = (action == "import").then(|| sandbox.join("讲义.pdf"));
        tx.try_send(Message::Request(Request {
            id,
            action,
            data,
            files: file.into_iter().collect(),
            preview_stop,
        }))
        .map_err(|_| anyhow::anyhow!("test request channel did not accept the message"))?;
    }
}

#[tokio::test]
#[ignore = "Requires the private pipes of tests/native/rust-easyui.cjs"]
async fn connected_ui() -> Result<()> {
    let root = PathBuf::from(env::var_os("RUST_TEST_PAYLOAD").context("missing test payload")?);
    let sandbox = PathBuf::from(env::var_os("RUST_TEST_DIR").context("missing UI sandbox")?);
    let port: u16 = env::var("RUST_TEST_PORT")?.parse()?;
    let url = format!("http://127.0.0.1:{port}/v1");
    ensure!(root.is_absolute() && root.join("portable.marker").is_file());
    ensure!(root.join("rust-preview.marker").is_file() && root.join("pdf2zh.exe").is_file());
    ensure!(sandbox.is_absolute() && sandbox.join("ui-test.marker").is_file());
    ensure!(sandbox.join("讲义.pdf").is_file());
    let home = sandbox.join("home");
    fs::create_dir(&home)?;
    let output = Output::new(0);
    let (tx, rx) = mpsc::channel(512);
    let (stop, stop_rx) = oneshot::channel();
    let run = crate::run(root, home, tx.clone(), rx, output.clone(), stop_rx);
    tokio::pin!(run);
    let result = tokio::select! {
        _ = &mut run => bail!("app left the message loop too soon"),
        r = bridge(&sandbox, tx, output, &url) => r,
    };
    let _ = stop.send(());
    ensure!(run.await.is_none());
    result?;
    emit(json!({"type":"closed"}))
}
