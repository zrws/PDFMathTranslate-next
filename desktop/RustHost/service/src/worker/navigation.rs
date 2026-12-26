//! Rebuild links, outlines and page labels after selection, grafting and imposition.
//! Never copy a reference into the source page tree. Only static destinations
//! and ordinary web/mail links are supported. Action chains, embedded scripts,
//! local file launches and references to omitted pages are not transferred.
use anyhow::{Context, Result, ensure};
use brayer::{
    interp::page_box,
    pdf::{Dictionary, Document, Object, ObjectId, edit::destination_matrix},
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

mod anchors;

type Rect = [f32; 4];
const MAX_ITEMS: usize = 65_536;
const MAX_DEPTH: usize = 32;

fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    Some(doc.dereference(d.get(key).ok()?).ok()?.1)
}

fn text(obj: &Object) -> Option<Object> {
    let value = obj.as_str().ok()?;
    (value.len() <= 16_384).then(|| obj.clone())
}

fn catalog(doc: &Document) -> Option<&Dictionary> {
    get(doc, &doc.trailer, b"Root")?.as_dict().ok()
}

/// Walk the zero-based page-label number tree without copying /Kids or any
/// source references. A malformed label tree must not abort a translation.
fn label_rules(source: &Document) -> Option<BTreeMap<usize, &Dictionary>> {
    let tree = catalog(source)?.get(b"PageLabels").ok()?;
    let mut stack = vec![(tree, 0)];
    let mut seen = HashSet::new();
    let mut budget = 4 * MAX_ITEMS;
    let mut labels = BTreeMap::new();
    while let Some((node, depth)) = stack.pop() {
        budget = budget.checked_sub(1)?;
        let Ok((id, Object::Dictionary(node))) = source.dereference(node) else {
            continue;
        };
        if depth >= MAX_DEPTH || id.is_some_and(|n| !seen.insert(n)) {
            continue;
        }
        if let Some(Object::Array(numbers)) = get(source, node, b"Nums") {
            for pair in numbers.as_chunks::<2>().0 {
                budget = budget.checked_sub(1)?;
                if let Ok((_, Object::Integer(n))) = source.dereference(&pair[0])
                    && let Ok(start) = usize::try_from(*n)
                    && let Ok((_, Object::Dictionary(rule))) = source.dereference(&pair[1])
                {
                    labels.insert(start, rule);
                }
            }
        }
        if let Some(Object::Array(kids)) = get(source, node, b"Kids") {
            if kids.len() > budget.saturating_sub(stack.len()) {
                return None;
            }
            stack.extend(kids.iter().map(|node| (node, depth + 1)));
        }
    }
    labels.contains_key(&0).then_some(labels)
}

/// A spread represents one original label. Alternating pages retain the
/// same label on both copies. Emit a new rule only when the previous one
/// would not produce the correct number (including gaps in sparse selections).
fn page_labels(source: &Document, order: &[usize], step: usize) -> Option<Dictionary> {
    let rules = label_rules(source)?;
    let mut numbers = Vec::new();
    let mut previous = None;
    let mut prefix_budget = 8_usize * 1024 * 1024;
    for (pos, &number) in order.iter().enumerate() {
        let page = number.checked_sub(1)?;
        let (&start, &rule) = rules.range(..=page).next_back()?;
        let style = get(source, rule, b"S").and_then(|s| s.as_name().ok());
        if let Some(style) = style
            && !matches!(style, b"D" | b"R" | b"r" | b"A" | b"a")
        {
            return None;
        }
        for side in 0..step {
            let continuous = previous.is_some_and(|(index, anchor)| {
                anchor == start && (style.is_none() || index + 1 == page)
            });
            previous = Some((page, start));
            if continuous {
                continue;
            }
            let mut label = Dictionary::new();
            if let Some(prefix) = get(source, rule, b"P") {
                prefix_budget = prefix_budget.checked_sub(prefix.as_str().ok()?.len())?;
                label.set("P", text(prefix)?);
            }
            if let Some(style) = style {
                let first = get(source, rule, b"St")
                    .and_then(|v| v.as_i64().ok())
                    .unwrap_or(1)
                    .max(1);
                let value = first.checked_add(i64::try_from(page - start).ok()?)?;
                label.set("S", Object::Name(style.to_vec()));
                label.set("St", value);
            }
            numbers.push(Object::Integer(i64::try_from(pos * step + side).ok()?));
            numbers.push(Object::Dictionary(label));
        }
    }
    let mut labels = Dictionary::new();
    labels.set("Nums", Object::Array(numbers));
    (!order.is_empty()).then_some(labels)
}

fn name_tree(src: &Document) -> HashMap<&[u8], &Object> {
    let mut names = HashMap::new();
    let Some(root) = catalog(src) else {
        return names;
    };
    if let Some(Object::Dictionary(old)) = get(src, root, b"Dests") {
        names.extend(old.iter().take(MAX_ITEMS).filter(|(k, _)| k.len() <= 4096));
    }
    let Some(Object::Dictionary(dict)) = get(src, root, b"Names") else {
        return names;
    };
    let Ok(tree) = dict.get(b"Dests") else {
        return names;
    };
    let mut stack = vec![tree];
    let mut seen = HashSet::new();
    let mut budget = MAX_ITEMS;
    while let Some(node) = stack.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let Ok((id, Object::Dictionary(node))) = src.dereference(node) else {
            continue;
        };
        if id.is_some_and(|n| !seen.insert(n)) {
            continue;
        }
        if let Some(Object::Array(data)) = get(src, node, b"Names") {
            for pair in data.as_chunks::<2>().0.iter().take(budget) {
                budget -= 1;
                if let Ok(key) = pair[0].as_str()
                    && key.len() <= 4096
                {
                    names.insert(key, &pair[1]);
                }
            }
        }
        if let Some(Object::Array(kids)) = get(src, node, b"Kids") {
            stack.extend(kids.iter().take(budget.saturating_sub(stack.len())));
        }
    }
    names
}

#[derive(Clone, Copy)]
struct Placement {
    id: ObjectId,
    scale: f32,
    x: f32,
    y: f32,
    bounds: Rect,
}

