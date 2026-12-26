//! Internal reference labels (sections, appendices, equations, citations and
//! footnotes) are document data. Carry their original glyphs through the
//! same protected placement path as formulas. Only report a new location
//! if every glyph of the label was actually stamped together. Annotation
//! actions and destinations are handled exclusively by the output writer.
use super::*;
use crate::pdf::{Dictionary, Object};
use std::sync::LazyLock;

#[derive(Default)]
pub(super) struct References {
    owners: HashMap<GlyphKey, usize>,
    labels: Vec<Label>,
    page: Rect,
}

struct Label {
    annotation: usize,
    source: Rect,
    glyphs: usize,
    placed: usize,
    destination: Option<Rect>,
    split: bool,
}

fn field<'a>(doc: &'a Document, dict: &'a Dictionary, name: &[u8]) -> Option<&'a Object> {
    Some(doc.dereference(dict.get(name).ok()?).ok()?.1)
}

fn internal(doc: &Document, obj: &Object, crop: Rect) -> Option<Rect> {
    let dict = doc.dereference(obj).ok()?.1.as_dict().ok()?;
    if field(doc, dict, b"Subtype")?.as_name().ok()? != b"Link" {
        return None;
    }
    if let Some(action) = field(doc, dict, b"A") {
        if field(doc, action.as_dict().ok()?, b"S")?.as_name().ok()? != b"GoTo" {
            return None;
        }
    } else {
        field(doc, dict, b"Dest")?;
    }
    let [a, b, c, d] = field(doc, dict, b"Rect")?.as_array().ok()? else {
        return None;
    };
    let num = |v| doc.dereference(v).ok()?.1.as_float().ok();
    let (x0, y0, x1, y1) = (num(a)?, num(b)?, num(c)?, num(d)?);
    let rect = [
        x0.min(x1) - crop[0],
        crop[3] - y0.max(y1),
        x0.max(x1) - crop[0],
        crop[3] - y0.min(y1),
    ];
    (is_valid_finite_rect(rect) && rect[3] - rect[1] <= 72.).then_some(rect)
}

impl References {
    pub(super) fn read(
        doc: &Document,
        page_id: ObjectId,
        order: &[GlyphKey],
        glyphs: &HashMap<GlyphKey, GlyphInfo>,
    ) -> Self {
        let Some(Object::Array(annots)) = doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|page| field(doc, page, b"Annots"))
        else {
            return Self::default();
        };
        let (crop, rotation) = interp::page_box(doc, page_id);
        // The output stage skips heuristic realignment on very dense
        // pages. Avoid collecting more labels than it can actually use.
        if rotation != 0 || annots.len() > 512 {
            return Self::default();
        }
        let mut boxes: Vec<_> = annots
            .iter()
            .enumerate()
            .filter_map(|(i, obj)| Some((i, internal(doc, obj, crop)?, Vec::new())))
            .collect();
        if boxes.is_empty() {
            return Self::default();
        }
        boxes.sort_unstable_by(|a, b| a.1[1].total_cmp(&b.1[1]));
        // Search only the vertical band containing a glyph. Bound both
        // comparisons and retained data on dense or malformed pages.
        let mut remaining = 1_048_576usize;
        for key in order {
            let [a, b, c, d] = glyphs[key].bbox;
            let (x, y) = ((a + c) * 0.5, (b + d) * 0.5);
            let from = boxes.partition_point(|(_, r, _)| r[1] < y - 72.);
            for (_, r, keys) in &mut boxes[from..] {
                if r[1] > y {
                    break;
                }
                if remaining == 0 {
                    return Self::default();
                }
                remaining -= 1;
                if keys.len() <= 32 && y <= r[3] && x >= r[0] && x <= r[2] {
                    keys.push(*key);
                }
            }
        }

