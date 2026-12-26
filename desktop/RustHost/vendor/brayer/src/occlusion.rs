//! Exclude text painted over by a subsequent solid rectangle. This is a
//! translation visibility test, not redaction. Never infer occlusion from
//! the bounding box of a curve, text clip, pattern or transparent fill.
use crate::device::PathCmd;
use crate::geom::{self, Point, Rect};
use crate::interp::{Glyph, Matrix, Trace};
use crate::pdf::Dictionary;
use crate::rule::Path;

pub(crate) fn simple_state(graphics: &Dictionary) -> bool {
    graphics
        .get(b"BM")
        .ok()
        .is_none_or(|v| matches!(v.as_name(), Ok(b"Normal" | b"Compatible")))
        && graphics
            .get(b"SMask")
            .ok()
            .is_none_or(|v| v.is_null() || matches!(v.as_name(), Ok(b"None")))
        && [b"op", b"OP"].iter().all(|k| {
            graphics
                .get(*k)
                .ok()
                .is_none_or(|v| matches!(v.as_bool(), Ok(false)))
        })
}

pub(crate) fn aligned(m: &Matrix) -> bool {
    (m[1] == 0. && m[2] == 0.) || (m[0] == 0. && m[3] == 0.)
}

fn corners(a: Point, b: Point, c: Point, d: Point) -> bool {
    (a.0 == b.0 && b.1 == c.1 && c.0 == d.0 && d.1 == a.1)
        || (a.1 == b.1 && b.0 == c.0 && c.1 == d.1 && d.0 == a.0)
}

/// A single PDF `re`, or its equivalent explicit four-corner path.
pub(crate) fn rectangle(path: &Path, ctm: &Matrix) -> Option<Rect> {
    use PathCmd::*;
    if !aligned(ctm) {
        return None;
    }
    match path.cmds() {
        [(Rect(_, _), _)] => {}
        [
            (Move(a), false),
            (Line(b), false),
            (Line(c), false),
            (Line(d), _),
            rest @ ..,
        ] if corners(*a, *b, *c, *d)
            && (rest.is_empty() || matches!(rest, [(Line(e), _)] if e == a)) => {}
        _ => return None,
    }
    let r = path.bound(ctm);
    (r.iter().all(|v| v.is_finite()) && !geom::is_empty(r)).then_some(r)
}

fn footprint(g: &Glyph) -> Rect {
    let ascent = g.metrics.ascender.unwrap_or(0.8) as f32;
    let descent = g.metrics.descender.unwrap_or(-0.2) as f32;
    let em = [
        g.advance.min(0.),
        ascent.min(descent),
        g.advance.max(0.),
        ascent.max(descent),
    ];
    geom::intersect(geom::transform(em, &g.matrix), g.scissor)
}

fn inside(r: Rect, box_: Rect) -> bool {
    r[0] >= box_[0] && r[2] <= box_[2] && r[1] >= box_[1] && r[3] <= box_[3]
}

/// First glyph *after* the fill and the area of its opaque interior.
type Cover = (usize, Rect);
const LEAF: usize = 8;

// Large tables may have a fill for every cell. Partition by position, with
// an upper limit on drawing order for each subtree. A background drawn
// before the glyph never obscures it, regardless of its size or color.
struct Node {
    envelope: Rect,
    end: usize,
    children: Option<[usize; 2]>,
    start: usize,
    len: usize,
}

impl Node {
    fn build(nodes: &mut Vec<Self>, covers: &mut [Cover], start: usize) -> usize {
        let mut envelope = geom::EMPTY;
        let mut end = 0;
        for &(at, area) in covers.iter() {
            envelope = geom::union(envelope, area);
            end = end.max(at);
        }
        let len = covers.len();
        let children = (len > LEAF).then(|| {
            let axis = usize::from(envelope[3] - envelope[1] > envelope[2] - envelope[0]);
            let middle = len / 2;
            let center = |r: &Rect| r[axis] + r[axis + 2];
            covers.select_nth_unstable_by(middle, |a, b| center(&a.1).total_cmp(&center(&b.1)));
            let (l, r) = covers.split_at_mut(middle);
            [
                Self::build(nodes, l, start),
                Self::build(nodes, r, start + middle),
            ]
        });
        nodes.push(Self {
            envelope,
            end,
            children,
            start,
            len,
        });
        nodes.len() - 1
    }

    fn hides(&self, nodes: &[Self], covers: &[Cover], index: usize, area: Rect) -> bool {
        if index >= self.end || !inside(area, self.envelope) {
            return false;
        }
        if let Some(children) = self.children {
            children
                .into_iter()
                .any(|i| nodes[i].hides(nodes, covers, index, area))
        } else {
            hidden(&covers[self.start..self.start + self.len], index, area)
        }
    }
}

