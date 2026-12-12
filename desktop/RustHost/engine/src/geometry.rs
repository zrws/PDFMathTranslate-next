//! Match a whole page at once. A tie depends on R-tree traversal order:
//! leave just that character to the reference implementation.
use std::slice;

const NONE: i32 = -1;
const RETRY: i32 = -2;

fn coverage(a: &[f64], b: &[f64]) -> f64 {
    let w = a[2].min(b[2]) - a[0].max(b[0]);
    let h = a[3].min(b[3]) - a[1].max(b[1]);
    if w <= 0. || h <= 0. {
        return 0.;
    }
    w * h / ((a[2] - a[0]) * (a[3] - a[1]))
}

fn classify(glyph: &[f64; 8], regions: &[[f64; 6]]) -> [i32; 2] {
    let (visual, pdf) = glyph.split_at(4);
    let math_box = if coverage(visual, pdf) < 0.2 {
        pdf
    } else {
        visual
    };
    let mut best = NONE;
    let mut formula = NONE;
    let mut rank = f64::INFINITY;
    let mut score = 0.;
    for (i, region) in regions.iter().enumerate() {
        if region[4] <= rank {
            let ratio = coverage(visual, region);
            if ratio > 0. {
                if region[4] < rank || ratio > score {
                    rank = region[4];
                    score = ratio;
                    best = i as i32;
                } else if ratio == score {
                    best = RETRY;
                }
            }
        }
        if region[5] == 1. && coverage(math_box, region) > 0.4 {
            if formula != NONE {
                return [RETRY, RETRY];
            }
            formula = i as i32;
        }
    }
    [best, formula]
}

/// # Safety
/// Caller supplies disjoint aligned arrays of n pairs of visual and physical
/// boxes, m regions (box, priority, formula bit), and n writable index pairs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_assign_v1(
    chars: *const [f64; 8],
    n: usize,
    layouts: *const [f64; 6],
    m: usize,
    results: *mut [i32; 2],
) -> i32 {
    if chars.is_null()
        || layouts.is_null()
        || results.is_null()
        || !(1..=100_000).contains(&n)
        || !(1..=2048).contains(&m)
        || n * m > 8_000_000
    {
        return -1;
    }
    let chars = unsafe { slice::from_raw_parts(chars, n) };
    let regions = unsafe { slice::from_raw_parts(layouts, m) };
    if !chars
        .iter()
        .flatten()
        .chain(regions.iter().flatten())
        .all(|v| v.abs() < 1e10)
    {
        return -1;
    }
    let pairs = unsafe { slice::from_raw_parts_mut(results, n) };
    for (glyph, result) in chars.iter().zip(pairs) {
        *result = classify(glyph, regions);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    const GLYPH: [f64; 8] = [0., 0., 10., 10., 0., 0., 10., 10.];
    #[test]
    fn priority_coverage_and_rtree_tie() {
        let a = [0., 0., 10., 10., 9., 0.];
        let b = [0., 0., 3., 10., 1., 0.];
        assert_eq!(classify(&GLYPH, &[a, b]), [1, NONE]);
        assert_eq!(classify(&GLYPH, &[a, a]), [RETRY, NONE]);
        assert_eq!(classify(&GLYPH, &[a, a, b]), [2, NONE]);
        assert_eq!(
            classify(&GLYPH, &[[10., 0., 12., 10., 1., 0.]]),
            [NONE, NONE]
        );
    }
    #[test]
    fn physical_substitution_and_strict_thresholds() {
        let mut g = GLYPH;
        let a = [10., 0., 15., 10., 4., 1.];
        g[4] = 8.;
        g[6] = 18.;
        assert_eq!(classify(&g, &[a]), [NONE, NONE]);
        g[4] = 9.;
        g[6] = 19.;
        assert_eq!(classify(&g, &[a]), [NONE, 0]);
        assert_eq!(classify(&g, &[a, a]), [RETRY, RETRY]);
        assert_eq!(classify(&g, &[[10., 0., 14., 10., 4., 1.]]), [NONE, NONE]);
    }
}
