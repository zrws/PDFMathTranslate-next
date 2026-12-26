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

    fn links(&self, output: &mut Document, page_ids: &[ObjectId]) -> Result<()> {
        let mut budget = MAX_ITEMS;
        for &id in page_ids {
            let Some(place) = self.pages.get(&id) else {
                continue;
            };
            let Some(Object::Array(annots)) =
                get(self.source, self.source.get_dictionary(id)?, b"Annots")
            else {
                continue;
            };
            let mut links = Vec::new();
            for entry in annots.iter().take(budget) {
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
                links.push(Object::Reference(output.add_object(link)));
            }
            if !links.is_empty() {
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

/// Column zero is always the first displayed column, independent of whether
/// source or translation appears first. A link keeps the reader on its side.
pub(super) fn restore(
    source: &Document,
    originals: &[ObjectId],
    order: &[usize],
    output: &mut Document,
    format: Format,
) -> Result<()> {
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
        nav.links(output, originals)?;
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
            restore(&src, &[src_id, skipped, target], &[1, 3], &mut out, format)?;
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
}
