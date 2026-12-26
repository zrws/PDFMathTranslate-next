//! Short-lived preview renderer. Metadata requests never load any models.
use anyhow::{Context, Result, ensure};
use brayer::{interp, pdf::Document, render};
use serde_json::json;
use std::{
    io::{self, Write},
    path::Path,
};

pub fn render_to(path: &Path, page: usize, width: usize, mut sink: impl Write) -> Result<()> {
    let doc = Document::load(path)?;
    let pages = doc.get_pages();
    ensure!((1..=10_000).contains(&pages.len()), "不支持的 PDF 页数");
    let page = page.clamp(1, pages.len());
    let image = if width > 0 {
        let id = pages.values().nth(page - 1).context("找不到 PDF 页")?;
        let (r, rotation) = interp::page_box(&doc, *id);
        let (mut w, mut h) = (r[2] - r[0], r[3] - r[1]);
        if matches!(rotation, 90 | 270) {
            std::mem::swap(&mut w, &mut h);
        }
        ensure!(
            w.is_finite() && h.is_finite() && w > 0. && h > 0.,
            "无效的 PDF 页面"
        );
        let scale = (width.clamp(200, 1600) as f32 / w.max(1.)).min(2400. / h.max(1.));
        let rendered = render::render_page_png(&doc, page - 1, 72. * scale)?;
        ensure!(
            rendered.width <= 1602 && rendered.height <= 2402,
            "预览尺寸超过限制"
        );
        rendered.png
    } else {
        Vec::new()
    };
    writeln!(
        sink,
        "{}",
        json!({"page_count":pages.len(),"page_index":page})
    )?;
    sink.write_all(&image)?;
    sink.flush()?;
    Ok(())
}

pub fn run(path: &Path, page: usize, width: usize) -> Result<()> {
    render_to(path, page, width, io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brayer::pdf::edit;
    #[test]
    fn metadata_and_png_respect_limits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("示例.pdf");
        let mut doc = Document::new();
        edit::new_page(&mut doc, 400., 800.)?;
        edit::new_page(&mut doc, 800., 400.)?;
        doc.save(&path)?;
        let mut bytes = vec![];
        render_to(&path, 88, 0, &mut bytes)?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes)?,
            json!({"page_count":2,"page_index":2})
        );
        bytes.clear();
        render_to(&path, 0, 1, &mut bytes)?;
        let img = &bytes[bytes.iter().position(|b| *b == b'\n').unwrap() + 1..];
        assert_eq!(&img[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&img[16..20], &200u32.to_be_bytes());
        assert_eq!(&img[20..24], &400u32.to_be_bytes());
        Ok(())
    }
}
