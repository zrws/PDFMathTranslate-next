//! Page ranges follow pdf2zh's one-based, inclusive CLI syntax.
use anyhow::{Context, Result, ensure};

pub fn select(spec: &str, total: usize) -> Result<Vec<usize>> {
    ensure!(
        (1..=10000).contains(&total),
        "PDF 页数需在 1 到 10000 之间。"
    );
    select_for_translation(spec, total)
}

/// Parse once before network/resource work without inventing a page count.
/// The actual selection always happens against the current document.
pub(crate) fn validate_syntax(spec: &str) -> Result<()> {
    visit_ranges(spec, |_, _| {})
}

fn visit_ranges(spec: &str, mut visit: impl FnMut(usize, usize)) -> Result<()> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Ok(());
    }
    ensure!(spec.len() <= 65536, "页码范围过长。");
    let page = |s: &str| -> Result<usize> {
        let s = s.trim();
        ensure!(
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()),
            "页码范围无效，例如 1,3,5-10。"
        );
        let n = s.parse().context("页码范围无效。")?;
        ensure!(n > 0, "页码从 1 开始。");
        Ok(n)
    };
    for item in spec.split(',') {
        let (first, last) = if let Some((start, end)) = item.trim().split_once('-') {
            (
                if start.is_empty() { 1 } else { page(start)? },
                if end.is_empty() {
                    usize::MAX
                } else {
                    page(end)?
                },
            )
        } else {
            let n = page(item)?;
            (n, n)
        };
        ensure!(first <= last, "页码范围的起始页不能大于结束页。");
        visit(first, last);
    }
    Ok(())
}

/// Settings, previews and desktop uploads retain the 10,000-page limit above.
/// The CLI and JSON API can select sparse pages up to the writer's own limit.
pub(crate) fn select_for_translation(spec: &str, total: usize) -> Result<Vec<usize>> {
    use brayer::pdf::edit::MAX_DUAL_PAGES;
    ensure!(
        (1..=MAX_DUAL_PAGES).contains(&total),
        "PDF 页数需在 1 到 {MAX_DUAL_PAGES} 之间。"
    );
    let spec = spec.trim();
    if spec.is_empty() {
        return Ok((1..=total).collect());
    }
    // Difference array bounds work even if a client repeats large ranges.
    let mut counts = vec![0i32; total + 2];
    visit_ranges(spec, |first, last| {
        // The legacy parser applies the ranges to pages that actually
        // exist. In a batch, even a short document can satisfy 1-100.
        if first <= total {
            counts[first] += 1;
            counts[last.min(total) + 1] -= 1;
        }
    })?;
    let mut depth = 0;
    let selected: Vec<_> = (1..=total)
        .filter(|&idx| {
            depth += counts[idx];
            depth > 0
        })
        .collect();
    ensure!(!selected.is_empty(), "页码超出文档范围（共 {total} 页）。");
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_validates_syntax_before_applying_per_document_limits() {
        use brayer::pdf::edit::MAX_DUAL_PAGES;
        let spec = "10001,99999-";
        validate_syntax(spec).unwrap();
        assert!(validate_syntax("10001,0").is_err());
        assert!(validate_syntax("10001-10000").is_err());
        assert!(validate_syntax(&"9".repeat(65_537)).is_err());
        assert!(select(spec, 10_001).is_err());
        assert!(select("1", 10_001).is_err());
        assert_eq!(select_for_translation(spec, 10_001).unwrap(), [10_001]);
        assert_eq!(
            select_for_translation(spec, MAX_DUAL_PAGES).unwrap(),
            [10_001, 99_999, 100_000]
        );
        assert!(select_for_translation("1", MAX_DUAL_PAGES + 1).is_err());
        assert!(select_for_translation(spec, 10_000).is_err());
        assert!(select_for_translation("", 0).is_err());
    }

    #[test]
    fn open_and_overlapping_ranges() {
        assert_eq!(select(" 6- , 3, -2,2-3", 8).unwrap(), [1, 2, 3, 6, 7, 8]);
        assert_eq!(select("", 3).unwrap(), [1, 2, 3]);
        assert_eq!(select("-", 4).unwrap(), [1, 2, 3, 4]);
        assert_eq!(select("-10", 4).unwrap(), [1, 2, 3, 4]);
        assert_eq!(select("1-99", 4).unwrap(), [1, 2, 3, 4]);
        assert_eq!(select("2,4-99,15-", 4).unwrap(), [2, 4]);
        assert_eq!(select(&format!("3-{}", usize::MAX), 4).unwrap(), [3, 4]);
        for spec in [
            "1-2-3", "0", "1,,3", "3-2", "9", "9-10", "9-", "-0", "1 2", "+1", "1,",
        ] {
            assert!(select(spec, 8).is_err(), "{spec}");
        }
    }
}
