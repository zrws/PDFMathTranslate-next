//! Operations on BabelDOC's page-local glyph records. No retained pointers.
use std::{fmt::Write, slice};

fn paragraphs(rows: &mut [[f64; 5]]) {
    // layout (0 = excluded), XObject, area, flags, starts_new
    let mut areas: Vec<_> = rows.iter().map(|r| r[2]).collect();
    areas.sort_unstable_by(f64::total_cmp);
    let threshold = (areas[areas.len() / 2] + areas[(areas.len() - 1) / 2]) * 0.025;
    let (mut layout, mut object) = (0., 0.);
    for r in rows {
        if r[0] == 0. {
            continue;
        }
        let flags = r[3] as u8;
        let small = r[2] < threshold && r[0] == layout;
        let split = layout == 0.
            || (!small && flags & 1 == 0 && (object != r[1] || (layout != r[0] && flags & 2 == 0)));
        if split {
            layout = r[0];
        }
        object = r[1];
        r[4] = if split { 1. } else { 0. };
    }
}
fn formulas(rows: &mut [[f64; 5]]) {
    // font size, predicate bits, bullet state, reserved, output (math | corner)
    let bullet = rows[0][2] != 0.;
    let (mut math, mut corner, mut previous_space) = (false, false, false);
    for i in 0..rows.len() {
        let flags = rows[i][1] as u8;
        let space = flags & 8 != 0;
        let neighbor = if i > 0 {
            rows[i - 1][0]
        } else {
            rows.get(1).map_or(0., |r| r[0])
        };
        corner = !bullet
            && !space
            && !previous_space
            && rows[i][0] < neighbor * if corner { 1.1 } else { 0.79 };
        if flags & 16 == 0 {
            math = corner || flags & 1 != 0 || flags & (if math { 4 } else { 2 }) != 0;
        }
        rows[i][4] = f64::from(u8::from(math) + 2 * u8::from(corner));
        previous_space = space;
    }
}
/// # Safety
/// rows points to n exclusive, initialized, aligned records of five doubles.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_flow_v1(mode: u32, rows: *mut [f64; 5], n: usize) -> i32 {
    if rows.is_null() || !rows.is_aligned() || !(1..=262144).contains(&n) {
        return 0;
    }
    let data = unsafe { slice::from_raw_parts_mut(rows, n) };
    if !data.iter().flatten().all(|x| x.is_finite()) {
        return 0;
    }
    match mode {
        1 => paragraphs(data),
        2 => formulas(data),
        _ => return 0,
    }
    1
}

// Each run shares a font and graphics state. Only group empty graphics states;
// arbitrary passthrough commands remain on the original writer.
fn draw(name: &str, width: usize, rows: &[[f64; 4]]) -> Option<String> {
    if !(1..=4).contains(&width)
        || name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_+.".contains(&c))
    {
        return None;
    }
    let mut out = format!("q BT /{name} {:.6} Tf ", rows.first()?[0]);
    for &[size, x, y, id] in rows {
        if size != rows[0][0]
            || !(0.001..=10000.).contains(&size)
            || !(x.abs() < 1e7 && y.abs() < 1e7)
            || id.fract() != 0.
            || !(0.0..(1u64 << (width * 8)) as f64).contains(&id)
        {
            return None;
        }
        write!(
            out,
            "1 0 0 1 {x:.6} {y:.6} Tm <{:0w$X}> Tj ",
            id as u32,
            w = width * 2
        )
        .ok()?;
    }
    out.push_str("ET Q \n");
    Some(out)
}
/// # Safety
/// name spans len bytes, rows spans n aligned 4-double records and dst spans cap
/// exclusive bytes. Caller retains all buffers for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_draw_v1(
    name: *const u8,
    len: usize,
    width: usize,
    rows: *const [f64; 4],
    n: usize,
    dst: *mut u8,
    cap: usize,
) -> usize {
    if name.is_null()
        || len > 127
        || rows.is_null()
        || !rows.is_aligned()
        || n > 8192
        || dst.is_null()
    {
        return 0;
    }
    let Ok(font) = std::str::from_utf8(unsafe { slice::from_raw_parts(name, len) }) else {
        return 0;
    };
    let Some(text) = draw(font, width, unsafe { slice::from_raw_parts(rows, n) }) else {
        return 0;
    };
    if text.len() > cap {
        return 0;
    }
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), dst, text.len()) };
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_boundaries_and_excluded_glyphs() {
        let mut page = [
            [1., 0., 100., 0., 0.],
            [0., 0., 1., 0., 0.],
            [2., 0., 100., 2., 0.],
            [2., 0., 100., 0., 0.],
            [2., 1., 100., 0., 0.],
            [2., 2., 1., 0., 0.],
        ];
        paragraphs(&mut page);
        assert_eq!(page.map(|r| r[4]), [1., 0., 0., 1., 1., 0.]);
    }

    #[test]
    fn protects_scripts_and_keeps_math_spaces() {
        let mut line = [
            [10., 1., 0., 0., 0.],
            [7., 0., 0., 0., 0.],
            [7., 0., 0., 0., 0.],
            [10., 24., 0., 0., 0.],
            [10., 4., 0., 0., 0.],
            [10., 0., 0., 0., 0.],
        ];
        formulas(&mut line);
        assert_eq!(line.map(|r| r[4]), [1., 3., 3., 1., 1., 0.]);
    }

    #[test]
    fn refuse_invalid_fonts_and_truncation() {
        let glyph = [[10., 12., 3., 256.]];
        assert!(draw("F", 1, &glyph).is_none());
        assert!(draw("F /Other", 2, &glyph).is_none());
        let stream = draw("F", 2, &glyph).unwrap();
        assert!(stream.contains("12.000000 3.000000 Tm <0100> Tj"));
    }
}
