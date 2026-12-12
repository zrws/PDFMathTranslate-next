//! Project horizontal PDF text runs to page coordinates. Keep TJ offsets
//! separate from glyphs: a negative adjustment advances the writing position.
use std::slice;
type Run = [f64; 15]; // matrix, origin, size, scale, Tc, Tw, Ts, descent, token count
type Token = [f64; 2]; // CID and width, or -1 and TJ displacement
type Geometry = [f64; 7]; // matrix translation, advance, bbox

fn project(runs: &[Run], tokens: &[Token], out: &mut [Geometry]) -> Option<usize> {
    let mut cursor = 0usize;
    let mut written = 0;
    for &[
        a,
        b,
        c,
        d,
        e,
        f,
        mut x,
        y,
        size,
        scale,
        tc,
        tw,
        rise,
        descent,
        count,
    ] in runs
    {
        if count.fract() != 0. || count < 0. || count > tokens.len() as f64 {
            return None;
        }
        let end = cursor.checked_add(count as usize)?;
        let low = descent * size + rise;
        let high = low + size;
        for (i, &[cid, value]) in tokens.get(cursor..end)?.iter().enumerate() {
            if cid == -1. {
                x -= value * (0.001 * size * scale);
                continue;
            }
            if !(0.0..=255.0).contains(&cid) || cid.fract() != 0. {
                return None;
            }
            if i != 0 {
                x += tc * scale;
            }
            let tx = x * a + y * c + e;
            let ty = x * b + y * d + f;
            let advance = value * size * scale;
            let x0 = c * low + tx;
            let y0 = d * low + ty;
            let x1 = a * advance + c * high + tx;
            let y1 = b * advance + d * high + ty;
            *out.get_mut(written)? = [
                tx,
                ty,
                advance,
                x0.min(x1),
                y0.min(y1),
                x0.max(x1),
                y0.max(y1),
            ];
            written += 1;
            x += advance;
            if cid == 32. {
                x += tw * scale;
            }
        }
        cursor = end;
    }
    (cursor == tokens.len()).then_some(written)
}

/// # Safety
/// Buffers are aligned nonoverlapping initialized runs[n], tokens[m] and
/// writable geometry[m]. Returns the number of glyphs or -1 for fallback.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_glyphs_v1(
    runs: *const Run,
    n: usize,
    tokens: *const Token,
    m: usize,
    out: *mut Geometry,
) -> i32 {
    if !(1..=32768).contains(&n)
        || !(1..=131072).contains(&m)
        || runs.is_null()
        || tokens.is_null()
        || out.is_null()
        || !runs.is_aligned()
        || !tokens.is_aligned()
        || !out.is_aligned()
    {
        return -1;
    }
    let (runs, tokens, out) = unsafe {
        (
            slice::from_raw_parts(runs, n),
            slice::from_raw_parts(tokens, m),
            slice::from_raw_parts_mut(out, m),
        )
    };
    if runs
        .iter()
        .flatten()
        .chain(tokens.iter().flatten())
        .any(|v| !v.is_finite() || v.abs() > 1e9)
    {
        return -1;
    }
    project(runs, tokens, out).map_or(-1, |v| v as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation_rise_spacing_and_kerning() {
        let run = [
            0., 1., -1., 0., 20., 2., 1., 0., 10., 1., 1., 2., 3., -0.2, 3.,
        ];
        let mut out = [[0.; 7]; 3];
        let tokens = [[32., 0.5], [-1., 100.], [65., 0.7]];
        assert_eq!(project(&[run], &tokens, &mut out), Some(2));
        assert_eq!(out[0], [20., 3., 5., 9., 3., 19., 8.]);
        assert_eq!(out[1], [20., 10., 7., 9., 10., 19., 17.]);
        assert!(project(&[run], &tokens[..2], &mut out).is_none());
    }
}
