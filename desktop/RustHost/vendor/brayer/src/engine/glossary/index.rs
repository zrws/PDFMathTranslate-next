//! Large manual CSVs use one UTF-8 buffer, plus sorted offsets. Building
//! a trie for hundreds of thousands of phrases can cost several times the
//! entire document. Only matched rows allocate individual result strings.
use super::{BridgeError, Glossary, columns, language_alias, normalize_lang};
use std::collections::HashSet;
use std::io::Read;

#[derive(Clone, Copy)]
struct Row {
    start: u32,
    source_end: u32,
    target_end: u32,
    lang_end: u32,
    end: u32,
}

impl Row {
    fn source(self, data: &str) -> &str {
        &data[self.start as usize..self.source_end as usize]
    }

    fn target(self, data: &str) -> &str {
        &data[self.source_end as usize..self.target_end as usize]
    }

    fn language(self, data: &str) -> &str {
        &data[self.target_end as usize..self.lang_end as usize]
    }

    fn key(self, data: &str) -> &str {
        if self.lang_end == self.end {
            self.source(data)
        } else {
            &data[self.lang_end as usize..self.end as usize]
        }
    }
}

pub(super) struct Index {
    data: String,
    rows: Vec<Row>,
    // A 2 KiB first-byte index avoids a binary search for every single
    // character of unrelated prose, including Chinese and mixed scripts.
    start: [usize; 257],
}

impl Index {
    /// None requests the legacy encoding fallback. Other parse and IO
    /// errors are real failures. Reuse the CSV reader's UTF-8 row buffer.
    pub fn load(reader: impl Read, target: &str) -> Result<Option<Self>, BridgeError> {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(reader);
        let mut data = String::new();
        let mut rows = Vec::new();
        let mut record = csv::StringRecord::new();
        let mut indices = None;
        let wanted = normalize_lang(target);
        loop {
            match reader.read_record(&mut record) {
                Ok(false) => break,
                Ok(true) => {}
                Err(err) if matches!(err.kind(), csv::ErrorKind::Utf8 { .. }) => return Ok(None),
                Err(err) => return Err(BridgeError::Value(format!("invalid CSV row: {err}"))),
            }
            let (source, translation, lang) = match indices {
                Some(value) => value,
                None => {
                    let (s, t, l, skip) = columns(&record)?;
                    indices = Some((s, t, l));
                    if skip != 0 {
                        continue;
                    }
                    (s, t, l)
                }
            };
            let language = lang.and_then(|i| record.get(i)).unwrap_or("").trim();
            if !language.is_empty() && normalize_lang(language) != wanted {
                continue;
            }
            let source = record.get(source).unwrap_or("");
            let key = Glossary::normalize_source(source);
            if key.is_empty() {
                continue;
            }
            let start = data.len() as u32;
            data.push_str(source);
            let source_end = data.len() as u32;
            data.push_str(record.get(translation).unwrap_or(""));
            let target_end = data.len() as u32;
            data.push_str(language);
            let lang_end = data.len() as u32;
            if key != source {
                data.push_str(&key);
            }
            // No offset can wrap if the end of this append fits in u32.
            let end = u32::try_from(data.len())
                .map_err(|_| BridgeError::Value("glossary index exceeds 4 GiB".into()))?;
            rows.push(Row {
                start,
                source_end,
                target_end,
                lang_end,
                end,
            });
        }
        if indices.is_none() {
            return Err(BridgeError::Value("CSV has no rows".into()));
        }
        rows.sort_unstable_by(|a, b| {
            a.key(&data)
                .cmp(b.key(&data))
                .then_with(|| {
                    language_alias(a.language(&data), target)
                        .cmp(&language_alias(b.language(&data), target))
                })
                .then_with(|| a.start.cmp(&b.start))
        });
        // For equal language priority retain the first definition.
        rows.dedup_by(|a, b| a.key(&data) == b.key(&data));
        let mut start = [0; 257];
        for row in &rows {
            start[usize::from(row.key(&data).as_bytes()[0]) + 1] += 1;
        }
        for i in 1..start.len() {
            start[i] += start[i - 1];
        }
        Ok(Some(Self { data, rows, start }))
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.rows
            .binary_search_by(|r| r.key(&self.data).cmp(key))
            .is_ok()
    }

    pub fn active(&self, text: &str) -> Vec<(String, String)> {
        let normalized = Glossary::normalize_source(text);
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for (offset, _) in normalized.char_indices() {
            let suffix = &normalized.as_bytes()[offset..];
            let bucket = usize::from(suffix[0]);
            let mut rows = &self.rows[self.start[bucket]..self.start[bucket + 1]];
            let mut depth = 1;
            while let Some(first) = rows.first() {
                // The slice shares a common prefix. An exact match sorts
                // first and must be removed before reading the next byte.
                let key = first.key(&self.data);
                if key.len() == depth || rows.len() == 1 {
                    if (key.len() == depth || suffix.starts_with(key.as_bytes()))
                        && seen.insert(first.start)
                    {
                        found.push((offset + key.len(), *first));
                    }
                    rows = &rows[1..];
                    if rows.is_empty() {
                        break;
                    }
                }
                let Some(&byte) = suffix.get(depth) else {
                    break;
                };
                let at = |r: &Row| r.key(&self.data).as_bytes()[depth];
                let begin = rows.partition_point(|row| at(row) < byte);
                rows = &rows[begin..];
                let end = rows.partition_point(|row| at(row) == byte);
                rows = &rows[..end];
                depth += 1;
            }
        }
        found.sort_unstable_by_key(|(end, row)| (*end, row.start));
        found
            .into_iter()
            .map(|(_, row)| {
                (
                    row.source(&self.data).to_owned(),
                    row.target(&self.data).to_owned(),
                )
            })
            .collect()
    }

    pub fn to_csv(&self) -> String {
        let mut ordered: Vec<_> = self.rows.iter().collect();
        ordered.sort_unstable_by_key(|row| row.start);
        let mut out = csv::Writer::from_writer(Vec::new());
        out.write_record(["source", "target", "tgt_lng"]).unwrap();
        for row in ordered {
            out.write_record([
                row.source(&self.data),
                row.target(&self.data),
                row.language(&self.data),
            ])
            .unwrap();
        }
        String::from_utf8(out.into_inner().unwrap()).unwrap()
    }
}
