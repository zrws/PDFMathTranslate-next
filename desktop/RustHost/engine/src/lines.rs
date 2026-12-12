//! Resolve reading lines inside one layout region in PDF coordinates.
//! Keep paint order within a line: sorting by x breaks TeX scripts and accents.
use std::slice;

// visual bounds, text box midpoint, font size, text anchor flag
type Glyph = [f64; 7];
type Label = [u32; 2]; // row, column (bit 0) and word boundary after glyph (bit 1)

// PDF widths and visual ink bounds can differ substantially. Only the
// advances, not the ink bounds, are suitable for detecting missing spaces.
fn boundaries(g: &[Glyph], labels: &mut [Label], metrics: &[[f64; 3]]) {
    for i in 0..g.len() - 1 {
        let a = g[i];
        let b = g[i + 1];
        let left = metrics[i];
        let right = metrics[i + 1];
        if !prose(&a)
            || !prose(&b)
            || left[2] == 0.
            || right[2] != left[2]
            || labels[i] != labels[i + 1]
            || (a[4] - b[4]).abs() > a[5] * 0.06
            || (a[5] - b[5]).abs() > a[5] * 0.02
        {
            continue;
        }
        let gap = (right[0] - left[1]) / a[5];
        if !(0.2..=0.8).contains(&gap) {
            continue;
        }
        // Require adjacent tightly spaced letters. Avoid letter-spaced
        // headings, initials and isolated variables.
        let tight = |j: usize| {
            let a = metrics[j];
            let b = metrics[j + 1];
            a[2] == left[2] && b[2] == left[2] && (b[0] - a[1]).abs() < 0.1 * g[i][5]
        };
        if (i > 0 && tight(i - 1)) || (i + 2 < g.len() && tight(i + 1)) {
            labels[i][1] |= 2;
        }
    }
}

// Exact quarter-point coverage of the legacy line scan. A sparse page cannot
// cause an allocation proportional to its height.
fn components(g: &[Glyph], labels: &mut [Label]) {
    let top = g.iter().map(|c| c[3]).fold(f64::NEG_INFINITY, f64::max);
    let bottom = g.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min);
    labels.fill([0; 2]);
    if top - bottom < 5. {
        return;
    }
    let mut spans = g
        .iter()
        .enumerate()
        .map(|(i, c)| {
            (
                ((top - c[3]) * 4.).floor() as i64,
                ((top - c[1]) * 4.).floor() as i64,
                i,
            )
        })
        .collect::<Vec<_>>();
    spans.sort_unstable();
    let mut last = 0;
    let mut row = 0;
    for (start, end, i) in spans {
        if start > last + 1 {
            row += 1
        }
        last = last.max(end);
        labels[i][0] = row;
    }
}

fn prose(c: &Glyph) -> bool {
    c[6] == 1.
}
fn median(a: &mut [f64]) -> f64 {
    let m = a.len() / 2;
    *a.select_nth_unstable_by(m, f64::total_cmp).1
}

// An exponent or a tall glyph can bridge adjacent lines. Require a real
// carriage return and stable text on BOTH sides. A formula is never an anchor.
fn refine(g: &[Glyph], labels: &mut [Label]) -> u32 {
    let mut extra = 0;
    let mut start = 0;
    while start < g.len() {
        let id = labels[start][0];
        let mut end = start + 1;
        while end < g.len() && labels[end][0] == id {
            end += 1
        }
        let mut split = start;
        let mut anchors = 0;
        for i in start..end {
            let c = &g[i];
            if i > split
                && anchors >= 5
                && prose(c)
                && prose(&g[i - 1])
                && g[i - 1][0] - c[0] >= 3.0 * c[5]
                && g[i - 1][4] - c[4] >= 0.76 * c[5]
                && g[i - 1][4] - c[4] <= 2. * c[5]
            {
                let coherent = |r: &Glyph, center: f64| {
                    prose(r)
                        && (r[4] - center).abs() < 0.2 * c[5]
                        && (r[5] - c[5]).abs() < 0.2 * c[5]
                };
                if g[split..i]
                    .iter()
                    .rev()
                    .take(12)
                    .filter(|r| coherent(r, g[i - 1][4]))
                    .count()
                    >= 5
                    && g[i..end]
                        .iter()
                        .take(12)
                        .filter(|r| coherent(r, c[4]))
                        .count()
                        >= 5
                {
                    extra += 1;
                    split = i;
                    anchors = 0;
                }
            }
            anchors += usize::from(prose(c));
            labels[i][0] += extra;
        }
        start = end;
    }
    extra
}

// Split only strong, repeated gutters. Require one aligned gap on every row,
// substantive runs on both sides, and no mathematical or bidi content.
fn columns(g: &[Glyph], labels: &mut [Label], em: f64) -> bool {
    if labels.iter().any(|l| l[0] >= 512) || g.iter().any(|c| c[6] < 0.) {
        return false;
    }
    let rows = labels.last().unwrap()[0] as usize + 1;
    if rows < 3 {
        return false;
    }
    let mut start = 0;
    let mut lo = f64::NEG_INFINITY;
    let mut hi = f64::INFINITY;
    for row in 0..rows {
        let mut end = start;
        while end < g.len() && labels[end][0] as usize == row {
            end += 1
        }
        let line = &g[start..end];
        let mut cut = None;
        for (i, pair) in line.windows(2).enumerate() {
            let gap = pair[1][0] - pair[0][2];
            if gap < -em {
                return false;
            }
            if gap >= 2.1 * em {
                if cut.is_some() {
                    return false;
                }
                cut = Some(i + 1);
                lo = lo.max(pair[0][2]);
                hi = hi.min(pair[1][0]);
            }
        }
        let Some(idx) = cut else { return false };
        if hi - lo < 1.9 * em
            || [&line[..idx], &line[idx..]]
                .iter()
                .any(|s| s.iter().filter(|c| prose(c)).count() < 5)
        {
            return false;
        }
        start = end;
    }
    for (c, l) in g.iter().zip(labels) {
        l[1] = u32::from(c[0] >= hi)
    }
    true
}

