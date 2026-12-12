//! High-confidence, horizontal, text-only pages. Reject the entire proposal
//! if even one line resembles a table, equation, list, or floating label.
use std::slice;

// text box, font size, 1 for alphabetic
type Glyph = [f64; 6];
type Region = [f64; 4];

fn regions(g: &[Glyph], out: &mut [Region]) -> Option<usize> {
    let em = g[0][4];
    if !(5.0..=32.).contains(&em)
        || g.iter().any(|c| {
            c.iter().any(|x| !x.is_finite() || x.abs() > 1e6)
                || c[2] < c[0]
                || c[3] <= c[1]
                || (c[4] - em).abs() > 0.03 * em
                || !matches!(c[5], 0. | 1.)
                || c[2] - c[0] > 1.5 * em
                || !(0.72 * em..=1.35 * em).contains(&(c[3] - c[1]))
        })
    {
        return None;
    }
    let mut start = 0;
    let mut lines = Vec::new();
    // Accept monotone LTR runs only. Do not move or reorder any glyph.
    while start < g.len() {
        let mut end = start + 1;
        while end < g.len() && (g[end][1] - g[start][1]).abs() <= em * 0.05 {
            let gap = g[end][0] - g[end - 1][2];
            if !(-0.35 * em..=0.9 * em).contains(&gap) {
                return None;
            }
            end += 1;
        }
        let line = &g[start..end];
        let width = g[end - 1][2] - g[start][0];
        if width < 7. * em
            || line.iter().filter(|c| c[5] == 1.).count() * 5 < line.len() * 3
            || line.len() < 16
        {
            return None;
        }
        lines.push([g[start][0], g[start][1], g[end - 1][2], g[start][3]]);
        if lines.len() > 200 {
            return None;
        }
        start = end;
    }
    if lines.len() < 4 {
        return None;
    }
    let mut n = 0;
    let mut col = 0;
    let mut left = lines[0][0];
    for (i, &b) in lines.iter().enumerate() {
        let mut new = i == 0;
        if i > 0 {
            let prev = lines[i - 1];
            let gap = prev[1] - b[1];
            if gap < 0.
                && col == 0
                && i >= 4
                && lines.len() - i >= 4
                && lines[..i].iter().all(|a| a[2] + 1.9 * em <= b[0])
            {
                left = b[0];
                col = 1;
                new = true;
            } else if (b[0] - left).abs() > 0.25 * em
                || gap < 1.1 * em
                || gap > 5. * em
                || b[3] >= prev[1]
            {
                return None;
            } else if gap >= 1.7 * em {
                new = true
            }
        }
        if new {
            *out.get_mut(n)? = b;
            n += 1;
        } else {
            let item = &mut out[n - 1];
            item[0] = item[0].min(b[0]);
            item[1] = b[1];
            item[2] = item[2].max(b[2]);
        }
    }
    Some(n)
}

/// # Safety
/// src points to n initialized aligned glyphs. out points to 200 disjoint
/// writable and initialized regions. A zero result requires model inference.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_plain_v1(src: *const Glyph, n: usize, out: *mut Region) -> i32 {
    if !(64..=20000).contains(&n)
        || src.is_null()
        || out.is_null()
        || !src.is_aligned()
        || !out.is_aligned()
    {
        return 0;
    }
    unsafe {
        regions(
            slice::from_raw_parts(src, n),
            slice::from_raw_parts_mut(out, 200),
        )
    }
    .unwrap_or(0) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn columns_and_paragraph_gaps() {
        let mut g = vec![];
        for x in [20., 220.] {
            for y in [160., 146., 120., 106.] {
                for j in 0..20 {
                    let a = x + 5. * j as f64;
                    g.push([a, y, a + 5., y + 10., 10., 1.])
                }
            }
        }
        let mut out = [[0.; 4]; 200];
        assert_eq!(regions(&g, &mut out), Some(4));
        assert_eq!(out[2], [220., 146., 320., 170.]);
        let saved = g[18];
        for (k, v) in [(0, 135.), (4, 7.), (1, 153.), (3, f64::INFINITY)] {
            g[18][k] = v;
            assert_eq!(regions(&g, &mut out), None);
            g[18] = saved;
        }
        for c in &mut g[..12] {
            c[5] = 0.
        }
        assert_eq!(regions(&g, &mut out), None);
    }
}