        static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"^[\[(]?(?:[A-Z]|(?:[A-Za-z]\.)?[0-9]{1,7}(?:[.-][0-9]{1,7}){0,5}[a-z]?)[\])]?$",
            )
            .unwrap()
        });
        let mut result = Self {
            page: [0., 0., crop[2] - crop[0], crop[3] - crop[1]],
            ..Self::default()
        };
        for (annotation, source, keys) in boxes {
            if keys.is_empty() || keys.len() > 32 {
                continue;
            }
            let label: String = keys.iter().map(|k| k.2).collect();
            if !IDENTIFIER.is_match(&label) {
                continue;
            }
            if keys.iter().any(|k| result.owners.contains_key(k)) {
                // Ambiguous overlapping annotation rectangles have no
                // unique glyph ownership. Leave their geometry alone.
                for key in keys {
                    if let Some(&i) = result.owners.get(&key) {
                        result.labels[i].split = true;
                    }
                }
                continue;
            }
            let index = result.labels.len();
            result.labels.push(Label {
                annotation,
                source,
                glyphs: keys.len(),
                placed: 0,
                destination: None,
                split: false,
            });
            for key in keys {
                result.owners.insert(key, index);
            }
        }
        result.owners.retain(|_, i| !result.labels[*i].split);
        result
    }

    pub(super) fn protect(&self, paragraph: &mut TextParagraph) {
        if self.owners.is_empty() {
            return;
        }
        for line in &mut paragraph.lines {
            if !line
                .body
                .iter()
                .any(|s| !s.formula && s.at.iter().any(|k| self.owners.contains_key(k)))
            {
                continue;
            }
            for span in std::mem::take(&mut line.body) {
                if span.formula
                    || span.keep
                    || span.at.len() != span.text.chars().count()
                    || span.chars.len() != span.at.len()
                    || span.ink.len() != span.at.len()
                    || !span.at.iter().any(|key| self.owners.contains_key(key))
                {
                    line.body.push(span);
                    continue;
                }
                let mut flags: Vec<_> = span
                    .at
                    .iter()
                    .zip(span.text.chars())
                    .map(|(key, c)| !c.is_whitespace() && self.owners.contains_key(key))
                    .collect();
                // Keep the punctuation in an already-protected citation
                // such as [1, 2] or (2.7) even when only its digits are linked.
                let mut byte = 0;
                let mut offset = 0;
                for m in identifier_re().find_iter(&span.text) {
                    offset += span.text[byte..m.start()].chars().count();
                    let end = offset + m.as_str().chars().count();
                    if m.as_str().starts_with(['[', '('])
                        && end <= flags.len()
                        && flags[offset..end].iter().any(|b| *b)
                    {
                        flags[offset..end].fill(true);
                    }
                    byte = m.end();
                    offset = end;
                }
                let mut offset = 0;
                let mut chars = span.text.chars();
                for group in flags.chunk_by(|a, b| a == b) {
                    let text = chars.by_ref().take(group.len()).collect();
                    let end = offset + group.len();
                    line.body
                        .push(span.piece_with_text(offset, end, group[0], text));
                    offset = end;
                }
            }
        }
    }

    // Same top-down, centered, proportional transform as Grafter::stamp_page.
    pub(super) fn stamped(&mut self, region: &Region, stamp: Rect) {
        if self.owners.is_empty() {
            return;
        }
        let clip = rect_intersect(self.page, region.rect);
        if !is_valid_finite_rect(clip) {
            return;
        }
        let scale = ((stamp[2] - stamp[0]) / (clip[2] - clip[0]))
            .min((stamp[3] - stamp[1]) / (clip[3] - clip[1]));
        let x = (stamp[0] + stamp[2] - scale * (clip[0] + clip[2])) * 0.5;
        let y = (stamp[1] + stamp[3] - scale * (clip[1] + clip[3])) * 0.5;
        for key in &region.at {
            let Some(&i) = self.owners.get(key) else {
                continue;
            };
            let label = &mut self.labels[i];
            let [a, b, c, d] = label.source;
            let dst = rect_intersect(
                self.page,
                [x + scale * a, y + scale * b, x + scale * c, y + scale * d],
            );
            label.placed += 1;
            if !is_valid_finite_rect(dst) || label.destination.is_some_and(|rect| rect != dst) {
                label.split = true;
            }
            label.destination = Some(dst);
        }
    }

    pub(super) fn finish(self) -> Vec<(usize, Rect)> {
        self.labels
            .into_iter()
            .filter_map(|label| {
                (!label.split && label.placed == label.glyphs)
                    .then_some((label.annotation, label.destination?))
            })
            .collect()
    }
}
