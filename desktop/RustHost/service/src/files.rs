//! Shared durability and path rules for data owned by a desktop instance.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;

fn check_kind(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(m) => {
            #[cfg(windows)]
            let redirected = {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 != 0
            };
            #[cfg(not(windows))]
            let redirected = m.is_symlink();
            ensure!(
                !redirected,
                "数据目录中含有符号链接或重解析点，未修改文件。"
            );
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// Check every existing component including the root. A missing suffix can be
/// created by the caller. Never normalize away a parent component first.
pub fn owned(home: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(home.is_absolute(), "数据目录需为绝对路径。");
    let relative = path
        .strip_prefix(home)
        .context("路径不属于应用数据目录。")?;
    let mut here = home.to_path_buf();
    check_kind(&here)?;
    for part in relative.components() {
        ensure!(matches!(part, Component::Normal(_)), "数据路径越界。");
        here.push(part);
        check_kind(&here)?;
    }
    Ok(here)
}

pub fn directory(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    let normalized = value.replace('/', "\\");
    ensure!(
        path.is_absolute()
            && !normalized.starts_with(r"\\.\")
            && !normalized.starts_with(r"\\?\")
            && !value.contains('\0')
            && !path.components().any(|c| c == Component::ParentDir),
        "请选择有效的绝对保存目录。"
    );
    Ok(path.components().collect())
}

pub fn atomic_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write(path, |w| Ok(w.write_all(bytes)?))
}

pub fn atomic_json(path: &Path, value: &Value) -> Result<()> {
    atomic_write(path, |w| Ok(serde_json::to_writer(w, value)?))
}

fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("缺少保存目录。")?;
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(tmp.as_file_mut());
        write(&mut writer)?;
        writer.flush()?;
    }
    tmp.as_file().sync_all()?;
    persist_staged(tmp, path)
}

/// Publish a flushed and synced temporary file from the destination directory.
pub(crate) fn persist_staged(mut tmp: NamedTempFile, path: &Path) -> Result<()> {
    // A Windows reader may briefly hold the previous version without
    // FILE_SHARE_DELETE. Retry only the rename, never replay the mutation.
    for millis in [10, 30, 80, 160, 0] {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e)
                if cfg!(windows)
                    && millis > 0
                    && matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) =>
            {
                tmp = e.file;
                std::thread::sleep(Duration::from_millis(millis));
            }
            Err(e) => return Err(e.error.into()),
        }
    }
    unreachable!()
}

pub fn read_json(path: &Path) -> Result<Value> {
    read_json_as(path)
}

pub fn read_json_as<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut input = io::BufReader::new(File::open(path)?);
    let mut buf = [0u8; 3];
    let n = input.read(&mut buf)?;
    if buf == [0xef, 0xbb, 0xbf] {
        return Ok(serde_json::from_reader(input)?);
    }
    Ok(serde_json::from_reader(buf[..n].chain(input))?)
}

pub fn identity(path: &Path) -> Result<Value> {
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "请选择普通文件。");
    let (size, bytes) = pdfmath_core::export::transfer(file, None)?;
    Ok(json!({"size_bytes":size,"sha256":hex(&bytes)}))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(result, "{b:02x}").unwrap();
    }
    result
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn fingerprint(value: &Value) -> String {
    // Python used sort_keys=True, separators=(',',':'), ensure_ascii=False.
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    digest(&serde_json::to_vec(&sorted).expect("serializing JSON value"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn bounds_and_atomicity() -> Result<()> {
        let tmp = tempdir()?;
        let home = tmp.path();
        let path = home.join("config/中文.json");
        assert!(owned(home, &home.join("sub/../escape")).is_err());
        assert!(owned(home, Path::new("config")).is_err());
        assert!(directory(r"\\?\C:\devices").is_err());
        assert!(directory(r"\\.\name").is_err());
        assert!(directory("out").is_err());
        assert_eq!(owned(home, &path)?, path);
        atomic_json(&path, &json!({"key":123}))?;
        let result = atomic_write(&path, |w| {
            w.write_all(b"uncommitted")?;
            anyhow::bail!("test")
        });
        assert!(result.is_err());
        assert_eq!(read_json(&path)?, json!({"key":123}));
        atomic_bytes(&path, b"\xef\xbb\xbf{}")?;
        assert_eq!(read_json(&path)?, json!({}));
        assert_eq!(identity(&path)?["size_bytes"], 5);
        assert_eq!(
            fingerprint(&json!({"z":{"c":0,"a":"你"},"a":42})),
            digest(r#"{"a":42,"z":{"a":"你","c":0}}"#.as_bytes())
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn owned_rejects_links() -> Result<()> {
        let home = tempdir()?;
        let external = tempdir()?;
        std::os::unix::fs::symlink(external.path(), home.path().join("pointer"))?;
        assert!(owned(home.path(), &home.path().join("pointer/file")).is_err());
        Ok(())
    }
}
