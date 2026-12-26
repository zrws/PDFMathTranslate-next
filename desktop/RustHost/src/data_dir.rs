//! Shared by the GUI and CLI so they always find the same portable profile.
use anyhow::{Context, Result, ensure};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// Check the actual ACL. Read-only attributes on Windows directories do not
/// indicate whether the caller may create files in them. Do not create an
/// empty profile when someone only asks for --version.
fn probe(path: &Path) -> io::Result<()> {
    let parent = if path.try_exists()? {
        path
    } else {
        path.parent().unwrap()
    };
    let test = parent.join(format!(".pdf2zh-{}.tmp", Uuid::new_v4()));
    drop(fs::File::create_new(&test)?);
    fs::remove_file(test)
}

fn app_data(preview: bool) -> Result<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|p| p.join(".local/share")));
    let root = base
        .filter(|p| p.is_absolute())
        .context("请设置 PDF2ZH_HOME。")?;
    Ok(root.join(if preview {
        "PDFMathTranslate-Rust"
    } else {
        "PDFMathTranslate"
    }))
}

fn portable(root: &Path, check: impl FnOnce(&Path) -> io::Result<()>) -> Result<PathBuf> {
    let home = root.join("home");
    match check(&home) {
        Ok(()) => Ok(home),
        // Never change profiles for transient I/O errors or a full volume.
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            app_data(root.join("rust-preview.marker").is_file())
        }
        Err(err) => Err(err).context("无法访问便携数据目录。"),
    }
}

pub fn resolve(root: &Path) -> Result<PathBuf> {
    if let Some(value) = env::var_os("PDF2ZH_HOME").filter(|s| !s.is_empty()) {
        let path = PathBuf::from(value);
        ensure!(path.is_absolute(), "PDF2ZH_HOME 应为绝对路径。");
        return Ok(path);
    }
    if root.join("portable.marker").is_file() {
        return portable(root, probe);
    }
    #[cfg(windows)]
    if root.join("PDFMathTranslate.exe").is_file() {
        return app_data(root.join("rust-preview.marker").is_file());
    }
    env::home_dir().context("请设置 PDF2ZH_HOME。")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_fallback_is_limited_to_read_only_locations() -> Result<()> {
        let dir = env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir)?;
        assert_eq!(portable(&dir, probe)?, dir.join("home"));
        assert_eq!(fs::read_dir(&dir)?.count(), 0);
        assert!(portable(&dir, |_| Err(io::ErrorKind::StorageFull.into())).is_err());
        let stable = portable(&dir, |_| Err(io::ErrorKind::ReadOnlyFilesystem.into()))?;
        assert_eq!(stable.file_name().unwrap(), "PDFMathTranslate");
        fs::write(dir.join("rust-preview.marker"), b"")?;
        let preview = portable(&dir, |_| Err(io::ErrorKind::PermissionDenied.into()))?;
        assert_eq!(preview.file_name().unwrap(), "PDFMathTranslate-Rust");
        assert_ne!(stable, preview);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
