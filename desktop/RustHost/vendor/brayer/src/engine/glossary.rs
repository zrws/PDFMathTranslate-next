//! [INPUT]: depends on `csv`, `encoding_rs`, `aho_corasick`, `std::{collections::HashSet, fs, io, path::Path}`,
//!          and `crate::engine::errors::BridgeError`
//! [OUTPUT]: shared streaming CSV input, row validation, locale-aware glossary matching and ordered export
//! [POS]: user CSV and auto-extracted term glossary matcher inside `engine/`,
//!        mirroring `engine-bridge/pdf2zh_bridge/glossary.py`
//! [PROTOCOL]: Update this header on change, then check ../../README.md

mod encoding;
mod index;
mod rows;
pub use encoding::csv_input;
pub use rows::{CsvRow, CsvRows};

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;

use aho_corasick::{AhoCorasick, AhoCorasickKind};

use crate::engine::errors::BridgeError;

// ============================================================================
// Types
// ============================================================================

/// One source-to-target terminology rule, optionally scoped to one target language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryEntry {
    pub source: String,
    pub target: String,
    pub target_language: Option<String>,
}

impl GlossaryEntry {
    pub fn new(
        source: impl Into<String>,
        target: impl Into<String>,
        target_language: Option<String>,
    ) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            target_language,
        }
    }
}

/// Deduplicated glossary of source terms matched case-insensitively anywhere in a text.
#[derive(Clone)]
pub struct Glossary {
    pub name: String,
    /// The active list, automatic CSV export, and in-flight translation
    /// snapshots all refer to the same immutable rows and matcher.
    pub entries: Arc<Vec<GlossaryEntry>>,
    // Only for matching large user CSV files. The public row-preserving
    // constructor and the extracted-term export always use entries.
    compact: Option<Arc<index::Index>>,
    // A shared NFA keeps overlapping and nested terms without one regex
    // allocation (and one full scan of the paragraph) per entry.
    matcher: Option<AhoCorasick>,
}

impl fmt::Debug for Glossary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Glossary(name={:?}, num_entries={})",
            self.name,
            self.compact.as_ref().map_or(self.entries.len(), |index| index.len())
        )
    }
}

// ============================================================================
// Implementation
// ============================================================================

impl Glossary {
    /// Builds a deduplicated glossary, discarding blank sources and duplicate normalized keys.
    pub fn new(name: impl Into<String>, entries: impl IntoIterator<Item = GlossaryEntry>) -> Self {
        let mut seen = HashSet::new();
        let mut kept = Vec::new();
        for entry in entries {
            let key = Self::normalize_source(&entry.source);
            if !key.is_empty() && seen.insert(key) {
                kept.push(entry);
            }
        }
        drop(seen);
        // Contiguous NFA has substantially lower peak memory than a
        // fully materialized DFA on scientific vocabularies. Preserve all
        // terms even when a very large pattern set exceeds the NFA limit.
        let matcher = if kept.is_empty() {
            None
        } else {
            AhoCorasick::builder()
                .kind(Some(AhoCorasickKind::ContiguousNFA))
                .build(kept.iter().map(|e| Self::normalize_source(&e.source)))
                .ok()
        };
        Self {
            name: name.into(),
            entries: Arc::new(kept),
            compact: None,
            matcher,
        }
    }

    /// Lowercase with whitespace runs collapsed to a single space and trimmed.
    pub fn normalize_source(source: &str) -> String {
        let lowered = source.trim().to_lowercase();
        if !lowered.contains("  ") && !lowered.contains(|c: char| c != ' ' && c.is_whitespace()) {
            return lowered;
        }
        let mut collapsed = String::with_capacity(lowered.len());
        for word in lowered.split_whitespace() {
            if !collapsed.is_empty() {
                collapsed.push(' ');
            }
            collapsed.push_str(word);
        }
        collapsed
    }

