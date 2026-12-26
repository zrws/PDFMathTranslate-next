//! Shared, immutable storage for PDF streams. Small files and edited streams
//! use ordinary heap buffers. A large file gets a private, delete-on-close
//! snapshot. The parser can seek across the whole snapshot, but decoders and
//! writers touch large payloads through short-lived windows of that file.
use std::{
    fmt,
    io::{self, Write},
    ops::{Deref, Range},
    path::Path,
    sync::Arc,
};

#[cfg(feature = "paged-input")]
mod snapshot {
    use memmap2::{Mmap, MmapOptions};
    use std::{
        fs::File,
        io::{self, Read},
        ops::Range,
    };

    pub struct Snapshot {
        pub view: Mmap,
        file: File,
    }

    impl Snapshot {
        pub fn create(input: File, len: usize) -> io::Result<Self> {
            // Do not map the caller's path. Even a read-only handle would
            // permit truncation/replacement by other software on Unix.
            let mut file = tempfile::tempfile()?;
            let copied = io::copy(&mut input.take(len as u64), &mut file)?;
            if copied != len as u64 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let view = Self::map(&file, 0..len)?;
            #[cfg(unix)]
            let _ = view.advise(memmap2::Advice::Random);
            Ok(Self { view, file })
        }

        fn map(file: &File, range: Range<usize>) -> io::Result<Mmap> {
            // SAFETY: Only the private tempfile created above is mapped.
            // It is anonymous on Unix and exclusive with delete-on-close
            // on Windows. All writes are complete before creating any view.
            // No other code receives the handle, resizes or writes the file.
            unsafe {
                MmapOptions::new()
                    .offset(range.start as u64)
                    .len(range.len())
                    .map(file)
            }
        }

        pub fn window(&self, range: Range<usize>) -> io::Result<Mmap> {
            Self::map(&self.file, range)
        }
    }
}

pub(super) enum Backing {
    Heap(Vec<u8>),
    #[cfg(feature = "paged-input")]
    File(snapshot::Snapshot),
}

impl Backing {
    pub(super) fn read(path: &Path) -> io::Result<Arc<Self>> {
        // A system with little temporary space can still use the heap path.
        #[cfg(feature = "paged-input")]
        if let Ok(file) = std::fs::File::open(path)
            && let Ok(metadata) = file.metadata()
            && metadata.is_file()
            && let Ok(n) = usize::try_from(metadata.len())
            && n >= 32 * 1024 * 1024
            && let Ok(snapshot) = snapshot::Snapshot::create(file, n)
        {
            return Ok(Arc::new(Self::File(snapshot)));
        }
        std::fs::read(path).map(|v| Arc::new(Self::Heap(v)))
    }

    fn visit<T>(&self, range: Range<usize>, read: impl FnOnce(&[u8]) -> T) -> T {
        // A short-lived mapping drops its resident pages with the window.
        // Keep many tiny streams in the main parser view to avoid syscall
        // overhead. A failed window allocation simply uses the same bytes.
        #[cfg(feature = "paged-input")]
        if range.len() >= 64 * 1024
            && let Self::File(snapshot) = self
            && let Ok(small) = snapshot.window(range.clone())
        {
            return read(&small);
        }
        read(&self[range])
    }
}

impl Deref for Backing {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Heap(data) => data,
            #[cfg(feature = "paged-input")]
            Self::File(snapshot) => &snapshot.view,
        }
    }
}

#[derive(Clone)]
pub struct StreamBytes {
    data: Arc<Backing>,
    range: Range<usize>,
}

impl StreamBytes {
    pub(super) fn slice(data: &Arc<Backing>, start: usize, end: usize) -> Self {
        assert!(start <= end && end <= data.len());
        Self {
            data: Arc::clone(data),
            range: start..end,
        }
    }

    pub(crate) fn visit<T>(&self, read: impl FnOnce(&[u8]) -> T) -> T {
        self.data.visit(self.range.clone(), read)
    }

    /// Visit just a band of an uncompressed image. The exposed bytes stay
    /// within the stream, even when the stream itself is a snapshot slice.
    pub(crate) fn visit_range<T>(&self, range: Range<usize>, read: impl FnOnce(&[u8]) -> T) -> T {
        assert!(range.start <= range.end && range.end <= self.range.len());
        let start = self.range.start;
        self.data
            .visit(start + range.start..start + range.end, read)
    }

    fn windows(n: usize) -> impl Iterator<Item = Range<usize>> {
        const WINDOW: usize = 2 * 1024 * 1024;
        (0..n)
            .step_by(WINDOW)
            .map(move |start| start..start.saturating_add(WINDOW).min(n))
    }

    pub(super) fn append_prefix(&self, out: &mut Vec<u8>, n: usize) {
        for range in Self::windows(n) {
            self.visit_range(range, |bytes| out.extend_from_slice(bytes));
        }
    }

    pub(super) fn write_to(&self, out: &mut dyn Write) -> io::Result<()> {
        for range in Self::windows(self.range.len()) {
            self.visit_range(range, |bytes| out.write_all(bytes))?;
        }
        Ok(())
    }
}