fn hidden(covers: &[Cover], i: usize, area: Rect) -> bool {
    covers.iter().any(|&(end, r)| i < end && inside(area, r))
}

pub(crate) fn exclude_covered(trace: &Trace, shown: &mut [bool]) {
    let fills = &trace.opaque_fills;
    let Some(&(last, _)) = fills.last() else {
        return;
    };
    let mut nodes = Vec::new();
    let mut indexed = Vec::new();
    if fills.len() > LEAF {
        indexed.extend_from_slice(fills);
        Node::build(&mut nodes, &mut indexed, 0);
    }
    for (i, (glyph, show)) in trace.glyphs.iter().zip(shown).take(last).enumerate() {
        if !*show || glyph.vertical_advance.is_some() {
            continue;
        }
        let area = footprint(glyph);
        if geom::is_empty(area) {
            continue;
        }
        if let Some(root) = nodes.last() {
            *show = !root.hides(&nodes, &indexed, i, area);
        } else {
            *show = !hidden(fills, i, area);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::Tracer;
    use crate::pdf::{Document, Object, edit};

    #[test]
    fn solid_fill_only_masks_earlier_text_inside_the_rectangle() {
        let mut doc = Document::new();
        let page = edit::new_page(&mut doc, 300., 360.).unwrap();
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        let mut fonts = Dictionary::new();
        fonts.set("F", doc.add_object(font));
        let mut effects = Dictionary::new();
        let mut translucent = Dictionary::new();
        translucent.set("ca", Object::Real(0.3));
        effects.set("Translucent", doc.add_object(translucent));
        let mut blend = Dictionary::new();
        blend.set("BM", Object::Name(b"Multiply".to_vec()));
        effects.set("Blend", doc.add_object(blend));
        let mut res = Dictionary::new();
        res.set("Font", fonts);
        res.set("ExtGState", effects);
        doc.get_dictionary_mut(page).unwrap().set("Resources", res);

        // The first line is overpainted. The next is painted on top of
        // the same box. The rest must survive clips, highlights and rules.
        doc.change_page_content(
            page,
            br"
            BT /F 12 Tf 30 320 Td (Secret) Tj ET
            q 1 g 20 310 180 30 re f Q
            BT /F 12 Tf 30 320 Td (Public) Tj ET
            BT /F 12 Tf 30 280 Td (Highlight) Tj ET
            q /Translucent gs 1 1 0 rg 20 270 180 30 re f Q
            BT /F 12 Tf 30 240 Td (Blend) Tj ET
            q /Blend gs 1 g 20 230 180 30 re f Q
            BT /F 12 Tf 30 200 Td (Clip) Tj ET
            q 220 190 60 30 re W n 0 180 300 40 re f Q
            BT /F 12 Tf 30 160 Td (Triangle) Tj ET
            q 20 150 m 190 190 l 190 150 l h f Q
            BT /F 12 Tf 30 120 Td (Underline) Tj ET
            q 28 118 160 1 re f Q
            BT /F 12 Tf 30 80 Td (Outline) Tj ET
            q 25 70 100 40 re S Q
            BT /F 12 Tf 30 40 Td (Obscured) Tj ET
            q 0 g 20 20 m 20 70 l 160 70 l 160 20 l h B Q
        "
            .to_vec(),
        )
        .unwrap();
        let trace = Tracer::new(&doc).page(page);
        let mut shown = vec![true; trace.glyphs.len()];
        exclude_covered(&trace, &mut shown);
        let visible: String = trace
            .glyphs
            .iter()
            .zip(shown)
            .filter_map(|(g, visible)| visible.then(|| char::from_u32(g.code)).flatten())
            .collect();
        assert_eq!(visible, "PublicHighlightBlendClipTriangleUnderlineOutline");
        assert_eq!(trace.glyphs.len(), visible.len() + "SecretObscured".len());
    }

    #[test]
    fn indexed_visibility_matches_a_full_search_in_dense_tables() {
        let mut boxes = vec![];
        for i in 1..=1600 {
            let x = ((i * 7) % 37) as f32;
            let y = ((i * 131) % 89) as f32;
            boxes.push((i, [x, y, x + 2., y + 1.5]));
        }
        let mut nodes = vec![];
        let root = Node::build(&mut nodes, &mut boxes, 0);
        for i in 0..=1750 {
            let x = ((i * 23) % 39) as f32;
            let y = ((i * 3) % 90) as f32;
            let area = [x + 0.01, y, x + 0.71, y + 0.5];
            assert_eq!(
                nodes[root].hides(&nodes, &boxes, i, area),
                hidden(&boxes, i, area)
            );
        }
    }
}