    /// Prepare an immutable matching snapshot. For large user CSVs the
    /// public entries vector is empty. Use from_csv to inspect individual
    /// rows, or to_csv for ordered export of either representation.
    pub fn for_matching(path: &Path, target_lang: &str) -> Result<Self, BridgeError> {
        const THRESHOLD: u64 = 1024 * 1024;
        let file = fs::File::open(path)?;
        if file.metadata()?.len() < THRESHOLD {
            return Self::from_file(file, path, target_lang, true);
        }
        let index = parse_csv(file, |reader| index::Index::load(reader, target_lang))?;
        Ok(Self {
            name: path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_owned(),
            entries: Arc::default(),
            compact: Some(Arc::new(index)),
            matcher: None,
        })
    }

    pub(super) fn contains_key(&self, normalized: &str) -> bool {
        if let Some(index) = &self.compact {
            return index.contains(normalized);
        }
        if let Some(matcher) = &self.matcher {
            return matcher.find_overlapping_iter(normalized.as_bytes())
                .any(|hit| hit.start() == 0 && hit.end() == normalized.len());
        }
        self.entries.iter().any(|entry| Self::normalize_source(&entry.source) == normalized)
    }

    /// Loads glossary rows from a CSV file (`source,target[,tgt_lng]`) filtered for `target_lang`.
    ///
    /// Recognize UTF-16 with a BOM, otherwise try UTF-8, GB18030 and Latin-1.
    pub fn from_csv(path: &Path, target_lang: &str) -> Result<Self, BridgeError> {
        Self::from_file(fs::File::open(path)?, path, target_lang, super::translator::is_desktop())
    }

    fn from_file(
        file: fs::File,
        path: &Path,
        target_lang: &str,
        allow_headerless: bool,
    ) -> Result<Self, BridgeError> {
        let mut entries = parse_csv(file, |reader| {
            let mut entries = Vec::new();
            let ok = read_terms(reader, target_lang, allow_headerless, |source, target, lang| {
                entries.push(GlossaryEntry::new(
                    source,
                    target,
                    (!lang.is_empty()).then(|| lang.to_owned()),
                ));
                Ok(())
            })?;
            Ok(ok.then_some(entries))
        })?;
        // BabelDOC keeps the first exact-language or untagged definition.
        // Accept aliases only for terms that would otherwise be missing.
        // Preserve the CSV order of the winning rows, including for export.
        let fallback = |entry: &GlossaryEntry| {
            language_alias(entry.target_language.as_deref().unwrap_or(""), target_lang)
        };
        if entries.iter().any(fallback) {
            let preferred: HashSet<_> = entries
                .iter()
                .filter(|entry| !fallback(entry))
                .map(|entry| Self::normalize_source(&entry.source))
                .collect();
            entries.retain(|entry| {
                !fallback(entry) || !preferred.contains(&Self::normalize_source(&entry.source))
            });
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        Ok(Self::new(name, entries))
    }

    /// Returns `(source, target)` for every entry matching `text`, ordered by match end offset
    /// then insertion index. Each entry is matched independently, so nested terms also match.
    pub fn get_active_entries_for_text(&self, text: &str) -> Vec<(String, String)> {
        if let Some(index) = &self.compact {
            return index.active(text);
        }
        if self.entries.is_empty() || text.is_empty() {
            return Vec::new();
        }
        let collapsed = Self::normalize_source(text);
        let mut found = Vec::new();
        if let Some(matcher) = &self.matcher {
            // Keep a compact per-scan bitset. In large shared glossaries a
            // separate byte per term and per concurrent request adds up.
            let mut matched = vec![0_u64; self.entries.len().div_ceil(64)];
            for hit in matcher.find_overlapping_iter(collapsed.as_bytes()) {
                let index = hit.pattern().as_usize();
                let mask = 1_u64 << (index % 64);
                let bucket = &mut matched[index / 64];
                if *bucket & mask == 0 {
                    *bucket |= mask;
                    found.push((hit.end(), index));
                    if found.len() == self.entries.len() {
                        break;
                    }
                }
            }
        } else {
            for (index, entry) in self.entries.iter().enumerate() {
                let key = Self::normalize_source(&entry.source);
                if let Some(offset) = collapsed.find(&key) {
                    found.push((offset + key.len(), index));
                }
            }
        }
        found.sort_unstable();
        found
            .into_iter()
            .map(|(_, index)| {
                (
                    self.entries[index].source.clone(),
                    self.entries[index].target.clone(),
                )
            })
            .collect()
    }

    /// Serializes entries back to UTF-8 CSV (`source,target,tgt_lng`).
    pub fn to_csv(&self) -> String {
        if let Some(index) = &self.compact {
            return index.to_csv();
        }
        Self::rows_csv(self.entries.iter())
    }

    pub(crate) fn rows_csv<'a>(entries: impl IntoIterator<Item = &'a GlossaryEntry>) -> String {
        let mut writer = csv::Writer::from_writer(Vec::new());
        let _ = writer.write_record(["source", "target", "tgt_lng"]);
        for entry in entries {
            let _ = writer.write_record([
                entry.source.as_str(),
                entry.target.as_str(),
                entry.target_language.as_deref().unwrap_or(""),
            ]);
        }
        let bytes = writer.into_inner().unwrap_or_default();
        String::from_utf8(bytes).unwrap_or_default()
    }
}

