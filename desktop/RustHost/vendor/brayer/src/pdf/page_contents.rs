//! Append decoded streams once. Repeated /Contents entries refer to bytes
//! already in the output buffer instead of keeping a second copy per stream.
use super::{Document, Object, ObjectId, PdfError, Stream, filter};
use std::collections::HashMap;
use std::ops::Range;

impl Document {
    /// Add a newline after each stream, even the final one, to preserve the
    /// content offsets used by erase. Broken entries are skipped as before.
    pub fn get_page_content(&self, page_id: ObjectId) -> Vec<u8> {
        self.page_content_capped(page_id, filter::MAX_DECODED_BYTES)
    }

    fn page_content_capped(&self, page_id: ObjectId, limit: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let Ok((_, contents)) = self
            .get_dictionary(page_id)
            .and_then(|d| d.get(b"Contents"))
            .and_then(|v| self.dereference(v))
        else {
            return out;
        };
        match contents {
            Object::Stream(stream) => {
                let _ = append(&mut out, stream, limit);
            }
            Object::Array(items) => {
                let mut offsets = HashMap::<u32, Range<usize>>::new();
                for item in items {
                    if out.len() >= limit {
                        break;
                    }
                    let Ok((id, Object::Stream(stream))) = self.dereference(item) else {
                        continue;
                    };
                    if let Some((num, _)) = id
                        && let Some(range) = offsets.get(&num)
                    {
                        let n = range.len().min(limit - out.len());
                        out.extend_from_within(range.start..range.start + n);
                        continue;
                    }
                    let start = out.len();
                    if append(&mut out, stream, limit).is_ok()
                        && let Some((num, _)) = id
                    {
                        offsets.insert(num, start..out.len());
                    }
                }
            }
            _ => {}
        }
        out
    }
}

fn append(out: &mut Vec<u8>, stream: &Stream, limit: usize) -> Result<(), PdfError> {
    let room = limit - out.len();
    if !stream.dict.get(b"Filter").is_ok_and(|v| !v.is_null()) {
        // Don't copy an entire unfiltered stream just to take a prefix.
        let n = stream.content.len().min(room);
        out.reserve(n.saturating_add(1).min(room));
        stream.content.append_prefix(out, n);
    } else {
        let mut decoded = stream.decompressed_content()?;
        decoded.truncate(room);
        if out.is_empty() {
            // The common case is a single compressed content stream.
            *out = decoded;
            if out.len() < limit && out.len() == out.capacity() {
                out.reserve_exact(1);
            }
        } else {
            out.extend_from_slice(&decoded);
        }
    }
    if out.len() < limit {
        out.push(b'\n');
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::{Dictionary, edit};

    #[test]
    fn content_ranges_preserve_offsets_and_partial_last_stream() -> Result<(), PdfError> {
        let mut doc = Document::new();
        let page = edit::new_page(&mut doc, 20., 10.)?;
        let mut dict = Dictionary::new();
        dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
        let a = doc.add_object(Stream::new(dict, filter::encode_flate(b"q 1 0 0")?));
        let b = doc.add_object(Stream::new(Dictionary::new(), b"1 0 0 cm".as_slice()));
        let c = Object::Stream(Stream::new(Dictionary::new(), Vec::new()));
        doc.get_dictionary_mut(page)?.set("Contents", a);
        assert_eq!(doc.get_page_content(page), b"q 1 0 0\n");
        doc.get_dictionary_mut(page)?.set(
            "Contents",
            Object::Array(vec![
                a.into(),
                b.into(),
                Object::Null,
                c,
                b.into(),
                a.into(),
            ]),
        );
        let expected = b"q 1 0 0\n1 0 0 cm\n\n1 0 0 cm\nq 1 0 0\n";
        for n in 0..=expected.len() + 2 {
            assert_eq!(
                doc.page_content_capped(page, n),
                expected[..n.min(expected.len())]
            );
        }
        Ok(())
    }
}
