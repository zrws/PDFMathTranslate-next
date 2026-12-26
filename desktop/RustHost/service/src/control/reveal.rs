//! Local WebUI only. A legacy path is a database lookup key, never a shell
//! argument or a path to resolve against the server's filesystem.
use super::{
    ApiError, ApiResult, App, Arc, Browser, Extension, HeaderMap, Json, Object, Path, Reply, State,
    StatusCode, Value, blocking, documents, filename, files, header, json, text,
};
use std::{env, process::Stdio};
use tokio::process::Command;

const KINDS: [&str; 5] = [
    "dual",
    "mono",
    "dual_no_watermark",
    "mono_no_watermark",
    "glossary",
];

#[derive(Default)]
pub(super) struct Locator {
    busy: tokio::sync::Mutex<()>,
    #[cfg(test)]
    pub(super) commands: std::sync::Mutex<Vec<Command>>,
}

fn missing() -> ApiError {
    ApiError::missing("找不到可定位的已完成任务文件。")
}

#[cfg(any(not(test), windows))]
fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "无法启动本机文件管理器，请使用下载按钮。",
    )
}

fn select<'a>(tasks: &'a Value, input: &Value) -> ApiResult<(&'a Value, &'static str)> {
    let fields = input.as_object().ok_or_else(missing)?;
    let (id, kind) = if fields.len() == 1
        && let Some(path) = input["path"].as_str().filter(|v| !v.is_empty())
    {
        tasks
            .as_object()
            .into_iter()
            .flatten()
            .find_map(|(id, task)| {
                let kind = KINDS
                    .into_iter()
                    .find(|k| task["outputs"][*k]["path"].as_str() == Some(path))?;
                Some((id.as_str(), kind))
            })
            .ok_or_else(missing)?
    } else if fields.len() == 2
        && let Some(id) = input["task_id"].as_str()
    {
        let kind = KINDS
            .into_iter()
            .find(|k| input["kind"] == *k)
            .ok_or_else(missing)?;
        (id, kind)
    } else {
        return Err(ApiError::bad("请指定任务和输出版本。"));
    };
    let task = &tasks[id];
    if task["id"] != id
        || id.is_empty()
        || !id.chars().all(char::is_alphanumeric)
        || task["status"] != "done"
        || task["hidden"] == true
    {
        return Err(missing());
    }
    Ok((task, kind))
}

fn resolve(app: &App, input: &Value) -> ApiResult<(Command, String)> {
    // Hashing a large PDF must not block progress events or hold the state lock.
    let (task, kind) = {
        let store = app.store();
        let (task, kind) = select(&store.state["tasks"], input)?;
        (task.clone(), kind)
    };
    let path = documents::output_path(&app.home, &task, kind)?;
    let ext = if kind == "glossary" { "csv" } else { "pdf" };
    if !path
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
    {
        return Err(missing());
    }
    let expected = &task["outputs"][kind];
    let actual = files::identity(&path).map_err(|_| missing())?;
    if actual["size_bytes"] == 0
        || expected["size_bytes"] != actual["size_bytes"]
        || expected["sha256"] != actual["sha256"]
    {
        return Err(ApiError::conflict("输出文件已更改，请重新翻译。"));
    }
    let current = app.task(text(&task["id"]))?;
    if current["hidden"] == true
        || current["status"] != "done"
        || current["outputs"][kind] != *expected
        || documents::output_path(&app.home, &current, kind)? != path
        || app.stop.is_cancelled()
    {
        return Err(missing());
    }
    Ok((command(&path)?, filename(&task, kind)))
}

fn command(path: &Path) -> ApiResult<Command> {
    // No shell, no user-specified executable, no provider credentials.
    #[cfg(windows)]
    let mut cmd = {
        use std::path::{Component, PathBuf, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            return Err(missing());
        }
        let root = PathBuf::from(env::var_os("SystemRoot").ok_or_else(unavailable)?);
        if !root.is_absolute() {
            return Err(unavailable());
        }
        let mut cmd = Command::new(root.join("explorer.exe"));
        cmd.arg("/select,").arg(path).current_dir(root);
        cmd
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut cmd = Command::new(if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else {
            "/usr/bin/xdg-open"
        });
        cmd.arg(path.parent().ok_or_else(missing)?).current_dir("/");
        cmd
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear();
    #[cfg(not(windows))]
    cmd.env("PATH", "/usr/bin:/bin");
    for key in [
        "SystemRoot",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TMP",
        "TEMP",
        "HOME",
        "USER",
        "LOGNAME",
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "DESKTOP_SESSION",
        "DBUS_SESSION_BUS_ADDRESS",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(val) = env::var_os(key) {
            cmd.env(key, val);
        }
    }
    Ok(cmd)
}

pub(super) async fn locate(
    State(app): State<App>,
    Extension(browser): Extension<Arc<Browser>>,
    headers: HeaderMap,
    Object(input): Object,
) -> Reply {
    // Host, Origin value, CSRF token and any configured login have already
    // been validated by authorize. This operation additionally requires an
    // explicit same-origin POST from the local page, without a reverse proxy.
    let locator = browser.locator.as_ref().ok_or_else(missing)?;
    if browser.public.is_some()
        || !headers.contains_key(header::ORIGIN)
        || headers.keys().any(|k| {
            matches!(k.as_str(), "forwarded" | "via") || k.as_str().starts_with("x-forwarded-")
        })
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "请从本机页面打开文件位置。",
        ));
    }
    let _guard = locator
        .busy
        .try_lock()
        .map_err(|_| ApiError::new(StatusCode::TOO_MANY_REQUESTS, "正在查找文件，请稍后再试。"))?;
    let (cmd, name) = blocking(move || resolve(&app, &input)).await?;
    #[cfg(test)]
    locator.commands.lock().unwrap().push(cmd);
    #[cfg(not(test))]
    {
        let mut command = cmd;
        let mut child = command.spawn().map_err(|_| unavailable())?;
        // An existing Explorer may assume ownership and report a non-zero
        // status. Some desktop launchers instead remain alive with the window.
        match tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await {
            Ok(Ok(status)) if status.success() || cfg!(windows) => (),
            Ok(_) => return Err(unavailable()),
            Err(_) => {
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
            }
        }
    }
    Ok(Json(json!({"revealed":name})))
}
