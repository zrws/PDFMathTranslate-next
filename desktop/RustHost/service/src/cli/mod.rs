//! Command-line client of the same one-document worker as the desktop app.
mod options;
use crate::{assets, control, settings};
use anyhow::{Context, Result, bail, ensure};
pub(crate) use options::home;
use options::{Options, expand};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// The JSON consumer already received each per-document failure. Callers
/// should only synthesize a terminal error event for other kinds of errors.
#[derive(Debug)]
pub struct ReportedError {
    total: usize,
    failed: usize,
}
impl std::fmt::Display for ReportedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} 个文件中有 {} 个未成功。", self.total, self.failed)
    }
}
impl std::error::Error for ReportedError {}

// Mark only errors writing to our caller's streams. A broken pipe to a
// worker or provider is a real translation failure and must still be reported.
#[derive(Debug)]
struct OutputError(io::Error);

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for OutputError {}

fn output(line: std::fmt::Arguments<'_>) -> Result<()> {
    writeln!(io::stdout().lock(), "{line}").map_err(OutputError)?;
    Ok(())
}

fn diagnostic(line: std::fmt::Arguments<'_>) -> Result<()> {
    writeln!(io::stderr().lock(), "{line}").map_err(OutputError)?;
    Ok(())
}

pub(crate) fn ignore_closed_pipe(result: Result<()>) -> Result<()> {
    if let Err(err) = &result
        && let Some(output) = err.downcast_ref::<OutputError>()
        && output.0.kind() == io::ErrorKind::BrokenPipe
    {
        return Ok(());
    }
    result
}

pub fn run() -> Result<()> {
    ignore_closed_pipe(run_inner())
}

fn run_inner() -> Result<()> {
    let home = home()?;
    let args = env::args_os()
        .skip(1)
        .map(|a| {
            a.into_string()
                .map_err(|_| anyhow::anyhow!("请使用 Unicode 路径。"))
        })
        .collect::<Result<Vec<_>>>()?;
    // A separate local action. Neither a profile nor an environment variable
    // may request a second history import or combine it with a shared server.
    if args.first().is_some_and(|v| v == "--import-legacy-history") {
        ensure!(
            args.len() == 2,
            "单独运行 pdf2zh --import-legacy-history 旧版绝对目录，不能与其他选项同时使用。"
        );
        let (count, missing) = control::import_legacy_history(&home, &args[1])?;
        return output(format_args!(
            "已导入 {count} 条历史，{missing} 份旧产物不可用。未导入渠道或密钥，旧文件已保留。"
        ));
    }
    let vars = env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.into_string().ok()?;
            k.to_ascii_uppercase()
                .replace('-', "_")
                .starts_with("PDF2ZH_")
                .then_some((k, v.into_string().ok()?))
        })
        .collect::<BTreeMap<_, _>>();
    let Some(options) = options::parse(&home, args, &vars)? else {
        return Ok(());
    };
    drop(vars);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(dispatch(&home, options))
}

