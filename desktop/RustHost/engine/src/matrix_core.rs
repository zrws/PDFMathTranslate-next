//! Reclassify a table only when both outer edges contain full-height
//! extensible TeX brackets and the interior has math but no prose.
pub(super) fn matrix(glyphs: &[[f32; 3]]) -> bool {
    let mut edges = [(0, 1.0_f32, 0.0_f32); 2];
    let mut math = 0;
    for &[x, y, kind] in glyphs {
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return false;
        }
        match kind {
            1. => math += 1,
            2. if x <= 0.12 || x >= 0.88 => {
                let edge = &mut edges[usize::from(x >= 0.88)];
                edge.0 += 1;
                edge.1 = edge.1.min(y);
                edge.2 = edge.2.max(y);
            }
            0. | 2. => (),
            _ => return false,
        }
    }
    math >= 4
        && edges
            .iter()
            .all(|&(n, low, high)| n >= 3 && low <= 0.25 && high >= 0.75)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matched_full_height_brackets_only() {
        let mut pts = vec![[0.4, 0.5, 1.]; 4];
        for x in [0.03, 0.96] {
            for y in [0.1, 0.5, 0.9] {
                pts.push([x, y, 2.]);
            }
        }
        assert!(matrix(&pts));
        pts.push([0.3, 0.15, 3.]); // text cell
        assert!(!matrix(&pts));
        pts.pop();
        pts.pop();
        assert!(!matrix(&pts));
    }
}
