//! Desktop decorations follow BabelDOC's asymmetric overlap checks. A
//! decoration is removed only with the paragraph that was actually replaced.
//! Display and inline math remains the responsibility of the formula pass.

use super::*;

#[derive(Default)]
pub(super) struct PageLayout {
    pub formulas: Vec<Rect>,
    pub protected: Vec<Rect>,
    tables: Vec<Rect>,
    titles: Vec<Rect>,
}

impl PageLayout {
    pub fn from_boxes(boxes: Vec<(String, f32, Rect)>) -> Self {
        let mut layout = Self::default();
        for (label, _, r) in boxes {
            if rect_area(r) <= 0. {
                continue;
            }
            match label.as_str() {
                "isolate_formula" => layout.formulas.push(r),
                "title" => layout.titles.push(r),
                label if shared::table_layout(label) => {
                    layout.tables.push(r);
                    layout.protected.push(r);
                }
                "figure" | "figure_text" | "figure_caption" | "figure_title" | "table_caption"
                | "table_title" | "chart_title" | "table_footnote" => {
                    layout.protected.push(r);
                }
                _ => (),
            }
        }
        layout
    }

    /// A single OCR line or glyph span can straddle an entire table edge.
    /// Ignore mere edge contact, but do not send partially covered rows.
    pub fn touches_table(&self, rect: Rect, cells: &[Rect]) -> bool {
        self.tables.iter().chain(cells).any(|&area| rect_intersects(rect, area))
    }

    pub fn inside_title(&self, rect: Rect) -> bool {
        self.titles.iter().any(|&area| fraction(rect, area) > 0.5)
    }

    pub fn inside_table(&self, rect: Rect) -> bool {
        self.tables.iter().any(|&area| fraction(rect, area) > 0.5)
    }
}

fn fraction(line: Rect, area: Rect) -> f32 {
    let size = rect_area(line);
    if size <= 0. {
        return 0.;
    }
    rect_area(rect_intersect(line, area)) / size
}

fn removable(
    line: Rect,
    body: Rect,
    protected: &[Rect],
    maths: &[Rect],
    overlap: f32,
    protection: f32,
) -> bool {
    fraction(line, body) > overlap
        && !protected.iter().any(|&r| fraction(line, r) > protection)
        && !maths.iter().any(|&r| fraction(line, r) > 0.)
}

fn additional_rule(path: &Drawing) -> Option<Rect> {
    // Horizontal rules are already in PageText::rules, including stroked
    // paths of zero geometric height. Include narrow vertical or curved strokes
    // but never treat filled figures, closed shapes or large drawings as text.
    if path.kind != "s" || path.items.is_empty() || path.close_path == Some(true) {
        return None;
    }
    let [left, top, right, bottom] = path.rect;
    if right - left >= 2.
        && bottom - top < 0.5
        && path.items.iter().all(|p| matches!(p, DrawItem::Line(_, _)))
    {
        return None;
    }
    let bound = drawing_bound(path);
    let width = bound[2] - bound[0];
    let height = bound[3] - bound[1];
    if width.min(height) > 4. || width.max(height) < 2. {
        return None;
    }
    path.items
        .iter()
        .all(|op| matches!(op, DrawItem::Line(_, _) | DrawItem::Curve(..)))
        .then_some(bound)
}

pub(super) fn needs_layout(text: &PageText) -> bool {
    crate::engine::desktop::options().is_some_and(|options| {
        !options.tables
            || (options.remove_lines
                && (!text.rules.is_empty()
                    || text.drawings.iter().any(|d| additional_rule(d).is_some())))
    })
}

pub(super) fn collect(
    paragraphs: &mut [TextParagraph],
    text: &PageText,
    layout: &PageLayout,
    overlap: f32,
    protection: f32,
) {
    let extra: Vec<_> = text.drawings.iter().filter_map(additional_rule).collect();
    if paragraphs.is_empty() || (text.rules.is_empty() && extra.is_empty()) {
        return;
    }
    let mut protected = layout.protected.clone();
    protected.extend_from_slice(&text.table_cells);
    protected.extend(
        text.bboxlog
            .iter()
            .filter(|b| matches!(b.kind, "fill-image" | "fill-imgmask" | "fill-shade"))
            .map(|b| b.bbox),
    );
    let mut maths = layout.formulas.clone();
    maths.extend(
        paragraphs
            .iter()
            .flat_map(|p| &p.lines)
            .flat_map(|l| &l.body)
            .filter(|s| s.formula)
            .map(|s| s.rect),
    );

    let mut decorations = Vec::new();
    for paragraph in paragraphs {
        let body = paragraph.rect();
        let keep = |r| removable(r, body, &protected, &maths, overlap, protection);
        decorations.clear();
        decorations.extend(text.rules.iter().filter(|rule| keep(rule.bound)).cloned());
        // Redraw only true word underlines. Other non-formula rules inside
        // the replaced text should not cut across the new glyphs.
        detect_underlines(std::slice::from_mut(paragraph), &decorations);
        paragraph.rules.clear();
        paragraph.rules.extend(decorations.iter().map(|r| r.bound));
        paragraph
            .rules
            .extend(extra.iter().copied().filter(|&r| keep(r)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_compared_to_their_own_area_and_use_strict_thresholds() {
        let line = [0., 10., 100., 11.];
        let body = [0., 0., 100., 20.];
        let half = [0., 0., 50., 20.];
        assert!(!removable(line, half, &[], &[], 0.5, 0.9));
        assert!(removable(line, half, &[], &[], 0.49, 0.9));
        assert!(removable(line, body, &[half], &[], 0.9, 0.5));
        assert!(!removable(line, body, &[half], &[], 0.9, 0.49));
        assert!(!removable(line, body, &[], &[half], 0.9, 1.0));
        assert!(!removable(line, body, &[], &[], 1.0, 0.0));
    }

    #[test]
    fn table_filter_does_not_hide_captions_or_identify_them_as_formulas() {
        let caption = [0., 0., 10., 10.];
        let cell = [0., 12., 10., 32.];
        let formula = [0., 36., 10., 48.];
        let layout = PageLayout::from_boxes(vec![
            ("figure_caption".into(), 0.8, caption),
            ("table_cell".into(), 0.99, cell),
            ("isolate_formula".into(), 0.95, formula),
        ]);
        assert!(!layout.inside_table(caption));
        assert!(layout.inside_table(cell));
        assert!(!layout.touches_table(caption, &[]));
        assert!(!layout.touches_table([0., 2., 10., 12.], &[]));
        assert!(layout.touches_table([0., 10., 100., 20.], &[]));
        assert!(PageLayout::default().touches_table(cell, &[cell]));
        assert_eq!(layout.protected, vec![caption, cell]);
        assert_eq!(layout.formulas, vec![formula]);
    }
}
