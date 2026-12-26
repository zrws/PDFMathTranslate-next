//! [INPUT]: depends on `super::*` paragraphs, `crate::engine::typeset`, and `crate::ttf`
//! [OUTPUT]: provides font/style classification, spatial index (`Rows`/`Room`), `Pen`, reflow layout, and shorter-translation repair
//! [POS]: reflow and room-allocation stage inside `engine/text_engine/`
//! [PROTOCOL]: Update this header on change, then check ../../../README.md

use super::*;

// ============================================================================
// Fonts, Style & Paragraph Alignment Classification
// ============================================================================

#[derive(Debug, Clone)]
pub(super) struct FontFaces {
    pub(super) sans_regular: (PathBuf, String),
    pub(super) sans_bold: (PathBuf, String),
    pub(super) serif_regular: (PathBuf, String),
    pub(super) serif_bold: (PathBuf, String),
}

impl FontFaces {
    pub(super) fn load(lang_out: &str) -> Result<Self, BridgeError> {
        let resolve = |serif: bool, bold: bool| -> Result<(PathBuf, String), BridgeError> {
            let name = crate::engine::desktop::font_name(lang_out, serif, bold);
            let path = assets::font_path(&name);
            if !path.exists() {
                return Err(BridgeError::Engine(EngineError::new(
                    "AssetMissing",
                    format!("font for {lang_out} not found: {}", path.display()),
                )));
            }
            let res_name = format!(
                "zh{}{}",
                if serif { "s" } else { "" },
                if bold { "b" } else { "" }
            );
            Ok((path, res_name))
        };
        Ok(Self {
            sans_regular: resolve(false, false)?,
            sans_bold: resolve(false, true)?,
            serif_regular: resolve(true, false)?,
            serif_bold: resolve(true, true)?,
        })
    }

    pub(super) fn get(&self, serif: bool, bold: bool) -> &(PathBuf, String) {
        match (serif, bold) {
            (false, false) => &self.sans_regular,
            (false, true) => &self.sans_bold,
            (true, false) => &self.serif_regular,
            (true, true) => &self.serif_bold,
        }
    }
}