impl Placement {
    fn new(id: ObjectId, from: Rect, rect: Rect) -> Option<Self> {
        let sw = from[2] - from[0];
        let sh = from[3] - from[1];
        let w = rect[2] - rect[0];
        let h = rect[3] - rect[1];
        let scale = (w / sw).min(h / sh);
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        Some(Self {
            id,
            scale,
            bounds: rect,
            x: rect[0] + (w - sw * scale) * 0.5 - scale * from[0],
            y: rect[1] + (h - sh * scale) * 0.5 - scale * from[1],
        })
    }
    fn x(self, x: f32) -> f32 {
        (self.scale * x + self.x).clamp(self.bounds[0], self.bounds[2])
    }
    fn y(self, y: f32) -> f32 {
        (self.scale * y + self.y).clamp(self.bounds[1], self.bounds[3])
    }

    fn rect(self, value: &Object) -> Option<Object> {
        let [a, b, c, d] = value.as_array().ok()? else {
            return None;
        };
        let (x1, y1) = (self.x(a.as_float().ok()?), self.y(b.as_float().ok()?));
        let (x2, y2) = (self.x(c.as_float().ok()?), self.y(d.as_float().ok()?));
        if x1 == x2 || y1 == y2 || ![x1, y1, x2, y2].iter().all(|x| x.is_finite()) {
            return None;
        }
        Some(Object::Array(
            [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)]
                .into_iter()
                .map(Object::Real)
                .collect(),
        ))
    }
}

struct Navigation<'a> {
    source: &'a Document,
    names: HashMap<&'a [u8], &'a Object>,
    pages: HashMap<ObjectId, Placement>,
}

/// A baked quarter turn may swap the axes. A missing coordinate stays
/// unspecified on its *new* axis, e.g. /FitH becomes /FitV after a 90° turn.
fn rotated_point(
    [a, b, c, d, tx, ty]: [f32; 6],
    x: Option<f32>,
    y: Option<f32>,
) -> (Option<f32>, Option<f32>) {
    let axis = |u: f32, v: f32, offset: f32| {
        if u != 0. {
            x.map(|n| n * u + offset)
        } else {
            y.map(|n| n * v + offset)
        }
        .filter(|v| v.is_finite())
    };
    (axis(a, c, tx), axis(b, d, ty))
}

