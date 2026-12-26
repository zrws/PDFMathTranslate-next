use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

// Each of 4096 slots can contain at most 512 detections (~48 MiB total).
// A prefix collision only evicts a page. The full digest is required to read.
pub const MAX_ROWS: usize = 512;
const LIMIT: usize = 64 + MAX_ROWS * 24;
const VERSION:&[u8]=b"doclayout-v2/BabelDOC-0.6.2/cpu/1024/stride32/0.25/fece9af02f618b603ff7921ccec6861d13e7e1f9830e091dfb7e8ad9311e5b21";
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Native inference uses a square 1024px letterbox and stores detections
/// after undoing the padding. It must never consume the legacy v2 boxes.
pub fn native_fingerprint(w: u32, h: u32, classes: u32, rgb: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"pdf2zh-layout/v3/native-cpu/1024x1024/0.25/fece9af02f618b603ff7921ccec6861d13e7e1f9830e091dfb7e8ad9311e5b21")
        .chain_update(w.to_le_bytes())
        .chain_update(h.to_le_bytes())
        .chain_update(classes.to_le_bytes())
        .chain_update(rgb)
        .finalize()
        .into()
}

pub fn fingerprint(w: u32, h: u32, classes: u32, rgb: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(VERSION)
        .chain_update(w.to_le_bytes())
        .chain_update(h.to_le_bytes())
        .chain_update(classes.to_le_bytes())
        .chain_update(rgb)
        .finalize()
        .into()
}
fn slot(dir: &Path, k: &[u8; 32]) -> PathBuf {
    dir.join(format!("{:02x}{:x}.boxes", k[0], k[1] >> 4))
}
pub(crate) fn valid(data: &[f32], classes: u32) -> bool {
    data.as_chunks::<6>().0.iter().all(|r| {
        r.iter().all(|x| x.is_finite() && x.abs() <= 65536.0)
            && r[0] <= r[2]
            && r[1] <= r[3]
            && r[4] > 0.25
            && r[4] <= 1.0
            && r[5].fract() == 0.
            && (0.0..classes as f32).contains(&r[5])
    })
}
pub fn load(dir: &Path, key: &[u8; 32], out: &mut [f32], classes: u32) -> Option<usize> {
    let file = slot(dir, key);
    let meta = fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    File::open(file)
        .ok()?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if !(64..=LIMIT).contains(&buf.len())
        || !(buf.len() - 64).is_multiple_of(24)
        || &buf[..32] != key
    {
        return None;
    }
    let (body, checksum) = buf.split_at(buf.len() - 32);
    if &Sha256::digest(body)[..] != checksum {
        return None;
    }
    let n = (body.len() - 32) / 4;
    let target = out.get_mut(..n)?;
    for (value, bytes) in target.iter_mut().zip(body[32..].as_chunks::<4>().0) {
        *value = f32::from_le_bytes(*bytes);
    }
    valid(target, classes).then_some(n / 6)
}
pub fn save(dir: &Path, key: &[u8; 32], data: &[f32], classes: u32) -> io::Result<()> {
    if data.len() > MAX_ROWS * 6 || !data.len().is_multiple_of(6) || !valid(data, classes) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::with_capacity(64 + data.len() * 4);
    bytes.extend_from_slice(key);
    for v in data {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes.extend_from_slice(&Sha256::digest(&bytes));
    let tmp = dir.join(format!(
        ".{}-{}.part",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut stream = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = stream.write_all(&bytes);
    drop(stream);
    let result = written.and_then(|_| fs::rename(&tmp, slot(dir, key)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_includes_pixels_shape_and_classes() {
        let key = fingerprint(2, 1, 2, b"abcdef");
        assert_ne!(key, native_fingerprint(2, 1, 2, b"abcdef"));
        assert_ne!(key, fingerprint(1, 2, 2, b"abcdef"));
        assert_ne!(key, fingerprint(2, 1, 1, b"abcdef"));
        assert_ne!(key, fingerprint(2, 1, 2, b"abcdeg"));
    }
    #[test]
    fn bounded_checksummed_cache() {
        let dir = std::env::temp_dir().join(format!(
            "pdfmath-core-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let key = [3; 32];
        let mut collision = key;
        collision[2] = 9;
        let mut out = [0.; 6];
        let data = [-2.5, 1., 20., 60., 0.81, 1.];
        save(&dir, &key, &data, 2).unwrap();
        assert_eq!(load(&dir, &key, &mut out, 2), Some(1));
        assert_eq!(data, out);
        assert_eq!(load(&dir, &collision, &mut out, 2), None);
        assert_eq!(load(&dir, &key, &mut out, 1), None);
        let file = slot(&dir, &key);
        let mut bytes = fs::read(&file).unwrap();
        bytes[35] ^= 1;
        fs::write(&file, bytes).unwrap();
        assert_eq!(load(&dir, &key, &mut out, 2), None);
        assert!(save(&dir, &key, &[f32::NAN; 6], 2).is_err());
        assert!(save(&dir, &key, &[0.; 6 * (MAX_ROWS + 1)], 2).is_err());
        save(&dir, &collision, &[], 2).unwrap();
        assert_eq!(load(&dir, &collision, &mut out, 2), Some(0));
        assert_eq!(load(&dir, &key, &mut out, 2), None);
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
