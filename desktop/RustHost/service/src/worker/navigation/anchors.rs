//! Reflow can move a reference away from its source /Rect. Only move a small
//! internal link when the printed label identifies its new location. Preserve
//! the existing destination, the original side and every unresolved link.
use super::{Dictionary, Document, HashMap, Object, ObjectId, Placement, Rect, page_box};
use brayer::interp::Tracer;

// Pairing labels with annotations and rejecting collisions are quadratic in
// the number of labels, not in page text. Leave atypical dense maps unchanged.
const MAX_LABELS: usize = 512;
type Labels = HashMap<String, Vec<Rect>>;

#[derive(Clone, Copy)]
struct Letter {
    ch: char,
    left: f32,
    right: f32,
    baseline: f32,
    em: f32,
}

fn adjacent(a: Letter, b: Letter) -> bool {
    (a.baseline - b.baseline).abs() < 0.15
        && (a.em - b.em).abs() < a.em * 0.1
        && (-0.12..0.42).contains(&((b.left - a.right) / a.em))
}

fn number(label: &str) -> bool {
    let mut parts = label.split('.');
    let Some(head) = parts.next() else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    (digits(head)
        || (head.len() == 1 && head.as_bytes()[0].is_ascii_uppercase() && label.contains('.')))
        && parts.all(digits)
}

// PDF text objects need not follow reading order. Join only neighbouring
// horizontal glyphs on the same baseline. A bare "3" is not evidence for [3].
fn labels(doc: &Document, id: ObjectId, bounds: Rect) -> Option<Labels> {
    let (crop, angle) = page_box(doc, id);
    if angle != 0 {
        return None;
    }
    let trace = Tracer::new(doc).page(id);
    if trace.glyphs.len() > 65_536
        || trace.opaque_fills.len().saturating_mul(trace.glyphs.len()) > 2_000_000
    {
        return None;
    }
    let mut row = Vec::new();
    for (idx, g) in trace.glyphs.iter().enumerate() {
        let ch = match char::from_u32(g.code) {
            Some('（') => '(',
            Some('）') => ')',
            Some('［') => '[',
            Some('］') => ']',
            Some('，') => ',',
            Some(c) => c,
            None => '�',
        };
        if g.blank
            || g.in_decoration
            || g.in_artifact
            || !g.extra.is_empty()
            || g.vertical_advance.is_some()
            || g.in_text_clip
            || !(0..=2).contains(&g.render)
            || g.color >> 24 == 0
            || g.matrix[1].abs() > 0.01
            || g.matrix[2].abs() > 0.01
            || g.matrix[3] >= 0.0
            || !(2.0..=80.0).contains(&g.size)
        {
            continue;
        }
        let em = g.size as f32;
        let width = g.matrix[0] * g.advance;
        if !(0.05..=1.5).contains(&(width / em)) {
            continue;
        }
        let (x, y) = (g.x as f32, g.y as f32);
        let (xmid, ymid) = (x + 0.5 * width, y - 0.3 * em);
        let inside = |r: Rect| r[0] <= xmid && xmid <= r[2] && r[1] <= ymid && ymid <= r[3];
        if !inside(g.scissor) {
            continue;
        }
        if trace
            .opaque_fills
            .iter()
            .any(|&(count, r)| count > idx && inside(r))
        {
            continue;
        }
        let left = x + crop[0];
        let right = left + width;
        let baseline = crop[3] - y;
        if left >= bounds[0]
            && right <= bounds[2]
            && baseline - 0.2 * em >= bounds[1]
            && baseline + 0.8 * em <= bounds[3]
        {
            row.push(Letter {
                ch,
                left,
                right,
                baseline,
                em,
            });
        }
    }
    drop(trace);
    row.sort_unstable_by(|a, b| {
        (b.baseline * 8.)
            .round()
            .total_cmp(&(a.baseline * 8.).round())
            .then_with(|| a.left.total_cmp(&b.left))
    });
    let mut labels = Labels::new();
    let mut count = 0;
    for (i, first) in row.iter().enumerate() {
        if !matches!(first.ch, '(' | '[') {
            continue;
        }
        let mut j = i + 1;
        while j < row.len() && adjacent(row[j - 1], row[j]) {
            let start = j;
            while j < row.len()
                && j - start < 20
                && adjacent(row[j - 1], row[j])
                && matches!(row[j].ch, '0'..='9' | 'A'..='Z' | '.')
            {
                j += 1;
            }
            if j == start
                || j == row.len()
                || !adjacent(row[j - 1], row[j])
                || !matches!((first.ch, row[j].ch), ('(', ')') | ('[', ']' | ','))
            {
                break;
            }
            let mut key: String = row[start..j].iter().map(|g| g.ch).collect();
            if !number(&key) {
                break;
            }
            key.insert(0, first.ch);
            let g = row[start];
            let rect = [
                g.left,
                g.baseline - 0.2 * g.em,
                row[j - 1].right,
                g.baseline + 0.8 * g.em,
            ];
            labels.entry(key).or_default().push(rect);
            count += 1;
            if count > MAX_LABELS {
                return None;
            }
            if row[j].ch != ',' {
                break;
            }
            j += 1;
        }
    }
    Some(labels)
}

fn close(r: Rect, text: Rect) -> bool {
    let em = text[3] - text[1];
    (0.55..=1.6).contains(&((r[3] - r[1]) / em))
        && (r[0] - text[0]).abs() < 0.2 * em
        && (r[2] - text[2]).abs() < 0.2 * em
        && (r[1] + r[3] - text[1] - text[3]).abs() < 0.45 * em
}

