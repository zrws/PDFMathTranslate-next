//! [INPUT]: depends on `tiny-skia`, `png`, `crate::pdf::{Document, PdfError}`, and submodules
//!          `color`, `image`, `glyph`, `shade`, `canvas`
//! [OUTPUT]: provides `RenderError`, `RenderedImage`, `RenderedPng`, `render_page_rgb`,
//!           `render_page_rgb_with_cache`, `render_page_png`, `render_page_png_with_cache`, `encode_rgb_png`, indexed page targets and OOM/recursion safety constants
//! [POS]: pure-Rust PDF page rasterizer (Phase B2) replacing all remaining PyMuPDF `get_pixmap`
//!        calls. Reuses the opaque RGBA canvas for preview, layout and OCR RGB output.
//! [PROTOCOL]: Update this header on change, then check ../../README.md

pub mod canvas;
pub mod color;
pub mod glyph;
pub mod image;
pub mod shade;

use std::fmt;

use crate::pdf::{Document, PdfError};

// ============================================================================
// Safety Limits (OOM & Recursion Guards)
// ============================================================================

/// Maximum rendered output pixels per page/clip (~256 MB RGBA8888).
pub const MAX_RENDER_PIXELS: u64 = 64_000_000;

/// Maximum decoded image XObject / inline image pixels before allocation (~400 MB RGBA).
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;

/// Maximum nesting depth for Form XObjects, Tiling Patterns, and Type 3 CharProcs.
pub const MAX_RENDER_DEPTH: usize = 32;

/// Maximum total PDF content-stream operators executed during one page render.
pub const MAX_RENDER_OPS: usize = 2_000_000;

// ============================================================================
// Public Types
// ============================================================================

#[derive(Debug)]
pub struct RenderError(pub String);

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RenderError {}

impl From<PdfError> for RenderError {
    fn from(e: PdfError) -> Self {
        Self(format!("PDF error: {e}"))
    }
}

/// Rendered RGB888 image (contiguous HWC `u8`, `rgb.len() == width * height * 3`)
/// plus pixel-grid origin `(origin_x, origin_y)` matching MuPDF's `Pixmap.x` / `Pixmap.y`.
#[derive(Debug, Clone)]
pub struct RenderedImage {
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
}

/// Encoded PNG preview for one page along with its pixel dimensions and document page count.
#[derive(Debug, Clone)]
pub struct RenderedPng {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub total_pages: usize,
}

// ============================================================================
// Public Entry Points
// ============================================================================

/// Keep public page-index entry points, but let the engines pass a page
/// already resolved in this exact document. Object numbers never cross
/// between the immutable source and the group's editable page copy.
#[derive(Clone, Copy)]
pub(crate) enum PageTarget {
    Index(usize),
    Resolved(crate::pdf::ObjectId),
}

impl PageTarget {
    fn resolve(self, doc: &Document) -> Result<crate::pdf::ObjectId, RenderError> {
        match self {
            Self::Resolved(id) => {
                doc.get_dictionary(id)?;
                Ok(id)
            }
            Self::Index(index) => {
                let pages = doc.get_pages();
                pages.values().nth(index).copied().ok_or_else(|| {
                    RenderError(format!(
                        "page index {index} out of range (document has {} pages)",
                        pages.len()
                    ))
                })
            }
        }
    }
}

/// Renders 0-based `page_index` of `doc` at `dpi` (optionally cropped to top-down `clip`
/// `[x0, y0, x1, y1]` in displayed page points) onto an opaque white background and returns RGB888.
pub fn render_page_rgb(
    doc: &Document,
    page_index: usize,
    dpi: f32,
    clip: Option<[f32; 4]>,
) -> Result<RenderedImage, RenderError> {
    render_target_rgb(doc, PageTarget::Index(page_index), dpi, clip)
}

/// Same as [`render_page_rgb`], reusing a caller-provided [`glyph::RenderFontCache`] across
/// pages of the same immutable `doc`.
pub fn render_page_rgb_with_cache(
    doc: &Document,
    page_index: usize,
    dpi: f32,
    clip: Option<[f32; 4]>,
    font_cache: &mut glyph::RenderFontCache,
) -> Result<RenderedImage, RenderError> {
    render_target_rgb_with_cache(doc, PageTarget::Index(page_index), dpi, clip, font_cache)
}

pub(crate) fn render_target_rgb(
    doc: &Document,
    page: PageTarget,
    dpi: f32,
    clip: Option<[f32; 4]>,
) -> Result<RenderedImage, RenderError> {
    render_target_rgb_with_cache(doc, page, dpi, clip, &mut glyph::RenderFontCache::new())
}

fn render_target_rgb_with_cache(
    doc: &Document,
    page: PageTarget,
    dpi: f32,
    clip: Option<[f32; 4]>,
    font_cache: &mut glyph::RenderFontCache,
) -> Result<RenderedImage, RenderError> {
    let (pixmap, origin_x, origin_y) =
        canvas::render_target_to_pixmap(doc, page, dpi, clip, font_cache)?;
    let width = pixmap.width();
    let height = pixmap.height();
    let rgb = canvas_into_rgb(pixmap);
    Ok(RenderedImage {
        rgb,
        width,
        height,
        origin_x,
        origin_y,
    })
}

