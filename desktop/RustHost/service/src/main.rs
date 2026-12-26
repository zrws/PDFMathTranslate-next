use anyhow::{Context, Result};
use pdfmath_service::{control, preview, worker};
use std::{env, io::Write, path::PathBuf};

fn main() {
    if let Err(e) = run() {
        let _ = writeln!(std::io::stderr().lock(), "{e}");
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    match first.as_ref().and_then(|a| a.to_str()) {
        Some("worker") => {
            // ONNX Runtime can create an identifier and log a startup event
            // before DisableTelemetryEvents is available. Apply its process
            // opt-out before loading the library, including direct workers.
            // SAFETY: This is the single-threaded binary entry point, before
            // starting the worker, allocator helpers, Tokio or native libraries.
            unsafe { env::set_var("ORT_DISABLE_TELEMETRY", "1") };
            worker::run()
        }
        Some("translate-json") => pdfmath_service::api::run(),
        Some("provider-json") => pdfmath_service::providers::pipe::run(),
        Some("preview") => {
            let path = PathBuf::from(args.next().context("缺少 PDF 路径")?);
            let page = args.next().context("缺少页码")?.to_string_lossy().parse()?;
            let width = args
                .next()
                .context("缺少预览宽度")?
                .to_string_lossy()
                .parse()?;
            preview::run(&path, page, width)
        }
        Some("serve") => {
            let home = PathBuf::from(env::var_os("PDF2ZH_HOME").context("缺少数据目录")?);
            let legacy = env::var_os("PDF2ZH_LEGACY_ROOT")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.clone());
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()?
                .block_on(control::serve(&home, &legacy))
        }
        _ => pdfmath_service::cli::run(),
    }
}