impl Navigation<'_> {
    fn destination(&self, initial: &Object) -> Option<Object> {
        let mut current = initial;
        for _ in 0..8 {
            current = self.source.dereference(current).ok()?.1;
            match current {
                Object::String(key, _) | Object::Name(key) if key.len() <= 4096 => {
                    current = self.names.get(key.as_slice())?
                }
                Object::Dictionary(dict) => current = dict.get(b"D").ok()?,
                Object::Array(parts) => {
                    let target = parts.first()?.as_reference().ok()?;
                    let page = *self.pages.get(&target)?;
                    let matrix = destination_matrix(self.source, target);
                    let arg = |i: usize| Some(self.source.dereference(parts.get(i)?).ok()?.1);
                    let kind = arg(1)?.as_name().ok()?;
                    let number = |i| arg(i)?.as_float().ok().filter(|v| v.is_finite());
                    let (x, y) = match kind {
                        b"XYZ" => rotated_point(matrix, number(2), number(3)),
                        b"FitH" | b"FitBH" => rotated_point(matrix, None, number(2)),
                        b"FitV" | b"FitBV" => rotated_point(matrix, number(2), None),
                        b"FitR" => {
                            let (x1, y1) = rotated_point(matrix, number(2), number(3));
                            let (x2, y2) = rotated_point(matrix, number(4), number(5));
                            (Some(x1?.min(x2?)), Some(y1?.max(y2?)))
                        }
                        b"Fit" | b"FitB" => (None, None),
                        _ => return None,
                    };
                    let zoom = (kind == b"XYZ")
                        .then(|| number(4).filter(|z| *z >= 0.))
                        .flatten();
                    return Some(Object::Array(vec![
                        Object::Reference(page.id),
                        Object::Name(b"XYZ".to_vec()),
                        Object::Real(x.map_or(page.bounds[0], |x| page.x(x))),
                        Object::Real(y.map_or(page.bounds[3], |y| page.y(y))),
                        zoom.map_or(Object::Null, Object::Real),
                    ]));
                }
                _ => return None,
            }
        }
        None
    }

    fn action(&self, source: &Dictionary, out: &mut Dictionary) -> Option<()> {
        if let Ok(dest) = source.get(b"Dest") {
            out.set("Dest", self.destination(dest)?);
            return Some(());
        }
        let action = get(self.source, source, b"A")?.as_dict().ok()?;
        match get(self.source, action, b"S")?.as_name().ok()? {
            b"GoTo" => out.set("Dest", self.destination(action.get(b"D").ok()?)?),
            b"URI" => {
                let value = text(get(self.source, action, b"URI")?)?;
                let url = value.as_str().ok()?;
                if url.iter().any(|c| c.is_ascii_control())
                    || ![b"https://".as_slice(), b"http://", b"mailto:"]
                        .iter()
                        .any(|start| {
                            url.get(..start.len())
                                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(start))
                        })
                {
                    return None;
                }
                let mut action = Dictionary::new();
                action.set("S", Object::Name(b"URI".to_vec()));
                action.set("URI", value);
                out.set("A", action);
            }
            _ => return None,
        }
        Some(())
    }

    fn links(
        &self,
        output: &mut Document,
        page_ids: &[ObjectId],
        translated: bool,
        layout: &Layout<'_>,
    ) -> Result<()> {
        let mut budget = MAX_ITEMS;
        for (index, &id) in page_ids.iter().enumerate() {
            let Some(place) = self.pages.get(&id) else {
                continue;
            };
            let Some(Object::Array(annots)) =
                get(self.source, self.source.get_dictionary(id)?, b"Annots")
            else {
                continue;
            };
            let rendered = translated && layout.rendered.get(index) == Some(&true);
            let mut links = Vec::new();
            let mut exact = Vec::new();
            for (ordinal, entry) in annots.iter().take(budget).enumerate() {
                budget -= 1;
                let Ok((_, Object::Dictionary(d))) = self.source.dereference(entry) else {
                    continue;
                };
                if !matches!(get(self.source, d, b"Subtype"), Some(Object::Name(name)) if name == b"Link")
                {
                    continue;
                }
                let Some(rect) = get(self.source, d, b"Rect").and_then(|v| place.rect(v)) else {
                    continue;
                };
                let mut link = Dictionary::new();
                if self.action(d, &mut link).is_none() {
                    continue;
                }
                link.set("Type", Object::Name(b"Annot".to_vec()));
                link.set("Subtype", Object::Name(b"Link".to_vec()));
                link.set("Rect", rect);
                link.set("Border", Object::Array(vec![Object::Integer(0); 3]));
                if rendered {
                    exact.push(if link.has(b"Dest") {
                        layout.positions.rect(index + 1, ordinal, place.bounds)
                    } else {
                        None
                    });
                }
                links.push(link);
            }
            if !links.is_empty() {
                if rendered {
                    super::check(layout.cancel)?;
                    anchors::align(self.source, id, output, *place, &mut links, &exact);
                }
                let links: Vec<_> = links
                    .into_iter()
                    .map(|link| Object::Reference(output.add_object(link)))
                    .collect();
                let dict = output.get_dictionary_mut(place.id)?;
                if let Ok(Object::Array(existing)) = dict.get_mut(b"Annots") {
                    existing.extend(links);
                } else {
                    dict.set("Annots", Object::Array(links));
                }
            }
            if budget == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Rebuild the doubly-linked tree and its visible counts. A chapter with
    /// no included page is pruned unless it is needed to group a kept child.
    fn siblings(
        &self,
        output: &mut Document,
        mut next: Option<ObjectId>,
        parent: ObjectId,
        seen: &mut HashSet<ObjectId>,
        depth: usize,
    ) -> Result<usize> {
        if depth >= MAX_DEPTH {
            return Ok(0);
        }
        let mut prev = None;
        let mut count = 0;
        while let Some(id) = next {
            if seen.len() >= MAX_ITEMS || !seen.insert(id) {
                break;
            }
            let Ok(d) = self.source.get_dictionary(id) else {
                break;
            };
            let reference = |key: &[u8]| d.get(key).ok()?.as_reference().ok();
            next = reference(b"Next");
            let Some(title) = get(self.source, d, b"Title").and_then(text) else {
                continue;
            };
            let mut item = Dictionary::new();
            item.set("Title", title);
            let has_action = self.action(d, &mut item).is_some();
            let first = reference(b"First");
            if !has_action && first.is_none() {
                continue;
            }
            item.set("Parent", parent);
            if let Some(style @ 1..=3) = d.get_int(b"F") {
                item.set("F", style);
            }
            let new = output.add_object(item);
            let visible = self.siblings(output, first, new, seen, depth + 1)?;
            if !has_action && visible == 0 {
                continue;
            }
            if visible > 0 {
                let expanded = d.get_int(b"Count").unwrap_or(0) >= 0;
                let value = if expanded {
                    count += visible;
                    visible as i64
                } else {
                    -(visible as i64)
                };
                output.get_dictionary_mut(new)?.set("Count", value);
            }
            if let Some(old) = prev {
                output.get_dictionary_mut(old)?.set("Next", new);
                output.get_dictionary_mut(new)?.set("Prev", old);
            } else {
                output.get_dictionary_mut(parent)?.set("First", new);
            }
            count += 1;
            prev = Some(new);
        }
        if let Some(last) = prev {
            output.get_dictionary_mut(parent)?.set("Last", last);
        }
        Ok(count)
    }

    fn outline(&self, output: &mut Document) -> Result<()> {
        let Some(root) = catalog(self.source) else {
            return Ok(());
        };
        let Some(Object::Dictionary(tree)) = get(self.source, root, b"Outlines") else {
            return Ok(());
        };
        let first = tree.get(b"First").ok().and_then(|o| o.as_reference().ok());
        let mut outlines = Dictionary::new();
        outlines.set("Type", Object::Name(b"Outlines".to_vec()));
        let parent = output.add_object(outlines);
        let n = self.siblings(output, first, parent, &mut HashSet::new(), 0)?;
        if n > 0 {
            output.get_dictionary_mut(parent)?.set("Count", n as i64);
            let id = output.trailer.get(b"Root")?.as_reference()?;
            let dst = output.get_dictionary_mut(id)?;
            dst.set("Outlines", parent);
            if matches!(get(self.source, root, b"PageMode"), Some(Object::Name(name)) if name == b"UseOutlines")
            {
                dst.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
            }
        }
        Ok(())
    }
}

fn metadata(source: &Document, output: &mut Document) {
    let mut info = Dictionary::new();
    if let Some(Object::Dictionary(old)) = get(source, &source.trailer, b"Info") {
        for key in [
            "Title",
            "Subject",
            "Keywords",
            "Author",
            "Creator",
            "CreationDate",
        ] {
            if let Some(value) = get(source, old, key.as_bytes()).and_then(text) {
                info.set(key, value);
            }
        }
    }
    info.set(
        "Producer",
        Object::string_literal(
            concat!("PDFMathTranslate ", env!("CARGO_PKG_VERSION"), " (Rust)").as_bytes(),
        ),
    );
    let id = output.add_object(info);
    output.trailer.set("Info", id);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Mono,
    Spread,
    Alternating,
}

/// Private layout results, never read from PDF attributes or model output.
/// Keys use the original one-based page and unfiltered zero-based /Annots index.
#[derive(Default)]
pub(super) struct Positions(HashMap<(usize, usize), Option<Rect>>);

impl Positions {
    pub fn record(&mut self, number: usize, rows: Vec<(usize, Rect)>) {
        for (ordinal, r) in rows {
            let key = (number, ordinal);
            if let Some(existing) = self.0.get_mut(&key) {
                // Split, repeated or otherwise ambiguous records need fallback.
                *existing = None;
            } else if self.0.len() < MAX_ITEMS && ordinal < MAX_ITEMS {
                self.0.insert(key, Some(r));
            }
        }
    }

    fn rect(
        &self,
        number: usize,
        ordinal: usize,
        [left, bottom, right, top]: Rect,
    ) -> Option<Rect> {
        let &[x0, y0, x1, y1] = self.0.get(&(number, ordinal))?.as_ref()?;
        if !(0. <= x0 && x0 < x1 && x1 <= right - left && 0. <= y0 && y0 < y1 && y1 <= top - bottom)
        {
            return None;
        }
        // Layout uses top-left single-page points. PDF /Rect uses bottom-left
        // coordinates in the actual destination page (including the spread offset).
        Some([left + x0, top - y1, left + x1, top - y0])
    }
}

pub(super) struct Layout<'a> {
    pub format: Format,
    pub translated_first: bool,
    pub rendered: &'a [bool],
    pub positions: &'a Positions,
    pub cancel: &'a AtomicBool,
}

