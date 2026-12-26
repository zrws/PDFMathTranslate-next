//! A dedicated dense CID space for shaped glyphs. OpenType substitution
//! can turn several Unicode characters into one glyph, and the same glyph
//! can be used for different source clusters. A GID alone is not sufficient
//! to recover the original text in those cases.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use super::*;

/// Read just the cmap when trying fallback candidates. The large CJK and
/// pan-Unicode font files are only loaded after a coverage match.
pub(crate) struct Coverage(Vec<u8>);

impl Coverage {
    pub(crate) fn load(path: &Path) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let mut header = [0; 12];
        file.read_exact(&mut header).ok()?;
        let count = u16::from_be_bytes([header[4], header[5]]);
        for _ in 0..count.min(1024) {
            let mut record = [0; 16];
            file.read_exact(&mut record).ok()?;
            if &record[..4] != b"cmap" {
                continue;
            }
            let offset = u32::from_be_bytes(record[8..12].try_into().ok()?);
            let length = u32::from_be_bytes(record[12..16].try_into().ok()?);
            if length > 1024 * 1024 {
                return None;
            }
            file.seek(SeekFrom::Start(u64::from(offset))).ok()?;
            let mut data = vec![0; length as usize];
            file.read_exact(&mut data).ok()?;
            cmap::Table::parse(&data)?;
            return Some(Self(data));
        }
        None
    }

    pub(crate) fn covers(&self, chars: impl Iterator<Item = char>) -> bool {
        let Some(table) = cmap::Table::parse(&self.0) else {
            return false;
        };
        let mut chars = chars;
        chars.all(|ch| cmap_glyph_index(table, ch).is_some_and(|gid| gid != 0))
    }
}

/// Dense CIDs start at 1. Zero is reserved by the PDF renderer for .notdef.
#[derive(Default)]
pub(super) struct ShapedCids {
    by_key: HashMap<(u16, Arc<str>, i32), u16>,
    records: Vec<(u16, Arc<str>, i32)>,
}

impl ShapedCids {
    fn encode(&mut self, gid: u16, cluster: &str, width: i32) -> Result<u16, PdfError> {
        let key = (gid, Arc::<str>::from(cluster), width);
        if let Some(&cid) = self.by_key.get(&key) {
            return Ok(cid);
        }
        let cid = u16::try_from(self.records.len() + 1)
            .map_err(|_| font_err("too many distinct glyph clusters in PDF font"))?;
        self.records.push(key.clone());
        self.by_key.insert(key, cid);
        Ok(cid)
    }

    pub(super) fn cid_map(&self, remapper: &GlyphRemapper) -> Result<Vec<u8>, PdfError> {
        let mut bytes = Vec::with_capacity((self.records.len() + 1) * 2);
        bytes.extend_from_slice(&[0, 0]);
        for (gid, _, _) in &self.records {
            let subset = remapper
                .get(*gid)
                .filter(|n| *n != 0)
                .ok_or_else(|| font_err("glyph missing from PDF subset"))?;
            bytes.extend_from_slice(&subset.to_be_bytes());
        }
        Ok(bytes)
    }

    pub(super) fn widths(&self) -> Vec<Object> {
        let widths = self
            .records
            .iter()
            .map(|(_, _, w)| Object::Integer(i64::from(*w)))
            .collect();
        vec![Object::Integer(1), Object::Array(widths)]
    }

    pub(super) fn to_unicode(&self) -> Vec<u8> {
        use std::fmt::Write;
        let entries: Vec<_> = self
            .records
            .iter()
            .enumerate()
            .map(|(i, (_, text, _))| {
                let mut line = format!("<{:04X}> <", i + 1);
                for word in text.encode_utf16() {
                    write!(line, "{word:04X}").unwrap();
                }
                line.push('>');
                line
            })
            .collect();
        cmap_entries(&entries)
    }
}

impl FontRegistry {
    /// Find an existing resource for the face, or create a private fallback
    /// resource. The ordinary GID-based path and the dense CID path must
    /// never share a resource even for the same font file.
    pub(crate) fn use_extra_face(
        &mut self,
        doc: &mut Document,
        page_id: ObjectId,
        face: &Arc<FontFace>,
        shaped: bool,
    ) -> Result<String, PdfError> {
        let name = self
            .fonts
            .iter()
            .find_map(|(name, font)| {
                (Arc::ptr_eq(&font.face, face) && font.shaped.is_some() == shaped)
                    .then(|| name.clone())
            })
            .unwrap_or_else(|| {
                let mut index = self.fonts.len();
                loop {
                    let name = format!("zfb{index}");
                    if !self.fonts.contains_key(&name) {
                        break name;
                    }
                    index += 1;
                }
            });
        self.use_on_page(doc, page_id, &name, Arc::clone(face))?;
        if shaped {
            self.fonts
                .get_mut(&name)
                .unwrap()
                .shaped
                .get_or_insert_with(Default::default);
        }
        Ok(name)
    }

    /// Widths are the advances after OpenType kerning and positioning, in
    /// PDF 1/1000-em units. This keeps extraction boxes in step with the ink.
    pub(crate) fn encode_shaped_glyph(
        &mut self,
        name: &str,
        gid: u16,
        text: &str,
        advance: i32,
    ) -> Result<u16, PdfError> {
        let font = self
            .fonts
            .get_mut(name)
            .ok_or_else(|| font_err("unregistered shaped font"))?;
        if gid == 0 || gid >= font.face.num_glyphs() {
            return Err(font_err("invalid glyph in shaped text"));
        }
        let shaped = font
            .shaped
            .as_mut()
            .ok_or_else(|| font_err("expected a dense CID font"))?;
        self.dirty = true;
        font.used_gids.insert(gid);
        shaped.encode(gid, text, advance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaped_cids_distinguish_unicode_clusters_and_widths_for_the_same_gid() {
        let mut table = ShapedCids::default();
        let mut remapper = GlyphRemapper::new();
        let gid = remapper.remap(27);
        assert_eq!(table.encode(27, "fi", 600).unwrap(), 1);
        assert_eq!(table.encode(27, "fi", 600).unwrap(), 1);
        assert_eq!(table.encode(27, "ﬁ", 600).unwrap(), 2);
        assert_eq!(table.encode(27, "fi", 612).unwrap(), 3);
        assert_eq!(table.encode(27, "𝑎", 600).unwrap(), 4);
        let bytes = table.cid_map(&remapper).unwrap();
        assert_eq!(&bytes[..2], [0, 0]);
        assert!(bytes[2..].chunks_exact(2).all(|b| b == gid.to_be_bytes()));
        let unicode = String::from_utf8(table.to_unicode()).unwrap();
        assert!(unicode.contains("<0001> <00660069>"));
        assert!(unicode.contains("<0002> <FB01>"));
        assert!(unicode.contains("<0004> <D835DC4E>"));
    }
}