pub(super) fn is_serif_paragraph(paragraph: &TextParagraph) -> bool {
    let spans = paragraph.spans();
    let font = dominant_key(&spans, |s| s.text.trim().chars().count(), |s| s.font.clone());
    !sans_font_re().is_match(&font) && serif_font_re().is_match(&font)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Align {
    Left,
    Center,
    Right,
    Lines,
}

pub(super) fn paragraph_layout(paragraph: &TextParagraph) -> Align {
    let rects: Vec<Rect> = paragraph.lines.iter().map(|l| l.body_rect()).collect();
    let block = paragraph.block;
    let centres: Vec<f32> = rects.iter().map(|r| (r[0] + r[2]) * 0.5).collect();
    if rects.len() == 1 {
        if paragraph.flush_right {
            return Align::Right;
        }
        if paragraph.lines[0].marker.is_none()
            && !is_listed(&paragraph.lines[0])
            && (centres[0] - (block[0] + block[2]) * 0.5).abs() < 2.0
            && rects[0][0] > block[0] + 2.0
        {
            return Align::Center;
        }
        return Align::Left;
    }
    if rects.len() == 2 {
        if (rects[0][0] - rects[1][0]).abs() <= 3.0 {
            return Align::Left;
        }
        if spread_vals(&centres) < 3.0 {
            return Align::Center;
        }
        let size = paragraph.lines[0].size().max(paragraph.lines[1].size());
        let indent_like = rects[0][0] > rects[1][0] && rects[0][0] - rects[1][0] <= 3.5 * size;
        if (rects[0][2] - rects[1][2]).abs() < 3.0 && !indent_like {
            return Align::Right;
        }
        return Align::Left;
    }
    let rest_x0: Vec<f32> = rects[1..].iter().map(|r| r[0]).collect();
    if spread_vals(&rest_x0) <= 3.0 {
        return Align::Left;
    }
    if spread_vals(&centres) < 3.0 {
        return Align::Center;
    }
    let init_x1: Vec<f32> = rects[..rects.len() - 1].iter().map(|r| r[2]).collect();
    if spread_vals(&init_x1) < 3.0 {
        let all_x1: Vec<f32> = rects.iter().map(|r| r[2]).collect();
        return if spread_vals(&all_x1) < 3.0 {
            Align::Right
        } else {
            Align::Lines
        };
    }
    Align::Lines
}

pub(super) fn style_of(paragraph: &TextParagraph) -> (f32, bool, i32) {
    let spans = paragraph.spans();
    let size_tenth = dominant_key(
        &spans,
        |s| s.text.trim().chars().count(),
        |s| round_tenth_i32(s.size),
    );
    let bold = dominant_key(&spans, |s| s.text.trim().chars().count(), |s| s.bold);
    let colour = dominant_key(&spans, |s| s.text.trim().chars().count(), |s| s.color);
    let colour = if crate::engine::desktop::options().is_some_and(|o| o.ocr_workaround) { 0 } else { colour };
    ((size_tenth as f32) / 10.0, bold, colour)
}

// ============================================================================
// Spatial Index (_Rows) & Page Room (_Room)
// ============================================================================

pub(super) struct Rows {
    pub(super) rows: HashMap<i32, Vec<(Rect, Option<usize>)>>,
}

impl Rows {
    pub(super) fn new() -> Self {
        Self {
            rows: HashMap::new(),
        }
    }

    pub(super) fn row_range(extent: Rect) -> Option<std::ops::RangeInclusive<i32>> {
        if !extent.iter().all(|v| v.is_finite()) {
            return None;
        }
        let lo = ((extent[1] / ROW_HEIGHT).floor() as i32).clamp(-MAX_ROW_COORD, MAX_ROW_COORD);
        let hi = ((extent[3] / ROW_HEIGHT).floor() as i32).clamp(-MAX_ROW_COORD, MAX_ROW_COORD);
        if lo > hi {
            return None;
        }
        Some(lo..=hi)
    }

    pub(super) fn add(&mut self, extent: Rect, owner: Option<usize>) {
        let Some(range) = Self::row_range(extent) else {
            return;
        };
        for row in range {
            self.rows.entry(row).or_default().push((extent, owner));
        }
    }

    pub(super) fn hits(&self, extent: Rect) -> Vec<(Rect, Option<usize>)> {
        let Some(range) = Self::row_range(extent) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for row in range {
            if let Some(items) = self.rows.get(&row) {
                for &(other, owner) in items {
                    if rect_intersects(extent, other) {
                        out.push((other, owner));
                    }
                }
            }
        }
        out
    }
}

pub(super) struct Room {
    pub(super) rect: Rect,
    pub(super) things: Rows,
    pub(super) own: HashMap<usize, Vec<Rect>>,
    pub(super) column: f32,
}

impl Room {
    pub(super) fn new(
        page_rect: Rect,
        text: &PageText,
        paragraphs: &[TextParagraph],
        translated_indices: &[usize],
    ) -> Self {
        let mut gone: HashSet<GlyphKey> = HashSet::new();
        for &idx in translated_indices {
            for line in &paragraphs[idx].lines {
                for span in &line.body {
                    gone.extend(span.at.iter().copied());
                }
            }
        }

        let mut kept: Vec<Rect> = Vec::new();
        for block in &text.blocks {
            for line in &block.lines {
                let inks: Vec<Rect> = line
                    .spans
                    .iter()
                    .flat_map(|s| s.chars.iter())
                    .filter(|ch| {
                        let c = char::from_u32(ch.c).unwrap_or('\u{FFFD}');
                        !c.is_whitespace() && !gone.contains(&char_at(ch))
                    })
                    .map(|ch| text.ink_of(ch))
                    .collect();
                if !inks.is_empty() {
                    kept.push(union_rects(&inks));
                }
            }
        }

        // Painted text clips remain in the source stream. They are layout
        // obstacles even though they never enter the translation request.
        for event in &text.trace.events {
            if let DeviceEvent::TextObject { bbox, glyphs, .. } = event
                && text.trace.glyphs.get(glyphs.start).is_some_and(|g| {
                    (g.color as u32 >> 24) != 0 && (g.in_text_clip || matches!(g.render, 4..=6))
                })
            {
                kept.push(*bbox);
            }
        }

        let mask_rules: Vec<Rect> = {
            let candidates = image_mask_rules(text);
            if candidates.is_empty() {
                Vec::new()
            } else {
                let formula_regions: Vec<&Region> = translated_indices
                    .iter()
                    .flat_map(|&idx| paragraphs[idx].placeholders.iter())
                    .filter_map(|held| match held {
                        Placeholder::Region(reg) => Some(reg),
                        Placeholder::Text(_) => None,
                    })
                    .collect();
                candidates
                    .into_iter()
                    .map(|(r, _)| r)
                    .filter(|&line| {
                        formula_regions
                            .iter()
                            .any(|reg| is_formula_image_rule(line, reg))
                    })
                    .collect()
            }
        };

        let mut things = Rows::new();
        for &r in &kept {
            things.add(r, None);
        }
        for entry in &text.bboxlog {
            if is_drawn_kind(entry.kind) {
                let is_formula_mask = entry.kind == "fill-imgmask"
                    && mask_rules.iter().any(|&mr| {
                        (entry.bbox[0] - mr[0]).abs() < 0.5
                            && (entry.bbox[1] - mr[1]).abs() < 0.5
                            && (entry.bbox[2] - mr[2]).abs() < 0.5
                            && (entry.bbox[3] - mr[3]).abs() < 0.5
                    });
                if !is_formula_mask {
                    things.add(entry.bbox, None);
                }
            }
        }

        let mut own: HashMap<usize, Vec<Rect>> = HashMap::with_capacity(translated_indices.len());
        for &idx in translated_indices {
            let p = &paragraphs[idx];
            let mut own_rects = Vec::with_capacity(p.lines.len());
            for line in &p.lines {
                let inks: Vec<Rect> = line
                    .body
                    .iter()
                    .flat_map(|span| {
                        span.text
                            .chars()
                            .zip(span.ink.iter().copied())
                            .filter_map(|(c, r)| (!c.is_whitespace()).then_some(r))
                    })
                    .collect();
                let drawn_at = if !inks.is_empty() {
                    union_rects(&inks)
                } else {
                    line.body_rect()
                };
                things.add(drawn_at, Some(idx));
                own_rects.push(non_empty_rect_union(drawn_at, line.body_rect()));
            }
            own.insert(idx, own_rects);
        }

        let column = kept
            .iter()
            .map(|r| r[2])
            .chain(translated_indices.iter().map(|&i| paragraphs[i].rect()[2]))
            .reduce(f32::max)
            .unwrap_or(0.0);

        Room {
            rect: page_rect,
            things,
            own,
            column,
        }
    }

    pub(super) fn others(&self, para_idx: usize, rect: Rect) -> Vec<Rect> {
        let own = self.own.get(&para_idx).map(Vec::as_slice).unwrap_or(&[]);
        self.things
            .hits(rect)
            .into_iter()
            .filter_map(|(extent, owner)| {
                if owner == Some(para_idx) {
                    return None;
                }
                let mut any_hit = false;
                let mut all_grazing = true;
                let mut max_right = f32::NEG_INFINITY;
                for &line in own {
                    if rect_intersects(extent, line) {
                        any_hit = true;
                        let line_area = rect_area(line);
                        let ov_area = rect_area(rect_intersect(extent, line));
                        if line_area <= 0.0 || ov_area >= 0.5 * line_area {
                            all_grazing = false;
                            break;
                        }
                        max_right = max_right.max(line[2]);
                    }
                }
                if !any_hit {
                    return Some(extent);
                }
                // Preserve the right-of-paragraph portion of an adjacent sibling obstacle (e.g. a
                // MathType formula image whose transparent left margin grazes the text box edge)
                // while still ignoring enclosing backgrounds and inline highlights.
                if all_grazing && extent[2] > max_right + 2.0 {
                    let trimmed = [max_right, extent[1], extent[2], extent[3]];
                    if rect_intersects(trimmed, rect) {
                        return Some(trimmed);
                    }
                }
                None
            })
            .collect()
    }

    pub(super) fn clear(&self, para_idx: usize, placed: &Placed) -> bool {
        let page = [
            self.rect[0] - 1.0,
            self.rect[1] - 1.0,
            self.rect[2] + 1.0,
            self.rect[3] + 1.0,
        ];
        placed
            .areas
            .iter()
            .all(|&area| rect_contains_rect(page, area) && self.others(para_idx, area).is_empty())
    }

    pub(super) fn take(&mut self, para_idx: usize, placed: &Placed) {
        for &area in &placed.areas {
            self.things.add(area, Some(para_idx));
        }
    }

    pub(super) fn edge(&self, para_idx: usize, paragraph: &TextParagraph) -> f32 {
        let rect = paragraph.rect();
        let rect_h = rect[3] - rect[1];
        let reach = [rect[2] - 1.0, rect[1], self.rect[2].max(rect[2]), rect[3]];
        let size = style_of(paragraph).0;
        let mut best = self.column;
        for ext in self.others(para_idx, reach) {
            if ext[0] >= rect[2] - 1.0
                && ext[3].min(rect[3]) - ext[1].max(rect[1]) > 0.3 * rect_h
            {
                best = best.min(ext[0] - 0.5 * size);
            }
        }
        best
    }

    pub(super) fn below(&self, para_idx: usize, paragraph: &TextParagraph, b: &BoxArea) -> f32 {
        let size = style_of(paragraph).0;
        let under = [b.first_x.min(b.rest_x), b.bottom, b.right, self.rect[3]];
        let min_top = self
            .others(para_idx, under)
            .into_iter()
            .map(|ext| ext[1])
            .fold(self.rect[3], f32::min);
        min_top - INK_BELOW * size
    }
}

// ============================================================================
// Pen, Line Cutting, Reflow Layout & Shorter-Translation Repair
// ============================================================================

#[derive(Debug, Clone)]
pub(super) struct Placed {
    pub(super) lines: Vec<(f32, f32, String, f32)>,
    pub(super) areas: Vec<Rect>,
    pub(super) scale: f32,
}

#[derive(Clone)]
pub(super) struct Look {
    pub(super) font: Arc<FontFace>,
    pub(super) res_name: String,
    pub(super) colour: [f32; 3],
    pub(super) underlined: bool,
}

pub(super) enum PenPart {
    Prepared {
        run: typeset::shaping::Run,
        look: Look,
    },
    Text {
        text: String,
        x: f32,
        look: Look,
    },
    Formula {
        sentinel: char,
        x: f32,
        stamp: Rect,
        look: Look,
    },
}

pub(super) struct Pen {
    pub(super) font: Arc<FontFace>,
    pub(super) res_name: String,
    pub(super) colour: [f32; 3],
    pub(super) size: f32,
    /// Formula advance widths in ems, cached at layout time (before `_isolate` alters clips).
    pub(super) boxes: HashMap<char, f32>,
    pub(super) faces: HashMap<char, Arc<FontFace>>,
    pub(super) most: f32,
    pub(super) underlined: bool,
    pub(super) looks: HashMap<char, Look>,
    pub(super) underline: Option<Underline>,
}

impl Pen {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        face_path: &Path,
        res_name: String,
        colour: [f32; 3],
        size: f32,
        paragraph: &TextParagraph,
        looks_spec: &[(char, &Path, String, [f32; 3], bool)],
        underlined: bool,
        underline: Option<Underline>,
    ) -> Result<Self, BridgeError> {
        let size = if size.is_finite() && size > 0.0 {
            size
        } else {
            1.0
        };
        let font = typeset::load_font_face(face_path)?;
        let mut boxes = HashMap::new();
        for (i, held) in paragraph.placeholders.iter().enumerate() {
            if let Placeholder::Region(reg) = held {
                let w = reg.rect[2] - reg.rect[0];
                boxes.insert(sentinel(i), w / size + 2.0 * PAD);
            }
        }
        let mut looks = HashMap::new();
        let mut faces = HashMap::new();
        for (mark, path, rname, col, ul) in looks_spec {
            let f = typeset::load_font_face(path)?;
            faces.insert(*mark, Arc::clone(&f));
            looks.insert(
                *mark,
                Look {
                    font: f,
                    res_name: rname.clone(),
                    colour: *col,
                    underlined: *ul,
                },
            );
        }
        Ok(Self {
            font,
            res_name,
            colour,
            size,
            boxes,
            faces,
            most: 1.0,
            underlined,
            looks,
            underline,
        })
    }

    pub(super) fn length(&self, text: &str, size: f32) -> f32 {
        typeset::length(text, &self.font, size, Some(&self.boxes), Some(&self.faces))
    }

    pub(super) fn advances(&self, text: &str, size: f32) -> Vec<f32> {
        typeset::advances(text, &self.font, size, Some(&self.boxes), Some(&self.faces))
    }

    pub(super) fn wrap(&self, text: &str, size: f32, first: f32, rest: f32) -> Vec<String> {
        typeset::wrap(
            text,
            &self.font,
            size,
            first,
            rest,
            Some(&self.boxes),
            Some(&self.faces),
        )
    }

    fn stamp(&self, x: f32, baseline: f32, size: f32, region: &Region) -> Rect {
        let scale = size / self.size;
        let left = x + PAD * size;
        [
            left,
            baseline - (region.baseline - region.rect[1]) * scale,
            left + (region.rect[2] - region.rect[0]) * scale,
            baseline + (region.rect[3] - region.baseline) * scale,
        ]
    }

    pub(super) fn parts(
        &self,
        mut x: f32,
        baseline: f32,
        text: &str,
        size: f32,
        regions: &HashMap<char, &Region>,
    ) -> Result<Vec<PenPart>, BridgeError> {
        let own = Look {
            font: Arc::clone(&self.font),
            res_name: self.res_name.clone(),
            colour: self.colour,
            underlined: self.underlined,
        };
        if let Some(plan) = typeset::shaping::plan(
            text, &self.font, size, Some(&self.boxes), Some(&self.faces),
        )? {
            let look_for = |style: Option<char>| {
                style.and_then(|c| self.looks.get(&c)).cloned().unwrap_or_else(|| own.clone())
            };
            let mut visual = Vec::with_capacity(plan.parts.len());
            for part in plan.parts {
                match part {
                    typeset::shaping::Part::Text(run) => {
                        visual.push(PenPart::Prepared { look: look_for(run.style), run });
                    }
                    typeset::shaping::Part::Formula { x: offset, style, sentinel } => {
                        let region = regions.get(&sentinel).ok_or_else(|| {
                            BridgeError::Value("missing inline formula region".to_string())
                        })?;
                        visual.push(PenPart::Formula {
                            sentinel,
                            x: x + offset,
                            stamp: self.stamp(x + offset, baseline, size, region),
                            look: look_for(style),
                        });
                    }
                }
            }
            return Ok(visual);
        }

        let mut look = own.clone();
        let mut run = String::new();
        let mut out = Vec::new();

        for ch in text.chars() {
            if !regions.contains_key(&ch) && !typeset::marked(ch) {
                run.push(ch);
                continue;
            }
            if !run.is_empty() {
                let adv = look.font.text_length(&run, size);
                out.push(PenPart::Text {
                    text: std::mem::take(&mut run),
                    x,
                    look: look.clone(),
                });
                x += adv;
            }
            if typeset::marked(ch) {
                look = self.looks.get(&ch).cloned().unwrap_or_else(|| own.clone());
            } else if let Some(&region) = regions.get(&ch) {
                let stamp = self.stamp(x, baseline, size, region);
                out.push(PenPart::Formula {
                    sentinel: ch,
                    x,
                    stamp,
                    look: look.clone(),
                });
                x += self.boxes[&ch] * size;
            }
        }
        if !run.is_empty() {
            out.push(PenPart::Text {
                text: run,
                x,
                look,
            });
        }
        Ok(out)
    }

    pub(super) fn place(
        &self,
        lines: Vec<(f32, f32, String, f32)>,
        scale: f32,
        regions: &HashMap<char, &Region>,
    ) -> Placed {
        let mut areas = Vec::with_capacity(lines.len());
        for (x, baseline, text, size) in &lines {
            let mut area = [
                *x,
                baseline - INK_ABOVE * size,
                x + self.length(text, *size),
                baseline + INK_BELOW * size,
            ];
            // Layout probes need only the formula extents. Actual writing
            // propagates errors, including those in a shortened translation.
            if !regions.is_empty()
                && let Ok(parts) = self.parts(*x, *baseline, text, *size, regions)
            {
                for part in parts {
                    if let PenPart::Formula { stamp, .. } = part {
                        area = non_empty_rect_union(area, stamp);
                    }
                }
            }
            areas.push(area);
        }
        Placed {
            lines,
            areas,
            scale,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn write(
        &self,
        placed: &Placed,
        paragraph: &TextParagraph,
        ink_canvas: &mut PageCanvas,
        registry: &mut FontRegistry,
        overlays: &mut Document,
        overlay_page_id: ObjectId,
        stamps: &mut Document,
        stamp_page_id: ObjectId,
        pad: &Document,
        pad_page_id: ObjectId,
        pad_grafter: &mut Grafter,
        references: &mut References,
    ) -> Result<(), BridgeError> {
        let regions = paragraph_regions_map(paragraph);
        for (x, baseline, text, size) in &placed.lines {
            if !(x.is_finite() && baseline.is_finite() && size.is_finite() && *size > 0.0) {
                continue;
            }
            for part in self.parts(*x, *baseline, text, *size, &regions)? {
                let (left, right, look) = match part {
                    PenPart::Prepared { run, look } => {
                        let (l, r) = run.draw(
                            ink_canvas, registry, overlays, overlay_page_id,
                            [*x, *baseline], &look.font, &look.res_name, *size, look.colour,
                        )?;
                        (l, r, look)
                    }
                    PenPart::Text {
                        text: run_text,
                        x: start,
                        look,
                    } => {
                        registry.use_on_page(
                            overlays,
                            overlay_page_id,
                            &look.res_name,
                            Arc::clone(&look.font),
                        )?;
                        let encoded = registry.encode_text(&look.res_name, &run_text)?;
                        ink_canvas.draw_text_hex(
                            [start, *baseline],
                            &look.res_name,
                            &encoded,
                            *size,
                            look.colour,
                            0,
                        )?;
                        let lead_bytes = run_text.len() - run_text.trim_start().len();
                        let l = start + look.font.text_length(&run_text[..lead_bytes], *size);
                        let r = start + look.font.text_length(run_text.trim_end(), *size);
                        (l, r, look)
                    }
                    PenPart::Formula {
                        sentinel: ch,
                        x: start,
                        stamp,
                        look,
                    } => {
                        let clip = regions[&ch].rect;
                        if is_valid_finite_rect(stamp) && is_valid_finite_rect(clip) {
                            pad_grafter.stamp_page(
                                stamps,
                                stamp_page_id,
                                stamp,
                                pad,
                                regions[&ch].stamp_source.unwrap_or(pad_page_id),
                                Some(clip),
                                true,
                            )?;
                            references.stamped(regions[&ch], stamp);
                        }
                        let r = start + self.boxes[&ch] * *size;
                        (start, r, look)
                    }
                };
                if look.underlined
                    && let Some(ref ul) = self.underline
                    && right > left
                {
                    let middle = baseline + ul.below * size;
                    let half = ul.thickness * size * 0.5;
                    let rule = [left, middle - half, right, middle + half];
                    if is_valid_finite_rect(rule) {
                        ink_canvas.draw_rect(rule, Some(ul.colour), None, 0.0, 1.0, 1.0)?;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn paragraph_regions_map(paragraph: &TextParagraph) -> HashMap<char, &Region> {
    paragraph
        .placeholders
        .iter()
        .enumerate()
        .filter_map(|(i, held)| match held {
            Placeholder::Region(reg) => Some((sentinel(i), reg)),
            Placeholder::Text(_) => None,
        })
        .collect()
}

pub(super) fn cut_to_widths(text: &str, widths: &[f32], pen: &Pen) -> Vec<String> {
    let n_chars = text.chars().count();
    let advances = pen.advances(text, 1.0);
    let breaks = typeset::LineBreaks::new(text);
    let total = {
        let s: f32 = advances.iter().sum();
        if s == 0.0 { 1.0 } else { s }
    };
    let room = {
        let s: f32 = widths.iter().sum();
        if s == 0.0 { 1.0 } else { s }
    };
    let mut starts: Vec<usize> = Vec::with_capacity(widths.len());
    let mut start = 0usize;
    let mut used = 0.0f32;
    let mut target = 0.0f32;

    for &width in &widths[..widths.len().saturating_sub(1)] {
        target += total * width / room;
        let mut end = start;
        while end < n_chars && used + advances[end] <= target {
            used += advances[end];
            end += 1;
        }
        while end > 0 && end < n_chars && !breaks.breakable(end) {
            used += advances[end];
            end += 1;
        }
        starts.push(start);
        start = end;
    }

    if let Some(&prev_start) = starts.last() {
        let cut = breaks.company(prev_start, start);
        if cut < start {
            let mut candidate_starts = starts.clone();
            candidate_starts.push(cut);
            let mut pieces = typeset::lines(text, &candidate_starts);
            if let Some(last) = pieces.pop() {
                let max_fill = pieces
                    .iter()
                    .zip(&widths[..widths.len() - 1])
                    .map(|(piece, &w)| if w > 0.0 { pen.length(piece, 1.0) / w } else { 0.0 })
                    .fold(1.0 / pen.size, f32::max);
                if pen.length(&last, 1.0) <= *widths.last().unwrap() * max_fill {
                    start = cut;
                }
            }
        }
    }
    starts.push(start);
    typeset::lines(text, &starts)
}

pub(super) fn place_on_lines(pen: &Pen, paragraph: &TextParagraph, text: &str) -> Option<Placed> {
    let size = pen.size;
    let lines = &paragraph.lines;
    let widths: Vec<f32> = lines
        .iter()
        .map(|l| {
            let r = l.body_rect();
            r[2] - r[0]
        })
        .collect();
    let pieces = cut_to_widths(text, &widths, pen);
    if pieces.len() != lines.len() || pieces.iter().any(|p| p.is_empty()) {
        return None;
    }
    let needed: Vec<f32> = pieces.iter().map(|p| pen.length(p, size)).collect();
    let mut scale = pen.most;
    for (&w, &need) in widths.iter().zip(&needed) {
        if need > w {
            scale = scale.min(w / need);
        }
    }
    if scale < MIN_SCALE {
        return None;
    }
    if lines
        .windows(2)
        .any(|w| w[1].baseline - w[0].baseline < size * scale)
    {
        return None;
    }
    let init_x1: Vec<f32> = lines[..lines.len().saturating_sub(1)]
        .iter()
        .map(|l| l.body_rect()[2])
        .collect();
    let right_aligned = typeset::shaping::rtl(text)
        || (!init_x1.is_empty() && spread_vals(&init_x1) < 3.0);
    let placed_lines: Vec<(f32, f32, String, f32)> = lines
        .iter()
        .zip(pieces)
        .zip(needed)
        .map(|((line, piece), need)| {
            let r = line.body_rect();
            let x = if right_aligned {
                r[2] - need * scale
            } else {
                r[0]
            };
            (x, line.baseline, piece, size * scale)
        })
        .collect();
    let regions = paragraph_regions_map(paragraph);
    Some(pen.place(placed_lines, scale, &regions))
}

#[derive(Debug, Clone, Copy)]
pub(super) struct BoxArea {
    pub(super) align: Align,
    pub(super) first_x: f32,
    pub(super) rest_x: f32,
    pub(super) right: f32,
    pub(super) top: f32,
    pub(super) pitch: f32,
    pub(super) bottom: f32,
}

pub(super) fn box_for(pen: &Pen, paragraph: &TextParagraph, align: Align, edge: f32, height: f32) -> BoxArea {
    let size = pen.size;
    let lines = &paragraph.lines;
    let rect = paragraph.rect();
    let block = paragraph.block;
    let mut first_x = lines[0].body_rect()[0];
    let mut rest_x = if lines.len() > 1 && align == Align::Left {
        lines[1].body_rect()[0]
    } else {
        first_x
    };
    let right = match align {
        Align::Center => {
            let centre = (rect[0] + rect[2]) * 0.5;
            let r = centre + (centre - block[0]).max(block[2] - centre);
            first_x = 2.0 * centre - r;
            rest_x = first_x;
            r
        }
        Align::Right => {
            let r = rect[2];
            first_x = if lines.len() == 1 {
                block[0].min(first_x)
            } else {
                rect[0]
            };
            rest_x = first_x;
            r
        }
        Align::Left | Align::Lines => {
            let reach = if lines.len() == 1 {
                edge
            } else {
                block[2].min(edge)
            };
            let target = if paragraph.in_cell { block[2] } else { reach };
            rect[2].max(target)
        }
    };
    let baselines: Vec<f32> = lines.iter().map(|l| l.baseline).collect();
    let pitch = if baselines.len() > 1 {
        let diffs: Vec<f32> = baselines.windows(2).map(|w| w[1] - w[0]).collect();
        median_f32(&diffs).max(PITCH * size)
    } else {
        1.2 * size
    };
    let mut bottom = *baselines.last().unwrap() + 0.5 * size;
    let foot = height + pen.font.descender() * size;
    if baselines[0] <= foot {
        bottom = bottom.min(foot);
    }
    BoxArea {
        align,
        first_x,
        rest_x,
        right,
        top: baselines[0],
        pitch,
        bottom,
    }
}

pub(super) fn place_in_box(
    pen: &Pen,
    paragraph: &TextParagraph,
    text: &str,
    b: &BoxArea,
    clear: impl Fn(&Placed) -> bool,
    kept: Option<&[String]>,
) -> Option<Placed> {
    if !pen.most.is_finite() || pen.most < MIN_SCALE - 0.01 {
        return None;
    }
    let size = pen.size;
    let rect = paragraph.rect();
    let regions = paragraph_regions_map(paragraph);
    let right_aligned = b.align == Align::Right || typeset::shaping::rtl(text);
    let mut scale = pen.most;
    while scale > MIN_SCALE - 0.01 {
        let wrapped: Vec<String> = match kept {
            Some(k) => k.to_vec(),
            None => pen.wrap(text, size * scale, b.right - b.first_x, b.right - b.rest_x),
        };
        let fits = match kept {
            None => true,
            Some(k) => k.iter().enumerate().all(|(number, piece)| {
                let start_x = if number > 0 { b.rest_x } else { b.first_x };
                pen.length(piece, size * scale) <= b.right - start_x
            }),
        };
        let rows = wrapped.len().saturating_sub(1) as f32;
        if fits && b.top + rows * b.pitch * scale <= b.bottom {
            let mut placed_lines = Vec::with_capacity(wrapped.len());
            for (number, piece) in wrapped.into_iter().enumerate() {
                let width = pen.length(&piece, size * scale);
                let mut x = if number == 0 { b.first_x } else { b.rest_x };
                if b.align == Align::Center {
                    x = (rect[0] + rect[2]) * 0.5 - width * 0.5;
                } else if right_aligned {
                    x = b.right - width;
                }
                placed_lines.push((x, b.top + (number as f32) * b.pitch * scale, piece, size * scale));
            }
            let placed = pen.place(placed_lines, scale, &regions);
            if clear(&placed) {
                return Some(placed);
            }
        }
        scale = (((scale as f64) - 0.05) * 100.0).round_ties_even() as f32 / 100.0;
    }
    None
}

#[derive(Debug, Clone)]
pub(super) struct ShorterRequest {
    pub(super) text: String,
    pub(super) styled: String,
    pub(super) translation: Option<String>,
    pub(super) limit: usize,
}

pub(super) struct Layout {
    pub(super) height: f32,
    pub(super) room: Room,
    pub(super) pens: HashMap<usize, Pen>,
    pub(super) placed: HashMap<usize, Placed>,
    pub(super) para_indices: Vec<usize>,
    pub(super) long: Vec<usize>,
    pub(super) asked: HashMap<usize, ShorterRequest>,
    pub(super) shortened: usize,
    pub(super) spread_out: usize,
    pub(super) left: Vec<usize>,
    pub(super) styled: usize,
    pub(super) unstyled: usize,
}

/// Formula sentinels are indexed by the full placeholder list, including
/// literal text and URLs. An out-of-range formula would turn into a style
/// change or an unrelated glyph. Keep that paragraph as a source obstacle
/// and count it amongst unplaced lines. Ordinary text has no such limit.
pub(super) fn layout_indices(
    paragraphs: &[TextParagraph],
    translated_indices: &[usize],
) -> (Vec<usize>, Vec<usize>) {
    let limit = (typeset::SENTINEL_END - typeset::SENTINEL_START) as usize;
    let mut fitting = Vec::with_capacity(translated_indices.len());
    let mut left = Vec::new();
    for &idx in translated_indices {
        if paragraphs[idx].placeholders.iter().skip(limit).any(|h| matches!(h, Placeholder::Region(_))) {
            left.push(idx);
        } else {
            fitting.push(idx);
        }
    }
    (fitting, left)
}

impl Layout {
    pub(super) fn new(
        page_rect: Rect,
        paragraphs: &[TextParagraph],
        translated_indices: &[usize],
        text: &PageText,
        fonts: &FontFaces,
    ) -> Result<Self, BridgeError> {
        let (indices, left) = layout_indices(paragraphs, translated_indices);
        let translated_indices = indices.as_slice();
        let room = Room::new(page_rect, text, paragraphs, translated_indices);
        let mut pens: HashMap<usize, Pen> = HashMap::with_capacity(translated_indices.len());
        for &idx in translated_indices {
            let p = &paragraphs[idx];
            let (size, bold, colour) = style_of(p);
            let serif = is_serif_paragraph(p);
            let (face_path, res_name) = fonts.get(serif, bold);
            let mut looks_spec: Vec<(char, &Path, String, [f32; 3], bool)> = Vec::new();
            for (number, &(look_bold, look_colour, look_ul)) in p.styles().iter().enumerate() {
                let mark = char::from_u32(typeset::MARK + (number as u32) + 1)
                    .expect("valid style mark");
                let (lp, lr) = fonts.get(serif, look_bold);
                looks_spec.push((
                    mark,
                    lp.as_path(),
                    lr.clone(),
                    rgb_from_int(look_colour),
                    look_ul,
                ));
            }
            let pen = Pen::new(
                face_path,
                res_name.clone(),
                rgb_from_int(colour),
                size,
                p,
                &looks_spec,
                p.whole(),
                p.underline.clone(),
            )?;
            pens.insert(idx, pen);
        }

        // Tighten `pen.most` for adjacent continued parts that overlap horizontally.
        for pair in translated_indices.windows(2) {
            let (above_idx, below_idx) = (pair[0], pair[1]);
            let above = &paragraphs[above_idx];
            let below = &paragraphs[below_idx];
            let last = above.lines.last().unwrap().body_rect();
            let first = below.lines[0].body_rect();
            let gap = below.lines[0].baseline - above.lines.last().unwrap().baseline;
            if below.continues && gap > 0.0 && last[2].min(first[2]) > last[0].max(first[0]) {
                for &idx in &[above_idx, below_idx] {
                    if let Some(pen) = pens.get_mut(&idx) {
                        pen.most = MIN_SCALE.max(pen.most.min(gap / (PITCH * pen.size)));
                    }
                }
            }
        }

        let mut layout = Layout {
            height: page_rect[3] - page_rect[1],
            room,
            pens,
            placed: HashMap::new(),
            para_indices: indices,
            long: Vec::new(),
            asked: HashMap::new(),
            shortened: 0,
            spread_out: 0,
            left,
            styled: 0,
            unstyled: 0,
        };

        for &idx in &layout.para_indices {
            // Fail explicitly even when a paragraph would not fit its box.
            let pen = &layout.pens[&idx];
            let clean = layout.text_for(idx, &paragraphs[idx]);
            typeset::shaping::validate(&clean, &pen.font, Some(&pen.boxes), Some(&pen.faces))?;
            if let Some(p) = layout.in_place(idx, paragraphs, None) {
                layout.placed.insert(idx, p);
            } else {
                layout.long.push(idx);
            }
        }
        Ok(layout)
    }

    pub(super) fn text_for(&self, para_idx: usize, paragraph: &TextParagraph) -> String {
        typeset::drawable(&paragraph.display_text(), &self.pens[&para_idx].font)
    }

    pub(super) fn box_of(&self, para_idx: usize, paragraph: &TextParagraph) -> BoxArea {
        let mut align = paragraph_layout(paragraph);
        if matches!(align, Align::Left | Align::Lines) {
            align = if paragraph.translation.as_deref().is_some_and(typeset::shaping::has_rtl)
                && typeset::shaping::rtl(&self.text_for(para_idx, paragraph))
            {
                Align::Right
            } else {
                Align::Left
            };
        }
        box_for(
            &self.pens[&para_idx],
            paragraph,
            align,
            self.room.edge(para_idx, paragraph),
            self.height,
        )
    }

    pub(super) fn in_place(
        &self,
        para_idx: usize,
        paragraphs: &[TextParagraph],
        explicit_box: Option<BoxArea>,
    ) -> Option<Placed> {
        let paragraph = &paragraphs[para_idx];
        let pen = &self.pens[&para_idx];
        let text = self.text_for(para_idx, paragraph);
        let clear = |p: &Placed| self.room.clear(para_idx, p);

        if explicit_box.is_none()
            && paragraph_layout(paragraph) == Align::Lines
            && let Some(placed) = place_on_lines(pen, paragraph, &text)
            && clear(&placed)
        {
            return Some(placed);
        }

        let own = explicit_box.unwrap_or_else(|| self.box_of(para_idx, paragraph));
        let placed = place_in_box(pen, paragraph, &text, &own, clear, None);
        if explicit_box.is_none()
            && let Some(ref p) = placed
            && p.scale < pen.most
            && own.align == Align::Left
        {
            let edge = self.room.edge(para_idx, paragraph);
            if edge > own.right {
                let kept: Vec<String> = p.lines.iter().map(|(_, _, s, _)| s.clone()).collect();
                let wider = BoxArea { right: edge, ..own };
                if let Some(grown) = place_in_box(pen, paragraph, &text, &wider, clear, Some(&kept))
                {
                    return Some(grown);
                }
            }
        }
        placed
    }

    pub(super) fn shorter(&mut self, paragraphs: &[TextParagraph]) -> Vec<(usize, ShorterRequest)> {
        let mut out = Vec::new();
        for &idx in &self.long {
            let paragraph = &paragraphs[idx];
            let pen = &self.pens[&idx];
            let text = self.text_for(idx, paragraph);
            let b = self.box_of(idx, paragraph);
            let size = pen.size * MIN_SCALE;
            let wrapped = pen.wrap(&text, size, b.right - b.first_x, b.right - b.rest_x);
            let rows = (((b.bottom - b.top) / (b.pitch * MIN_SCALE)).floor() as i32 + 1).max(1);
            let share = 1.0f32.min((rows as f32) / (wrapped.len().max(1) as f32)) * SHORTER_SHARE;
            let translation = paragraph.translation.as_deref().unwrap_or("");
            let no_tags = own_engine::style_tag_re().replace_all(translation, "");
            let clean = placeholder_re().replace_all(&no_tags, "");
            let length = clean.chars().count();
            let limit = ((length as f32) * share).floor() as usize;
            if limit >= 2 {
                let req = ShorterRequest {
                    text: paragraph.text().to_string(),
                    styled: paragraph.styled().to_string(),
                    translation: Some(translation.to_string()),
                    limit,
                };
                self.asked.insert(idx, req.clone());
                out.push((idx, req));
            }
        }
        out
    }

    pub(super) fn set_shorter_translation(&mut self, para_idx: usize, translation: Option<String>) {
        if let Some(req) = self.asked.get_mut(&para_idx) {
            req.translation = translation;
        }
    }

    pub(super) fn retry(&mut self, paragraphs: &mut [TextParagraph]) {
        let mut still = Vec::new();
        let long = std::mem::take(&mut self.long);
        for idx in long {
            let first = paragraphs[idx].translation.clone();
            let new = self
                .asked
                .get(&idx)
                .and_then(|req| req.translation.clone());
            let first_clean = own_engine::style_tag_re()
                .replace_all(first.as_deref().unwrap_or(""), "");
            let new_clean = own_engine::style_tag_re()
                .replace_all(new.as_deref().unwrap_or(""), "");
            let same = same_terms(&first_clean, &new_clean);
            let ph_count = paragraphs[idx].placeholders.len();
            if let Some(ref new_str) = new
                && !new_str.is_empty()
                && lost_placeholders(Some(new_str.as_str()), ph_count)
                    <= lost_placeholders(first.as_deref(), ph_count)
                && same
            {
                paragraphs[idx].translation = Some(new_str.clone());
                if let Some(placed) = self.in_place(idx, paragraphs, None) {
                    self.placed.insert(idx, placed);
                    self.shortened += 1;
                    continue;
                }
                paragraphs[idx].translation = first;
            }
            still.push(idx);
        }
        self.long = still;
    }

    pub(super) fn spread(&mut self, paragraphs: &[TextParagraph]) {
        let long = std::mem::take(&mut self.long);
        for idx in long {
            let paragraph = &paragraphs[idx];
            let pen = &self.pens[&idx];
            let mut b = self.box_of(idx, paragraph);
            let foot = self.height + pen.font.descender() * pen.size;
            b.bottom = b.bottom.max(self.room.below(idx, paragraph, &b).min(foot));
            if b.align == Align::Left && !paragraph.in_cell {
                b.right = b.right.max(self.room.edge(idx, paragraph));
            }
            // A tall equation can intersect the first baseline while the
            // remaining paragraph box has ample space. Search locally only
            // after normal wrapping fails. Retain collision and font limits.
            let mut candidate = self.in_place(idx, paragraphs, Some(b));
            if candidate.is_none() && !paragraph.in_cell && b.align == Align::Left {
                for step in 1..=8 {
                    let delta = (step as f32) * pen.size * 0.25;
                    for (dx, dy) in [(0., delta), (delta, 0.), (delta, delta)] {
                        let shifted = BoxArea {
                            top: b.top + dy, first_x: b.first_x + dx, ..b
                        };
                        if shifted.top > shifted.bottom || shifted.first_x + pen.size >= b.right {
                            continue;
                        }
                        if let Some(p) = self.in_place(idx, paragraphs, Some(shifted)) {
                            candidate = Some(p);
                            break;
                        }
                    }
                    if candidate.is_some() { break; }
                }
            }
            // A URL or the previous paragraph can occupy the first row
            // of a hanging indent. Try the intact final row at its own
            // baseline without crossing a column or touching neighbours.
            if candidate.is_none() && !paragraph.in_cell && paragraph.lines.len() > 1 {
                let last = paragraph.lines.last().unwrap();
                let row = last.body_rect();
                if row[0] < paragraph.lines[0].body_rect()[0] && row[2] > row[0] + pen.size {
                    let tail = BoxArea {
                        align: Align::Left, first_x: row[0], rest_x: row[0], right: row[2],
                        top: last.baseline, bottom: last.baseline, ..b
                    };
                    candidate = self.in_place(idx, paragraphs, Some(tail)).filter(|placed| {
                        placed.lines.len() == 1 && placed.areas.iter().all(|a| a[0] >= row[0] - 1.0 && a[2] <= row[2] + 1.0)
                    });
                }
            }
            if let Some(placed) = candidate {
                self.room.take(idx, &placed);
                self.placed.insert(idx, placed);
                self.spread_out += 1;
            } else {
                self.left.push(idx);
            }
        }
    }

    pub(super) fn drawn(&self) -> Vec<usize> {
        self.para_indices
            .iter()
            .copied()
            .filter(|idx| self.placed.contains_key(idx))
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn write(
        &mut self,
        paragraphs: &[TextParagraph],
        ink_canvas: &mut PageCanvas,
        registry: &mut FontRegistry,
        overlays: &mut Document,
        overlay_page_id: ObjectId,
        stamps: &mut Document,
        stamp_page_id: ObjectId,
        pad: &Document,
        pad_page_id: ObjectId,
        pad_grafter: &mut Grafter,
        references: &mut References,
    ) -> Result<usize, BridgeError> {
        let mut lost = 0usize;
        for idx in self.drawn() {
            let paragraph = &paragraphs[idx];
            let raw = paragraph.translation.as_deref();
            lost += lost_placeholders(raw, paragraph.placeholders.len());
            if !paragraph.styles().is_empty() {
                self.styled += 1;
            }
            if paragraph.marked(raw.unwrap_or("")).is_none() {
                self.unstyled += 1;
            }
            self.pens[&idx].write(
                &self.placed[&idx],
                paragraph,
                ink_canvas,
                registry,
                overlays,
                overlay_page_id,
                stamps,
                stamp_page_id,
                pad,
                pad_page_id,
                pad_grafter,
                references,
            )?;
        }
        Ok(lost)
    }
}

pub(super) fn same_terms(first: &str, shorter: &str) -> bool {
    fn terms(text: &str) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for m in term_re().find_iter(text) {
            let t = m.as_str().trim_end_matches('.');
            if !t.is_empty() {
                *counts.entry(t.to_string()).or_insert(0) += 1;
            }
        }
        counts
    }
    terms(first) == terms(shorter)
}

pub(super) fn lost_placeholders(translation: Option<&str>, placeholder_count: usize) -> usize {
    let mut claims = MarkerClaims::new(placeholder_count);
    if let Some(t) = translation {
        for caps in placeholder_re().captures_iter(t) {
            let _ = claims.claim(&caps[1]);
        }
    }
    claims.errors()
}


#[cfg(test)]
mod shaping_tests {
    use super::*;

    fn paragraph() -> TextParagraph {
        let rect = [10., 5., 340., 26.];
        let span = Span {
            rect,
            text: "x".to_owned(),
            font: "Times-Roman".to_owned(),
            size: 16.,
            color: 0,
            bold: false,
            keep: false,
            baseline: 21.,
            cell: -1,
            formula: false,
            chars: vec![rect],
            ink: vec![rect],
            at: vec![(100, 210, 'x')],
        };
        let line = TextLine {
            rect,
            marker: None,
            body: vec![span],
            baseline: 21.,
            wrapped: false,
        };
        let mut p = TextParagraph::new(vec![line], rect, false);
        p.placeholders.push(Placeholder::Region(Region {
            stamp_source: None,
            rect: [45., 4., 77., 26.],
            baseline: 21.,
            size: 16.,
            chars: vec![],
            ink: vec![],
            at: vec![],
            rules: vec![],
            image_rules: vec![],
            color: [0.; 3],
        }));
        p
    }

    #[test]
    fn rtl_formula_keeps_its_baseline_and_style_and_aligns_to_the_source_right_edge() {
        let Some(path) = typeset::shaping::test_font("GoNotoKurrent-Regular.ttf") else {
            return;
        };
        let p = paragraph();
        let styled = [(
            '\u{e801}',
            path.as_path(),
            "fb".to_string(),
            [0., 0., 1.],
            true,
        )];
        let pen = Pen::new(
            &path,
            "f".to_owned(),
            [0.; 3],
            16.,
            &p,
            &styled,
            false,
            None,
        )
        .unwrap();
        let text = "שלום \u{e801}\u{e000}\u{e800} السلام";
        let regions = paragraph_regions_map(&p);
        let parts = pen.parts(10., 41., text, 8., &regions).unwrap();
        let mut stamps = Vec::new();
        for part in parts {
            if let PenPart::Formula { stamp, look, x, .. } = part {
                assert!(look.underlined);
                assert_eq!(look.colour, [0., 0., 1.]);
                assert_eq!(stamp[0], x + 8. * PAD);
                assert!((stamp[2] - stamp[0] - 16.).abs() < 0.001);
                assert_eq!([stamp[1], stamp[3]], [32.5, 43.5]);
                // Arabic is the logical suffix and the visual prefix.
                assert!((x - 10. - pen.length(" السلام", 8.)).abs() < 0.001);
                stamps.push(stamp);
            }
        }
        assert_eq!(stamps.len(), 1);
        let b = box_for(&pen, &p, Align::Left, 340., 240.);
        let placed = place_in_box(&pen, &p, text, &b, |_| true, None).unwrap();
        assert_eq!(placed.lines.len(), 1);
        assert!((placed.areas[0][2] - 340.).abs() < 0.001);
        let on_lines = place_on_lines(&pen, &p, text).unwrap();
        assert!((on_lines.areas[0][2] - 340.).abs() < 0.001);
    }

    #[test]
    fn chinese_equation_preserves_the_original_unshaped_formula_path() {
        let Some(path) = typeset::shaping::test_font("SourceHanSansCN-Regular.ttf") else {
            return;
        };
        let p = paragraph();
        let pen = Pen::new(&path, "f".to_owned(), [0.; 3], 16., &p, &[], false, None).unwrap();
        let regions = paragraph_regions_map(&p);
        let text = "根据公式 \u{e000} 可知。";
        let parts = pen.parts(10., 21., text, 16., &regions).unwrap();
        assert!(matches!(
            parts.as_slice(),
            [
                PenPart::Text { .. },
                PenPart::Formula { .. },
                PenPart::Text { .. }
            ]
        ));
        let PenPart::Formula { stamp, .. } = parts[1] else {
            unreachable!()
        };
        assert_eq!(
            stamp[0],
            10. + pen.font.text_length("根据公式 ", 16.) + PAD * 16.
        );
        assert_eq!([stamp[1], stamp[3]], [4., 26.]);
        assert!((stamp[2] - stamp[0] - 32.).abs() < 0.001);
    }
}