/// Column zero is always the first displayed column, independent of whether
/// source or translation appears first. A link keeps the reader on its side.
pub(super) fn restore(
    source: &Document,
    originals: &[ObjectId],
    order: &[usize],
    output: &mut Document,
    layout: Layout<'_>,
) -> Result<()> {
    let format = layout.format;
    let targets: Vec<_> = output.get_pages().into_values().collect();
    let step = if format == Format::Alternating { 2 } else { 1 };
    ensure!(targets.len() == order.len() * step, "输出导航页数不一致");
    metadata(source, output);
    if let Some(labels) = page_labels(source, order, step) {
        let root = output.trailer.get(b"Root")?.as_reference()?;
        output.get_dictionary_mut(root)?.set("PageLabels", labels);
    }
    let mut nav = Navigation {
        source,
        names: name_tree(source),
        pages: HashMap::with_capacity(order.len()),
    };
    for side in 0..if format == Format::Mono { 1 } else { 2 } {
        nav.pages.clear();
        for (pos, &number) in order.iter().enumerate() {
            let src = *originals
                .get(number.wrapping_sub(1))
                .context("无效的原始页码")?;
            let dst = targets[pos * step + side * (step - 1)];
            let (mut rect, _) = page_box(output, dst);
            if format == Format::Spread {
                let mid = (rect[0] + rect[2]) * 0.5;
                if side == 0 {
                    rect[2] = mid;
                } else {
                    rect[0] = mid;
                }
            }
            if let Some(place) = Placement::new(dst, page_box(source, src).0, rect) {
                nav.pages.insert(src, place);
            }
        }
        let translated = format == Format::Mono || (side == 0) == layout.translated_first;
        nav.links(output, originals, translated, &layout)?;
        if side == 0 {
            nav.outline(output)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brayer::pdf::edit::{new_page, rotate_and_bake};

    #[test]
    fn page_labels_follow_sparse_selection_and_alternating_duplicates() -> Result<()> {
        let mut doc = Document::new();
        assert!(page_labels(&doc, &[1], 1).is_none());
        let mut front = Dictionary::new();
        front.set("S", Object::Name(b"r".to_vec()));
        let mut chapter = Dictionary::new();
        chapter.set("P", Object::string_literal(b"A-"));
        chapter.set("S", Object::Name(b"D".to_vec()));
        chapter.set("St", 7_i64);
        chapter.set("AA", Object::string_literal(b"not a label"));
        let mut appendix = Dictionary::new();
        appendix.set("P", Object::string_literal(b"End"));
        let mut leaf = Dictionary::new();
        leaf.set(
            "Nums",
            Object::Array(vec![
                0.into(),
                front.into(),
                2.into(),
                doc.add_object(chapter).into(),
                7.into(),
                appendix.into(),
            ]),
        );
        let leaf = doc.add_object(leaf);
        let tree = doc.reserve_object_id();
        let mut branch = Dictionary::new();
        branch.set("Kids", Object::Array(vec![tree.into(), leaf.into()]));
        doc.set_object(tree, branch);
        let root = doc.trailer.get(b"Root")?.as_reference()?;
        doc.get_dictionary_mut(root)?.set("PageLabels", tree);
        let expected = [
            (
                &[2, 3, 4, 6, 8][..],
                1,
                vec![(0, 2), (1, 7), (3, 10), (4, 0)],
            ),
            (
                &[2, 3, 4, 6, 8][..],
                2,
                vec![
                    (0, 2),
                    (1, 2),
                    (2, 7),
                    (3, 7),
                    (5, 8),
                    (6, 10),
                    (7, 10),
                    (8, 0),
                ],
            ),
            (&[6][..], 1, vec![(0, 10)]),
            (&[6][..], 2, vec![(0, 10), (1, 10)]),
        ];
        for (order, step, expected) in expected {
            let labels = page_labels(&doc, order, step).unwrap();
            let numbers = labels.get(b"Nums")?.as_array()?;
            assert_eq!(numbers.len(), 2 * expected.len());
            for (pair, (index, value)) in numbers.as_chunks::<2>().0.iter().zip(expected) {
                assert_eq!(pair[0].as_i64()?, index);
                let rule = pair[1].as_dict()?;
                assert_eq!(rule.get_int(b"St").unwrap_or(0), value);
                assert!(!rule.has(b"AA"));
                if value >= 7 {
                    assert_eq!(rule.get(b"P")?.as_str()?, b"A-");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn baked_destination_uses_target_rotation_before_spread() -> Result<()> {
        for (turn, expected) in [
            (0, [90., 300.]),
            (90, [300., 230.]),
            (180, [230., 180.]),
            (270, [180., 90.]),
        ] {
            let mut src = Document::new();
            let target = new_page(&mut src, 320., 480.)?;
            rotate_and_bake(&mut src, target, turn)?;
            // Auto-orientation and its inverse must not lose the original
            // /Rotate transform or apply it twice.
            rotate_and_bake(&mut src, target, 90)?;
            rotate_and_bake(&mut src, target, 270)?;
            let rect = page_box(&src, target).0;
            let w = rect[2];
            let place = Placement::new((42, 0), rect, [w, 0., 2. * w, rect[3]]).unwrap();
            let nav = Navigation {
                source: &src,
                names: HashMap::new(),
                pages: HashMap::from([(target, place)]),
            };
            let xyz = nav
                .destination(&Object::Array(vec![
                    target.into(),
                    Object::Name(b"XYZ".to_vec()),
                    90.into(),
                    300.into(),
                    Object::Real(1.5),
                ]))
                .unwrap();
            let parts = xyz.as_array()?;
            assert_eq!(parts[0].as_reference()?, (42, 0));
            assert_eq!(parts[2].as_float()?, w + expected[0]);
            assert_eq!(parts[3].as_float()?, expected[1]);
            assert_eq!(parts[4].as_float()?, 1.5);
        }
        Ok(())
    }

    #[test]
    fn rotated_fit_destinations_preserve_missing_axes_and_bound_rectangles() -> Result<()> {
        let mut src = Document::new();
        let target = new_page(&mut src, 320., 480.)?;
        src.get_dictionary_mut(target)?.set(
            "CropBox",
            Object::Array(vec![10.into(), 20.into(), 300.into(), 430.into()]),
        );
        rotate_and_bake(&mut src, target, 90)?;
        let crop = page_box(&src, target).0;
        assert_eq!(crop, [20., 20., 430., 310.]);
        let place = Placement::new((42, 0), crop, [410., 0., 820., 290.]).unwrap();
        let nav = Navigation {
            source: &src,
            names: HashMap::new(),
            pages: HashMap::from([(target, place)]),
        };
        for (kind, args, x, y) in [
            ("FitH", vec![300], 690., 290.),
            ("FitV", vec![90], 410., 210.),
            ("FitR", vec![90, 260, 125, 300], 650., 210.),
            ("FitB", vec![], 410., 290.),
        ] {
            let mut parts = vec![target.into(), Object::Name(kind.as_bytes().to_vec())];
            parts.extend(args.into_iter().map(Object::Integer));
            let result = nav.destination(&Object::Array(parts)).unwrap();
            let dest = result.as_array()?;
            assert_eq!(dest[2].as_float()?, x, "{kind}");
            assert_eq!(dest[3].as_float()?, y, "{kind}");
        }
        Ok(())
    }

    #[test]
    fn restore_remaps_links_and_discards_active_actions_and_broken_destinations() -> Result<()> {
        let mut src = Document::new();
        let src_id = new_page(&mut src, 300., 400.)?;
        let skipped = new_page(&mut src, 300., 400.)?;
        let target = new_page(&mut src, 300., 400.)?;
        let root = src.trailer.get(b"Root")?.as_reference()?;
        let dest = Object::Array(vec![
            target.into(),
            Object::Name(b"XYZ".to_vec()),
            20.into(),
            370.into(),
            Object::Null,
        ]);
        let section = Object::string_literal(b"section");
        let mut tree = Dictionary::new();
        tree.set("Names", Object::Array(vec![section.clone(), dest.clone()]));
        let mut names = Dictionary::new();
        names.set("Dests", tree);
        src.get_dictionary_mut(root)?.set("Names", names);
        let mut outline = Dictionary::new();
        outline.set("Title", Object::string_literal(b"Part two"));
        outline.set("Dest", section.clone());
        let bookmark = src.add_object(outline);
        // A malformed loop must not cause infinite traversal or duplicate output.
        src.get_dictionary_mut(bookmark)?.set("Next", bookmark);
        let mut toc = Dictionary::new();
        toc.set("First", bookmark);
        src.get_dictionary_mut(root)?.set("Outlines", toc);
        let mut link = Dictionary::new();
        link.set("Subtype", Object::Name(b"Link".to_vec()));
        link.set(
            "Rect",
            Object::Array(vec![10.into(), 20.into(), 100.into(), 80.into()]),
        );
        let mut internal = link.clone();
        internal.set("Dest", section);
        let mut omitted = link.clone();
        omitted.set(
            "Dest",
            Object::Array(vec![skipped.into(), Object::Name(b"Fit".to_vec())]),
        );
        let mut url = Dictionary::new();
        url.set("S", Object::Name(b"URI".to_vec()));
        url.set("URI", Object::string_literal(b"https://example.org/paper"));
        url.set("Next", bookmark);
        let mut web = link.clone();
        web.set("A", url);
        let mut unsafe_action = Dictionary::new();
        unsafe_action.set("S", Object::Name(b"Launch".to_vec()));
        link.set("A", unsafe_action);
        let annots = [internal, omitted, web, link]
            .into_iter()
            .map(|a| src.add_object(a).into())
            .collect();
        src.get_dictionary_mut(src_id)?
            .set("Annots", Object::Array(annots));

        for format in [Format::Mono, Format::Spread, Format::Alternating] {
            let mut out = Document::new();
            let width = if format == Format::Spread { 600. } else { 300. };
            for _ in 0..if format == Format::Alternating { 4 } else { 2 } {
                new_page(&mut out, width, 400.)?;
            }
            restore(
                &src,
                &[src_id, skipped, target],
                &[1, 3],
                &mut out,
                Layout {
                    format,
                    translated_first: false,
                    rendered: &[true, false, true],
                    positions: &Positions::default(),
                    cancel: &AtomicBool::new(false),
                },
            )?;
            let mut buf = Vec::new();
            out.save_compact_to(&mut buf)?;
            let output = Document::load_mem(&buf)?;
            let ids: Vec<_> = output.get_pages().into_values().collect();
            let first = output.get_dictionary(ids[0])?;
            let annots = first.get(b"Annots")?.as_array()?;
            assert_eq!(annots.len(), if format == Format::Spread { 4 } else { 2 });
            let page = if format == Format::Alternating { 2 } else { 1 };
            let internal = output.dereference(&annots[0])?.1.as_dict()?;
            assert_eq!(
                internal.get(b"Dest")?.as_array()?[0].as_reference()?,
                ids[page]
            );
            let web = output
                .dereference(&annots[1])?
                .1
                .as_dict()?
                .get(b"A")?
                .as_dict()?;
            assert_eq!(web.get(b"URI")?.as_str()?, b"https://example.org/paper");
            assert!(!web.has(b"Next"));
            let outline = get(&output, catalog(&output).unwrap(), b"Outlines")
                .unwrap()
                .as_dict()?;
            assert_eq!(outline.get_int(b"Count"), Some(1));
            let title = get(&output, outline, b"First").unwrap().as_dict()?;
            assert_eq!(title.get(b"Title")?.as_str()?, b"Part two");
            assert_eq!(
                title.get(b"Dest")?.as_array()?[0].as_reference()?,
                ids[page]
            );
            if format == Format::Spread {
                let right = output.dereference(&annots[2])?.1.as_dict()?;
                assert_eq!(right.get(b"Rect")?.as_array()?[0].as_float()?, 310.);
                assert_eq!(right.get(b"Dest")?.as_array()?[2].as_float()?, 320.);
            } else if format == Format::Alternating {
                let annots = output.get_dictionary(ids[1])?.get(b"Annots")?.as_array()?;
                let right = output.dereference(&annots[0])?.1.as_dict()?;
                assert_eq!(right.get(b"Dest")?.as_array()?[0].as_reference()?, ids[3]);
            }
        }
        Ok(())
    }

    fn reference_page(doc: &mut Document, width: f32, text: &str) -> Result<ObjectId> {
        use brayer::pdf::Stream;
        let id = new_page(doc, width, 200.)?;
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        font.set("FirstChar", 0);
        font.set("LastChar", 127);
        font.set("Widths", Object::Array(vec![500.into(); 128]));
        let mut fonts = Dictionary::new();
        fonts.set("F", font);
        let mut resources = Dictionary::new();
        resources.set("Font", fonts);
        let stream = doc.add_object(Stream::new(
            Dictionary::new(),
            format!("BT /F 10 Tf {text} ET").into_bytes(),
        ));
        let page = doc.get_dictionary_mut(id)?;
        page.set("Resources", resources);
        page.set("Contents", stream);
        Ok(id)
    }

    fn reference(id: ObjectId, x: i64, y: i64) -> Dictionary {
        let mut link = Dictionary::new();
        link.set("Subtype", Object::Name(b"Link".to_vec()));
        link.set(
            "Dest",
            Object::Array(vec![id.into(), Object::Name(b"Fit".to_vec())]),
        );
        link.set(
            "Rect",
            Object::Array(vec![
                x.into(),
                (y - 2).into(),
                (x + 15).into(),
                (y + 8).into(),
            ]),
        );
        link
    }

    #[test]
    fn translated_reference_rect_moves_only_on_selected_translated_side() -> Result<()> {
        let mut src = Document::new();
        let s = reference_page(&mut src, 200., "40 120 Td ((2.7)) Tj")?;
        let link = src.add_object(reference(s, 45, 120));
        src.get_dictionary_mut(s)?
            .set("Annots", Object::Array(vec![link.into()]));
        for format in [Format::Mono, Format::Spread, Format::Alternating] {
            for first in [false, true] {
                for selected in [false, true] {
                    let mut out = Document::new();
                    // Put a matching number at a different spot on *both*
                    // sides. Only the selected translation may ever be changed.
                    let page = if format == Format::Spread {
                        reference_page(&mut out, 400., "80 140 Td ((2.7)) Tj 200 0 Td ((2.7)) Tj")?
                    } else {
                        reference_page(&mut out, 200., "80 140 Td ((2.7)) Tj")?
                    };
                    if format == Format::Alternating {
                        reference_page(&mut out, 200., "80 140 Td ((2.7)) Tj")?;
                    }
                    restore(
                        &src,
                        &[s],
                        &[1],
                        &mut out,
                        Layout {
                            format,
                            translated_first: first,
                            rendered: &[selected],
                            positions: &Positions::default(),
                            cancel: &AtomicBool::new(false),
                        },
                    )?;
                    let ids = out.get_pages();
                    assert_eq!(ids[&1], page);
                    let mut side = 0;
                    for &id in ids.values() {
                        for value in out.get_dictionary(id)?.get(b"Annots")?.as_array()? {
                            let d = out.dereference(value)?.1.as_dict()?;
                            let area = d.get(b"Rect")?.as_array()?;
                            let moved =
                                selected && (format == Format::Mono || first == (side == 0));
                            let x = if moved { 85. } else { 45. }
                                + if format == Format::Spread && side == 1 {
                                    200.
                                } else {
                                    0.
                                };
                            assert_eq!(area[0].as_float()?, x);
                            assert_eq!(area[1].as_float()?, if moved { 138. } else { 118. });
                            assert_eq!(d.get(b"Dest")?.as_array()?[0].as_reference()?, id);
                            side += 1;
                        }
                    }
                    assert_eq!(side, if format == Format::Mono { 1 } else { 2 });
                }
            }
        }
        Ok(())
    }

    #[test]
    fn reflow_keeps_ambiguous_missing_hidden_and_external_links() -> Result<()> {
        let mut src = Document::new();
        let s = reference_page(&mut src, 200., "40 120 Td ([123]) Tj 0 -30 Td ([123]) Tj")?;
        let mut out = Document::new();
        let page = reference_page(&mut out, 200., "80 140 Td ([123]) Tj 0 -30 Td ([123]) Tj")?;
        let place = Placement::new(page, [0., 0., 200., 200.], [0., 0., 200., 200.]).unwrap();
        let same = vec![reference(page, 45, 120), reference(page, 45, 90)];
        let mut ok = same.clone();
        anchors::align(&src, s, &out, place, &mut ok, &[]);
        for d in &ok {
            assert_eq!(d.get(b"Rect")?.as_array()?[0].as_float()?, 85.);
        }

        let mut web = reference(page, 85, 140);
        web.remove(b"Dest");
        web.set("A", Dictionary::new());
        let mut blocked = same.clone();
        blocked.push(web.clone());
        anchors::align(&src, s, &out, place, &mut blocked, &[]);
        assert_eq!(blocked[0], same[0]);
        assert_eq!(blocked[2], web);

        let mut conflict = vec![reference(page, 45, 120), reference((999, 0), 45, 90)];
        let old = conflict.clone();
        anchors::align(&src, s, &out, place, &mut conflict, &[]);
        assert_eq!(conflict, old);
        let mut incomplete = vec![reference(page, 45, 120)];
        anchors::align(&src, s, &out, place, &mut incomplete, &[]);
        assert_eq!(incomplete, same[..1]);
        for text in [
            "80 140 Td ([123]) Tj",
            "80 140 Td ([1234]) Tj 0 -30 Td ([1234]) Tj",
            "80 140 Td (123) Tj 0 -30 Td (123) Tj",
            "3 Tr 80 140 Td ([123]) Tj 0 -30 Td ([123]) Tj",
        ] {
            let id = reference_page(&mut out, 200., text)?;
            let mut links = same.clone();
            anchors::align(&src, s, &out, Placement { id, ..place }, &mut links, &[]);
            assert_eq!(links, same);
        }
        Ok(())
    }

    #[test]
    fn same_page_equation_number_is_not_mistaken_for_a_citation() -> Result<()> {
        let mut src = Document::new();
        let s = reference_page(
            &mut src,
            200.,
            "150 160 Td ((1.4)) Tj -110 -40 Td ((1.4)) Tj",
        )?;
        let mut out = Document::new();
        for (text, expected) in [
            ("150 160 Td ((1.4)) Tj -70 -20 Td ((1.4)) Tj", 85.),
            ("110 160 Td ((1.4)) Tj -30 -20 Td ((1.4)) Tj", 45.),
            ("150 160 Td ((1.4)) Tj -70 -20 Td ([1.4]) Tj", 45.),
            ("150 160 Td ((1.4)) Tj -70 -20 Td ((1.i4)) Tj", 45.),
        ] {
            let page = reference_page(&mut out, 200., text)?;
            let place = Placement::new(page, [0., 0., 200., 200.], [0., 0., 200., 200.]).unwrap();
            let mut links = [reference(page, 45, 120)];
            anchors::align(&src, s, &out, place, &mut links, &[]);
            assert_eq!(links[0].get(b"Rect")?.as_array()?[0].as_float()?, expected);
        }
        Ok(())
    }

    #[test]
    fn recorded_layout_uses_original_annotation_indices_and_precedes_text_search() -> Result<()> {
        let mut src = Document::new();
        let s = reference_page(&mut src, 200., "40 120 Td ((2.7)) Tj")?;
        let mut web = reference(s, 60, 90);
        web.remove(b"Dest");
        let mut url = Dictionary::new();
        url.set("S", Object::Name(b"URI".to_vec()));
        url.set("URI", Object::string_literal(b"https://example.org/"));
        web.set("A", url);
        // The first entry is discarded. None of the following ordinals may shift.
        let annots = vec![
            Object::Null,
            reference(s, 45, 120).into(),
            web.into(),
            reference(s, 20, 60).into(),
        ];
        src.get_dictionary_mut(s)?
            .set("Annots", Object::Array(annots));
        let mut positions = Positions::default();
        positions.record(
            1,
            vec![
                (0, [30., 80., 40., 90.]),
                (1, [105., 52., 121., 62.]),
                (2, [75., 71., 98., 81.]),
                (3, [30., 105., 40., 115.]),
            ],
        );
        for first in [true, false] {
            let mut out = Document::new();
            let page = reference_page(&mut out, 400., "80 140 Td ((2.7)) Tj 200 0 Td ((2.7)) Tj")?;
            restore(
                &src,
                &[s],
                &[1],
                &mut out,
                Layout {
                    format: Format::Spread,
                    translated_first: first,
                    rendered: &[true],
                    positions: &positions,
                    cancel: &AtomicBool::new(false),
                },
            )?;
            let annots = out.get_dictionary(page)?.get(b"Annots")?.as_array()?;
            assert_eq!(annots.len(), 6);
            for (i, entry) in annots.iter().enumerate() {
                let link = out.dereference(entry)?.1.as_dict()?;
                let area = link.get(b"Rect")?.as_array()?;
                let translated = first == (i < 3);
                let offset = if i < 3 { 0. } else { 200. };
                let [x, y] = match (i % 3, translated) {
                    (0, true) => [105., 138.],
                    (0, false) => [45., 118.],
                    (1, _) => {
                        assert!(link.has(b"A"));
                        [60., 88.]
                    }
                    (2, true) => [30., 85.],
                    _ => [20., 58.],
                };
                assert_eq!(area[0].as_float()?, x + offset);
                assert_eq!(area[1].as_float()?, y);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_or_duplicate_layout_records_are_ignored() {
        let mut positions = Positions::default();
        let valid = [1., 2., 3., 4.];
        positions.record(
            7,
            vec![
                (0, valid),
                (1, valid),
                (1, [4., 4., 6., 6.]),
                (2, [0., 0., f32::NAN, 1.]),
                (3, [-1., 2., 4., 5.]),
                (4, [2., 2., 2., 5.]),
                (5, [1., 2., 22., 23.]),
                (6, [1., 2., 4., 100.]),
            ],
        );
        let bounds = [-10., 10., 10., 100.];
        assert_eq!(positions.rect(7, 0, bounds), Some([-9., 96., -7., 98.]));
        assert_eq!(positions.rect(6, 0, bounds), None);
        for idx in 1..=6 {
            assert_eq!(positions.rect(7, idx, bounds), None);
        }
    }

    #[test]
    fn overlapping_layout_positions_leave_unrelated_references_intact() -> Result<()> {
        let mut doc = Document::new();
        let page = new_page(&mut doc, 200., 200.)?;
        let place = Placement::new(page, [0., 0., 200., 200.], [0., 0., 200., 200.]).unwrap();
        let mut links = [
            reference(page, 20, 100),
            reference(page, 70, 100),
            reference(page, 110, 100),
        ];
        let old = links.clone();
        let areas = [
            Some([10., 18., 25., 28.]),
            Some([21., 18., 36., 28.]),
            Some([50., 18., 65., 28.]),
        ];
        anchors::align(&doc, page, &doc, place, &mut links, &areas);
        assert_eq!(links[..2], old[..2]);
        assert_eq!(links[2].get(b"Rect")?.as_array()?[0].as_float()?, 50.);
        Ok(())
    }

    fn web_reference(uri: &str, label: &str, x: i64, y: i64) -> Dictionary {
        let mut action = Dictionary::new();
        action.set("S", Object::Name(b"URI".to_vec()));
        action.set("URI", Object::string_literal(uri.as_bytes()));
        let mut link = Dictionary::new();
        link.set("Subtype", Object::Name(b"Link".to_vec()));
        link.set("A", action);
        link.set(
            "Rect",
            Object::Array(vec![
                x.into(),
                (y - 2).into(),
                (x + 5 * label.len() as i64).into(),
                (y + 8).into(),
            ]),
        );
        link
    }

    #[test]
    fn uri_labels_move_only_on_the_rendered_side_without_changing_actions() -> Result<()> {
        for (url, printed) in [
            ("https://example.org/a?q=1", "https://example.org/a?q=1"),
            ("mailto:user+list@example.org", "user+list@example.org"),
            ("https://arxiv.org/abs/quant-ph/9612043", "quant-ph/9612043"),
            ("http://arxiv.org/abs/2401.01234v2", "2401.01234v2"),
        ] {
            let mut src = Document::new();
            let page = reference_page(&mut src, 240., &format!("20 120 Td ({printed}) Tj"))?;
            let link = web_reference(url, printed, 20, 120);
            let mut ftp = web_reference("ftp://example.org/ignored", "ignored", 20, 50);
            ftp.set("Subtype", Object::Name(b"Link".to_vec()));
            src.get_dictionary_mut(page)?.set(
                "Annots",
                Object::Array(vec![ftp.into(), link.clone().into()]),
            );
            let mut out = Document::new();
            let id = reference_page(
                &mut out,
                480.,
                &format!("60 90 Td ({printed}) Tj 220 30 Td ({printed}) Tj"),
            )?;
            restore(
                &src,
                &[page],
                &[1],
                &mut out,
                Layout {
                    format: Format::Spread,
                    translated_first: true,
                    rendered: &[true],
                    positions: &Positions::default(),
                    cancel: &AtomicBool::new(false),
                },
            )?;
            let annots = out.get_dictionary(id)?.get(b"Annots")?.as_array()?;
            assert_eq!(annots.len(), 2);
            for (i, entry) in annots.iter().enumerate() {
                let d = out.dereference(entry)?.1.as_dict()?;
                assert_eq!(d.get(b"A")?, link.get(b"A")?);
                assert_eq!(
                    d.get(b"Rect")?.as_array()?[0].as_float()?,
                    if i == 0 { 60. } else { 260. }
                );
            }
        }
        Ok(())
    }

    #[test]
    fn repeated_urls_need_equal_counts_one_owner_and_clear_hit_areas() -> Result<()> {
        let mut doc = Document::new();
        let src = reference_page(
            &mut doc,
            220.,
            "20 140 Td (math/9812106) Tj 0 -30 Td (math/9812106) Tj",
        )?;
        let dst = reference_page(
            &mut doc,
            220.,
            "80 130 Td (math/9812106) Tj 10 -50 Td (math/9812106) Tj",
        )?;
        let place = Placement::new(dst, [0., 0., 220., 200.], [0., 0., 220., 200.]).unwrap();
        let url = "https://arxiv.org/abs/math/9812106";
        let old = [
            web_reference(url, "math/9812106", 20, 110),
            web_reference(url, "math/9812106", 20, 140),
        ];
        let mut moved = old.clone();
        anchors::align(&doc, src, &doc, place, &mut moved, &[]);
        assert_eq!(moved[0].get(b"Rect")?.as_array()?[0].as_float()?, 90.);
        assert_eq!(moved[1].get(b"Rect")?.as_array()?[0].as_float()?, 80.);
        let mut conflict = [
            old[0].clone(),
            web_reference("http://arxiv.org/abs/math/9812106", "math/9812106", 20, 140),
        ];
        let initial = conflict.clone();
        anchors::align(&doc, src, &doc, place, &mut conflict, &[]);
        assert_eq!(conflict, initial);
        let mut one = old.clone();
        let single = reference_page(&mut doc, 220., "90 80 Td (math/9812106) Tj")?;
        anchors::align(
            &doc,
            src,
            &doc,
            Placement {
                id: single,
                ..place
            },
            &mut one,
            &[],
        );
        assert_eq!(one, old);
        let mut blocked = [old[0].clone(), old[1].clone(), reference(dst, 91, 80)];
        anchors::align(&doc, src, &doc, place, &mut blocked, &[]);
        assert_eq!(blocked[0], old[0]);
        assert_eq!(blocked[1], moved[1]);
        Ok(())
    }

    #[test]
    fn uri_substrings_substitutions_and_multiline_labels_stay_put() -> Result<()> {
        let mut doc = Document::new();
        for (url, label, text) in [
            (
                "https://e.test",
                "https://e.test",
                "(https://e.test.evil) Tj",
            ),
            ("https://e.test", "https://e.test", "(https://e.test/a) Tj"),
            ("https://e.test", "https://e.test", "(https://e.test?x) Tj"),
            (
                "https://e.test",
                "https://e.test",
                "(https://e.test) Tj 0 20 Td (https://e.test) Tj",
            ),
            (
                "https://e.test",
                "https://e.test",
                "(https://) Tj 0 -12 Td (e.test) Tj",
            ),
            (
                "https://e.test",
                "https://e.test",
                "(https://) Tj 50 0 Td (e.test) Tj",
            ),
            (
                "https://e.test",
                "https://e.test",
                "3 Tr (https://e.test) Tj",
            ),
            (
                "https://e.test",
                "https://e.test",
                "1 g (https://e.test) Tj",
            ),
            ("https://e.test", "click here", "(click here) Tj"),
            ("mailto:a@b.org", "a@b.org", "(ba@b.org) Tj"),
            (
                "https://arxiv.org.bad/abs/math/9812106",
                "math/9812106",
                "(math/9812106) Tj",
            ),
            (
                "https://arxiv.org/abs/math/9812106",
                "math/9812106",
                "(math/9812106v2) Tj",
            ),
            ("ftp://e.test", "ftp://e.test", "(ftp://e.test) Tj"),
        ] {
            let src = reference_page(&mut doc, 220., &format!("20 120 Td ({label}) Tj"))?;
            let dst = reference_page(&mut doc, 220., &format!("80 80 Td {text}"))?;
            let place = Placement::new(dst, [0., 0., 220., 200.], [0., 0., 220., 200.]).unwrap();
            let old = [web_reference(url, label, 20, 120)];
            let mut links = old.clone();
            anchors::align(&doc, src, &doc, place, &mut links, &[]);
            assert_eq!(links, old, "{text}");
        }
        Ok(())
    }
}
