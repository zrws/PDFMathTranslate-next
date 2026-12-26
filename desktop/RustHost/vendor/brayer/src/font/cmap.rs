//! Type 0 font character codes (one to four bytes) → CID → Unicode.
//! ToUnicode uses the original code. Widths, vertical metrics and the glyph
//! program use the CID. Preserve the original bytes when rewriting TJ arrays.
//! See build/rust-cmaps.py and LICENSE-ADOBE-CMAP for the embedded data.
use flate2::read::ZlibDecoder;
use regex::bytes::Regex;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::{Arc, LazyLock, Mutex};

const ARCHIVE: &[u8] = include_bytes!("../../resources/adobe-cmaps.bin");

fn entry(name: &str) -> Option<Vec<u8>> {
    let mut src = ARCHIVE;
    while !src.is_empty() {
        let n = src.iter().position(|&b| b == 0)?;
        let len = u32::from_le_bytes(src.get(n + 1..n + 5)?.try_into().ok()?) as usize;
        let data = src.get(n + 5..n + 5 + len)?;
        if &src[..n] == name.as_bytes() {
            let mut buf = Vec::new();
            ZlibDecoder::new(data).read_to_end(&mut buf).ok()?;
            return Some(buf);
        }
        src = &src[n + 5 + len..];
    }
    None
}

// Cache only the most recently used maps. A library document may outlive many
// page renderers. Repeated visits to the same font share one immutable table.
struct Cache<T>(Mutex<VecDeque<(String, Arc<T>)>>);
impl<T> Cache<T> {
    const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    fn fetch(&self, name: &str, build: impl FnOnce() -> Option<T>) -> Option<Arc<T>> {
        {
            let mut items = self.0.lock().ok()?;
            if let Some(i) = items.iter().position(|(key, _)| key == name) {
                let pair = items.remove(i)?;
                let answer = pair.1.clone();
                items.push_front(pair);
                return Some(answer);
            }
        }
        // A vertical map can recursively request a horizontal base.
        let item = Arc::new(build()?);
        let mut items = self.0.lock().ok()?;
        if let Some((_, found)) = items.iter().find(|(key, _)| key == name) {
            return Some(found.clone());
        }
        items.push_front((name.to_owned(), item.clone()));
        items.truncate(4);
        Some(item)
    }
}

pub(super) struct Unicode {
    single: Vec<u32>,
    multiple: HashMap<u32, Vec<u32>>,
}

impl Unicode {
    pub fn for_collection(collection: &str) -> Option<Arc<Self>> {
        static CACHE: Cache<Unicode> = Cache::new();
        if !matches!(collection, "GB1" | "CNS1" | "Japan1" | "Korea1" | "KR") {
            return None;
        }
        CACHE.fetch(collection, || {
            let bytes = entry(&format!("Adobe-{collection}-UCS2"))?;
            let mut single = Vec::new();
            let mut multiple = HashMap::new();
            for (cid, text) in std::str::from_utf8(&bytes).ok()?.split('\0').enumerate() {
                let mut scalars = text.chars();
                let first = scalars.next().map_or(0, u32::from);
                if scalars.next().is_some() {
                    multiple.insert(cid as u32, text.chars().map(u32::from).collect());
                }
                single.push(first);
            }
            Some(Self { single, multiple })
        })
    }

    pub fn get(&self, cid: u32) -> Option<Vec<u32>> {
        let cp = *self.single.get(cid as usize)?;
        if cp == 0 {
            return None;
        }
        Some(self.multiple.get(&cid).cloned().unwrap_or_else(|| vec![cp]))
    }
}

#[derive(Default, serde::Deserialize)]
pub(super) struct Encoding {
    pub collection: String,
    pub vertical: bool,
    base: String,
    // Number of bytes, low and high values of each code space.
    spaces: Vec<[u32; 3]>,
    // Sorted disjoint intervals (low, high, first CID), by code length.
    ranges: [Vec<[u32; 3]>; 4],
    #[serde(skip)]
    parent: Option<Arc<Encoding>>,
}

impl Encoding {
    pub fn named(name: &str) -> Option<Arc<Self>> {
        static CACHE: Cache<Encoding> = Cache::new();
        CACHE.fetch(name, || {
            if matches!(name, "Identity-H" | "Identity-V") {
                let mut identity = Self {
                    vertical: name.ends_with("-V"),
                    spaces: vec![[2, 0, 65535]],
                    ..Self::default()
                };
                identity.ranges[1].push([0, 65535, 0]);
                return Some(identity);
            }
            let map: Self = serde_json::from_slice(&entry(name)?).ok()?;
            map.complete()
        })
    }