// Called after filtering out unrelated languages. Empty tags are universal,
// and letter case or '-' vs '_' never makes an exact tag an alias.
fn language_alias(language: &str, target: &str) -> bool {
    let fold = |b: u8| if b == b'_' { b'-' } else { b.to_ascii_lowercase() };
    !language.is_empty() && !language.bytes().map(fold).eq(target.trim().bytes().map(fold))
}

fn normalize_lang(code: &str) -> String {
    match code.trim().to_lowercase().replace('-', "_").as_str() {
        "zh" | "zh_hans" | "zh_cn" | "zh_hans_cn" => "zh_cn".into(),
        "zh_hant" | "zh_tw" | "zh_hant_tw" => "zh_tw".into(),
        "zh_hant_hk" => "zh_hk".into(),
        other => other.to_owned(),
    }
}

// Reuse one CSV record for both index strategies. Return false only for
// an unmarked non-UTF-8 file, allowing parse_csv to try legacy encodings.
fn read_terms(
    input: impl Read,
    target: &str,
    allow_headerless: bool,
    mut entry: impl FnMut(&str, &str, &str) -> Result<(), BridgeError>,
) -> Result<bool, BridgeError> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(input);
    let mut columns = CsvRows::new(allow_headerless);
    let mut record = csv::StringRecord::new();
    let wanted = normalize_lang(target);
    loop {
        match reader.read_record(&mut record) {
            Ok(false) => break,
            Ok(true) => {}
            Err(err) if matches!(err.kind(), csv::ErrorKind::Utf8 { .. }) => return Ok(false),
            Err(err) => return Err(BridgeError::Value(format!("invalid CSV row: {err}"))),
        }
        let Some(CsvRow::Term { source, target, language, .. }) = columns.read(&record)? else {
            continue;
        };
        if language.is_empty() || normalize_lang(language) == wanted {
            entry(source, target, language)?;
        }
    }
    columns.check_header()?;
    Ok(true)
}

// Both matchers read UTF-8 and BOM-marked UTF-16 incrementally. A CSV
// UTF-8 error (and only that error) requests the older GB18030/Latin-1
// fallback on the same open file. A bad UTF-16 sequence is an I/O error.
fn parse_csv<T>(
    mut file: fs::File,
    parse: impl Fn(&mut dyn Read) -> Result<Option<T>, BridgeError>,
) -> Result<T, BridgeError> {
    if let Some(data) = parse(&mut csv_input(&mut file)?)? {
        return Ok(data);
    }
    file.rewind()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = decode_csv_bytes(&bytes);
    parse(&mut text.as_bytes())?
        .ok_or_else(|| BridgeError::Value("invalid glossary encoding".into()))
}