async fn dispatch(home: &Path, options: Options) -> Result<()> {
    let raw = &options.config;
    let basic = &raw["basic"];
    if basic["version"] == true {
        options::version()?;
        return Ok(());
    }
    let cancel = CancellationToken::new();
    let interrupted = cancel.clone();
    let interrupted_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            interrupted.cancel();
        }
    });
    let package = basic["generate_offline_assets"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| expand(home, s));
    let restore = basic["restore_offline_assets"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| expand(home, s));
    if basic["warmup"] == true || package.is_some() || restore.is_some() {
        let local = home.to_owned();
        return tokio::task::spawn_blocking(move || {
            if let Some(path) = restore {
                assets::restore(&local, &path, &cancel)?;
                if options.json {
                    output(format_args!("{}", json!({"type":"finish","restored":path})))?;
                } else {
                    output(format_args!("已校验并导入离线资源。"))?;
                }
            } else if let Some(path) = package {
                if options.ocr {
                    assets::warmup(&local, true, &cancel)?;
                }
                let archive = assets::pack(&local, &path, &cancel)?;
                if options.json {
                    output(format_args!(
                        "{}",
                        json!({"type":"finish","archive":archive})
                    ))?;
                } else {
                    output(format_args!("{}", archive.display()))?;
                }
            } else {
                let status = assets::warmup(&local, options.ocr, &cancel)?;
                if options.json {
                    output(format_args!("{status}"))?;
                } else {
                    output(format_args!(
                        "{}",
                        status["message"].as_str().unwrap_or_default()
                    ))?;
                }
            }
            Ok(())
        })
        .await?;
    }
    if basic["gui"] == true {
        interrupted_task.abort();
        return control::web(home, &options.legacy_root, raw).await;
    }
    let inputs = collect(home, &basic["input_files"])?;
    let model = command_line_model(options.config, |name| env::var_os(name))?;
    dispatch_model(
        home,
        inputs,
        model,
        options.ocr,
        &options.tier,
        options.json,
        cancel,
    )
    .await
}