impl From<Vec<u8>> for StreamBytes {
    fn from(data: Vec<u8>) -> Self {
        Self {
            range: 0..data.len(),
            data: Arc::new(Backing::Heap(data)),
        }
    }
}

impl From<&[u8]> for StreamBytes {
    fn from(bytes: &[u8]) -> Self {
        bytes.to_vec().into()
    }
}

impl Deref for StreamBytes {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        &self.data[self.range.clone()]
    }
}

impl AsRef<[u8]> for StreamBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq for StreamBytes {
    fn eq(&self, other: &Self) -> bool {
        if self.range.len() != other.range.len() {
            return false;
        }
        if Arc::ptr_eq(&self.data, &other.data) && self.range == other.range {
            return true;
        }
        // Equal full-page scans can occupy different stream objects in
        // the input. Compare *all* bytes but map only two windows at once.
        Self::windows(self.range.len())
            .all(|range| self.visit_range(range.clone(), |a| other.visit_range(range, |b| a == b)))
    }
}

impl fmt::Debug for StreamBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamBytes")
            .field("len", &self.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::{Dictionary, Document, Stream, edit};

    #[cfg(feature = "paged-input")]
    #[test]
    fn snapshot_survives_source_changes_and_unaligned_writes() -> io::Result<()> {
        let mut input = tempfile::NamedTempFile::new()?;
        let bytes: Vec<_> = (0..4 * 1024 * 1024 + 571)
            .map(|i| (i % 251) as u8)
            .collect();
        input.write_all(&bytes)?;
        let mut file = input.reopen()?;
        std::io::Seek::rewind(&mut file)?;
        let owner = Arc::new(Backing::File(snapshot::Snapshot::create(
            file,
            bytes.len(),
        )?));
        let stream = StreamBytes::slice(&owner, 37, bytes.len() - 1);
        input.as_file().set_len(0)?;
        drop(input);
        drop(owner);
        let expected = &bytes[37..bytes.len() - 1];
        let mut out = vec![];
        stream.write_to(&mut out)?;
        assert_eq!(out, expected);
        assert_eq!(stream.as_ref(), expected);
        stream.visit(|payload| assert_eq!(payload, expected));
        assert_eq!(stream, StreamBytes::from(out.clone()));
        for i in [0, 2 * 1024 * 1024, out.len() - 1] {
            let mut changed = out.clone();
            changed[i] ^= 1;
            assert_ne!(stream, StreamBytes::from(changed));
        }
        let mut prefix = vec![1, 2, 3];
        stream.append_prefix(&mut prefix, expected.len() - 31);
        assert_eq!(&prefix[3..], &expected[..expected.len() - 31]);
        Ok(())
    }

    #[test]
    fn large_compact_stream_lengths_survive_round_trip() {
        let mut src = Document::new();
        let mut streams = Vec::new();
        for (n, b) in [(5 * 1024 * 1024, 42), (3 * 1024 * 1024, 64), (352, 21)] {
            let page = edit::new_page(&mut src, 100., 90.).unwrap();
            let id = src.add_object(Stream::new(Dictionary::new(), vec![b; n]));
            src.get_dictionary_mut(page).unwrap().set("Contents", id);
            streams.push((id, n, b));
        }
        let mut out = Vec::new();
        src.save_compact_to(&mut out).unwrap();
        assert!(out.len() < 12000);
        let returned = Document::load_mem(&out).unwrap();
        for (id, n, b) in streams {
            let stream = returned.get_object(id).unwrap().as_stream().unwrap();
            assert_eq!(stream.decompressed_content().unwrap(), vec![b; n]);
            if n > 2 * 1024 * 1024 {
                // Loading resolves indirect lengths to a direct integer.
                let declared = stream.dict.get(b"Length").unwrap().as_i64().unwrap();
                assert_eq!(declared, stream.content.len() as i64);
            }
        }
    }

    #[test]
    fn file_parser_and_grafter_share_images_but_not_unrelated_bytes() {
        let mut src = Document::new();
        let page = edit::new_page(&mut src, 100., 120.).unwrap();
        let payload = vec![b'X'; 64 * 1024];
        let stream = src.add_object(Stream::new(Dictionary::new(), payload.clone()));
        src.get_dictionary_mut(page)
            .unwrap()
            .set("Contents", stream);
        let owner = Arc::new(Backing::Heap(src.save_to_bytes().unwrap()));
        let doc = Document::parse_file(&owner, b"", Some(&owner)).unwrap();
        let parsed = doc.get_object(stream).unwrap().as_stream().unwrap();
        assert!(Arc::ptr_eq(&owner, &parsed.content.data));
        assert_eq!(parsed.content.as_ref(), payload);
        let mut dst = Document::new();
        let page = edit::Grafter::new(&doc)
            .import_page(&doc, page, &mut dst)
            .unwrap();
        let id = dst
            .get_dictionary(page)
            .unwrap()
            .get(b"Contents")
            .unwrap()
            .as_reference()
            .unwrap();
        let copy = &dst.get_object(id).unwrap().as_stream().unwrap().content;
        assert!(Arc::ptr_eq(&owner, &copy.data));
        drop(owner);
        drop(doc);
        assert_eq!(copy.as_ref(), payload);
        assert_eq!(copy, &StreamBytes::from(payload));
    }
}