/// Decodes raw CSV bytes using Python's fallback order: UTF-8-SIG -> GB18030 -> Latin-1.
fn decode_csv_bytes(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(utf8.strip_prefix('\u{feff}').unwrap_or(utf8));
    }
    if let Some(gb) =
        encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)
    {
        return gb;
    }
    // Exact ISO-8859-1 / Latin-1 mapping (matches Python's `latin-1`, preserving 0x80..=0x9F).
    Cow::Owned(bytes.iter().map(|&b| char::from(b)).collect())
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_csv(name: &str, bytes: &[u8]) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "pdf2zh-glossary-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn compact_index_preserves_unicode_nested_hits_and_first_definition() {
        let csv = concat!(
            "\u{feff}source,target,tgt_lng\n",
            "Machine Learning,one,zh\nmachine   learning,duplicate,zh-Hans\n",
            "LEARNING,two,zh-CN\nearn,three,\n法,method,\n",
            "法式,style,\n式,pattern,\nπ,wrong,en\nπ,pi,\n",
            "a,1,\naa,2,\naaa,3,\naaaa,4,\naaaaa,5,\n",
            "\"apple, pear\",\"two, fruits\",\n\"two\nwords\",quoted,\n",
            "İstanbul,city,\nМодель,model,\n,empty,\n"
        );
        let path = temp_csv("terms.csv", csv.as_bytes());
        let small = Glossary::from_csv(&path, "zh-CN").unwrap();
        let index = index::Index::load(csv.as_bytes(), "zh-CN").unwrap().unwrap();
        assert_eq!(small.to_csv(), index.to_csv());
        assert_eq!(small.entries.len(), index.len());
        for query in [
            "Machine\n LearnING. MACHINE LEARNING", "ππ法式 的 法", "learn earn",
            "aaa", "aaaaa", "aaaaaaabaaaaaa", "aaacaaa", "apple, pear",
            "İstanbul МОДЕЛЬ", "two\twords", "word", "", "   ",
        ] {
            assert_eq!(index.active(query), small.get_active_entries_for_text(query), "{query:?}");
            let normalized = Glossary::normalize_source(query);
            assert_eq!(index.contains(&normalized), small.contains_key(&normalized));
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn script_region_glossary_aliases_respect_the_region_and_exact_tag() {
        let csv = concat!(
            "source,target,tgt_lng\n",
            "water,mainland,zh-CN\n",
            "water,taiwan,zh-TW\n",
            "water,hongkong,zh-HK\n",
            "water,exact,zh_Hant_HK\n"
        );
        let path = temp_csv("terms.csv", csv.as_bytes());
        for (tag, expected) in [
            ("zh-Hans-CN", "mainland"),
            ("zh-Hant-TW", "taiwan"),
            ("zh-Hant-HK", "exact"),
            ("zh-HK", "hongkong"),
        ] {
            let small = Glossary::from_csv(&path, tag).unwrap();
            let index = index::Index::load(csv.as_bytes(), tag).unwrap().unwrap();
            assert_eq!(small.to_csv(), index.to_csv());
            assert_eq!(small.get_active_entries_for_text("water")[0].1, expected);
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn aliases_only_fill_missing_terms_in_both_matchers() {
        let csv = concat!(
            "\u{feff}source,target,tgt_lng\n",
            "SALT,alias,zh\n",
            "water,universal,\n",
            "salt,exact,ZH_cn\n",
            "water,later,zh-CN\n",
            "acid,first,zh-Hans\n",
            "acid,duplicate,zh\n",
            "base,regional,zh-CN\n",
            "base,later,\n",
            "oxygen,ignored,zh-TW\n",
            "carbon,alias,zh\n",
            "Carbon,untagged,\n"
        );
        let path = temp_csv("terms.csv", csv.as_bytes());
        let small = Glossary::from_csv(&path, "zh-CN").unwrap();
        let index = index::Index::load(csv.as_bytes(), "zh-CN").unwrap().unwrap();
        assert_eq!(small.to_csv(), index.to_csv());
        let query = "salt water acid base oxygen carbon";
        let found = small.get_active_entries_for_text(query);
        assert_eq!(index.active(query), found);
        let winners: Vec<_> = found.iter().map(|(_, tgt)| tgt.as_str()).collect();
        assert_eq!(winners, ["exact", "universal", "first", "regional", "untagged"]);

        // Public callers may pass an unqualified target directly.
        let generic = Glossary::from_csv(&path, "zh").unwrap();
        let index = index::Index::load(csv.as_bytes(), "zh").unwrap().unwrap();
        assert_eq!(generic.to_csv(), index.to_csv());
        assert_eq!(generic.get_active_entries_for_text("acid")[0].1, "duplicate");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn utf16_bom_with_aliases_and_quoted_fields_in_both_matchers() {
        let csv = concat!(
            "source,target,tgt_lng\r\n",
            "\"Salt, test\",\"盐📖\n第二行\",ZH_cn\r\n",
            "acid,fallback,zh\r\nacid,酸,zh-CN\r\nacid,France,fr\r\n"
        );
        for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
            let mut data: Vec<_> = std::iter::once(0xfeff)
                .chain(csv.encode_utf16())
                .flat_map(bytes)
                .collect();
            let path = temp_csv("terms.csv", &data);
            let small = Glossary::for_matching(&path, "zh-CN").unwrap();
            assert!(small.compact.is_none());
            let query = "acid and Salt, test";
            let hits = small.get_active_entries_for_text(query);
            assert_eq!(hits, [
                ("acid".into(), "酸".into()),
                ("Salt, test".into(), "盐📖\n第二行".into()),
            ]);
            let padding = format!("ignored,{},fr\r\n", "字".repeat(4096));
            let line: Vec<_> = padding.encode_utf16().flat_map(bytes).collect();
            while data.len() < 1024 * 1024 {
                data.extend_from_slice(&line);
            }
            fs::write(&path, &data).unwrap();
            let large = Glossary::for_matching(&path, "zh-CN").unwrap();
            assert!(large.compact.is_some());
            assert_eq!(large.to_csv(), small.to_csv());
            assert_eq!(large.get_active_entries_for_text(query), hits);
            assert_eq!(fs::read(&path).unwrap(), data);
            data.pop();
            fs::write(&path, data).unwrap();
            assert!(Glossary::for_matching(&path, "zh-CN").is_err());
            assert!(Glossary::from_csv(&path, "zh-CN").is_err());
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn matching_accepts_unlabelled_rows_without_a_desktop_job() {
        for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
            let text = "# note\n\n\"A, B\",第一行\nterm,translation\nsrc,tgt\n#tag,符号\n";
            let mut data: Vec<_> = std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(bytes)
                .collect();
            let path = temp_csv("legacy.csv", &data);
            let glossary = Glossary::for_matching(&path, "zh-CN").unwrap();
            let query = "A, B term src #tag";
            let hits = glossary.get_active_entries_for_text(query);
            assert_eq!(hits, [
                ("A, B".into(), "第一行".into()),
                ("term".into(), "translation".into()),
                ("src".into(), "tgt".into()),
                ("#tag".into(), "符号".into()),
            ]);
            let pad: Vec<_> = format!("unused,{}\n", "字".repeat(4096))
                .encode_utf16()
                .flat_map(bytes)
                .collect();
            while data.len() < 1024 * 1024 {
                data.extend_from_slice(&pad);
            }
            fs::write(&path, data).unwrap();
            let large = Glossary::for_matching(&path, "zh-CN").unwrap();
            assert!(large.compact.is_some());
            assert_eq!(large.get_active_entries_for_text(query), hits);
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn user_csv_format_and_language_checks_match_for_both_index_sizes() {
        for first in ["source,dst", "src,target", "a,b,tgt_lng", "source,target,source",
                      "a,b\nmalformed", "a,\0b", "a,b\nc,\0d"] {
            let path = temp_csv("bad.csv", format!("{first}\n").as_bytes());
            assert!(Glossary::for_matching(&path, "zh-CN").is_err(), "{first:?}");
            fs::OpenOptions::new().write(true).open(&path).unwrap()
                .set_len(1024 * 1024).unwrap();
            assert!(Glossary::for_matching(&path, "zh-CN").is_err(), "{first:?}");
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
        let rows = b"term,alias,zh\nterm,exact,zh_CN\nterm,wrong,fr\n";
        let path = temp_csv("terms.csv", rows);
        let small = Glossary::for_matching(&path, "zh-CN").unwrap();
        let index = index::Index::load(&rows[..], "zh-CN").unwrap().unwrap();
        assert_eq!(small.to_csv(), index.to_csv());
        assert_eq!(small.get_active_entries_for_text("term")[0].1, "exact");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn matching_large_files_uses_a_shared_snapshot_and_old_encodings() {
        let mut csv = b"source,target,tgt_lng\ncaf\xe9,drink,\n".to_vec();
        for n in 0..52000 {
            csv.extend_from_slice(format!("known-{n:05},exam-{n:05},\n").as_bytes());
        }
        assert!(csv.len() >= 1024 * 1024);
        let path = temp_csv("terms.csv", &csv);
        let terms = Glossary::for_matching(&path, "zh-CN").unwrap();
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        let copy = terms.clone();
        assert!(Arc::ptr_eq(copy.compact.as_ref().unwrap(), terms.compact.as_ref().unwrap()));
        assert!(terms.contains_key("café"));
        assert!(!terms.contains_key("known-5199"));
        assert_eq!(
            copy.get_active_entries_for_text("known-51999 and café"),
            [("known-51999".into(), "exam-51999".into()), ("café".into(), "drink".into())]
        );
    }

    #[test]
    fn normalize_source_and_deduplication() {
        assert_eq!(
            Glossary::normalize_source("  Large\t\nLanguage   Model "),
            "large language model"
        );
        let g = Glossary::new(
            "terms",
            [
                GlossaryEntry::new("Language Model", "语言模型", None),
                GlossaryEntry::new("  language   model ", "重复项", None),
                GlossaryEntry::new("   ", "blank", None),
                GlossaryEntry::new("model", "模型", None),
            ],
        );
        assert_eq!(g.entries.len(), 2);
        assert_eq!(g.entries[0].target, "语言模型");
        assert_eq!(g.entries[1].target, "模型");

        // Nested term ("model") and longer term ("Language Model") both match; both end at the
        // same offset so insertion order breaks ties.
        let active = g.get_active_entries_for_text("A large\nlanguage model works.");
        assert_eq!(
            active,
            vec![
                ("Language Model".to_string(), "语言模型".to_string()),
                ("model".to_string(), "模型".to_string()),
            ]
        );
    }

    #[test]
    fn unicode_whitespace_overlaps_and_literal_metacharacters_match_once() {
        let mut glossary = Glossary::new(
            "test",
            [
                GlossaryEntry::new("Σχήμα", "图", None),
                GlossaryEntry::new("MÉTHODE", "方法", None),
                GlossaryEntry::new("A+B", "相加", None),
                GlossaryEntry::new("语言  模型", "language model", None),
                GlossaryEntry::new("模型", "model", None),
                GlossaryEntry::new("模式", "pattern", None),
                GlossaryEntry::new("ABA", "first", None),
                GlossaryEntry::new("BAB", "second", None),
            ],
        );
        let sentence = "σχήμα, méthode A+B AAB 语言\n模型 模型 ABABABA";
        let found = glossary.get_active_entries_for_text(sentence);
        let targets: Vec<_> = found.iter().map(|item| item.1.as_str()).collect();
        assert_eq!(
            targets,
            [
                "图",
                "方法",
                "相加",
                "language model",
                "model",
                "first",
                "second"
            ]
        );
        glossary.matcher = None;
        assert_eq!(found, glossary.get_active_entries_for_text(sentence));
    }

    #[test]
    fn repeated_hits_near_a_bitset_boundary_and_unicode_spaces() {
        let glossary = Glossary::new(
            "many",
            (0..129).map(|i| {
                GlossaryEntry::new(format!("Science term {i:03}"), format!("T{i:03}"), None)
            }),
        );
        let hits = glossary.get_active_entries_for_text(
            "SCIENCE term 064 Science term 063 Science term 064 Science\u{2003}term 128",
        );
        assert_eq!(
            hits.iter()
                .map(|(_, target)| target.as_str())
                .collect::<Vec<_>>(),
            ["T064", "T063", "T128"],
        );
        assert_eq!(
            Glossary::normalize_source("  A  B  \n C\u{2003}D\t E "),
            "a b c d e"
        );
    }

    #[test]
    fn from_csv_utf8_bom_and_language_filter() {
        let csv_data = "\u{feff}source,target,tgt_lng\nTransformer,变换器,zh-CN\nAttention,注意力,\nToken,词元,ja\n";
        let path = temp_csv("ml.csv", csv_data.as_bytes());

        let g = Glossary::from_csv(&path, "zh_cn").unwrap();
        assert_eq!(g.name, "ml");
        assert_eq!(g.entries.len(), 2);
        assert_eq!(g.entries[0].source, "Transformer");
        assert_eq!(g.entries[0].target, "变换器");
        assert_eq!(g.entries[0].target_language.as_deref(), Some("zh-CN"));
        assert_eq!(g.entries[1].source, "Attention");
        assert_eq!(g.entries[1].target_language, None);

        // Round-trip through to_csv().
        let rt_path = temp_csv("rt.csv", g.to_csv().as_bytes());
        let g2 = Glossary::from_csv(&rt_path, "zh-CN").unwrap();
        assert_eq!(g2.entries, g.entries);

        let _ = fs::remove_dir_all(path.parent().unwrap());
        let _ = fs::remove_dir_all(rt_path.parent().unwrap());
    }

    #[test]
    fn from_csv_decodes_gb18030_and_windows_1252() {
        let gb_src = "source,target\nNeural Network,神经网络\n";
        let (gb_bytes, _, had_errors) = encoding_rs::GB18030.encode(gb_src);
        assert!(!had_errors);
        let gb_path = temp_csv("gb.csv", &gb_bytes);
        let g_gb = Glossary::from_csv(&gb_path, "zh-CN").unwrap();
        assert_eq!(g_gb.entries.len(), 1);
        assert_eq!(g_gb.entries[0].target, "神经网络");
        let _ = fs::remove_dir_all(gb_path.parent().unwrap());

        // Single byte 0xe9 ('é' in Windows-1252 / Latin-1) is invalid UTF-8 and invalid GB18030.
        let win_bytes = b"source,target\ncaf\xe9,coffee\n";
        let win_path = temp_csv("win.csv", win_bytes);
        let g_win = Glossary::from_csv(&win_path, "zh-CN").unwrap();
        assert_eq!(g_win.entries.len(), 1);
        assert_eq!(g_win.entries[0].source, "café");
        let _ = fs::remove_dir_all(win_path.parent().unwrap());
    }

    #[test]
    fn from_csv_rejects_missing_required_columns() {
        let path = temp_csv("bad.csv", b"term,translation\nfoo,bar\n");
        let err = Glossary::from_csv(&path, "zh-CN").unwrap_err();
        assert!(err.to_string().contains("'source' and 'target'"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