fn plan(g: &[Glyph], labels: &mut [Label], allow_columns: bool) -> i32 {
    if g.iter().any(|c| {
        c.iter().any(|v| !v.is_finite() || v.abs() > 1e7)
            || c[0] > c[2]
            || c[1] > c[3]
            || c[5] <= 0.
            || !matches!(c[6], -1. | 0. | 1.)
    }) {
        return -1;
    }
    components(g, labels);
    // Non-monotone paint order still uses geometric vertical order. Avoid
    // ambiguous source-adjacency decisions for those regions.
    if g.len() < 10 || labels.windows(2).any(|p| p[0][0] > p[1][0]) {
        return 0;
    }
    let mut result = i32::from(refine(g, labels) > 0);
    if allow_columns && labels.last().unwrap()[0] >= 2 {
        let mut sizes = g.iter().map(|c| c[5]).collect::<Vec<_>>();
        if columns(g, labels, median(&mut sizes)) {
            result |= 2
        }
    }
    result
}

/// # Safety
/// The caller owns n initialized aligned glyphs, n aligned text metrics
/// and n disjoint writable pairs of u32. All stay live until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_lines_v1(
    src: *const Glyph,
    metrics: *const [f64; 3],
    n: usize,
    mode: u8,
    out: *mut Label,
) -> i32 {
    if !(1..=65536).contains(&n)
        || mode > 1
        || src.is_null()
        || metrics.is_null()
        || !metrics.is_aligned()
        || out.is_null()
        || !src.is_aligned()
        || !out.is_aligned()
    {
        return -1;
    }
    unsafe {
        let g = slice::from_raw_parts(src, n);
        let m = slice::from_raw_parts(metrics, n);
        let labels = slice::from_raw_parts_mut(out, n);
        if m.iter().flatten().any(|v| !v.is_finite()) {
            return -1;
        }
        let status = plan(g, labels, mode != 0);
        if status >= 0 {
            boundaries(g, labels, m)
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(x: f64, y: f64) -> Vec<Glyph> {
        (0..7)
            .map(|i| {
                let a = x + i as f64 * 5.;
                [a, y, a + 5., y + 10., y + 5., 10., 1.]
            })
            .collect()
    }
    #[test]
    fn words_need_neighbors_and_matching_fonts() {
        let g = word(0., 0.);
        let mut m: Vec<_> = g.iter().map(|c| [c[0], c[2], 1.]).collect();
        for c in &mut m[3..] {
            c[0] += 2.4;
            c[1] += 2.4
        }
        let mut labels = [[0; 2]; 7];
        boundaries(&g, &mut labels, &m);
        assert_eq!(labels[2][1], 2);
        labels.fill([0; 2]);
        m[2][2] = 0.;
        boundaries(&g, &mut labels, &m);
        assert_eq!(labels[2][1], 0);
        for (i, c) in m.iter_mut().enumerate() {
            *c = [8. * i as f64, 8. * i as f64 + 5., 1.]
        }
        boundaries(&g, &mut labels, &m);
        assert!(labels.iter().all(|l| l[1] == 0));
    }
    #[test]
    fn crossing_script_and_dense_prose() {
        let mut c = word(20., 30.);
        c[1][1] = 26.;
        c[1][6] = -1.;
        c.extend(word(20., 19.));
        let mut labels = vec![[0; 2]; 14];
        assert_eq!(plan(&c, &mut labels, true), 1);
        assert_eq!(labels[1], [0, 0]);
        assert_eq!(labels[7], [1, 0]);
        for r in &mut c[7..] {
            r[6] = -1.
        }
        assert_eq!(plan(&c, &mut labels, true), 0);
        assert_eq!(labels[7], [0, 0]);
    }
    #[test]
    fn only_consistent_columns() {
        let mut g = vec![];
        for y in [60., 45., 30.] {
            g.extend(word(0., y));
            g.extend(word(110., y));
        }
        let mut l = vec![[0; 2]; 42];
        assert_eq!(plan(&g, &mut l, true), 2);
        assert_eq!(l[10], [0, 1]);
        assert_eq!(l[28], [2, 0]);
        assert_eq!(plan(&g, &mut l, false), 0);
        g[0][6] = -1.;
        assert_eq!(plan(&g, &mut l, true), 0);
        g[0][6] = 1.;
        g[7][0] = 36.;
        assert_eq!(plan(&g, &mut l, true), 0);
    }
    #[test]
    fn order_and_extremes() {
        let mut g = word(0., 1.);
        g.extend(word(0., 1e6));
        let mut l = vec![[0; 2]; 14];
        assert_eq!(plan(&g, &mut l, true), 0);
        assert_eq!(l[0], [1, 0]);
        assert_eq!(l[7], [0, 0]);
        g[2][4] = f64::NAN;
        assert_eq!(plan(&g, &mut l, true), -1);
    }
}
