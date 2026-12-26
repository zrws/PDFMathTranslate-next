//! Keep copied formula glyphs scoped to their own stamp. A viewer clips
//! drawing to each placement rectangle, but text extractors can still read
//! every glyph in a shared page Form once per occurrence. The scratch pages
//! below contain original PDF character codes and shared font references,
//! not re-encoded Unicode or raster snapshots.
use super::*;
use crate::geom;
use crate::interp::{Glyph, Trace};
use crate::pdf::{Dictionary, Object, Stream};
use std::fmt::Write as _;

pub(super) const MAX_GLYPHS: usize = 100_000;
type Runs<'a> = Vec<Vec<(&'a Glyph, ObjectId)>>;
type MaskRule = (Rect, [f32; 3], f32);

/// The pad has already been stripped of prose, pictures and paths. Re-read
/// its actual remaining glyphs once, using the pad's own indirect font IDs.
/// A page is all-or-nothing: keep the old clipped graphics for any effect or
/// layout that cannot be reproduced exactly by the simple text path.
pub(super) fn prepare(
    doc: &mut Document,
    page: ObjectId,
    regions: &mut [&mut Region],
    rules: &[&Drawing],
    masks: &[MaskRule],
    kept_ink: impl Fn(GlyphKey) -> Option<Rect>,
) -> Result<bool, BridgeError> {
    if !(2..=1024).contains(&regions.len())
        || regions.iter().any(|r| !is_valid_finite_rect(r.rect))
        || doc.get_dictionary(page)?.has(b"Group")
        || doc
            .trailer
            .get(b"Root")
            .and_then(|root| doc.dereference(root))
            .is_ok_and(|(_, root)| matches!(root, Object::Dictionary(d) if d.has(b"OCProperties")))
    {
        return Ok(false);
    }
    let trace = interp::Tracer::for_stamps(doc).page(page);
    let Some(groups) = partition(doc, &trace, regions, rules.len() + masks.len()) else {
        return Ok(false);
    };
    let (width, height) = (trace.size.0 as f32, trace.size.1 as f32);
    for (region, group) in regions.iter_mut().zip(groups) {
        // Scratch pages have the same *unrotated* dimensions as the source
        // crop. The existing placement clip and scale can then be reused.
        let id = edit::new_page(doc, width, height)?;
        let mut fonts = Dictionary::new();
        let mut text = String::new();
        let mut active = None;
        let paint = private_clip(region, &group, &kept_ink);
        for (glyph, font) in group {
            let state = (glyph.ctm, glyph.scissor);
            if active != Some(state) || glyph.new_object {
                if active.is_some() {
                    text.push_str("ET Q\n");
                }
                start_text(&mut text, glyph, height);
                active = Some(state);
            }
            write_glyph(&mut text, &mut fonts, glyph, font);
        }
        text.push_str("ET Q\n");
        let mut resources = Dictionary::new();
        resources.set("Font", fonts);
        let content = doc.add_object(Stream::new(Dictionary::new(), text.into_bytes()));
        let page = doc.get_dictionary_mut(id)?;
        page.set("Resources", resources);
        page.set("Contents", content);

        // Preserve the existing drawing order, stroke width and opacity.
        // A bar crossing a clip boundary is painted into both affected clips.
        let paths: Vec<_> = rules
            .iter()
            .copied()
            .filter(|rule| rect_intersects(drawing_bound(rule), region.rect))
            .collect();
        let bars: Vec<_> = masks
            .iter()
            .copied()
            .filter(|(r, _, _)| rect_intersects(*r, region.rect))
            .collect();
        redraw_drawings(doc, id, &paths, &bars)?;
        // A shared rule may cross a clip edge. Never reveal a longer part
        // of that rule or bring a neighbouring drawing into this stamp.
        if paths
            .iter()
            .all(|p| rect_contains_rect(region.rect, drawing_bound(p)))
            && bars.iter().all(|b| rect_contains_rect(region.rect, b.0))
        {
            region.rect = paint;
        }
        region.stamp_source = Some(id);
    }
    Ok(true)
}

