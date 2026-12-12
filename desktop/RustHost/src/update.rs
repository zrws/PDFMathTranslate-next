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
pub fn stable(root: &Path) -> Option<String> {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(root.join("version.json")).ok()?).ok()?;
    let v = text(&manifest["version"]);
    (manifest["channel"] == "stable" && version(v).is_some()).then(|| v.to_owned())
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
    pub async fn launch(&self, path: &Path) -> Result<()> {
        let _locked = self.verify(path).await?;
        std::process::Command::new(path).arg("/SILENT").spawn()?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
        pkg.verify(&file).await?;
        std::fs::write(&file, b"bad!")?;
        assert!(pkg.verify(&file).await.is_err());
        std::fs::remove_file(file)?;
        Ok(())
    }
}
