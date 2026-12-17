//! Geometry for a paragraph at one candidate scale. Font shaping stays
//! with the caller. A formula (including its internal rules) is one box.
use std::{collections::HashMap, slice};

const SPACE: u16 = 1;
const BREAK: u16 = 2;
const HANG: u16 = 4;
const KEEP_NEXT: u16 = 8;
const CJK: u16 = 16;
const NO_GAP: u16 = 32;
const NO_GAP_AFTER: u16 = 64;
const FORMULA: u16 = 128;
const DIGIT: u16 = 256;
const DATE_UNIT: u16 = 512;

// The legacy look-ahead includes the current advance twice, so varying
// digit widths can break a year after its first digit. Reserve the run
// and its calendar suffix once, unless the whole group exceeds a line.
fn calendar_runs(units: &[Unit], ahead: &mut [f64], width: f64, scale: f64) {
    let mut start = 0;
    for (i, u) in units.iter().enumerate() {
        let flags = u[4] as u16;
        if flags & DIGIT != 0 {
            continue;
        }
        if flags & DATE_UNIT != 0 && (1..=4).contains(&(i - start)) {
            let extent: f64 = units[start..i].iter().map(|u| u[5]).sum::<f64>() + u[0] * scale;
            if extent <= width && units[start..=i].iter().all(|u| u[2] == 0. && u[5] > 0.) {
                ahead[start] = (extent - units[start][0] * scale).max(0.);
                ahead[start + 1..i].fill(0.);
            }
        }
        start = i + 1;
    }
}

// Distribute only unused line width. Never move a line break, shrink a
// formula, or change the relative position of glyphs inside a formula.
fn pad_formulas(units: &[Unit], positions: &mut [Position], right: f64, gap: f64, scale: f64) {
    let mut begin = 0;
    let mut boundaries = Vec::new();
    while begin < units.len() {
        if positions[begin][2] == 0. {
            begin += 1;
            continue;
        }
        boundaries.clear();
        let y = positions[begin][1];
        let mut last = begin;
        let mut end = begin + 1;
        let mut edge = f64::NEG_INFINITY;
        while end <= units.len() {
            edge = edge.max(positions[last][0] + units[last][5] + units[last][2] * scale);
            if end == units.len() {
                break;
            }
            if positions[end][2] == 0. {
                end += 1;
                continue;
            }
            if positions[end][1] != y {
                break;
            }
            let a = units[last][4] as u16;
            let b = units[end][4] as u16;
            if (a | b) & (SPACE | NO_GAP | HANG) == 0
                && a & NO_GAP_AFTER == 0
                && ((a & FORMULA != 0 && b & CJK != 0) || (a & CJK != 0 && b & FORMULA != 0))
            {
                boundaries.push(end);
            }
            last = end;
            end += 1;
        }
        if !boundaries.is_empty() && edge < right {
            let step = gap.min((right - edge) / boundaries.len() as f64);
            let mut count = 0;
            for (offset, pos) in positions[begin..end].iter_mut().enumerate() {
                if boundaries.get(count) == Some(&(begin + offset)) {
                    count += 1;
                }
                if pos[2] != 0. {
                    pos[0] += step * count as f64;
                }
            }
        }
        begin = end;
    }
}

#[derive(Default)]
struct Heights {
    counts: HashMap<u64, (usize, usize)>,
    mode: f64,
    max: f64,
    best: (usize, usize),
}

impl Heights {
    fn add(&mut self, h: f64) {
        // Resolve ties by first occurrence, just like statistics.mode.
        let order = usize::MAX - self.counts.len();
        let entry = self.counts.entry(h.to_bits()).or_insert((0, order));
        entry.0 += 1;
        if *entry > self.best {
            self.mode = h;
            self.best = *entry;
        }
        self.max = self.max.max(h);
    }
}

type Unit = [f64; 6]; // width, height, formula dx/dy, flags, scaled advance
type Position = [f64; 3]; // x, y, placed
fn place(
    units: &[Unit],
    [
        left,
        bottom,
        right,
        top,
        scale,
        skip,
        space,
        indent,
        english,
    ]: [f64; 9],
    out: &mut [Position],
) -> bool {
    let mut heights = Heights::default();
    let mut ahead = vec![0.0; units.len()];
    for u in units {
        heights.add(u[1]);
    }
    if english != 0.0 {
        // Avoid building a new slice of the remaining paragraph at each glyph.
        let mut width = 0.;
        for (u, w) in units.iter().zip(&mut ahead).rev() {
            width = if u[4] as u16 & BREAK != 0 {
                0.
            } else {
                width + u[0]
            };
            *w = width * scale;
        }
    }
    if units.iter().any(|u| u[4] as u16 & DATE_UNIT != 0) {
        calendar_runs(units, &mut ahead, right - left, scale);
    }
    let mut x = left + indent * space * 4.;
    let mut y = top - heights.mode * scale;
    let mut line = Heights::default();
    let mut line_height = 0.;
    let mut previous = None;
    for ((&[w, h, dx, dy, flags, advance], next), pos) in
        units.iter().zip(ahead).zip(out.iter_mut())
    {
        *pos = [0.; 3];
        let flags = flags as u16;
        let (w, h) = (w * scale, h * scale);
        if x == left && flags & SPACE != 0 {
            continue;
        }
        if let Some((prev, low, high)) = previous
            && (prev ^ flags) & CJK != 0
            && low != 0.
            && y - 0.1 <= high
            && high <= y + line_height + 0.1
            && (prev | flags) & NO_GAP == 0
            && prev & NO_GAP_AFTER == 0
            && x > left
        {
            x += space * 0.5;
        }
        if flags & HANG == 0
            && (x + w > right
                || x + w + next > right
                || flags & KEEP_NEXT != 0 && x + w * 2. > right)
        {
            if line.counts.is_empty() {
                return false;
            }
            x = left;
            y -= (line.mode * skip).max(line.max * 1.05);
            if y < bottom {
                return false;
            }
            line = Heights::default();
            line_height = 0.;
            if flags & SPACE != 0 {
                line_height = h;
                continue;
            }
        }
        *pos = [x, y, 1.];
        if flags & SPACE == 0 {
            line.add(h);
        }
        previous = Some((flags, y + dy * scale, y + dy * scale + h));
        x += advance + dx * scale;
    }
    if units.iter().any(|u| u[4] as u16 & FORMULA != 0) {
        pad_formulas(units, out, right, space * 0.32, scale);
    }
    true
}

