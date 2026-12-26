//! Streaming export. The caller owns exclusive creation, commit and rollback.
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

pub fn transfer(
    mut src: impl Read,
    mut dest: Option<&mut dyn Write>,
) -> io::Result<(u64, [u8; 32])> {
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut size = 0;
    loop {
        let n = match src.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        if let Some(out) = dest.as_mut() {
            out.write_all(&buf[..n])?;
        }
        digest.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, digest.finalize().into()))
}

#[cfg(windows)]
/// # Safety
/// Caller supplies fresh synchronous file handles (null destination for hash only),
/// valid for the call, and writable outputs of 8 and 32 bytes respectively.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_transfer_v1(
    source: std::os::windows::io::RawHandle,
    target: std::os::windows::io::RawHandle,
    size: *mut u64,
    sha: *mut u8,
) -> i32 {
    use std::os::windows::io::{BorrowedHandle, RawHandle};
    if source.is_null()
        || source == target
        || size.is_null()
        || sha.is_null()
        || source as isize == -1
        || target as isize == -1
    {
        return 87;
    }
    let open = |raw: RawHandle| {
        unsafe { BorrowedHandle::borrow_raw(raw) }
            .try_clone_to_owned()
            .map(std::fs::File::from)
    };
    let run = || {
        let input = open(source)?;
        let mut output = if target.is_null() {
            None
        } else {
            Some(open(target)?)
        };
        let result = transfer(input, output.as_mut().map(|f| f as &mut dyn Write))?;
        if let Some(file) = output {
            file.sync_all()?;
        }
        Ok::<_, io::Error>(result)
    };
    match run() {
        Ok((length, hash)) => {
            unsafe {
                size.write_unaligned(length);
                sha.copy_from_nonoverlapping(hash.as_ptr(), 32);
            }
            0
        }
        Err(e) => e.raw_os_error().unwrap_or(1117),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_and_reread_match() {
        for n in [0, 1, 1024 * 1024 + 37] {
            let data = vec![0x97; n];
            let mut copy = Vec::new();
            let id = transfer(data.as_slice(), Some(&mut copy)).unwrap();
            assert_eq!(id.0, n as u64);
            assert_eq!(id.1[..], Sha256::digest(&data)[..]);
            assert_eq!(copy, data);
            assert_eq!(transfer(copy.as_slice(), None).unwrap(), id);
        }
    }
    #[test]
    fn short_destination_fails() {
        let mut bytes = [0; 3];
        assert!(transfer(&b"four"[..], Some(&mut bytes.as_mut_slice())).is_err());
    }
}
