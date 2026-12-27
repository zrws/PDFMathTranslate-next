use crate::{Message, rows, text};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc::Sender,
};

const LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const FEED: &str = "https://api.github.com/repos/zrws/PDFMathTranslate-next/releases/latest";
fn trusted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "api.github.com"
                    | "objects.githubusercontent.com"
                    | "release-assets.githubusercontent.com"
            )
        )
}
fn client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(Policy::custom(|attempt| {
            if trusted(attempt.url()) && attempt.previous().len() < 8 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .user_agent("PDFMathTranslate-Desktop/Rust")
        .timeout(Duration::from_secs(900))
        .build()?)
}
fn version(s: &str) -> Option<[u32; 3]> {
    s.split('.')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .try_into()
        .ok()
}
pub enum Release {
    Preview,
    Portable(String),
    Installed(String),
}

impl Release {
    pub fn read(root: &Path) -> Self {
        if root.join("rust-preview.marker").exists() {
            return Self::Preview;
        }
        let Some(manifest) = std::fs::read(root.join("version.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            return Self::Preview;
        };
        let v = text(&manifest["version"]);
        if manifest["channel"] != "stable" || manifest["modified"] == true || version(v).is_none() {
            return Self::Preview;
        }
        if root.join("portable.marker").exists() {
            Self::Portable(v.to_owned())
        } else {
            Self::Installed(v.to_owned())
        }
    }

    pub fn can_update(&self) -> bool {
        matches!(self, Self::Installed(_))
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Installed(_) => "尚未检查更新",
            Self::Portable(_) => "便携版请手动下载新压缩包，退出程序并备份 home 目录后再更换版本。",
            Self::Preview => "开发预览，正式更新源已停用",
        }
    }
}

async fn manifest(client: &Client, url: &str) -> Result<Value> {
    let url = Url::parse(url)?;
    ensure!(trusted(&url), "更新地址不受信任");
    let mut res = client.get(url).send().await?;
    ensure!(res.status().is_success(), "无法读取更新清单");
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= 1024 * 1024, "更新清单过大");
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
#[derive(Clone)]
pub struct Package {
    pub name: String,
    url: Url,
    sha: String,
    size: u64,
}
pub async fn check(current: &str) -> Result<Option<Package>> {
    let client = client()?;
    let info = manifest(&client, FEED).await?;
    let Some(asset) = rows(&info["assets"])
        .iter()
        .find(|v| v["name"] == "latest.json")
    else {
        return Ok(None);
    };
    let data = manifest(&client, text(&asset["browser_download_url"])).await?;
    let name = text(&data["version"]);
    if version(name).context("无效的更新版本")? <= version(current).context("无效的当前版本")?
    {
        return Ok(None);
    }
    let url = Url::parse(text(&data["url"]))?;
    let sha = text(&data["sha256"]).to_lowercase();
    let size = data["size"].as_u64().unwrap_or_default();
    ensure!(
        trusted(&url)
            && sha.len() == 64
            && sha.bytes().all(|v| v.is_ascii_hexdigit())
            && size <= LIMIT,
        "更新清单无效"
    );
    Ok(Some(Package {
        name: name.to_owned(),
        url,
        sha,
        size,
    }))
}
impl Package {
    async fn verify(&self, file: &Path) -> Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(file)?;
        let mut input = File::from_std(locked);
        let mut digest = Sha256::new();
        let mut buf = vec![0u8; 81920];
        loop {
            let n = input.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            digest.update(&buf[..n]);
        }
        ensure!(
            format!("{:x}", digest.finalize()) == self.sha,
            "安装文件校验失败，请重新下载。"
        );
        Ok(input)
    }
    pub async fn download(&self, home: &Path, tx: &Sender<Message>) -> Result<PathBuf> {
        let folder = home.join("updates");
        tokio::fs::create_dir_all(&folder).await?;
        let target = folder.join(format!(
            "PDFMathTranslate-Setup-{}-{}.exe",
            self.name,
            uuid::Uuid::new_v4()
        ));
        let partial = target.with_extension("partial");
        let mut res = client()?.get(self.url.clone()).send().await?;
        ensure!(res.status().is_success(), "下载更新失败");
        let handle = File::create_new(&partial).await?;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(partial.clone());
        // Windows requires a closed file before cleanup on a failed download.
        let mut file = handle;
        let mut done = 0;
        let mut percent = 0;
        let total = res.content_length().unwrap_or(self.size);
        while let Some(chunk) = res.chunk().await? {
            done += chunk.len() as u64;
            ensure!(
                done <= LIMIT && (self.size == 0 || done <= self.size),
                "安装包大小超限"
            );
            file.write_all(&chunk).await?;
            if total > 0 && done * 100 / total > percent {
                percent = done * 100 / total;
                let _ = tx.send(Message::Progress(percent)).await;
            }
        }
        ensure!(self.size == 0 || self.size == done, "安装包大小不匹配");
        file.sync_all().await?;
        drop(file);
        self.verify(&partial).await?;
        tokio::fs::rename(partial, &target).await?;
        Ok(target)
    }
    pub async fn prepare_install(&self, path: &Path) -> Result<PendingUpdate> {
        Ok(PendingUpdate {
            path: path.to_owned(),
            _locked: self.verify(path).await?.into_std().await,
        })
    }
}