/// The original clip protects a shared page, so it can trim an owned
/// numerator or superscript. Once the glyphs have been partitioned, recover
/// just their ink. Keep x0 fixed: the typesetter anchors the stamp there.
fn private_clip(
    region: &Region,
    group: &[(&Glyph, ObjectId)],
    kept_ink: &impl Fn(GlyphKey) -> Option<Rect>,
) -> Rect {
    let clip = region.rect;
    let mut paint = clip;
    for &(g, _) in group {
        if g.blank {
            continue;
        }
        let x = round_tenth_i32(g.x as f32);
        let y = round_tenth_i32(g.y as f32);
        let Some(mut ink) = std::iter::once(&g.code)
            .chain(&g.extra)
            .find_map(|&c| kept_ink((x, y, char::from_u32(c)?)))
        else {
            // A geometric fallback can own a glyph without an exact source
            // match. Do not open the clip around any such uncertain content.
            return clip;
        };
        // TeX can draw a zero-advance combining stroke over another
        // glyph, e.g. U+0338 over '='. Its y extents are real. Use a
        // narrow interval inside the old clip to test visibility only.
        let overprint = g.advance == 0.0 && ink[0] == ink[2];
        if overprint && clip[0] <= ink[0] && ink[0] < clip[2] {
            ink[2] = (ink[0] + INK_MARGIN).min(clip[2]);
        }
        let [a, b, c, d, _, _] = g.matrix;
        if b != 0.0 || c != 0.0 || a <= 0.0 || d >= 0.0 || !is_valid_finite_rect(ink) {
            return clip;
        }
        // Limit growth by the old box too. A wildly scaled or malformed
        // glyph must never turn an inline stamp into a page-sized clip.
        let em = (-d).min(clip[3] - clip[1]);
        let baseline = g.y as f32;
        if baseline + 0.25 * em < region.baseline && baseline > clip[1] {
            // Some subset fonts report only a fragment of a raised glyph.
            // Its own baseline and ascender give a bounded second estimate.
            let asc = (g.metrics.ascender.unwrap_or(0.8) as f32).clamp(0.7, 0.85);
            ink[1] = ink[1].min(baseline - asc * em);
        }
        let cm_math = g
            .font
            .rsplit('+')
            .next()
            .is_some_and(|name| name.starts_with("CMMI"));
        // The source trace measures vertical ink, but horizontal boxes end
        // at the advance. Math italics such as M can overhang that advance.
        // Stay within the trailing padding already reserved by the pen.
        // A capital-only clip can be much shorter than one em, for
        // example CMMI12 P. Scale this allowance with the actual font,
        // bounded by the region's font and a fraction of its old height.
        let overhang = (0.10 * a.min(-d).min(region.size)).min(0.15 * (clip[3] - clip[1]));
        if !overprint && (cm_math || g.metrics.style.italic) {
            ink[2] += overhang;
        }
        let ink = rect_intersect(ink, g.scissor);
        if !is_valid_finite_rect(ink) || !rect_intersects(clip, ink) {
            return clip;
        }
        let needed = clip_ink(ink);
        paint[1] = paint[1].min(needed[1].max(clip[1] - 0.6 * em));
        if !overprint {
            paint[2] = paint[2].max(needed[2].min(clip[2] + overhang));
        }
        paint[3] = paint[3].max(needed[3].min(clip[3] + 0.6 * em));
    }
    paint
}

