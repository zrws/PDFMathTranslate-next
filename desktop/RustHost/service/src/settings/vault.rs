//! On Windows the wire format stays identical to channels.crypt: CurrentUser
//! DPAPI with no optional entropy, then standard (padded) base64. On Unix use
//! a random owner-only key and authenticated encryption, never a dummy codec.
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::path::Path;

const FAILED: &str = "无法读取或保护渠道密钥，请在本机重新输入密钥。";

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    pub const ARCHIVE_FORMAT: &str = "dpapi-original-bytes-v1";

    fn crypt(bytes: &[u8], decrypt: bool) -> Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).context(FAILED)?,
            pbData: bytes.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: DPAPI treats the input as read-only. All input pointers live
        // through this call. Its successful output is owned by LocalAlloc.
        unsafe {
            let flags = CRYPTPROTECT_UI_FORBIDDEN;
            let ok = if decrypt {
                CryptUnprotectData(
                    &input,
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    flags,
                    &mut output,
                )
            } else {
                let label = windows_sys::w!("PDFMathTranslate channel");
                CryptProtectData(&input, label, null(), null(), null(), flags, &mut output)
            };
            ensure!(ok != 0 && !output.pbData.is_null(), FAILED);
            let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(output.pbData.cast());
            Ok(result)
        }
    }

    pub fn seal(_: &Path, text: &str) -> Result<String> {
        Ok(STANDARD.encode(crypt(text.as_bytes(), false)?))
    }

    pub fn open(_: &Path, encoded: &str) -> Result<String> {
        let data = STANDARD.decode(encoded).context(FAILED)?;
        String::from_utf8(crypt(&data, true)?).context(FAILED)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use crate::files::owned;
    use chacha20poly1305::{
        XChaCha20Poly1305, XNonce,
        aead::{Aead, AeadCore, KeyInit, OsRng},
    };
    use std::{
        fs,
        io::{Read, Write},
        os::unix::fs::MetadataExt,
    };
    use tempfile::NamedTempFile;

    const PREFIX: &str = "xchacha20-v1:";
    pub const ARCHIVE_FORMAT: &str = "xchacha20-original-bytes-v1";

    fn cipher(home: &Path, create: bool) -> Result<XChaCha20Poly1305> {
        let path = owned(home, &home.join("config/.credentials.key"))?;
        if create && !path.try_exists()? {
            let dir = path.parent().unwrap();
            fs::create_dir_all(dir)?;
            let mut keyfile = NamedTempFile::new_in(dir)?;
            keyfile.write_all(&XChaCha20Poly1305::generate_key(&mut OsRng))?;
            keyfile.as_file().sync_all()?;
            // Never replace a concurrent writer's key. NamedTempFile is 0600.
            if let Err(e) = keyfile.persist_noclobber(&path)
                && e.error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.error.into());
            }
        }
        let mut keyfile = fs::File::open(path).context(FAILED)?;
        let info = keyfile.metadata()?;
        ensure!(
            info.is_file()
                && info.uid() == unsafe { libc::geteuid() }
                && info.mode() & 0o077 == 0
                && info.len() == 32,
            FAILED
        );
        let mut key = [0u8; 32];
        keyfile.read_exact(&mut key)?;
        Ok(XChaCha20Poly1305::new(&key.into()))
    }

    pub fn seal(home: &Path, text: &str) -> Result<String> {
        let cipher = cipher(home, true)?;
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let data = cipher
            .encrypt(&nonce, text.as_bytes())
            .map_err(|_| anyhow::anyhow!(FAILED))?;
        let mut bytes = nonce.to_vec();
        bytes.extend(data);
        Ok(format!("{PREFIX}{}", STANDARD.encode(bytes)))
    }

    pub fn open(home: &Path, encoded: &str) -> Result<String> {
        let raw = STANDARD
            .decode(encoded.strip_prefix(PREFIX).context(FAILED)?)
            .context(FAILED)?;
        let (nonce, data) = raw.split_at_checked(24).context(FAILED)?;
        let nonce: [u8; 24] = nonce.try_into().context(FAILED)?;
        let plaintext = cipher(home, false)?
            .decrypt(&XNonce::from(nonce), data)
            .map_err(|_| anyhow::anyhow!(FAILED))?;
        String::from_utf8(plaintext).context(FAILED)
    }
}
pub(super) use platform::{ARCHIVE_FORMAT, open, seal};

