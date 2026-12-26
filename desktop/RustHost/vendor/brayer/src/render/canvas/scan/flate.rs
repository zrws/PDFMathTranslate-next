//! Decode 8-bit Flate scans in row order, including horizontal differencing
//! and PNG filters. Keep the previous decoded PNG row even across a cropped
//! or skipped portion of the image. No full-image predictor buffer is needed.
use super::{OverlappingRows, Scan, expand};
use crate::pdf::{
    Document, Object,
    filter::{MAX_DECODED_BYTES, unfilter_png_row, unfilter_tiff8_row},
};
use flate2::bufread::ZlibDecoder;
use std::io::{self, Read};
use tiny_skia::{Pixmap, Transform};

#[derive(Clone, Copy, PartialEq)]
enum Predictor {
    Plain,
    Tiff,
    Png,
}

impl Predictor {
    fn parse(doc: &Document, params: Option<&Object>, scan: Scan) -> Option<Self> {
        let Some(params) = params else {
            return Some(Self::Plain);
        };
        let (_, p) = doc.dereference(params).ok()?;
        let p = match p {
            Object::Array(items) if items.len() == 1 => doc.dereference(&items[0]).ok()?.1,
            _ => p,
        };
        if p.is_null() {
            return Some(Self::Plain);
        }
        let dict = p.as_dict().ok()?;
        let value = |key: &[u8], default: i64| {
            if dict.has(key) {
                dict.get_int(key)
            } else {
                Some(default)
            }
        };
        let predictor = value(b"Predictor", 1)?;
        if predictor == 1 {
            return Some(Self::Plain);
        }
        if value(b"Columns", 1)? != scan.w as i64
            || value(b"Colors", 1)? != scan.channels as i64
            || value(b"BitsPerComponent", 8)? != 8
        {
            return None;
        }
        match predictor {
            2 => Some(Self::Tiff),
            10..=15 => Some(Self::Png),
            _ => None,
        }
    }
}

/// Check the inflated size and every PNG tag before painting anything.
/// The input is immutable, so the second pass can write to the real canvas.
fn validate(raw: &[u8], scan: Scan, predictor: Predictor) -> Option<()> {
    let stride = scan.w * scan.channels;
    let png = predictor == Predictor::Png;
    let length = (stride + usize::from(png)).checked_mul(scan.h)?;
    if length > MAX_DECODED_BYTES {
        return None;
    }
    let mut reader = ZlibDecoder::new(raw);
    if png {
        let mut row = vec![0; stride + 1];
        for _ in 0..scan.h {
            reader.read_exact(&mut row).ok()?;
            if row[0] > 4 {
                return None;
            }
        }
        if reader.read(&mut [0]).ok()? != 0 {
            return None;
        }
    } else {
        let mut check = reader.take(length as u64 + 1);
        if io::copy(&mut check, &mut io::sink()).ok()? != length as u64 {
            return None;
        }
    }
    Some(())
}

pub(super) fn paint(
    doc: &Document,
    params: Option<&Object>,
    scan: Scan,
    raw: &[u8],
    ctm: Transform,
    dest: &mut Pixmap,
) -> Option<()> {
    let mode = Predictor::parse(doc, params, scan)?;
    validate(raw, scan, mode)?;
    let stride = scan.w * scan.channels;
    let mut reader = ZlibDecoder::new(raw);
    let mut input = OverlappingRows::default();
    let mut prev = Vec::new();
    let mut row = Vec::new();
    if mode == Predictor::Png {
        prev.resize(stride, 0);
        row.resize(stride, 0);
    }
    scan.draw(ctm, dest, |range, out| {
        let data = input.samples(range, |skip, output| {
            debug_assert!(skip.is_multiple_of(stride) && output.len().is_multiple_of(stride));
            if mode == Predictor::Png {
                let mut read = |cur: &mut [u8]| {
                    let mut tag = [0];
                    reader.read_exact(&mut tag).ok()?;
                    reader.read_exact(cur).ok()?;
                    unfilter_png_row(tag[0], cur, &prev, scan.channels).ok()?;
                    prev.copy_from_slice(cur);
                    Some(())
                };
                for _ in 0..skip / stride {
                    read(&mut row)?;
                }
                for cur in output.chunks_exact_mut(stride) {
                    read(cur)?;
                }
                return Some(());
            }
            if skip != 0
                && io::copy(&mut reader.by_ref().take(skip as u64), &mut io::sink()).ok()?
                    != skip as u64
            {
                return None;
            }
            reader.read_exact(output).ok()?;
            if mode == Predictor::Tiff {
                for row in output.chunks_exact_mut(stride) {
                    unfilter_tiff8_row(row, scan.channels);
                }
            }
            Some(())
        })?;
        expand(data, scan.channels, out);
        Some(())
    })
}