fn partition<'a>(
    doc: &Document,
    trace: &'a Trace,
    regions: &[&mut Region],
    lines: usize,
) -> Option<Runs<'a>> {
    let (w, h) = trace.size;
    if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.)
        || trace.notes.iter().any(|n| !n.starts_with("page rotated "))
        || trace
            .events
            .iter()
            .any(|e| !matches!(e, DeviceEvent::TextObject { .. }))
        || trace.glyphs.is_empty()
        || trace.guessed != 0
        || trace.glyphs.len() > MAX_GLYPHS
    {
        return None;
    }
    // A generated equation can contain thousands of tiny runs. Bound
    // geometric fallbacks independently of the fast, exact key lookup.
    let mut budget = 2_000_000usize.checked_sub(lines.checked_mul(regions.len())?)?;
    let mut owners = HashMap::new();
    for (index, region) in regions.iter().enumerate() {
        for &key in &region.at {
            if owners.insert(key, index).is_some_and(|old| old != index) {
                return None;
            }
        }
    }
    let mut fonts = HashSet::new();
    let mut groups = vec![Vec::new(); regions.len()];
    for g in &trace.glyphs {
        if g.stamp_code_len == 0
            || g.in_decoration
            || g.vertical_advance.is_some()
            || !g
                .local
                .iter()
                .chain(&g.ctm)
                .chain(&g.matrix)
                .all(|v| v.is_finite())
            || !is_valid_finite_rect(g.scissor)
        {
            return None;
        }
        let font = g.font_id?;
        if fonts.insert(font) {
            if fonts.len() > 512 {
                return None;
            }
            let subtype = doc
                .get_dictionary(font)
                .ok()?
                .get(b"Subtype")
                .ok()?
                .as_name()
                .ok()?;
            if !matches!(subtype, b"Type0" | b"Type1" | b"MMType1" | b"TrueType") {
                return None;
            }
        }
        let x = round_tenth_i32(g.x as f32);
        let y = round_tenth_i32(g.y as f32);
        let exact = std::iter::once(&g.code)
            .chain(&g.extra)
            .find_map(|&code| owners.get(&(x, y, char::from_u32(code)?)).copied());
        let owner = if let Some(index) = exact {
            index
        } else {
            // Extra TeX marks and minor rounding after replacing the
            // surrounding text by TJ advances may have no exact key.
            budget = budget.checked_sub(regions.len())?;
            geometric_owner(g, regions)?
        };
        groups[owner].push((g, font));
    }
    groups
        .iter()
        .all(|group| !group.is_empty())
        .then_some(groups)
}

fn geometric_owner(g: &Glyph, regions: &[&mut Region]) -> Option<usize> {
    let ascent = g.metrics.ascender.unwrap_or(0.8) as f32;
    let descent = g.metrics.descender.unwrap_or(-0.2) as f32;
    let em = [
        g.advance.min(0.),
        descent.min(ascent),
        g.advance.max(0.),
        ascent.max(descent),
    ];
    let [l, t, r, b] = geom::transform(em, &g.matrix);
    let (x, y) = ((l + r) * 0.5, (t + b) * 0.5);
    // TeX extension fonts can have the origin at the top of the symbol,
    // with ink entirely below the baseline. Prefer an unambiguous origin
    // over a generic ascent box. A clipped subscript can have a baseline
    // just outside the clip, so use its centre or a small rounding margin.
    let (u, v) = (g.x as f32, g.y as f32);
    let mut choice = None;
    let mut best = 0;
    for (i, region) in regions.iter().enumerate() {
        let [a, b, c, d] = region.rect;
        let origin = rect_contains_point(region.rect, u, v);
        let centre = rect_contains_point(region.rect, x, y);
        let score = if origin || centre {
            2 + 2 * u8::from(origin) + u8::from(centre)
        } else {
            let r = [a - 0.6, b - 0.6, c + 0.6, d + 0.6];
            u8::from(rect_contains_point(r, x, y) || rect_contains_point(r, u, v))
        };
        if score > best {
            best = score;
            choice = Some(i);
        } else if score == best {
            choice = None;
        }
    }
    choice
}

fn start_text(text: &mut String, g: &Glyph, height: f32) {
    text.push_str("q ");
    if g.scissor != geom::INFINITE {
        let [l, t, r, b] = g.scissor;
        write!(text, "{l} {} {} {} re W n ", height - b, r - l, b - t).unwrap();
    }
    // Undo the page's top-left coordinate conversion, retaining separate
    // CTM and Tm operations. This also handles text rise, non-square scaling,
    // rotation and embedded Forms without recomputing font advances.
    let [a, b, c, d, e, f] = g.ctm;
    if g.ctm != [1., 0., 0., -1., 0., height] {
        write!(text, "{a} {} {c} {} {e} {} cm ", -b, -d, height - f).unwrap();
    }
    text.push_str("0 g BT\n");
}

fn write_glyph(text: &mut String, fonts: &mut Dictionary, g: &Glyph, font: ObjectId) {
    let name = format!("F{}_{}", font.0, font.1);
    fonts.set(name.as_bytes(), Object::Reference(font));
    let [a, b, c, d, e, f] = g.local;
    let width = usize::from(g.stamp_code_len) * 2;
    writeln!(
        text,
        "/{name} 1 Tf {a} {b} {c} {d} {e} {f} Tm <{:0width$X}> Tj",
        g.raw_code
    )
    .unwrap();
}

#[cfg(test)]
mod tests;
