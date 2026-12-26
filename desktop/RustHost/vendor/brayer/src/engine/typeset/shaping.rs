//! Per-line fallback, Unicode bidi ordering and OpenType shaping. Ordinary
//! Latin/CJK lines keep their existing metrics and compact single Tj runs.
//! Layout advances stay in logical character order, while ink and formula
//! stamps are placed in visual order.
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use rustybuzz::{BufferFlags, Direction, Face, UnicodeBuffer};
use unicode_bidi::{BidiClass, ParagraphBidiInfo, bidi_class};
use unicode_normalization::char::canonical_combining_class;
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    canvas::PageCanvas,
    engine::errors::{BridgeError, EngineError},
    pdf::{Document, ObjectId},
    ttf::{Coverage, FontFace, FontRegistry, is_variation_selector},
};

use super::{load_font_face, marked};

type Faces = HashMap<char, Arc<FontFace>>;
type Boxes = HashMap<char, f32>;

fn missing(ch: char) -> BridgeError {
    BridgeError::Engine(EngineError::new(
        "MissingGlyph",
        format!("已安装的字体无法显示字符 U+{:04X}。", ch as u32),
    ))
}

pub(super) fn format_control(ch: char) -> bool {
    matches!(ch,'\u{061C}' | '\u{200C}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub(crate) fn has_rtl(text: &str) -> bool {
    text.chars()
        .any(|c| !c.is_ascii() && matches!(bidi_class(c), BidiClass::R | BidiClass::AL))
}

/// Paragraph alignment follows the first strong character, skipping
/// invisible style switches and neutral embedded formulas.
pub(crate) fn rtl(text: &str) -> bool {
    for ch in text
        .chars()
        .filter(|&c| !marked(c) && !super::is_sentinel(c))
    {
        match bidi_class(ch) {
            BidiClass::L => return false,
            BidiClass::R | BidiClass::AL => return true,
            _ => {}
        }
    }
    false
}

fn visible(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .filter(|&ch| !is_variation_selector(ch) && !format_control(ch))
}

fn supports(face: &FontFace, text: &str) -> bool {
    visible(text).all(|ch| face.has_glyph(ch) != 0)
}

fn common(script: Script) -> bool {
    matches!(script, Script::Common | Script::Inherited | Script::Unknown)
}

fn complex(ch: char) -> bool {
    if ch.is_ascii() {
        return false;
    }
    if format_control(ch)
        || canonical_combining_class(ch) != 0
        || matches!(ch as u32, 0x1100..=0x11ff | 0xa960..=0xa97f | 0xd7b0..=0xd7ff)
    {
        return true;
    }
    if matches!(bidi_class(ch), BidiClass::R | BidiClass::AL | BidiClass::AN) {
        return true;
    }
    !matches!(
        ch.script(),
        Script::Latin
            | Script::Han
            | Script::Hiragana
            | Script::Katakana
            | Script::Hangul
            | Script::Greek
            | Script::Cyrillic
            | Script::Bopomofo
            | Script::Common
            | Script::Inherited
            | Script::Unknown
    )
}

fn coverage(path: &Path) -> Option<Arc<Coverage>> {
    // These small coverage tables are the only permanently retained part
    // of a candidate font. Do not load entire font files to test a glyph.
    type Tables = HashMap<PathBuf, Option<Arc<Coverage>>>;
    static CACHE: OnceLock<Mutex<Tables>> = OnceLock::new();
    let mut tables = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = tables.get(path) {
        return cached.clone();
    }
    let table = Coverage::load(path).map(Arc::new);
    tables.insert(path.to_path_buf(), table.clone());
    table
}

fn symbol_path(directory: &Path, grapheme: &str) -> Option<PathBuf> {
    static BUNDLED: OnceLock<Option<PathBuf>> = OnceLock::new();
    let bundle = BUNDLED.get_or_init(|| {
        std::env::current_exe()
            .ok()?
            .parent()
            .map(|path| path.join("resources/symbols"))
    });
    for root in bundle.as_deref().into_iter().chain([directory]) {
        for file in ["NotoSansMath-Regular.ttf", "NotoSansSymbols2-Regular.ttf"] {
            let candidate = root.join(file);
            if coverage(&candidate).is_some_and(|table| table.covers(visible(grapheme))) {
                return Some(candidate);
            }
        }
    }
    None
}

fn fallback_path(face: &FontFace, grapheme: &str) -> Option<PathBuf> {
    let source = face.source()?;
    let directory = source.parent()?;
    let name = source.file_name()?.to_str()?;
    let family = if name.contains("Serif") {
        "Serif"
    } else {
        "Sans"
    };
    let weight = if name.contains("Bold") {
        "Bold"
    } else {
        "Regular"
    };
    let script = visible(grapheme)
        .map(|c| c.script())
        .find(|s| !common(*s))
        .unwrap_or_default();
    // These two small OFL fonts cover equations, arrows, checkboxes and
    // many letterlike symbols. They ship separately from the BabelDOC
    // cache, so offline bundles keep working without host fonts.
    let symbol = common(script)
        || visible(grapheme).any(|ch| {
            matches!(
                ch as u32, 0x2100..=0x2bff | 0x1d400..=0x1d7ff | 0x1f000..=0x1faff
            )
        });
    if symbol && let Some(path) = symbol_path(directory, grapheme) {
        return Some(path);
    }
    // Preserve the preferred style and use the appropriate regional form
    // wherever possible. Kurrent covers Arabic, Hebrew and Indic scripts.
    let order: &[&str] = match script {
        Script::Hangul => &["KR", "multi"],
        Script::Hiragana | Script::Katakana => &["JP", "multi"],
        Script::Han | Script::Bopomofo => &["CN", "TW", "HK", "JP", "KR", "multi"],
        Script::Latin | Script::Cyrillic | Script::Greek => &["latin", "multi", "CN"],
        _ => &["multi", "latin", "CN", "JP", "TW", "KR"],
    };
    for region in order {
        let file = match *region {
            "latin" => format!("Noto{family}-{weight}.ttf"),
            "multi" => format!("GoNotoKurrent-{weight}.ttf"),
            _ => format!("SourceHan{family}{region}-{weight}.ttf"),
        };
        if file == name {
            continue;
        }
        let candidate = directory.join(file);
        if coverage(&candidate).is_some_and(|table| table.covers(visible(grapheme))) {
            return Some(candidate);
        }
    }
    if !symbol && let Some(path) = symbol_path(directory, grapheme) {
        return Some(path);
    }
    // Additional script faces are already present in BabelDOC's asset
    // pack. Consult their coverage last, even for a missing bold glyph.
    for file in [
        "GoNotoKurrent-Regular.ttf",
        "NotoSans-Regular.ttf",
        "MaruBuri-Regular.ttf",
        "KleeOne-Regular.ttf",
        "LXGWWenKaiGB-Regular.1.520.ttf",
        "LXGWWenKaiTC-Regular.1.520.ttf",
    ] {
        if file == name {
            continue;
        }
        let candidate = directory.join(file);
        if coverage(&candidate).is_some_and(|table| table.covers(visible(grapheme))) {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn has_fallback(face: &FontFace, ch: char) -> bool {
    let mut buf = [0; 4];
    fallback_path(face, ch.encode_utf8(&mut buf)).is_some()
}

fn active<'a>(face: &'a FontFace, faces: Option<&'a Faces>, style: Option<char>) -> &'a FontFace {
    style
        .and_then(|s| faces?.get(&s))
        .map(Arc::as_ref)
        .unwrap_or(face)
}

fn needed(text: &str, face: &FontFace, boxes: Option<&Boxes>, faces: Option<&Faces>) -> bool {
    let mut current = face;
    for ch in text.chars() {
        if marked(ch) {
            current = active(face, faces, Some(ch));
        } else if boxes.is_some_and(|map| map.contains_key(&ch)) || is_variation_selector(ch) {
            continue;
        } else if complex(ch) || current.has_glyph(ch) == 0 {
            return true;
        }
    }
    false
}

struct Cell {
    byte: usize,
    source: usize,
    style: Option<char>,
    formula: Option<(char, f32)>,
}

/// A contiguous piece with a single style, font, script and bidi level.
struct Span {
    bytes: Range<usize>,
    style: Option<char>,
    fallback: Option<Arc<FontFace>>,
    script: Script,
    shape: bool,
    formula: Option<(char, f32)>,
}

fn same_font(left: &Option<Arc<FontFace>>, right: &Option<Arc<FontFace>>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn spans(
    logical: &str,
    range: Range<usize>,
    cells: &[Cell],
    base: &FontFace,
    faces: Option<&Faces>,
    rtl: bool,
) -> Result<Vec<Span>, BridgeError> {
    let mut spans: Vec<Span> = Vec::new();
    let mut i = cells.partition_point(|c| c.byte < range.start);
    for (at, grapheme) in logical[range.clone()].grapheme_indices(true) {
        let start = range.start + at;
        let end = start + grapheme.len();
        let cell = &cells[i];
        i += grapheme.chars().count();
        let primary = active(base, faces, cell.style);
        let script = grapheme
            .chars()
            .map(|c| c.script())
            .find(|s| !common(*s))
            .unwrap_or_default();
        let shape = rtl || grapheme.chars().any(complex);
        let fallback = if cell.formula.is_some() || supports(primary, grapheme) {
            None
        } else if let Some(previous) = spans.last()
            && previous.style == cell.style
            && previous.script == script
            && let Some(face) = &previous.fallback
            && supports(face, grapheme)
        {
            Some(Arc::clone(face))
        } else {
            let unavailable = || {
                missing(
                    visible(grapheme)
                        .find(|&c| primary.has_glyph(c) == 0)
                        .unwrap_or('\u{FFFD}'),
                )
            };
            let path = fallback_path(primary, grapheme).ok_or_else(unavailable)?;
            let extra = load_font_face(&path).map_err(|_| unavailable())?;
            if !supports(&extra, grapheme) {
                return Err(unavailable());
            }
            Some(extra)
        };
        if let Some(last) = spans.last_mut()
            && last.formula.is_none()
            && cell.formula.is_none()
            && last.style == cell.style
            && same_font(&last.fallback, &fallback)
            && (last.script == script
                || common(script)
                || common(last.script)
                || (!last.shape && !shape))
        {
            last.bytes.end = end;
            last.shape |= shape;
            if common(last.script) {
                last.script = script;
            }
        } else {
            spans.push(Span {
                bytes: start..end,
                style: cell.style,
                fallback,
                script,
                shape,
                formula: cell.formula,
            });
        }
    }
    if rtl {
        spans.reverse();
    }
    Ok(spans)
}

pub(crate) enum Part {
    Text(Run),
    Formula {
        x: f32,
        style: Option<char>,
        sentinel: char,
    },
}

pub(crate) struct Plan {
    pub(crate) advances: Vec<f32>,
    pub(crate) parts: Vec<Part>,
}

struct Glyph {
    id: u16,
    cluster: Range<usize>,
    x: f32,
    y: f32,
    advance: i32,
}

pub(crate) struct Run {
    pub(crate) style: Option<char>,
    pub(crate) x: f32,
    fallback: Option<Arc<FontFace>>,
    text: String,
    width: f32,
    rtl: bool,
    glyphs: Option<Vec<Glyph>>,
}

impl Run {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &self,
        canvas: &mut PageCanvas,
        registry: &mut FontRegistry,
        doc: &mut Document,
        page_id: ObjectId,
        origin: [f32; 2],
        primary: &Arc<FontFace>,
        name: &str,
        size: f32,
        rgb: [f32; 3],
    ) -> Result<(f32, f32), BridgeError> {
        let font = self.fallback.as_ref().unwrap_or(primary);
        let x = origin[0] + self.x;
        let baseline = [x, origin[1]];
        if let Some(glyphs) = &self.glyphs {
            if glyphs.is_empty() {
                return Ok((x, x));
            }
            let resource = registry.use_extra_face(doc, page_id, font, true)?;
            let mut positioned = Vec::with_capacity(glyphs.len());
            for glyph in glyphs {
                // Some script-specific substitutions emit more glyphs than
                // input scalars. Mark continuation glyphs as zero-width so
                // untagged extractors never synthesize a replacement box.
                let unicode = if glyph.cluster.is_empty() {
                    "\u{200B}"
                } else {
                    &self.text[glyph.cluster.clone()]
                };
                let cid =
                    registry.encode_shaped_glyph(&resource, glyph.id, unicode, glyph.advance)?;
                positioned.push((cid, glyph.x, glyph.y));
            }
            // Readers run bidi on the extracted text. With RTL ligatures
            // (e.g. Arabic lam-alef), one glyph maps to multiple scalars.
            // Supply their visual spelling before this last reversal, while
            // preserving the logical Unicode mapping of each CID.
            let visual;
            let actual_text = if !self.rtl {
                Some(self.text.as_str())
            } else if self.text.chars().count() != glyphs.len()
                || self
                    .text
                    .chars()
                    .any(|ch| canonical_combining_class(ch) != 0)
            {
                visual = self.text.chars().rev().collect::<String>();
                Some(visual.as_str())
            } else {
                None
            };
            canvas.draw_positioned_glyphs(
                baseline,
                &resource,
                &positioned,
                actual_text,
                size,
                rgb,
            )?;
        } else {
            let resource = if self.fallback.is_some() {
                registry.use_extra_face(doc, page_id, font, false)?
            } else {
                registry.use_on_page(doc, page_id, name, Arc::clone(primary))?;
                name.to_owned()
            };
            let bytes = registry.encode_text(&resource, &self.text)?;
            canvas.draw_text_hex(baseline, &resource, &bytes, size, rgb, 0)?;
        }
        let space = font.char_width(' ', size);
        let leading = self.text.len() - self.text.trim_start_matches(' ').len();
        let trailing = self.text.len() - self.text.trim_end_matches(' ').len();
        let (left, right) = if self.rtl {
            (trailing, leading)
        } else {
            (leading, trailing)
        };
        Ok((
            x + left as f32 * space,
            x + self.width - right as f32 * space,
        ))
    }
}

fn shape(
    text: &str,
    start: usize,
    cells: &[Cell],
    face: &FontFace,
    rtl: bool,
    size: f32,
    advances: &mut [f32],
) -> Result<(Vec<Glyph>, f32), BridgeError> {
    let hb = Face::from_slice(face.bytes(), 0)
        .ok_or_else(|| missing(text.chars().next().unwrap_or('\u{FFFD}')))?;
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.set_direction(if rtl {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    });
    buffer.set_flags(BufferFlags::REMOVE_DEFAULT_IGNORABLES);
    buffer.guess_segment_properties();
    let result = rustybuzz::shape(&hb, &[], buffer);
    let infos = result.glyph_infos();
    let positions = result.glyph_positions();
    let mut boundaries: Vec<usize> = infos.iter().map(|g| g.cluster as usize).collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    boundaries.push(text.len());
    let scale = size / face.units_per_em() as f32;
    let mut x = 0.0;
    let mut glyphs = Vec::with_capacity(infos.len());
    let mut i = 0;
    while i < infos.len() {
        let cluster = infos[i].cluster as usize;
        let next = boundaries
            .get(boundaries.partition_point(|&b| b <= cluster))
            .copied()
            .filter(|&end| text.get(cluster..end).is_some())
            .ok_or_else(|| missing('\u{FFFD}'))?;
        let mut j = i + 1;
        while j < infos.len() && infos[j].cluster == infos[i].cluster {
            j += 1;
        }
        let index = cells.partition_point(|c| c.byte < start + cluster);
        let source = cells[index].source;
        let mut offset = cluster;
        for k in i..j {
            let gid = infos[k].glyph_id;
            if gid == 0 || gid >= u32::from(face.num_glyphs()) {
                return Err(missing(
                    text[cluster..next].chars().next().unwrap_or('\u{FFFD}'),
                ));
            }
            let end = if k + 1 == j {
                next
            } else {
                offset + text[offset..next].chars().next().map_or(0, char::len_utf8)
            };
            let pos = &positions[k];
            glyphs.push(Glyph {
                id: gid as u16,
                cluster: offset..end,
                x: x + pos.x_offset as f32 * scale,
                y: pos.y_offset as f32 * scale,
                advance: (pos.x_advance as f32 * 1000.0 / face.units_per_em() as f32).round()
                    as i32,
            });
            let width = pos.x_advance as f32 * scale;
            advances[source] += width;
            x += width;
            offset = end;
        }
        i = j;
    }
    Ok((glyphs, x))
}

pub(crate) fn plan(
    text: &str,
    face: &FontFace,
    size: f32,
    boxes: Option<&Boxes>,
    faces: Option<&Faces>,
) -> Result<Option<Plan>, BridgeError> {
    if !needed(text, face, boxes, faces) {
        return Ok(None);
    }
    let mut logical = String::with_capacity(text.len());
    let mut cells = Vec::new();
    let mut style = None;
    let mut advances = Vec::with_capacity(text.len());
    for (index, ch) in text.chars().enumerate() {
        advances.push(0.0);
        if marked(ch) {
            style = (ch as u32 != super::MARK).then_some(ch);
            continue;
        }
        let formula = boxes.and_then(|map| map.get(&ch)).map(|&w| (ch, w * size));
        cells.push(Cell {
            byte: logical.len(),
            source: index,
            style,
            formula,
        });
        // Private-use sentinels are otherwise strong LTR letters. Treat them
        // as neutral objects so an RTL line positions its formulas correctly.
        logical.push(if formula.is_some() { '\u{FFFC}' } else { ch });
    }
    let mut parts = Vec::new();
    if logical.is_empty() {
        return Ok(Some(Plan { advances, parts }));
    }
    let bidi = ParagraphBidiInfo::new(&logical, None);
    let (levels, visual) = bidi.visual_runs(0..logical.len());
    let mut x = 0.0;
    for range in visual {
        let rtl = levels[range.start].is_rtl();
        for span in spans(&logical, range, &cells, face, faces, rtl)? {
            let first = cells.partition_point(|c| c.byte < span.bytes.start);
            if let Some((sentinel, width)) = span.formula {
                advances[cells[first].source] = width;
                parts.push(Part::Formula {
                    x,
                    style: span.style,
                    sentinel,
                });
                x += width;
                continue;
            }
            let current = span
                .fallback
                .as_deref()
                .unwrap_or_else(|| active(face, faces, span.style));
            let text = &logical[span.bytes.clone()];
            let (glyphs, width) = if span.shape {
                let (glyphs, width) = shape(
                    text,
                    span.bytes.start,
                    &cells,
                    current,
                    rtl,
                    size,
                    &mut advances,
                )?;
                (Some(glyphs), width)
            } else {
                for (ch, cell) in text.chars().zip(cells[first..].iter()) {
                    advances[cell.source] = current.char_width(ch, size);
                }
                (None, current.text_length(text, size))
            };
            parts.push(Part::Text(Run {
                style: span.style,
                x,
                fallback: span.fallback,
                text: text.to_owned(),
                width,
                rtl,
                glyphs,
            }));
            x += width;
        }
    }
    Ok(Some(Plan { advances, parts }))
}

/// Catch unsupported visible scalars even for a paragraph which will not fit
/// its box. Confirm the actual shaping result when a fallback is needed.
pub(crate) fn validate(
    text: &str,
    face: &FontFace,
    boxes: Option<&Boxes>,
    faces: Option<&Faces>,
) -> Result<(), BridgeError> {
    let _ = plan(text, face, 1.0, boxes, faces)?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_font(name: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PDF2ZH_TEST_FONT_DIR") {
        let path = PathBuf::from(dir).join(name);
        assert!(path.is_file(), "test font not found: {}", path.display());
        return Some(path);
    }
    let path = crate::engine::assets::font_path(name);
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_direction_ignores_formula_style_and_number_prefixes() {
        assert!(rtl("\u{e801}123 \u{e000} (مرحبا) PDF"));
        assert!(rtl("\u{e800}... שלום"));
        assert!(!rtl("英文 العربية"));
        assert!(!rtl("123 \u{e006}"));
        assert!(has_rtl("ABC שלום"));
        assert!(!has_rtl("中文 ABC 24.50"));
    }

    #[test]
    fn ordinary_chinese_english_formulas_preserve_unshaped_advances() {
        let Some(path) = test_font("SourceHanSansCN-Regular.ttf") else {
            return;
        };
        let face = load_font_face(&path).unwrap();
        let boxes = HashMap::from([('\u{e000}', 2.25)]);
        let text = "论文 PDF \u{e000} 中文 3.14";
        let plan = plan(text, &face, 12., Some(&boxes), None).unwrap();
        assert!(plan.is_none());
        let width = super::super::length(text, &face, 12., Some(&boxes), None);
        let expected = face.text_length("论文 PDF  中文 3.14", 12.) + 27.;
        assert!((width - expected).abs() < 0.001);
    }

    #[test]
    fn rtl_formula_and_styled_glyphs_keep_logical_widths_and_visual_offsets() {
        let Some(path) = test_font("GoNotoKurrent-Regular.ttf") else {
            return;
        };
        let face = load_font_face(&path).unwrap();
        let boxes = HashMap::from([('\u{e000}', 2.5)]);
        let text = "\u{e801}שלום\u{e800} \u{e000} سلام";
        let line = plan(text, &face, 16., Some(&boxes), None).unwrap().unwrap();
        assert_eq!(line.advances.len(), text.chars().count());
        let mut saw_formula = false;
        let mut cursor = 0.;
        for part in line.parts {
            match part {
                Part::Formula { x, sentinel, style } => {
                    assert_eq!(sentinel, '\u{e000}');
                    assert_eq!(style, None);
                    assert_eq!(x, cursor);
                    assert!(!saw_formula && x > 0.);
                    cursor += 40.;
                    saw_formula = true;
                }
                Part::Text(run) => {
                    assert_eq!(run.x, cursor);
                    if run.text.contains('ש') {
                        assert!(saw_formula && run.rtl);
                        assert_eq!(run.style, Some('\u{e801}'));
                    }
                    if run.text.contains('س') {
                        assert!(!saw_formula && run.rtl);
                    }
                    assert!(run.glyphs.unwrap().iter().all(|glyph| glyph.id > 0));
                    cursor += run.width;
                }
            }
        }
        assert!(saw_formula);
        assert!((line.advances.iter().sum::<f32>() - cursor).abs() < 0.001);
        for (i, ch) in text.chars().enumerate() {
            if marked(ch) {
                assert_eq!(line.advances[i], 0.);
            }
            if ch == '\u{e000}' {
                assert_eq!(line.advances[i], 40.);
            }
        }
    }

    #[test]
    fn real_mixed_page_uses_only_valid_subsets_and_keeps_complex_clusters() {
        use crate::engine::typeset;
        let Some(path) = test_font("NotoSans-Regular.ttf") else {
            return;
        };
        if test_font("GoNotoKurrent-Regular.ttf").is_none()
            || test_font("SourceHanSansKR-Regular.ttf").is_none()
            || test_font("SourceHanSansCN-Regular.ttf").is_none()
        {
            return;
        }
        let mut doc = Document::new();
        let page = crate::pdf::edit::new_page(&mut doc, 680., 270.).unwrap();
        let mut canvas = PageCanvas::new(680., 270.).unwrap();
        let mut fonts = FontRegistry::new();
        let face = load_font_face(&path).unwrap();
        for (row, text) in [
            "Latin 中文，繁體字 日本語 한국어 β 3.14",
            "مرحبا 2025 (PDF) שלום",
            "सुप्रभात दुनिया। परीक्षण कार्य",
            "สวัสดีชาวโลก ภาษาไทย ทดสอบ",
            "السَّلَامُ عَلَيْكُمْ",
        ]
        .into_iter()
        .enumerate()
        {
            let prepared = plan(text, &face, 16., None, None).unwrap().unwrap();
            let mut ink_width = 0.;
            for part in &prepared.parts {
                let Part::Text(run) = part else {
                    panic!("unexpected formula")
                };
                assert_eq!(ink_width, run.x);
                if let Some(glyphs) = &run.glyphs {
                    assert!(
                        glyphs
                            .iter()
                            .all(|g| g.id > 0 && g.x.is_finite() && g.y.is_finite())
                    );
                }
                ink_width += run.width;
            }
            assert!((ink_width - prepared.advances.iter().sum::<f32>()).abs() < 0.001);
            let y = row as f32 * 48. + 8.;
            typeset::fill(
                &mut canvas,
                &mut fonts,
                &mut doc,
                page,
                [8., y, 672., y + 40.],
                text,
                &path,
                16.,
                [0.; 3],
            )
            .unwrap();
        }
        let stream = String::from_utf8_lossy(canvas.into_bytes());
        assert!(stream.contains("/ActualText <FEFF"));
        assert!(stream.contains("/zfb"));
        assert!(!stream.contains("<0000> Tj"));
        canvas.commit(&mut doc, page).unwrap();
        fonts.finish_and_subset(&mut doc).unwrap();
        let pdf = doc.save_to_bytes().unwrap();
        assert!(pdf.len() < 1_000_000, "full fonts leaked into the page");
        Document::load_mem(&pdf).unwrap();

        // UAX #14 emergency wrapping must keep all continuation marks
        // with their base even when one grapheme already exceeds the box.
        let parts = typeset::wrap("سَسَ", &face, 16., 1., 1., None, None);
        assert_eq!(parts, ["سَ", "سَ"]);
    }
}