fn rect(link: &Dictionary) -> Option<Rect> {
    let [a, b, c, d] = link.get(b"Rect").ok()?.as_array().ok()? else {
        return None;
    };
    Some([
        a.as_float().ok()?,
        b.as_float().ok()?,
        c.as_float().ok()?,
        d.as_float().ok()?,
    ])
}

// Reserve unchanged, unlinked occurrences (e.g. the equation number in the
// margin) before matching references in the paragraph on that same page.
fn pair(
    place: Placement,
    appearances: Vec<Rect>,
    mut targets: Vec<Rect>,
    old: &[Rect],
    links: &[Dictionary],
) -> Option<Vec<(usize, Rect)>> {
    if targets.len() != appearances.len() {
        return None;
    }
    let mut indices = Vec::new();
    for [x0, y0, x1, y1] in appearances {
        let printed = [place.x(x0), place.y(y0), place.x(x1), place.y(y1)];
        let mut hits = old.iter().enumerate().filter(|(_, r)| close(**r, printed));
        let Some((i, _)) = hits.next() else {
            let mut fixed = targets
                .iter()
                .enumerate()
                .filter(|(_, t)| t.iter().zip(printed).all(|(a, b)| (a - b).abs() < 0.02));
            let (k, _) = fixed.next()?;
            if fixed.next().is_some() {
                return None;
            }
            targets.remove(k);
            continue;
        };
        // Repeated references are interchangeable only when every one of
        // them points to exactly the same PDF destination.
        if hits.next().is_some()
            || indices.contains(&i)
            || links[i].get(b"Dest").is_err()
            || indices
                .first()
                .is_some_and(|&j| links[j].get(b"Dest") != links[i].get(b"Dest"))
        {
            return None;
        }
        indices.push(i);
    }
    Some(indices.into_iter().zip(targets).collect())
}

fn overlap([x0, y0, x1, y1]: Rect, [a, b, c, d]: Rect) -> bool {
    a < x1 && b < y1 && c > x0 && d > y0
}

fn infer(
    source: &Document,
    src: ObjectId,
    output: &Document,
    place: Placement,
    links: &[Dictionary],
    old: &[Rect],
    proposed: &mut [Option<Rect>],
) {
    let Some(original) = labels(source, src, page_box(source, src).0) else {
        return;
    };
    if original.is_empty() {
        return;
    }
    let Some(mut rendered) = labels(output, place.id, place.bounds) else {
        return;
    };
    for (key, appearances) in original {
        let Some(targets) = rendered.remove(&key) else {
            continue;
        };
        let Some(matches) = pair(place, appearances, targets, old, links) else {
            continue;
        };
        for (i, target) in matches {
            if !close(old[i], target) {
                if proposed[i].is_some() {
                    proposed.fill(None);
                    return;
                }
                proposed[i] = Some(target);
            }
        }
    }
}

pub(super) fn align(
    source: &Document,
    src: ObjectId,
    output: &Document,
    place: Placement,
    links: &mut [Dictionary],
    exact: &[Option<Rect>],
) {
    if links.len() > MAX_LABELS || !links.iter().any(|link| link.has(b"Dest")) {
        return;
    }
    let Some(old) = links.iter().map(rect).collect::<Option<Vec<_>>>() else {
        return;
    };
    let mut proposed = vec![None; old.len()];
    if links
        .iter()
        .enumerate()
        .any(|(i, d)| d.has(b"Dest") && !matches!(exact.get(i), Some(Some(_))))
    {
        infer(source, src, output, place, links, &old, &mut proposed);
    }
    // Exact layout positions win over inferred ones. Discard guesses covering
    // the same area, including ones made for a different copy of a label.
    for (i, r) in proposed.iter_mut().enumerate() {
        if let Some(&Some(area)) = exact.get(i) {
            *r = Some(area);
        } else if r.is_some_and(|area| exact.iter().flatten().any(|&other| overlap(area, other))) {
            *r = None;
        }
    }
    // Only the overlapping labels are ambiguous. Keep independent, known
    // positions elsewhere on this page, even if another pair cannot be used.
    let mut ambiguous = vec![false; links.len()];
    for (i, &r) in proposed.iter().enumerate() {
        let Some(area) = r else { continue };
        for (j, &other) in proposed[..i].iter().enumerate() {
            if other.is_some_and(|b| overlap(area, b)) {
                ambiguous[i] = true;
                ambiguous[j] = true;
            }
        }
    }
    for (r, discard) in proposed.iter_mut().zip(ambiguous) {
        if discard {
            *r = None;
        }
    }
    // A preserved annotation (including any URI) must not be covered by a new
    // hit area. Recheck the old position when a proposal becomes blocked.
    let mut fixed: Vec<_> = (0..links.len())
        .filter(|&i| proposed[i].is_none())
        .collect();
    while let Some(i) = fixed.pop() {
        for (j, r) in proposed.iter_mut().enumerate() {
            if r.is_some_and(|area| overlap(old[i], area)) {
                *r = None;
                fixed.push(j);
            }
        }
    }
    for (link, target) in links.iter_mut().zip(proposed) {
        if let Some(r) = target {
            link.set(
                "Rect",
                Object::Array(r.into_iter().map(Object::Real).collect()),
            );
        }
    }
}