/// # Safety
/// Input is n contiguous initialized units and 9 geometry scalars.
/// Output is n exclusive initialized triples. All are f64 aligned and disjoint.
/// Returns 1 for a complete plan, 0 for overflow, -1 for compatibility fallback.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_reflow_v1(
    input: *const Unit,
    n: usize,
    params: *const [f64; 9],
    output: *mut Position,
) -> i32 {
    if !(1..=65536).contains(&n)
        || input.is_null()
        || params.is_null()
        || output.is_null()
        || !input.is_aligned()
        || !params.is_aligned()
        || !output.is_aligned()
    {
        return -1;
    }
    let (units, params, out) = unsafe {
        (
            slice::from_raw_parts(input, n),
            *params,
            slice::from_raw_parts_mut(output, n),
        )
    };
    if params
        .iter()
        .chain(units.iter().flatten())
        .any(|v| !v.is_finite() || v.abs() > 1e9)
        || params[4] <= 0.
        || params[2] < params[0]
        || params[3] < params[1]
        || units
            .iter()
            .any(|u| u[1] < 0. || !(0.0..768.).contains(&u[4]) || u[4].fract() != 0.)
    {
        return -1;
    }
    i32::from(place(units, params, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proportional_calendar_digits_wrap_as_one() {
        let units = [
            [10., 10., 0., 0., 18., 10.],
            [4., 10., 0., 0., 256., 4.],
            [5., 10., 0., 0., 256., 5.],
            [5., 10., 0., 0., 256., 5.],
            [5., 10., 0., 0., 256., 5.],
            [9., 10., 0., 0., 530., 9.],
        ];
        let mut out = [[0.; 3]; 6];
        for english in [0., 1.] {
            for width in [30., 33., 36., 39.] {
                assert!(place(
                    &units,
                    [0., 0., width, 40., 1., 1.5, 5., 0., english],
                    &mut out
                ));
                assert!(out[1..].iter().all(|p| p[1] == out[1][1]));
                assert!(out[5][0] + 9. <= width);
                assert_eq!(out[1][1], if width < 38. { 15. } else { 30. });
            }
        }
    }
    #[test]
    fn math_gaps_use_only_remaining_space() {
        let units = [
            [10., 10., 0., 0., 18., 10.],
            [10., 10., 0., 0., 130., 10.],
            [10., 10., 0., 0., 18., 10.],
        ];
        let mut out = [[0.; 3]; 3];
        for (width, expected) in [(30., 20.), (31., 21.), (42., 23.2)] {
            assert!(place(
                &units,
                [0., 0., width, 40., 1., 1.5, 5., 0., 1.],
                &mut out
            ));
            assert_eq!(out[2], [expected, 30., 1.]);
        }
    }
    #[test]
    fn indivisible_formula_and_skipped_space() {
        let units = [
            [8., 10., 0., 0., 2., 8.],
            [12., 16., 1., -2., 2., 12.],
            [2., 10., 0., 0., 3., 2.],
            [8., 10., 0., 0., 2., 8.],
        ];
        let mut out = [[0.; 3]; 4];
        let mut p = [0., 0., 21., 40., 1., 1.5, 5., 0., 1.];
        assert!(place(&units, p, &mut out));
        assert_eq!(out, [[0., 30., 1.], [8., 30., 1.], [0.; 3], [0., 13.2, 1.]]);
        p[1] = 14.;
        assert!(!place(&units, p, &mut out));
    }
    #[test]
    fn english_run_and_opening_punctuation_wrap() {
        let mut u = [
            [7., 10., 0., 0., 2., 7.],
            [3., 10., 0., 0., 0., 3.],
            [3., 10., 0., 0., 0., 3.],
        ];
        let p = [0., 0., 12., 40., 1., 1.5, 5., 0., 1.];
        let mut out = [[0.; 3]; 3];
        for flag in [0., 10.] {
            u[1][4] = flag;
            assert!(place(&u, p, &mut out));
            assert_eq!(out[1], [0., 15., 1.]);
        }
    }
}

/// Most frequent positive font size, choosing the smaller size on ties
/// as in statistics.mode(sorted(sizes)). Zero requests compatibility layout.
///
/// # Safety
/// sizes points to n initialized, aligned doubles for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_font_mode_v1(sizes: *const f64, n: usize) -> f64 {
    if sizes.is_null() || !sizes.is_aligned() || n > 131072 {
        return 0.;
    }
    let mut counts = HashMap::new();
    let mut best = 0;
    let mut mode = 0.;
    for &size in unsafe { slice::from_raw_parts(sizes, n) } {
        if !size.is_finite() || size <= 0. {
            return 0.;
        }
        let count = counts.entry(size.to_bits()).or_insert(0usize);
        *count += 1;
        if *count > best || (*count == best && size < mode) {
            mode = size;
            best = *count;
        }
    }
    mode
}
