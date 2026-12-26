//! Assemble page layers once. Discard page traces, glyph runs and rendering
//! contexts as soon as the current group has been imported.
use super::{
    check,
    navigation::{self, Format, Layout},
};
use anyhow::{Context, Result, ensure};
use brayer::{
    interp,
    pdf::{
        Dictionary, Document, Object, ObjectId, Stream,
        edit::{self, Grafter},
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
use tempfile::NamedTempFile;

pub(super) struct Pages {
    source: Arc<Document>,
    turns: HashMap<usize, i64>,
    originals: Vec<ObjectId>,
    copy: Grafter,
    widths: edit::FontWidthIndex,
    translated: Document,
    // Source page index. Unselected pass-through pages keep their original links.
    rendered: Vec<bool>,
    positions: navigation::Positions,
    order: Vec<usize>,
    /// Zero-based position in the output, not the original document.
    first: Option<usize>,
    only: bool,
}

impl Pages {
    pub fn new(source: Arc<Document>, only: bool, turns: HashMap<usize, i64>) -> Self {
        let originals: Vec<_> = source.get_pages().into_values().collect();
        Self {
            rendered: vec![false; originals.len()],
            positions: navigation::Positions::default(),
            originals,
            copy: Grafter::new(&source),
            widths: edit::FontWidthIndex::default(),
            source,
            turns,
            translated: Document::new(),
            order: Vec::new(),
            first: None,
            only,
        }
    }
    fn fill_before(&mut self, next: usize) -> Result<()> {
        let from = self.order.last().copied().unwrap_or(0) + 1;
        ensure!(
            from <= next && next <= self.originals.len() + 1,
            "无效的页顺序"
        );
        if !self.only {
            for number in from..next {
                self.copy.import_page(
                    &self.source,
                    self.originals[number - 1],
                    &mut self.translated,
                )?;
                self.order.push(number);
            }
        }
        Ok(())
    }
    /// Record in-process layout data before appending the corresponding chunk.
    /// A baked rotation changes both geometry and, potentially, annotation order.
    pub(super) fn note_links(&mut self, number: usize, rows: Vec<(usize, [f32; 4])>) {
        if (1..=self.originals.len()).contains(&number) && !self.turns.contains_key(&number) {
            self.positions.record(number, rows);
        }
    }

    pub fn append(&mut self, numbers: &[usize], chunk: &Document) -> Result<()> {
        let ids = chunk.get_pages();
        ensure!(numbers.len() == ids.len(), "翻译后页数不一致");
        let mut graft = self.widths.grafter(chunk, &self.translated);
        for (&num, id) in numbers.iter().zip(ids.into_values()) {
            ensure!(num <= self.originals.len(), "无效的页顺序");
            self.fill_before(num)?;
            self.first.get_or_insert(self.order.len());
            graft.import_page(chunk, id, &mut self.translated)?;
            self.rendered[num - 1] = true;
            self.order.push(num);
        }
        Ok(())
    }

    fn dual(&self, options: &Value, cancel: &AtomicBool) -> Result<Document> {
        let mut dual = Document::new();
        let mut src = Grafter::new(&self.source);
        let mut dst = Grafter::new(&self.translated);
        // BabelDOC's compatibility mode switches both spread and alternating
        // outputs to translation first and skips the clean/compact pass.
        let first =
            options["dual_translate_first"] == true || options["enhance_compatibility"] == true;
        let alternating = options["use_alternating_pages_dual"] == true;
        let ids = self.translated.get_pages();
        ensure!(ids.len() == self.order.len(), "缺少译文页");
        for (&number, target_id) in self.order.iter().zip(ids.into_values()) {
            check(cancel)?;
            let original_id = self.originals[number - 1];
            if alternating {
                if first {
                    dst.import_page(&self.translated, target_id, &mut dual)?;
                }
                src.import_page(&self.source, original_id, &mut dual)?;
                if !first {
                    dst.import_page(&self.translated, target_id, &mut dual)?;
                }
                continue;
            }
            let (r, _) = interp::page_box(&self.translated, target_id);
            let (w, h) = (r[2] - r[0], r[3] - r[1]);
            let id = edit::new_page(&mut dual, w * 2., h)?;
            let mut sides = [[0., 0., w, h], [w, 0., w * 2., h]];
            if first {
                sides.swap(0, 1);
            }
            if edit::page_has_contents(&self.source, original_id) {
                src.stamp_page(
                    &mut dual,
                    id,
                    sides[0],
                    &self.source,
                    original_id,
                    None,
                    true,
                )?;
            }
            if edit::page_has_contents(&self.translated, target_id) {
                dst.stamp_page(
                    &mut dual,
                    id,
                    sides[1],
                    &self.translated,
                    target_id,
                    None,
                    true,
                )?;
            }
        }
        navigation::restore(
            &self.source,
            &self.originals,
            &self.order,
            &mut dual,
            Layout {
                format: if alternating {
                    Format::Alternating
                } else {
                    Format::Spread
                },
                translated_first: first,
                rendered: &self.rendered,
                positions: &self.positions,
                cancel,
            },
        )?;
        if compact_output(options) {
            dual.reuse_identical_streams();
        }
        Ok(dual)
    }

    pub fn finish(mut self, output: &Path, options: &Value, cancel: &AtomicBool) -> Result<Value> {
        self.fill_before(self.originals.len() + 1)?;
        if !self.turns.is_empty() {
            let targets = self.translated.get_pages();
            let source = Arc::make_mut(&mut self.source);
            for (&number, id) in self.order.iter().zip(targets.into_values()) {
                if let Some(turn) = self.turns.get(&number) {
                    edit::rotate_and_bake(source, self.originals[number - 1], 360 - turn)?;
                    edit::rotate_and_bake(&mut self.translated, id, 360 - turn)?;
                }
            }
        }
        let first = self.first.context("没有可输出的选页")?;
        if options["no_mono"] != true {
            navigation::restore(
                &self.source,
                &self.originals,
                &self.order,
                &mut self.translated,
                Layout {
                    format: Format::Mono,
                    translated_first: true,
                    rendered: &self.rendered,
                    positions: &self.positions,
                    cancel,
                },
            )?;
        }
        let mode = options["watermark_output_mode"]
            .as_str()
            .unwrap_or("watermarked");
        let mut pending = vec![];
        let mut files = json!({});
        let compact = compact_output(options);
        if compact {
            self.translated.reuse_identical_streams();
        }
        for marked in [false, true] {
            check(cancel)?;
            if (marked && mode == "no_watermark") || (!marked && mode == "watermarked") {
                continue;
            }
            if marked {
                watermark(&mut self.translated, first)?;
            }
            let suffix = if mode == "both" && !marked {
                "_no_watermark"
            } else {
                ""
            };
            if options["no_mono"] != true {
                let key = format!("mono{suffix}");
                pending.push(stage(output, &self.translated, &key, compact)?);
                files[key] = json!(pending.last().unwrap().1);
            }
            if options["no_dual"] != true {
                let key = format!("dual{suffix}");
                let dual = self.dual(options, cancel)?;
                pending.push(stage(output, &dual, &key, compact)?);
                files[key] = json!(pending.last().unwrap().1);
            }
        }
        check(cancel)?;
        ensure!(!pending.is_empty(), "至少选择一种 PDF 输出");
        for (tmp, path) in pending {
            tmp.persist_noclobber(path)?;
        }
        Ok(files)
    }
}

fn compact_output(options: &Value) -> bool {
    options["skip_clean"] != true && options["enhance_compatibility"] != true
}

fn stage(
    directory: &Path,
    doc: &Document,
    key: &str,
    compact: bool,
) -> Result<(NamedTempFile, PathBuf)> {
    let target = directory.join(format!("{key}.pdf"));
    let mut tmp = NamedTempFile::new_in(directory)?;
    let mut buf = BufWriter::with_capacity(128 * 1024, tmp.as_file_mut());
    if compact {
        doc.save_compact_to(&mut buf)?;
    } else {
        doc.save_to(&mut buf)?;
    }
    buf.flush()?;
    drop(buf);
    tmp.as_file().sync_all()?;
    Ok((tmp, target))
}

/// Stamp a small attribution in a separate Form XObject. The unmarked
/// documents have already been serialized and never contain this layer.
fn watermark(doc: &mut Document, idx: usize) -> Result<()> {
    let target = doc
        .get_pages()
        .into_values()
        .nth(idx)
        .context("水印页面不存在")?;
    let (r, _) = interp::page_box(doc, target);
    let (w, h) = (r[2] - r[0], r[3] - r[1]);
    let mut stamp = Document::new();
    let page = edit::new_page(&mut stamp, w, h)?;
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    let mut fonts = Dictionary::new();
    fonts.set("F", font);
    let mut resources = Dictionary::new();
    resources.set("Font", fonts);
    let size = 8f32.min(w / 26.).min(h / 10.);
    let content = format!(
        "q 0.38 g BT /F {size:.4} Tf {size:.4} {size:.4} Td (Translated by PDFMathTranslate) Tj ET Q\n"
    );
    let stream = stamp.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
    let p = stamp.get_dictionary_mut(page)?;
    p.set("Resources", resources);
    p.set("Contents", stream);
    Grafter::new(&stamp).stamp_page(doc, target, [0., 0., w, h], &stamp, page, None, true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_copies_and_variants() -> Result<()> {
        let mut src = Document::new();
        for w in [100., 200., 300., 400.] {
            edit::new_page(&mut src, w, 500.)?;
        }
        let mut chunk = Document::new();
        for w in [200., 400.] {
            edit::new_page(&mut chunk, w, 500.)?;
        }
        for only in [false, true] {
            for alternating in [false, true] {
                let tmp = tempfile::tempdir()?;
                let mut output = Pages::new(Arc::new(src.clone()), only, HashMap::new());
                output.append(&[2, 4], &chunk)?;
                let opts = json!({"use_alternating_pages_dual":alternating,"watermark_output_mode":"both","dual_translate_first":true});
                let outputs = output.finish(tmp.path(), &opts, &AtomicBool::new(false))?;
                assert_eq!(outputs.as_object().unwrap().len(), 4);
                for (key, file) in outputs.as_object().unwrap() {
                    let pdf = Document::load(file.as_str().unwrap())?;
                    let n = if only { 2 } else { 4 };
                    assert_eq!(
                        pdf.get_pages().len(),
                        if alternating && key.starts_with("dual") {
                            2 * n
                        } else {
                            n
                        }
                    );
                    let r = interp::page_box(&pdf, *pdf.get_pages().values().next().unwrap()).0;
                    let width = if only { 200. } else { 100. };
                    assert_eq!(
                        r[2] - r[0],
                        if !alternating && key.starts_with("dual") {
                            2. * width
                        } else {
                            width
                        }
                    );
                }
            }
        }
        Ok(())
    }
}
