//! Opt-in HTTPS forwarding for one temporary, password-protected WebUI.
//! Never bind a public socket, infer a host from proxy headers, or search PATH
//! for a forwarding program. Both delivery methods require operator setup.
use super::{ApiError, ApiResult, ProcessTree};
use crate::{assets, files};
use anyhow::{Context, Result, bail, ensure};
use axum::http::{HeaderMap, Method, StatusCode, header};
use futures_util::StreamExt;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io,
    process::{Child, Command},
    task::JoinHandle,
};
use tokio_util::codec::{FramedRead, LinesCodec};

pub(super) enum Target {
    Proxy(PublicOrigin),
    Quick(PathBuf),
}

pub(super) struct PublicOrigin(String);
impl PublicOrigin {
    pub(super) fn parse(value: &str) -> Result<Self> {
        const INVALID: &str =
            "共享来源需为完整的 HTTPS 域名，可附带非默认端口，不可包含路径、参数或凭据。";
        let url = reqwest::Url::parse(value).context(INVALID)?;
        let origin = url.origin().ascii_serialization();
        ensure!(
            url.scheme() == "https"
                && url
                    .domain()
                    .is_some_and(|s| s.contains('.') && !s.ends_with('.'))
                && (value == origin || value == format!("{origin}/")),
            INVALID
        );
        Ok(Self(origin))
    }
    fn quick(line: &str) -> Option<Self> {
        line.split_whitespace().find_map(|url| {
            let origin = Self::parse(url).ok()?;
            let name = origin.host().strip_suffix(".trycloudflare.com")?;
            if !name.is_empty()
                && name.len() <= 63
                && !name.starts_with('-')
                && !name.ends_with('-')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                Some(origin)
            } else {
                None
            }
        })
    }
    pub(super) fn url(&self) -> &str {
        &self.0
    }
    fn host(&self) -> &str {
        self.0.strip_prefix("https://").unwrap()
    }
    pub(super) fn check(&self, h: &HeaderMap, method: &Method) -> ApiResult<()> {
        let single = |key: &'static str, value: &str| {
            let mut fields = h.get_all(key).iter();
            fields.next().is_some_and(|v| v == value) && fields.next().is_none()
        };
        let read = matches!(*method, Method::HEAD | Method::GET);
        if !single("host", self.host())
            || !single("x-forwarded-proto", "https")
            || ((!read || h.contains_key(header::ORIGIN)) && !single("origin", &self.0))
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "请从已配置的 HTTPS 共享地址访问。",
            ));
        }
        Ok(())
    }
}

pub(super) fn private_home(home: &Path) -> Result<TempDir> {
    let tmp = files::owned(home, &home.join("tmp"))?;
    fs::create_dir_all(&tmp)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let root = builder.prefix("web-share-").tempdir_in(tmp)?;
    files::owned(home, root.path())?;
    assets::link_cache(home, root.path())?;
    Ok(root)
}

impl Target {
    pub(super) fn configured() -> Result<Self> {
        match (
            env::var_os("PDF2ZH_SHARE_ORIGIN"),
            env::var_os("PDF2ZH_CLOUDFLARED"),
        ) {
            (Some(value), None) => Ok(Self::Proxy(PublicOrigin::parse(
                value.to_str().context("共享域名无效。")?,
            )?)),
            (None, Some(path)) => {
                let path = PathBuf::from(path);
                ensure!(
                    path.is_absolute() && path.symlink_metadata().is_ok_and(|m| m.is_file()),
                    "请为 PDF2ZH_CLOUDFLARED 指定可信的 cloudflared 程序绝对路径。"
                );
                #[cfg(windows)]
                ensure!(
                    path.extension()
                        .and_then(|x| x.to_str())
                        .is_some_and(|x| x.eq_ignore_ascii_case("exe")),
                    "共享程序必须是 EXE 文件。"
                );
                Ok(Self::Quick(path))
            }
            _ => bail!(
                "使用 --share 时请设置 PDF2ZH_SHARE_ORIGIN 或 PDF2ZH_CLOUDFLARED，二者只能选其一。"
            ),
        }
    }