// Retain the read-only Windows handle across dispatcher shutdown. Neither a
// write nor a replacement of the verified installer may race CreateProcess.
pub struct PendingUpdate {
    path: PathBuf,
    _locked: std::fs::File,
}
impl PendingUpdate {
    pub fn launch(self) -> Result<()> {
        std::process::Command::new(&self.path)
            .arg("/SILENT")
            .spawn()
            .context("无法启动更新安装程序，请重新打开软件后重试。")?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_stable_installations_request_installer_updates() -> Result<()> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir)?;
        assert!(!Release::read(&dir).can_update());
        std::fs::write(
            dir.join("version.json"),
            r#"{"version":"2.11.0","channel":"stable","modified":false}"#,
        )?;
        assert!(Release::read(&dir).can_update());
        std::fs::write(dir.join("portable.marker"), b"")?;
        assert!(matches!(Release::read(&dir), Release::Portable(v) if v == "2.11.0"));
        assert!(!Release::read(&dir).can_update());
        std::fs::rename(dir.join("portable.marker"), dir.join("rust-preview.marker"))?;
        assert!(matches!(Release::read(&dir), Release::Preview));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[tokio::test]
    async fn scheduling_replies_once_before_download_progress() -> Result<()> {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let output = crate::Output::new(0);
        let mut app = crate::App::new(root.clone(), root, tx, output.clone());
        app.package = Some(Package {
            name: "2.12.0".to_owned(),
            url: Url::parse("about:blank")?,
            sha: String::new(),
            size: 0,
        });
        // On this single-threaded runtime the spawned job cannot run until
        // we yield. Supply its events directly, without a network request.
        for id in [1, 2] {
            app.handle(Message::Request(crate::Request {
                id,
                action: "command".to_owned(),
                data: serde_json::json!({"name":"downloadUpdate"}),
                files: Vec::new(),
                preview_stop: None,
            }))
            .await;
            let Some(crate::frames::Frame::Message(reply)) = output.take().pop_front() else {
                panic!("the download did not acknowledge scheduling");
            };
            assert_eq!(reply["id"], id);
            assert_eq!(reply["ok"], true);
            app.handle(Message::Progress(41)).await;
            assert!(text(&app.state["updateState"]).contains("41%"));
            app.handle(Message::Downloaded(if id == 1 {
                Err(anyhow::anyhow!("offline"))
            } else {
                Ok(PathBuf::from("verified.exe"))
            }))
            .await;
            assert!(output.take().is_empty());
            assert_eq!(app.state["canDownloadUpdate"], id == 1);
            assert_eq!(app.state["canInstallUpdate"], id == 2);
        }
        Ok(())
    }

    #[test]
    fn checks_host_and_version() {
        assert!(trusted(&Url::parse(FEED).unwrap()));
        for bad in [
            "http://github.com/",
            "https://github.com:8443/",
            "https://user@github.com/",
            "https://github.com.evil/",
        ] {
            assert!(!trusted(&Url::parse(bad).unwrap()));
        }
        assert!(version("2.10.0") > version("2.9.3"));
        assert!(version("../2.9.4").is_none());
    }
    #[tokio::test]
    async fn verify_again_before_install() -> Result<()> {
        let file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let pkg = Package {
            name: "2.9.3".into(),
            url: Url::parse(FEED)?,
            sha: format!("{:x}", Sha256::digest(b"good")),
            size: 4,
        };
        std::fs::write(&file, b"good")?;
        let pending = pkg.prepare_install(&file).await?;
        assert!(std::fs::write(&file, b"bad!").is_err());
        assert!(std::fs::remove_file(&file).is_err());
        drop(pending);
        std::fs::write(&file, b"bad!")?;
        assert!(pkg.prepare_install(&file).await.is_err());
        std::fs::remove_file(file)?;
        Ok(())
    }
}