/// Resolve the SDK defaults only for direct CLI jobs, after CLI / PDF2ZH_* /
/// TOML / profile selection and before validation and cache scoping. A web
/// profile or JSON caller owns its own endpoints. Never substitute credentials.
fn command_line_model(
    mut raw: Value,
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Value> {
    for (flag, field, variable) in [
        ("openai", "openai_base_url", "OPENAI_BASE_URL"),
        (
            "azureopenai",
            "azure_openai_base_url",
            "AZURE_OPENAI_ENDPOINT",
        ),
    ] {
        for prefix in ["", "term_"] {
            let section = format!("{prefix}{flag}_detail");
            let key = format!("{prefix}{field}");
            if raw[format!("{prefix}{flag}")] == true
                && raw[&section][&key].is_null()
                && let Some(base) = lookup(variable)
            {
                let endpoint = base
                    .to_str()
                    .filter(|value| !value.is_empty() && value.trim() == *value)
                    .with_context(|| format!("{variable} 不是有效的 HTTP(S) 地址。"))?;
                raw[section][key] = json!(endpoint);
            }
        }
    }
    settings::model(&raw)
}

/// An explicit desktop budget limits both channels. Without one, Python's
/// body pool defaults to its own QPS. A larger, independent term pool must
/// not raise the body concurrency just because they share a global cap.
pub(crate) fn local_policy(model: &mut Value, tier: &str, max_workers: u64) -> Result<Value> {
    let tr = &mut model["translation"];
    let qps = tr["qps"].as_u64().unwrap_or(4);
    let mut policy = control::policy(if tier.is_empty() { "balanced" } else { tier }, qps)?;
    if tier.is_empty() {
        let ceiling = max_workers.clamp(1, 128);
        let cap = qps.max(tr["term_qps"].as_u64().unwrap_or(0)).clamp(1, 128);
        let body = tr["pool_max_workers"]
            .as_u64()
            .unwrap_or(qps)
            .clamp(1, ceiling);
        let terms = tr["term_pool_max_workers"]
            .as_u64()
            .unwrap_or(0)
            .min(ceiling);
        tr["pool_max_workers"] = json!(body);
        policy["api_qps_cap"] = json!(cap);
        policy["api_inflight_limit"] = json!(body.max(terms));
    }
    Ok(policy)
}

/// Dispatch an already validated SettingsModel through the regular worker.
pub(crate) async fn dispatch_model(
    home: &Path,
    inputs: Vec<PathBuf>,
    mut model: Value,
    ocr: bool,
    tier: &str,
    as_json: bool,
    cancel: CancellationToken,
) -> Result<()> {
    ensure!(
        !inputs.is_empty(),
        "请指定至少一个 PDF 文件。可用 --gui 启动本地界面，或用 --help 查看参数。"
    );
    if let Some(pages) = model["pdf"]["pages"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        // Reject syntax errors before downloading assets or creating output
        // directories. The worker will check the actual per-document bounds.
        crate::pages::validate_syntax(pages)?;
    }
    settings::strip_launch_paths(&mut model);
    let tr = &model["translation"];
    let dest = tr["output"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| expand(home, s))
        .unwrap_or_else(|| PathBuf::from("."));
    let dest = std::path::absolute(&dest)?;
    if let Some(list) = tr["glossaries"].as_str().filter(|s| !s.is_empty()) {
        let mut normalized = Vec::new();
        for s in list
            .split([',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let path = std::path::absolute(expand(home, s))?;
            ensure!(path.is_file(), "找不到指定的术语表。");
            let path = path.to_str().context("术语表路径编码无效")?;
            ensure!(!path.contains([',', ';']), "术语表路径不能包含逗号或分号。");
            normalized.push(path.to_owned());
        }
        model["translation"]["glossaries"] = json!(normalized.join(","));
    }
    let qps = model["translation"]["qps"].as_u64().unwrap_or(4);
    let policy = local_policy(&mut model, tier, 128)?;
    let local = home.to_owned();
    let signal = cancel.clone();
    if ocr && model["pdf"]["ocr_workaround"] != true {
        model["pdf"]["auto_enable_ocr_workaround"] = json!(true);
        model["pdf"]["skip_scanned_detection"] = json!(false);
    }
    let ocr = model["pdf"]["auto_enable_ocr_workaround"] == true
        || model["pdf"]["ocr_workaround"] == true;
    if model["basic"]["debug"] == true {
        // Never dump settings, provider command lines, URLs, or keys.
        diagnostic(format_args!(
            "pdf2zh: files={}, engine={}, qps={}, max_inflight={}, ocr={ocr}",
            inputs.len(),
            model["translate_engine_settings"]["translate_engine_type"],
            qps,
            policy["api_inflight_limit"]
        ))?;
    }
    fs::create_dir_all(&dest)?;
    tokio::task::spawn_blocking(move || assets::warmup(&local, ocr, &signal)).await??;
    let mut errors = 0;
    for input in &inputs {
        if cancel.is_cancelled() {
            bail!("任务已取消。");
        }
        let result = execute(home, input, &dest, &model, &policy, as_json, &cancel).await;
        if let Err(e) = result {
            if e.is::<OutputError>() {
                return Err(e);
            }
            if cancel.is_cancelled() {
                bail!("任务已取消。");
            }
            errors += 1;
            if as_json {
                output(format_args!(
                    "{}",
                    json!({"type":"error","file":input,"error":e.to_string()})
                ))?;
            } else {
                diagnostic(format_args!("{}  {e}", input.display()))?;
            }
        }
    }
    if as_json && errors > 0 {
        return Err(ReportedError {
            total: inputs.len(),
            failed: errors,
        }
        .into());
    }
    ensure!(
        errors == 0,
        "{} 个文件中有 {errors} 个未成功。",
        inputs.len()
    );
    Ok(())
}

fn collect(home: &Path, inputs: &Value) -> Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = Vec::new();
    for item in inputs.as_array().context("请输入 PDF 路径列表。")? {
        let path = item.as_str().context("PDF 路径必须为文本。")?;
        let stripped = path.trim_matches(['\'', '"']);
        ensure!(!stripped.trim().is_empty(), "PDF 路径不能为空。");
        let original = expand(home, path);
        stack.push(if path != stripped && !original.try_exists()? {
            expand(home, stripped)
        } else {
            original
        });
    }
    stack.reverse();
    while let Some(path) = stack.pop() {
        let path = std::path::absolute(path)?;
        let key = path
            .canonicalize()
            .with_context(|| format!("找不到输入文件 {}", path.display()))?;
        if !visited.insert(key) {
            continue;
        }
        if path.is_dir() {
            let mut children = Vec::new();
            for entry in fs::read_dir(&path)? {
                let entry = entry?;
                let ty = entry.file_type()?;
                if ty.is_dir() || ty.is_file() && is_pdf(&entry.path()) {
                    children.push(entry.path());
                }
            }
            children.sort_unstable();
            stack.extend(children.into_iter().rev());
        } else {
            ensure!(path.is_file() && is_pdf(&path), "请选择 PDF 文件。");
            result.push(path);
        }
    }
    Ok(result)
}
fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// The interval only applies to repeated updates within the same part and
/// stage. Never drop a stage boundary, warning, provider event, or result.
#[derive(Default)]
pub(crate) struct Progress {
    last: Option<Instant>,
    part: u64,
    stage: String,
}
impl Progress {
    pub(crate) fn visible(&mut self, event: &Value, now: Instant, interval: f64) -> bool {
        if event["type"] != "progress_update" {
            return true;
        }
        let stage = event["stage"].as_str().unwrap_or_default();
        let part = event["part_index"].as_u64().unwrap_or_default();
        if self.part == part
            && self.stage == stage
            && self
                .last
                .is_some_and(|t| now.duration_since(t).as_secs_f64() < interval)
            && event["stage_progress"].as_f64().is_none_or(|v| v < 100.)
        {
            return false;
        }
        self.part = part;
        stage.clone_into(&mut self.stage);
        self.last = Some(now);
        true
    }
}

async fn stop_worker(input: &mut tokio::process::ChildStdin, child: &mut tokio::process::Child) {
    let _ = input.write_all(b"cancel\n").await;
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

async fn execute(
    home: &Path,
    src: &Path,
    dest: &Path,
    settings: &Value,
    policy: &Value,
    as_json: bool,
    cancel: &CancellationToken,
) -> Result<()> {
    if !as_json {
        diagnostic(format_args!("{}", src.display()))?;
    }
    let staging = tempfile::Builder::new()
        .prefix(".pdf2zh-")
        .tempdir_in(dest)?;
    let nonce = format!(
        "{}{}",
        Uuid::new_v4().simple(),
        &Uuid::new_v4().simple().to_string()[..16]
    );
    let prefix = format!("PDF2ZH_EVENT {nonce} ");
    let mut boot = json!({"settings":settings,"file":src,"policy":policy,"event_nonce":nonce,"supervisor_pid":std::process::id()});
    boot["settings"]["translation"]["output"] = json!(staging.path());
    boot["count_source_text"] = json!(as_json);
    let mut cmd = Command::new(env::current_exe()?);
    cmd.arg("worker")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, _) in env::vars_os() {
        let key = k.to_string_lossy().to_ascii_uppercase().replace('-', "_");
        if key.starts_with("PDF2ZH_")
            && !matches!(
                key.as_str(),
                "PDF2ZH_ORT_DYLIB"
                    | "PDF2ZH_OCR_CLS"
                    | "PDF2ZH_NO_IMAGE_OCR"
                    | "PDF2ZH_NO_BATCH"
                    | "PDF2ZH_NO_BRIEF"
                    | "PDF2ZH_TERMS"
                    | "PDF2ZH_NO_GPU"
            )
        {
            cmd.env_remove(k);
        }
    }
    cmd.env("PDF2ZH_HOME", home);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let (mut child, _tree) = control::ProcessTree::spawn(&mut cmd)?;
    let mut input = child.stdin.take().context("无法连接工作进程")?;
    let mut events = BufReader::new(child.stdout.take().context("无法连接工作进程")?).lines();
    let mut bytes = serde_json::to_vec(&boot)?;
    drop(boot);
    bytes.push(b'\n');
    input.write_all(&bytes).await?;
    input.flush().await?;
    drop(bytes);
    let mut done = None;
    let mut error = None;
    let mut progress = 0;
    let mut stage = String::new();
    loop {
        let line = tokio::select! {
            _=cancel.cancelled()=>{
                stop_worker(&mut input, &mut child).await;
                bail!("任务已取消。")
            },
            line=events.next_line()=>line?
        };
        let Some(line) = line else { break };
        let Some(payload) = line.strip_prefix(&prefix) else {
            continue;
        };
        let event: Value = serde_json::from_str(payload)?;
        if event.is_null() {
            break;
        }
        let sent = match event["type"].as_str().unwrap_or("") {
            // Liveness frames are private to the worker supervision protocol.
            "heartbeat" => continue,
            "error" => {
                error = Some(event["error"].as_str().unwrap_or("翻译失败。").to_owned());
                continue;
            }
            "finish" => {
                done = Some(event);
                continue;
            }
            _ if as_json => output(format_args!("{event}")),
            _ if event["overall_progress"].is_number() => {
                let pct = event["overall_progress"].as_f64().unwrap_or(0.).round() as u64;
                let label = event["stage"].as_str().unwrap_or("");
                if pct == progress && stage == label {
                    continue;
                }
                progress = pct;
                stage = label.to_owned();
                let mut stream = io::stderr().lock();
                write!(stream, "\r{pct:3}%  {label:<24}")
                    .and_then(|()| stream.flush())
                    .map_err(|e| OutputError(e).into())
            }
            _ => continue,
        };
        if let Err(e) = sent {
            // Honor the same cancellation protocol as Ctrl+C. Always reap
            // the worker before dropping its output staging directory.
            stop_worker(&mut input, &mut child).await;
            return Err(e);
        }
    }
    drop(input);
    let exit = timeout(Duration::from_secs(30), child.wait()).await??;
    if !as_json {
        diagnostic(format_args!(""))?;
    }
    if let Some(reason) = error {
        bail!(reason);
    }
    ensure!(exit.success(), "翻译工作进程异常退出。");
    let mut done = done.context("翻译工作进程没有返回结果。")?;
    ensure!(!cancel.is_cancelled(), "任务已取消。");
    let published = publish(src, dest, staging.path(), &done["outputs"], settings)?;
    if settings["basic"]["debug"] == true
        && let Some(path) = done["debug_dir"].as_str()
    {
        diagnostic(format_args!(
            "调试目录含文档副本，请妥善保管。位置为 {path}"
        ))?;
    }
    if as_json {
        done["file"] = json!(src);
        done["outputs"] = published;
        output(format_args!("{done}"))?;
    } else {
        if let Some(seconds) = done["total_seconds"].as_f64() {
            diagnostic(format_args!("翻译用时 {seconds:.2} 秒。"))?;
        }
        if let Some(bytes) = done["peak_rss_bytes"].as_u64() {
            diagnostic(format_args!(
                "工作进程峰值内存 {:.1} MiB。",
                bytes as f64 / 1_048_576.
            ))?;
        }
        for (name, label) in [("main", "正文"), ("term", "术语")] {
            let usage = &done["token_usage"][name];
            if usage.is_object() {
                let count = |key: &str| usage[key].as_u64().unwrap_or_default();
                diagnostic(format_args!(
                    "{label} Token 用量 {}，输入 {}，缓存命中 {}，输出 {}。",
                    count("total"),
                    count("prompt"),
                    count("cache_hit_prompt"),
                    count("completion")
                ))?;
            }
        }
        if let Some(n) = done["skipped_scans"].as_u64().filter(|&v| v != 0) {
            diagnostic(format_args!("已跳过 {n} 页扫描图像。"))?;
        }
        if done["extraction_complete"] == false {
            diagnostic(format_args!("部分术语提取未完成。"))?;
        }
        if let Some(n) = done["unplaced_lines"].as_u64().filter(|&v| v != 0) {
            diagnostic(format_args!("{n} 行无法放入原位置，已保留原文。"))?;
        }
        for value in published.as_object().unwrap().values() {
            output(format_args!("{}", value.as_str().unwrap()))?;
        }
    }
    Ok(())
}

/// Native workers stage on the same volume. Publish with no-clobber hard
/// links so two concurrent invocations cannot replace one another's results.
fn publish(
    src: &Path,
    dest: &Path,
    staging: &Path,
    outputs: &Value,
    settings: &Value,
) -> Result<Value> {
    let stem = src.file_stem().context("缺少文件名")?.to_string_lossy();
    let lang = settings["translation"]["lang_out"]
        .as_str()
        .context("缺少目标语言")?;
    let mode = &settings["pdf"]["watermark_output_mode"];
    let mut result = json!({});
    for (kind, path) in outputs.as_object().context("工作进程输出无效")? {
        let source = Path::new(path.as_str().context("输出路径无效")?);
        ensure!(
            source.parent() == Some(staging) && source.is_file() && !source.is_symlink(),
            "工作进程输出无效"
        );
        let name = kind.trim_end_matches("_no_watermark");
        let suffix = match name {
            "glossary" => format!(".{lang}.glossary.csv"),
            "mono" | "dual" => {
                let variant = if mode == "no_watermark" || kind.ends_with("_no_watermark") {
                    ".no_watermark"
                } else {
                    ""
                };
                format!("{variant}.{lang}.{name}.pdf")
            }
            _ => bail!("不支持的输出文件类型。"),
        };
        let mut copy = None;
        for n in 1..=10000 {
            // A valid input name can already be close to NAME_MAX. Keep
            // the full version, language and type on every output volume.
            let version = if n == 1 {
                String::new()
            } else {
                format!(" ({n})")
            };
            let budget = 255usize
                .checked_sub(version.len() + suffix.len())
                .context("输出后缀过长。")?;
            let prefix = &stem[..stem.floor_char_boundary(budget)];
            let target = dest.join(format!("{prefix}{version}{suffix}"));
            let attempt = fs::hard_link(source, &target);
            match attempt {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => {
                    // FAT, some network shares and sandboxed Windows folders.
                    if copy.is_none() {
                        let mut tmp = tempfile::NamedTempFile::new_in(dest)?;
                        std::io::copy(&mut fs::File::open(source)?, &mut tmp)?;
                        tmp.as_file().sync_all()?;
                        copy = Some(tmp);
                    }
                    if let Err(e) = copy.take().unwrap().persist_noclobber(&target) {
                        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                            copy = Some(e.file);
                            continue;
                        }
                        return Err(e.error.into());
                    }
                }
            }
            result[kind] = json!(target);
            break;
        }
        ensure!(result.get(kind).is_some(), "已有同名版本过多。");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn openai_sdk_default_only_fills_omitted_cli_endpoints() -> Result<()> {
        let with_openai = |raw, base: Option<&str>| {
            command_line_model(raw, |name| {
                assert_eq!(name, "OPENAI_BASE_URL");
                base.map(Into::into)
            })
        };
        let raw = json!({
            "openai":true, "openai_detail":{"openai_api_key":"dummy-main"},
            "term_openai":true,"term_openai_detail":{"term_openai_api_key":"dummy-terms",
                "term_openai_base_url":"https://explicit.invalid/v1"}
        });
        let main = "translate_engine_settings";
        let terms = "term_extraction_engine_settings";
        let url = "openai_base_url";
        let gateway = "http://127.0.0.1:9876/v1";
        let model = with_openai(raw.clone(), Some(gateway))?;
        assert_eq!(model[main][url], gateway);
        assert_eq!(model[terms][url], "https://explicit.invalid/v1");
        assert_eq!(
            with_openai(raw.clone(), None)?[main][url],
            "https://api.openai.com/v1"
        );
        for invalid in [
            "",
            "  ",
            "file:///tmp",
            "https://user:secret@bad.invalid/v1",
        ] {
            let err = with_openai(raw.clone(), Some(invalid)).unwrap_err();
            assert!(!format!("{err:#}").contains("secret"));
        }
        let mut terms_only = raw;
        terms_only["openai_detail"]["openai_base_url"] = json!("https://configured.invalid/v1");
        terms_only["term_openai_detail"]["term_openai_base_url"] = Value::Null;
        let model = with_openai(terms_only, Some(gateway))?;
        assert_eq!(model[main][url], "https://configured.invalid/v1");
        assert_eq!(model[terms][url], gateway);
        let other = json!({"deepseek":true,"deepseek_detail":{"deepseek_api_key":"dummy-other"}});
        assert_eq!(
            with_openai(other.clone(), Some("invalid"))?,
            settings::model(&other)?
        );
        Ok(())
    }

    #[test]
    fn azure_sdk_default_is_scoped_to_missing_azure_openai_endpoints() -> Result<()> {
        let mut raw = json!({
            "azureopenai":true,"azureopenai_detail":{"azure_openai_api_key":"fixture-main"},
            "term_openai":true,"term_openai_detail":{"term_openai_api_key":"fixture-term"},
        });
        let lookup = |name: &str| -> Option<std::ffi::OsString> {
            match name {
                "OPENAI_BASE_URL" => Some("https://ordinary.invalid/v1".into()),
                "AZURE_OPENAI_ENDPOINT" => Some("https://azure.invalid".into()),
                _ => panic!("unrelated variable"),
            }
        };
        let main = "translate_engine_settings";
        let terms = "term_extraction_engine_settings";
        let url = "azure_openai_base_url";
        assert!(command_line_model(raw.clone(), |_| None).is_err());
        let model = command_line_model(raw.clone(), lookup)?;
        assert_eq!(model[main][url], "https://azure.invalid");
        assert_eq!(
            model[terms]["openai_base_url"],
            "https://ordinary.invalid/v1"
        );
        assert!(raw["azureopenai_detail"][url].is_null());

        raw["azureopenai_detail"][url] = json!("https://explicit.invalid");
        raw["term_openai"] = json!(false);
        raw["term_azureopenai"] = json!(true);
        raw["term_azureopenai_detail"] = json!({"term_azure_openai_api_key":"fixture-terms"});
        let model = command_line_model(raw.clone(), lookup)?;
        assert_eq!(model[main][url], "https://explicit.invalid");
        assert_eq!(model[terms][url], "https://azure.invalid");
        for invalid in [
            "",
            " ",
            "https://user:secret@bad.invalid",
            "https://bad.invalid/?key=secret",
        ] {
            let err = command_line_model(raw.clone(), |name| {
                assert_eq!(name, "AZURE_OPENAI_ENDPOINT");
                Some(invalid.into())
            })
            .unwrap_err();
            assert!(!format!("{err:#}").contains("secret"));
        }
        raw["term_azureopenai_detail"]["term_azure_openai_base_url"] =
            json!("https://terms.invalid");
        let model = command_line_model(raw.clone(), |_| panic!("explicit endpoints"))?;
        assert_eq!(model, settings::model(&raw)?);
        Ok(())
    }

    #[test]
    fn larger_term_budgets_do_not_raise_body_parallelism() -> Result<()> {
        let model = json!({"translation":{"qps":3,"term_qps":12,"term_pool_max_workers":24}});
        let mut cli = model.clone();
        let policy = local_policy(&mut cli, "", 128)?;
        assert_eq!(policy["api_qps_cap"], 12);
        assert_eq!(policy["api_inflight_limit"], 24);
        assert_eq!(cli["translation"]["pool_max_workers"], 3);
        let mut pipe = model.clone();
        pipe["translation"]["pool_max_workers"] = json!(5);
        assert_eq!(local_policy(&mut pipe, "", 16)?["api_inflight_limit"], 16);
        assert_eq!(pipe["translation"]["pool_max_workers"], 5);
        let mut gui = model.clone();
        assert_eq!(local_policy(&mut gui, "eco", 128)?["api_inflight_limit"], 4);
        assert_eq!(gui, model);
        Ok(())
    }

    #[test]
    fn only_disconnected_output_consumers_are_quiet() {
        let broken = io::ErrorKind::BrokenPipe;
        assert!(ignore_closed_pipe(Err(OutputError(broken.into()).into())).is_ok());
        assert!(ignore_closed_pipe(Err(io::Error::from(broken).into())).is_err());
        let denied = io::ErrorKind::PermissionDenied;
        assert!(ignore_closed_pipe(Err(OutputError(denied.into()).into())).is_err());
    }

    #[test]
    fn recursive_input_and_versioned_output() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let child = root.join("nested");
        fs::create_dir(&child)?;
        let pdf = child.join("测试.PDF");
        fs::write(&pdf, "source")?;
        fs::write(root.join("ignore.md"), "hello")?;
        assert_eq!(collect(root, &json!([root, pdf]))?, vec![pdf.clone()]);
        let tmp = tempfile::tempdir_in(root)?;
        let path = tmp.path().join("dual.pdf");
        fs::write(&path, "new")?;
        let outputs = json!({"dual":path});
        let settings = json!({"translation":{"lang_out":"zh-CN"},"pdf":{"watermark_output_mode":"no_watermark"}});
        let target = root.join("测试.no_watermark.zh-CN.dual.pdf");
        fs::write(&target, "existing")?;
        let new = publish(&pdf, root, tmp.path(), &outputs, &settings)?;
        assert_eq!(fs::read(&target)?, b"existing");
        assert_eq!(fs::read(new["dual"].as_str().unwrap())?, b"new");
        Ok(())
    }

    #[test]
    fn long_names_keep_complete_output_suffixes_without_overwriting() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let pdf = root.join(format!("{}.pdf", "论".repeat(82)));
        fs::write(&pdf, b"source")?;
        let settings = json!({"translation":{"lang_out":"zh-Hans-CN"},"pdf":{"watermark_output_mode":"no_watermark"}});
        let mut published = Vec::new();
        for version in ["", " (2)"] {
            let stage = tempfile::tempdir_in(root)?;
            let dual = stage.path().join("dual.pdf");
            let terms = stage.path().join("terms.csv");
            fs::write(&dual, format!("dual{version}"))?;
            fs::write(&terms, format!("glossary{version}"))?;
            let outputs = json!({"dual":dual,"glossary":terms});
            let paths = publish(&pdf, root, stage.path(), &outputs, &settings)?;
            for (kind, suffix) in [
                ("dual", ".no_watermark.zh-Hans-CN.dual.pdf"),
                ("glossary", ".zh-Hans-CN.glossary.csv"),
            ] {
                let keep = (255 - suffix.len() - version.len()) / "论".len();
                let name = root.join(format!("{}{version}{suffix}", "论".repeat(keep)));
                assert_eq!(paths[kind], json!(name));
                published.push((name, format!("{kind}{version}")));
            }
        }
        assert_eq!(fs::read(&pdf)?, b"source");
        for (file, expected) in published {
            assert_eq!(fs::read_to_string(file)?, expected);
        }
        Ok(())
    }

    #[test]
    fn quoted_paths_and_empty_args_do_not_scan_the_current_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("one.pdf");
        fs::write(&file, "test")?;
        assert_eq!(
            collect(tmp.path(), &json!(["'~/one.pdf'", file]))?,
            vec![file]
        );
        assert!(collect(tmp.path(), &json!([""])).is_err());
        assert!(collect(tmp.path(), &json!([false])).is_err());
        Ok(())
    }

    #[test]
    fn progress_throttling_preserves_stage_part_and_terminal_events() {
        let mut clock = Progress::default();
        let now = Instant::now();
        let mut event = json!({"type":"progress_update","stage":"Parse","part_index":1});
        assert!(clock.visible(&event, now, 0.2));
        assert!(!clock.visible(&event, now + Duration::from_millis(10), 0.2));
        assert!(clock.visible(&event, now + Duration::from_millis(205), 0.2));
        event["stage"] = json!("Translate");
        let next = now + Duration::from_millis(210);
        assert!(clock.visible(&event, next, 0.2));
        event["part_index"] = json!(2);
        assert!(clock.visible(&event, next, 0.2));
        for kind in ["progress_end", "finish", "error", "call"] {
            assert!(clock.visible(&json!({"type":kind}), next, 0.2));
        }
    }
}