    pub(super) async fn start(
        self,
        port: u16,
        home: &Path,
    ) -> Result<(PublicOrigin, Option<Tunnel>)> {
        let path = match self {
            Self::Proxy(origin) => return Ok((origin, None)),
            Self::Quick(path) => path,
        };
        let scratch = tempfile::Builder::new().prefix("proxy-").tempdir_in(home)?;
        let mut command = Command::new(path);
        command
            .args([
                "tunnel",
                "--no-autoupdate",
                "--metrics",
                "127.0.0.1:0",
                "--url",
            ])
            .arg(format!("http://127.0.0.1:{port}"))
            .current_dir(scratch.path())
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in [
            "HOME",
            "USERPROFILE",
            "TMPDIR",
            "TMP",
            "TEMP",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
        ] {
            command.env(key, scratch.path());
        }
        #[cfg(windows)]
        {
            command.creation_flags(0x0800_0000);
            if let Some(root) = env::var_os("SystemRoot") {
                command.env("SystemRoot", root);
            }
        }

        let (mut child, tree) = ProcessTree::spawn(&mut command).context("无法启动共享程序。")?;
        let stderr = child.stderr.take().context("无法读取共享状态。")?;
        let mut lines = FramedRead::new(stderr, LinesCodec::new_with_max_length(16 * 1024));
        // Never reprint tunnel logs. A failed launch should not leave a
        // second process attached to this port or disclose its environment.
        let origin = tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(row) = lines.next().await {
                let line = row.context("共享状态格式无效。")?;
                if let Some(origin) = PublicOrigin::quick(&line) {
                    return Ok(origin);
                }
            }
            bail!("共享程序提前退出，未建立 HTTPS 隧道。")
        })
        .await
        .context("等待 HTTPS 隧道超时。")??;
        let drain = tokio::spawn(async move {
            let _ = io::copy(&mut lines.into_inner(), &mut io::sink()).await;
        });
        Ok((
            origin,
            Some(Tunnel {
                child,
                _tree: tree,
                drain,
                _scratch: scratch,
            }),
        ))
    }
}

pub(super) struct Tunnel {
    child: Child,
    _tree: ProcessTree,
    drain: JoinHandle<()>,
    _scratch: TempDir,
}
impl Tunnel {
    pub(super) async fn wait(&mut self) {
        let _ = self.child.wait().await;
    }
    pub(super) async fn stop(&mut self) {
        let _ = self.child.kill().await;
    }
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.drain.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_https_host_and_origin() -> Result<()> {
        for value in [
            "https://public.test/a",
            "http://public.test",
            "https://127.0.0.1",
            "https://public.test?name=other",
            "https://user:pass@public.test",
            "https://example.test/../",
        ] {
            assert!(PublicOrigin::parse(value).is_err());
        }
        let origin = PublicOrigin::parse("https://public.test:4433/")?;
        let mut h = HeaderMap::new();
        h.insert("host", "public.test:4433".parse()?);
        assert!(origin.check(&h, &Method::GET).is_err());
        h.insert("x-forwarded-proto", "https".parse()?);
        assert!(origin.check(&h, &Method::GET).is_ok());
        assert!(origin.check(&h, &Method::POST).is_err());
        h.insert("origin", "https://public.test:4433".parse()?);
        assert!(origin.check(&h, &Method::POST).is_ok());
        h.append("host", "public.test:4433".parse()?);
        assert!(origin.check(&h, &Method::GET).is_err());
        for value in [
            "https://evil.trycloudflare.com.example",
            "https://trycloudflare.com",
            "https://user@evil.trycloudflare.com",
            "https://sub.name.trycloudflare.com",
            "https://bad.trycloudflare.com:444",
        ] {
            assert!(PublicOrigin::quick(value).is_none());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mock_tunnel_has_no_inherited_env_and_exits_with_us() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let program = root.path().join("mock-proxy");
        fs::write(
            &program,
            r#"#!/bin/sh
set -eu
test "$1" = tunnel
test "$6" = "http://127.0.0.1:9080"
test -z "${CARGO_MANIFEST_DIR:-}"
test -z "${PDF2ZH_HOME:-}"
test -z "${USER:-}"
test "$HOME" = "$PWD"
echo 'INFO | https://unit-only.trycloudflare.com |' >&2
exec /bin/sleep 50
"#,
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
        let (origin, guard) = Target::Quick(program).start(9080, root.path()).await?;
        assert_eq!(origin.url(), "https://unit-only.trycloudflare.com");
        let mut guard = guard.unwrap();
        assert!(guard.child.try_wait()?.is_none());
        guard.stop().await;
        assert!(guard.child.try_wait()?.is_some());
        Ok(())
    }
}