    fn complete(mut self) -> Option<Self> {
        if !self.base.is_empty() {
            let parent = Self::named(&self.base)?;
            if self.spaces.is_empty() {
                self.spaces.clone_from(&parent.spaces);
            }
            if self.collection.is_empty() {
                self.collection.clone_from(&parent.collection);
            }
            self.parent = Some(parent);
        }
        self.spaces.sort_unstable();
        for table in &mut self.ranges {
            table.sort_unstable();
            if table.windows(2).any(|w| w[0][1] >= w[1][0]) {
                return None;
            }
        }
        (!self.spaces.is_empty()).then_some(self)
    }

    // Embedded CMaps are data. Never interpret PostScript. Restrict inherited
    // maps to named entries in the local archive and keep CID ranges compact.
    pub fn embedded(bytes: &[u8], inherited: Option<&str>, vertical: bool) -> Option<Arc<Self>> {
        static WORDS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?-u)%[^\r\n]*|<[0-9a-fA-F\s]{1,32}>|/[A-Za-z0-9._-]+|[A-Za-z0-9]+")
                .unwrap()
        });
        let mut map = Self {
            base: inherited.unwrap_or_default().to_owned(),
            vertical,
            ..Self::default()
        };
        let mut tokens = WORDS
            .find_iter(bytes)
            .map(|m| m.as_bytes())
            .filter(|w| !w.starts_with(b"%"));
        let mut previous = &b""[..];
        while let Some(word) = tokens.next() {
            match word {
                b"usecmap" if previous.starts_with(b"/") => {
                    map.base = std::str::from_utf8(&previous[1..]).ok()?.to_owned();
                }
                b"begincodespacerange" | b"begincidrange" | b"begincidchar" => {
                    let count: usize = std::str::from_utf8(previous).ok()?.parse().ok()?;
                    for _ in 0..count {
                        let (width, lo) = hex(tokens.next()?)?;
                        let hi = if word == b"begincidchar" {
                            lo
                        } else {
                            let (n, value) = hex(tokens.next()?)?;
                            if width != n || value < lo {
                                return None;
                            }
                            value
                        };
                        if word == b"begincodespacerange" {
                            if map.spaces.len() >= 256 {
                                return None;
                            }
                            map.spaces.push([width as u32, lo, hi]);
                        } else {
                            let cid: u32 =
                                std::str::from_utf8(tokens.next()?).ok()?.parse().ok()?;
                            if cid.checked_add(hi - lo)? > 65535
                                || map.ranges[width - 1].len() >= 65536
                            {
                                return None;
                            }
                            map.ranges[width - 1].push([lo, hi, cid]);
                        }
                    }
                }
                _ => {}
            }
            previous = word;
        }
        if map.base.is_empty() && map.ranges.iter().all(Vec::is_empty) {
            return None;
        }
        Some(Arc::new(map.complete()?))
    }

    fn width(&self, bytes: &[u8]) -> usize {
        for &[n, lo, hi] in &self.spaces {
            let n = n as usize;
            if bytes.len() < n {
                continue;
            }
            // Compare each byte separately. GBK2K, for instance, uses the
            // second byte to distinguish two-byte from four-byte codes.
            let low = lo.to_be_bytes();
            let high = hi.to_be_bytes();
            if (0..n).all(|i| low[4 - n + i] <= bytes[i] && bytes[i] <= high[4 - n + i]) {
                return n;
            }
        }
        // Consume at least one byte, even when the final code is truncated.
        1
    }

    fn cid(&self, width: usize, code: u32) -> Option<u32> {
        let group = &self.ranges[width - 1];
        let i = group.partition_point(|r| r[0] <= code);
        if i > 0 {
            let [lo, hi, first] = group[i - 1];
            if code <= hi {
                return Some(first + (code - lo));
            }
        }
        self.parent.as_ref()?.cid(width, code)
    }
}

fn hex(word: &[u8]) -> Option<(usize, u32)> {
    let mut value = 0;
    let mut digits = 0;
    for &byte in word.strip_prefix(b"<")?.strip_suffix(b">")? {
        if !byte.is_ascii_whitespace() {
            value = value << 4 | (byte as char).to_digit(16)?;
            digits += 1;
        }
    }
    if !(1..=8).contains(&digits) {
        return None;
    }
    if digits % 2 != 0 {
        value <<= 4;
    }
    Some(((digits + 1) / 2, value))
}

