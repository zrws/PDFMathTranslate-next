//! One request on stdin, one JSON event per stdout line. This is a public
//! integration point. It runs the same validation, asset checks, limits and
//! non-overwriting publication as the CLI. No key is needed on a command line.
use crate::{cli, settings};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};
use tokio_util::sync::CancellationToken;

const MAX_REQUEST: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    file: PathBuf,
    settings: Value,
    #[serde(default)]
    resource_tier: String,
    #[serde(default)]
    ocr: bool,
    // A one-shot shell pipeline closes stdin after the request. Bindings keep
    // it open, so closing it also cancels translations if a client disappears.
    #[serde(default)]
    cancel_on_eof: bool,
}

fn read_request(mut input: impl BufRead) -> Result<Request> {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(MAX_REQUEST + 1)
        .read_until(b'\n', &mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_REQUEST, "翻译请求过大。");
    let request: Request = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("请在标准输入中提供包含 file 和 settings 的单行 JSON。"))?;
    ensure!(
        matches!(
            request.resource_tier.as_str(),
            "" | "eco" | "balanced" | "performance"
        ),
        "资源档位无效。"
    );
    ensure!(request.settings.is_object(), "翻译设置应为对象。");
    Ok(request)
}

/// Process exactly one document per invocation. The service does not create
/// files or accept commands outside the caller's own local OS account.
pub fn run() -> Result<()> {
    let result = cli::ignore_closed_pipe(process());
    if let Err(err) = &result
        && !err.is::<cli::ReportedError>()
    {
        let _ = writeln!(
            io::stdout().lock(),
            "{}",
            serde_json::json!({"type":"error","error":err.to_string()})
        );
    }
    result
}

fn process() -> Result<()> {
    let home = cli::home()?;
    let mut request = read_request(io::stdin().lock())?;
    let path = std::path::absolute(&request.file)?;
    ensure!(
        path.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf")),
        "找不到所选 PDF 文件。"
    );
    settings::validate_model(&mut request.settings)
        .context("翻译设置无效，请检查参数和渠道配置。")?;
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let on_eof = request.cancel_on_eof;
    std::thread::spawn(move || {
        let read = io::stdin().read(&mut [0]);
        if !matches!(read, Ok(0)) || on_eof {
            signal.cancel();
        }
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let signal = cancel.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    signal.cancel();
                }
            });
            cli::dispatch_model(
                &home,
                vec![path],
                request.settings,
                request.ocr,
                &request.resource_tier,
                true,
                cancel,
            )
            .await
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_with_independent_cancel() {
        let mut reader = &b"{\"settings\":{},\"file\":\"example.pdf\"}\ncancel\n"[..];
        let request = read_request(&mut reader).unwrap();
        assert!(!request.cancel_on_eof);
        assert_eq!(reader, b"cancel\n");
        for raw in [
            r#"{"file":"x.pdf","settings":[]}"#,
            r#"{"file":"x.pdf","settings":{},"resource_tier":"turbo"}"#,
            r#"{"file":"x.pdf","settings":{},"api_key":"test-secret"}"#,
            "test-secret",
        ] {
            let err = read_request(raw.as_bytes()).err().unwrap().to_string();
            assert!(!err.contains("test-secret"));
        }
    }
}
