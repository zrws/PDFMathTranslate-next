//! A line in the PDF may have zero area. Decide whether a fraction owns it
//! by measuring how far the numerator and denominator extend on either side.
type Rect = [f64; 4];

fn bar([x, y, right, top]: Rect, bounds: Rect, ink: &[Rect]) -> bool {
    let width = right - x;
    let height = top - y;
    if width < 3. || height < 0. || height > 1.5_f64.min(width / 6.) {
        return false;
    }
    let middle = (y + top) / 2.;
    let pad = 5_f64.min((bounds[3] - bounds[1]) * 0.25);
    if middle <= bounds[1] || middle >= bounds[3] || x < bounds[0] - pad || right > bounds[2] + pad
    {
        return false;
    }
    let center = (x + right) / 2.;
    let mut spans = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for &[l, b, r, t] in ink {
        if r <= x || l >= right {
            continue;
        }
        let cy = (b + t) / 2.;
        let band = if cy >= middle + 1. && b >= middle - 1. {
            &mut spans[0]
        } else if cy <= middle - 1. && t <= middle + 1. {
            &mut spans[1]
        } else {
            continue;
        };
        band[0] = band[0].min(l);
        band[1] = band[1].max(r);
    }
    spans
        .iter()
        .all(|s| s[0] - 1. <= center && center <= s[1] + 1.)
}

/// # Safety
/// The caller supplies n aligned rectangles. First the stroke, then the
/// formula bounds, then the non-whitespace glyphs. -1 requests fallback.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_fraction_v1(rows: *const Rect, n: usize) -> i32 {
    if rows.is_null() || !(2..=32770).contains(&n) {
        return -1;
    }
    let rows = unsafe { std::slice::from_raw_parts(rows, n) };
    if rows
        .iter()
        .flatten()
        .any(|v| !v.is_finite() || v.abs() > 1e10)
    {
        return -1;
    }
    i32::from(bar(rows[0], rows[1], &rows[2..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_both_rows_and_rejects_table_rules() {
        let area = [0., 0., 12., 16.];
        let ink = [[4., 9., 7., 15.], [1., 0., 4., 7.], [8., 0., 10., 7.]];
        let line = [1., 8., 11., 8.];
        assert!(bar(line, area, &ink));
        assert!(!bar(line, area, &ink[1..]));
        assert!(!bar(line, area, &ink[..2]));
        assert!(!bar([-30., 8., 44., 8.], area, &ink));
        assert!(!bar([1., 8., 11., 10.], area, &ink));
    }
}