pub(super) fn decode<'a>(
    mut data: &'a [u8],
    length: usize,
    map: Option<&'a Encoding>,
) -> impl Iterator<Item = (&'a [u8], u32, u32)> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let n = map.map_or(length, |m| m.width(data)).clamp(1, data.len());
        let (bytes, tail) = data.split_at(n);
        data = tail;
        let raw = bytes.iter().fold(0u32, |v, &b| v << 8 | u32::from(b));
        let cid = map.map_or(raw, |m| m.cid(n, raw).unwrap_or(0));
        Some((bytes, raw, cid))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str, data: &[u8]) -> String {
        let map = Encoding::named(name).unwrap();
        let uni = Unicode::for_collection(&map.collection).unwrap();
        decode(data, 2, Some(&map))
            .flat_map(|(_, _, cid)| uni.get(cid).unwrap())
            .map(|cp| char::from_u32(cp).unwrap())
            .collect()
    }

    #[test]
    fn variable_length_gbk_big5_shift_jis_euc_kr() {
        assert_eq!(text("GBK-EUC-H", b"A\xd6\xd0\xce\xc4B"), "A中文B");
        assert_eq!(text("B5pc-H", b"A\xa4\xa4\xa4\xe5B"), "A中文B");
        assert_eq!(text("90ms-RKSJ-H", b"A\x93\xfa\x96\x7bB"), "A日本B");
        assert_eq!(text("KSC-EUC-H", b"A\xc7\xd1\xb1\xdbB"), "A한글B");
        assert_eq!(text("UniGB-UTF8-H", "A汉字".as_bytes()), "A汉字");
        assert_eq!(text("UniGB-UTF16-H", b"\x00A\x4e\x2d"), "A中");
    }

    #[test]
    fn gb18030_surrogates_inheritance_and_truncated_codes() {
        let map = Encoding::named("GBK2K-V").unwrap();
        assert!(map.vertical);
        let split: Vec<_> = decode(b"\x81\x30\x84\x36A\xd6\xd0\xfe", 2, Some(&map)).collect();
        assert_eq!(split.len(), 4);
        assert_eq!(split[0].2, 22354);
        assert_eq!(split[1].1, 65);
        assert_eq!(split[2].1, 0xd6d0);
        assert_eq!(split[3].2, 0);
        let map = Encoding::named("UniGB-UTF16-H").unwrap();
        assert_eq!(decode(b"\xd8\x40\xdc\x00\x00A", 2, Some(&map)).count(), 2);
        assert!(
            Encoding::named("ETenms-B5-V")
                .unwrap()
                .cid(2, 0xa4a4)
                .is_some()
        );
    }

    #[test]
    fn embedded_mixed_width_cidchar_cidrange_and_named_override() {
        let map = Encoding::embedded(
            b"% ignore 1 begincidrange A\n2 begincodespacerange <00><7f> <8100><81ff> endcodespacerange \
             1 begincidrange <8100><8130> 100 endcidrange \
             1 begincidchar <41> 50 endcidchar",
            None, false).unwrap();
        let rows: Vec<_> = decode(b"A\x81\x17B", 2, Some(&map)).collect();
        assert_eq!(
            rows,
            [
                (&b"A"[..], 65, 50),
                (&b"\x81\x17"[..], 0x8117, 123),
                (&b"B"[..], 66, 0)
            ]
        );
        let map = Encoding::embedded(
            b"/Identity-H usecmap 1 begincidchar <0010> 43 endcidchar",
            None,
            false,
        )
        .unwrap();
        assert_eq!(map.cid(2, 16), Some(43));
        assert_eq!(map.cid(2, 17), Some(17));
        assert!(
            Encoding::embedded(
                b"1 begincidrange <00> <ffffffff> 0 endcidrange",
                None,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn all_desktop_maps_load_and_use_known_collections() {
        let mut data = ARCHIVE;
        let mut count = 0;
        while !data.is_empty() {
            let n = data.iter().position(|&b| b == 0).unwrap();
            let name = std::str::from_utf8(&data[..n]).unwrap();
            if !name.ends_with("-UCS2") {
                let map = Encoding::named(name).unwrap_or_else(|| panic!("bad encoding {name}"));
                assert!(Unicode::for_collection(&map.collection).is_some());
                count += 1;
            }
            let len = u32::from_le_bytes(data[n + 1..n + 5].try_into().unwrap()) as usize;
            data = &data[n + 5 + len..];
        }
        assert_eq!(count, 144);
    }
}