/// The renderer clears the canvas to opaque white. Its premultiplied
/// colors are already RGB. Pack them into the same allocation from left
/// to right, never overwriting a later pixel. This avoids holding both a
/// 4-byte canvas and a 3-byte OCR input image at the same time.
fn canvas_into_rgb(pixmap: tiny_skia::Pixmap) -> Vec<u8> {
    let mut bytes = pixmap.take();
    let pixels = bytes.len() / 4;
    for i in 1..pixels {
        let start = 4 * i;
        bytes.copy_within(start..start + 3, 3 * i);
    }
    bytes.truncate(3 * pixels);
    bytes.shrink_to_fit();
    bytes
}

#[cfg(test)]
#[test]
fn resolved_raster_matches_indexed_and_does_not_revisit_the_page_tree() {
    use crate::pdf::{Dictionary, Stream, edit};

    let mut doc = Document::new();
    edit::new_page(&mut doc, 17., 29.).unwrap();
    let id = edit::new_page(&mut doc, 64., 36.).unwrap();
    let ink = doc.add_object(Stream::new(Dictionary::new(), b"1 0 0 rg 3 8 40 21 re f\n".to_vec()));
    let page = doc.get_dictionary_mut(id).unwrap();
    page.set("Rotate", 90i64);
    page.set("Contents", crate::pdf::Object::Reference(ink));
    let target = PageTarget::Resolved(id);
    let clips = [None, Some([2., 4., 29., 32.])];
    let reference = clips.map(|clip| render_page_rgb(&doc, 1, 96., clip).unwrap());
    assert!(reference[0].rgb.chunks_exact(3).any(|c| c == [255, 0, 0]));
    // Make page indexing impossible after we resolved the target. A fallback
    // that walks /Pages a second time would now fail the comparison.
    doc.trailer.remove(b"Root");
    assert!(render_page_rgb(&doc, 1, 96., None).is_err());
    for (clip, expected) in clips.into_iter().zip(reference) {
        let actual = render_target_rgb(&doc, target, 96., clip).unwrap();
        assert_eq!((actual.width, actual.height), (expected.width, expected.height));
        assert_eq!((actual.origin_x, actual.origin_y), (expected.origin_x, expected.origin_y));
        assert_eq!(actual.rgb, expected.rgb);
    }
    assert!(render_target_rgb(&doc, target, 0., None).is_err());
}

#[cfg(test)]
#[test]
fn opaque_canvas_packs_complete_rows_in_order() {
    for (w, h) in [(1, 1), (1, 257), (351, 9), (993, 101)] {
        let mut canvas = tiny_skia::Pixmap::new(w, h).unwrap();
        let mut expected = Vec::new();
        for (i, pixel) in canvas.data_mut().chunks_exact_mut(4).enumerate() {
            let color = [i as u8, (i >> 8) as u8, 255 - (i % 251) as u8];
            expected.extend_from_slice(&color);
            pixel[..3].copy_from_slice(&color);
            pixel[3] = 255;
        }
        assert_eq!(canvas_into_rgb(canvas), expected);
    }
}

/// Renders 0-based `page_index` of `doc` at `dpi` and encodes it as an RGB PNG for the preview UI.
pub fn render_page_png(
    doc: &Document,
    page_index: usize,
    dpi: f32,
) -> Result<RenderedPng, RenderError> {
    let mut font_cache = glyph::RenderFontCache::new();
    render_page_png_with_cache(doc, page_index, dpi, &mut font_cache)
}

/// Same as [`render_page_png`], reusing a caller-provided [`glyph::RenderFontCache`] across pages.
pub fn render_page_png_with_cache(
    doc: &Document,
    page_index: usize,
    dpi: f32,
    font_cache: &mut glyph::RenderFontCache,
) -> Result<RenderedPng, RenderError> {
    let total_pages = doc.get_pages().len();
    let rendered = render_page_rgb_with_cache(doc, page_index, dpi, None, font_cache)?;
    let png = encode_rgb_png(&rendered.rgb, rendered.width, rendered.height)?;
    Ok(RenderedPng {
        png,
        width: rendered.width,
        height: rendered.height,
        total_pages,
    })
}

/// Encodes a contiguous RGB888 buffer (`width * height * 3` bytes) as a standard PNG.
pub fn encode_rgb_png(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, RenderError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| RenderError("PNG dimensions overflow".to_string()))?;
    if rgb.len() != expected || width == 0 || height == 0 {
        return Err(RenderError(format!(
            "invalid RGB buffer length {} for {width}x{height}",
            rgb.len()
        )));
    }
    let mut out = Vec::with_capacity(expected / 4 + 256);
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| RenderError(format!("PNG header error: {e}")))?;
        writer
            .write_image_data(rgb)
            .map_err(|e| RenderError(format!("PNG encode error: {e}")))?;
    }
    Ok(out)
}