pub(super) fn secret(name: &str) -> bool {
    let key = name.to_ascii_lowercase().replace(['-', '_'], "");
    [
        "apikey",
        "password",
        "token",
        "secret",
        "credential",
        "authorization",
        "cookie",
        "accesskey",
        "authkey",
    ]
    .iter()
    .any(|s| key.contains(s))
}

// Both migrate_config and freeze() need to identify every credential even
// when its current value is null. Paths follow the Python JSON format.
pub(super) fn scrub(data: &mut Value, snapshot: bool) -> Vec<Value> {
    fn visit(data: &mut Value, snapshot: bool, path: &mut Vec<Value>, entries: &mut Vec<Value>) {
        match data {
            Value::Object(map) => {
                for (key, node) in map {
                    path.push(json!(key));
                    if secret(key)
                        || (snapshot
                            && key.starts_with("clitranslator_")
                            && key.ends_with("command"))
                    {
                        if snapshot {
                            entries.push(json!(path));
                            *node = Value::Null;
                        } else if let Some(s) = node.as_str().filter(|s| !s.is_empty()) {
                            entries.push(json!([path, s]));
                            *node = json!("");
                        } else if !node.is_null() && !node.is_string() {
                            *node = Value::Null;
                        }
                    } else {
                        visit(node, snapshot, path, entries);
                    }
                    path.pop();
                }
            }
            Value::Array(items) => {
                for (i, item) in items.iter_mut().enumerate() {
                    path.push(json!(i));
                    visit(item, snapshot, path, entries);
                    path.pop();
                }
            }
            _ => (),
        }
    }
    let mut found = Vec::new();
    visit(data, snapshot, &mut Vec::new(), &mut found);
    found
}

// Pin host, scheme and port when a term provider's key leaves the TOML.
// Later edits to a gateway must not accidentally forward its previous key.
pub(super) fn origins(cfg: &Value) -> Value {
    let mut map = json!({});
    for e in super::schema::ENGINES.iter() {
        let (Some(_), Some(url)) = (e.key, e.url) else {
            continue;
        };
        for prefix in ["", "term_"] {
            let section = format!("{prefix}{}", e.section);
            if let Some(item) = cfg.get(&section) {
                let address = item[format!("{prefix}{url}")]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(e.default_url);
                if let Ok(endpoint) = reqwest::Url::parse(address) {
                    map[section] = json!(endpoint.origin().ascii_serialization());
                }
            }
        }
    }
    map
}

/// Original Channels.legacy_secrets entries are lists of [path, value].
/// Only restore known credential fields, never routing or executable fields.
pub(super) fn inject_legacy(home: &Path, data: &Value, cfg: &mut Value) -> Result<()> {
    let Some(encoded) = data["legacy_secrets"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let entries: Vec<(Vec<Value>, String)> =
        serde_json::from_str(&open(home, encoded)?).context(FAILED)?;
    let current = origins(cfg);
    for (path, value) in entries {
        let [section, field] = path.as_slice() else {
            continue;
        };
        let (Some(section), Some(field)) = (section.as_str(), field.as_str()) else {
            continue;
        };
        if let Some(previous) = data.get("legacy_origins")
            && previous[section] != current[section]
        {
            continue;
        }
        if section.ends_with("_detail")
            && secret(field)
            && let Some(v) = cfg.get_mut(section).and_then(|s| s.get_mut(field))
            && v.as_str().is_none_or(str::is_empty)
        {
            *v = json!(value);
        }
    }
    Ok(())
}

/// Rotate only this provider's protected value. Preserve legacy credentials
/// used for other providers, including a different extractor on an old retry.
pub(super) fn update_term(
    home: &Path,
    channels: &mut Value,
    cfg: &mut Value,
    e: &super::schema::Engine,
    key: &str,
) -> Result<()> {
    let Some(name) = e.key else {
        ensure!(key.is_empty(), "此提词引擎不使用密钥。");
        return Ok(());
    };
    let section = format!("term_{}", e.section);
    let field = format!("term_{name}");
    let mut entries: Vec<Value> = if let Some(encoded) = channels["legacy_secrets"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        serde_json::from_str(&open(home, encoded)?).context(FAILED)?
    } else {
        Vec::new()
    };
    let path = json!([section, field]);
    entries.retain(|row| row[0] != path);
    if !key.is_empty() {
        entries.push(json!([path, key]));
    }
    cfg[&section][&field] = json!(key);
    channels["legacy_origins"][&section] = origins(cfg)[&section].clone();
    channels["legacy_secrets"] = if entries.is_empty() {
        json!("")
    } else {
        json!(seal(home, &serde_json::to_string(&entries)?)?)
    };
    Ok(())
}
