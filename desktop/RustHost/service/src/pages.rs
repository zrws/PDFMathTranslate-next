//! Page ranges follow pdf2zh's one-based, inclusive CLI syntax.
use anyhow::{Context, Result, ensure};

pub fn select(spec: &str, total: usize) -> Result<Vec<usize>> {
    ensure!(
        (1..=10000).contains(&total),
        "PDF 页数需在 1 到 10000 之间。"
    );
    let spec = spec.trim();
    if spec.is_empty() {
        return Ok((1..=total).collect());
    }
    ensure!(spec.len() <= 65536, "页码范围过长。");
    let page = |s: &str| -> Result<usize> {
        let s = s.trim();
        ensure!(
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()),
            "页码范围无效，例如 1,3,5-10。"
        );
        let n = s.parse().context("页码范围无效。")?;
        ensure!(
            (1..=total).contains(&n),
            "页码超出文档范围（共 {total} 页）。"
        );
        Ok(n)
    };
    // Difference array bounds work even if a client repeats large ranges.
    let mut counts = vec![0i32; total + 2];
    for item in spec.split(',') {
        let (first, last) = if let Some((start, end)) = item.trim().split_once('-') {
            ensure!(!start.is_empty() || !end.is_empty(), "缺少页码。");
            (
                if start.is_empty() { 1 } else { page(start)? },
                if end.is_empty() { total } else { page(end)? },
            )
        } else {
            let n = page(item)?;
            (n, n)
        };
        ensure!(first <= last, "页码范围的起始页不能大于结束页。");
        counts[first] += 1;
        counts[last + 1] -= 1;
    }
    let mut depth = 0;
    Ok((1..=total)
        .filter(|&idx| {
            depth += counts[idx];
            depth > 0
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_and_overlapping_ranges() {
        assert_eq!(select(" 6- , 3, -2,2-3", 8).unwrap(), [1, 2, 3, 6, 7, 8]);
        assert_eq!(select("", 3).unwrap(), [1, 2, 3]);
        for spec in ["1-2-3", "0", "1,,3", "3-2", "-", "-10", "1 2", "+1", "1,"] {
            assert!(select(spec, 8).is_err(), "{spec}");
        }
    }
}
