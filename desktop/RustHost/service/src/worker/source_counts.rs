//! Per-page source text statistics for the public JSON and Python APIs.
//! Reuse the prescan. Never retain a full-document text copy, count a
//! page again after rotation, or charge for a layout/translation retry.
use anyhow::Result;
use brayer::{
    engine::pdf_ops::{self, DocPreScan},
    interp::Trace,
    pdf::Document,
};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

type Totals = (usize, usize);

fn valid(ch: &char) -> bool {
    ch.is_whitespace()
        || (*ch != char::REPLACEMENT_CHARACTER
            && !matches!(
                ch.general_category(),
                GeneralCategory::Control
                    | GeneralCategory::PrivateUse
                    | GeneralCategory::Unassigned
            ))
}

pub(super) fn prepare(
    doc: &mut Document,
    selected: &[usize],
    enabled: bool,
) -> Result<(DocPreScan, Option<Totals>)> {
    if !enabled {
        return Ok((pdf_ops::prepare_pages(doc, Some(selected))?.1, None));
    }
    // Prescan already limits parallelism. Only initialize the vocabulary
    // for documents with usable text and release it before loading ONNX.
    tiktoken::set_parallelism(1);
    let encoder = OnceLock::new();
    let characters = AtomicUsize::new(0);
    let tokens = AtomicUsize::new(0);
    let count = |trace: &Trace| {
        let mut page = String::with_capacity(trace.glyphs.len());
        let shown = brayer::rawdict::translation_visibility(trace);
        for (glyph, visible) in trace.glyphs.iter().zip(shown) {
            if !visible {
                continue;
            }
            page.extend(
                std::iter::once(glyph.code)
                    .chain(glyph.extra.iter().copied())
                    .filter_map(char::from_u32)
                    .filter(valid),
            );
        }
        if !page.is_empty() {
            let bpe = encoder.get_or_init(tiktoken::encoding::o200k_base);
            characters.fetch_add(page.chars().count(), Ordering::Relaxed);
            tokens.fetch_add(bpe.count(&page), Ordering::Relaxed);
        }
    };
    let (_, scan) = pdf_ops::prepare_pages_with_observer(doc, Some(selected), Some(&count))?;
    Ok((scan, Some((characters.into_inner(), tokens.into_inner()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_page_counts_use_the_original_o200k_vocabulary() {
        let encoder = tiktoken::encoding::o200k_base();
        for (line, tokens) in [
            ("This final page is deliberately rotated.", 7),
            ("a 文\n∫", 5),
            ("本文论证混合数学 Equation x² = 4.", 13),
        ] {
            assert_eq!(encoder.count(line), tokens);
        }
    }

    #[test]
    fn visible_source_text_excludes_unmapped_glyphs() {
        let text: String = "a\u{e102}\u{0002} 文\n\u{fffd}∫"
            .chars()
            .filter(valid)
            .collect();
        assert_eq!(text, "a 文\n∫");
    }
}
