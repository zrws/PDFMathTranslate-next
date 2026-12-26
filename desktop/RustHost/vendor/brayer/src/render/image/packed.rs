//! Retain small, byte-aligned sample rows for bilevel or palette scans.
//! Compute the palette with the ordinary renderer, including its color
//! conversion, /Decode mapping, stencil color and alpha. Only rows requested
//! for the current destination strip ever expand to RGBA.
use super::{
    Dictionary, Document, Object, Pixmap, decode_stencil_mask, expand_filter_name, extract_sample,
    rasterize_color_image, resolve_bpc, resolve_color_space, resolve_decode_array,
    run_filter_pipeline,
};
use std::borrow::Cow;

pub(in crate::render) struct Packed<'a> {
    samples: Cow<'a, [u8]>,
    palette: Pixmap,
    width: usize,
    stride: usize,
    bits: u8,
}

impl<'a> Packed<'a> {
    // The caller checks dimensions and excludes external alpha/color-key
    // masks. Only decode known packed filters here. Do not try an expensive
    // JPEG/JPX decode just to discover that a malformed BPC was overridden.
    pub(in crate::render) fn decode(
        doc: &Document,
        dict: &Dictionary,
        resources: &[&Dictionary],
        fill: [f32; 3],
        (w, h): (usize, usize),
        raw: &'a [u8],
    ) -> Option<Self> {
        if let Ok(filter) = dict.get(b"Filter") {
            let name = match filter {
                Object::Array(arr) if arr.len() == 1 => arr[0].as_name().ok()?,
                _ => filter.as_name().ok()?,
            };
            if !matches!(
                expand_filter_name(name),
                b"CCITTFaxDecode"
                    | b"JBIG2Decode"
                    | b"FlateDecode"
                    | b"RunLengthDecode"
                    | b"LZWDecode"
            ) {
                return None;
            }
        }
        let stencil = matches!(dict.get(b"ImageMask"), Ok(Object::Boolean(true)));
        let mut image = run_filter_pipeline(doc, dict, raw, w as u32, h as u32).ok()?;
        let bits = if stencil {
            image.forced_bpc.unwrap_or(1)
        } else {
            resolve_bpc(doc, dict, &image).ok()?
        };
        if !matches!(bits, 1 | 2 | 4 | 8) || (stencil && bits != 1) {
            return None;
        }
        let stride = (w * usize::from(bits)).div_ceil(8);
        if image.data.len() != h.checked_mul(stride)? {
            return None;
        }

        // Pass one row containing each possible sample exactly once through
        // the same code that renders an unbanded image.
        let ramp = match bits {
            1 => vec![0b0100_0000],
            2 => vec![0b00_01_10_11],
            4 => vec![0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
            8 => (0u8..=255).collect(),
            _ => return None,
        };
        let samples = std::mem::replace(&mut image.data, Cow::Owned(ramp));
        image.width = 1 << bits;
        image.height = 1;
        let palette = if stencil {
            decode_stencil_mask(doc, dict, &image, fill, 1.0, 1).ok()?
        } else {
            let (cs, n) = resolve_color_space(doc, dict, resources, &image);
            if n != 1 {
                return None;
            }
            let ranges = resolve_decode_array(doc, dict, &cs, n, bits);
            rasterize_color_image(
                &image.data,
                image.width,
                1,
                1,
                bits,
                &cs,
                1,
                &ranges,
                None,
                None,
                None,
                1.0,
            )
            .ok()?
        };
        Some(Self {
            samples,
            palette,
            width: w,
            stride,
            bits,
        })
    }

    pub(in crate::render) fn expand(&self, start: usize, output: &mut [u8]) -> Option<()> {
        let table = self.palette.data();
        let first = (start / self.width) * self.stride;
        let rows = output.len() / (4 * self.width);
        let samples = self.samples.get(first..first + rows * self.stride)?;
        for (row, dest) in samples
            .chunks_exact(self.stride)
            .zip(output.chunks_exact_mut(4 * self.width))
        {
            for (i, pixel) in dest.chunks_exact_mut(4).enumerate() {
                let color = 4 * usize::from(extract_sample(row, i, self.bits));
                pixel.copy_from_slice(&table[color..color + 4]);
            }
        }
        Some(())
    }
}
