//! Draw large scans and simple stencils without allocating an image-sized RGBA pixmap.
//! The caller checks compositing and clipping. Other images use the general
//! PDF decoder, including its color conversions and transparency masks.
use super::{FilterQuality, Pixmap, PixmapPaint, Stream, Transform, pdf_concat};
use crate::pdf::{Dictionary, Document, Object};
use crate::render::{
    MAX_IMAGE_PIXELS,
    image::{packed::Packed, scan_jpeg, scan_jpeg_decoder},
};
use std::ops::Range;
use tiny_skia::{PixmapMut, PixmapRef};
use zune_jpeg::{ScanlineReadStatus, ScanlineStatus};

mod axes;
mod flate;
mod progressive;

const MIN_PIXELS: u64 = 1024 * 1024;
const BAND_PIXELS: usize = 1024 * 1024;

pub(super) fn paint(
    doc: &Document,
    stream: &Stream,
    resources: &[&Dictionary],
    fill: [f32; 3],
    ctm: Transform,
    dest: &mut Pixmap,
) -> Option<()> {
    let dict = &stream.dict;
    if dict.has(b"F") || dict.has(b"Mask") || dict.has(b"SMask") || dict.has(b"SMaskInData") {
        return None;
    }
    let dim = |key: &[u8]| u16::try_from(dict.get(key).ok()?.as_i64().ok()?).ok();
    let w = usize::from(dim(b"Width")?);
    let h = usize::from(dim(b"Height")?);
    let count = w as u64 * h as u64;
    if !(MIN_PIXELS..=MAX_IMAGE_PIXELS).contains(&count) {
        return None;
    }
    let stencil = match dict.get(b"ImageMask") {
        Ok(Object::Boolean(on)) => *on,
        Ok(_) => return None,
        Err(_) => false,
    };
    let bits = match dict.get(b"BitsPerComponent") {
        Err(_) if stencil => 1,
        entry => entry.ok()?.as_i64().ok()?,
    };
    let indexed = matches!(
        dict.get(b"ColorSpace"),
        Ok(Object::Array(items)) if matches!(items.first(), Some(Object::Name(k)) if k == b"Indexed")
    );
    if stencil && (bits != 1 || dest.data().len() > axes::MAX_CANVAS_BYTES) {
        return None;
    }
    if matches!(bits, 1 | 2 | 4) || (bits == 8 && indexed) {
        let scan = Scan { w, h, channels: 1 };
        return axes::with_axes(ctm, dest, count, |ctm, dest| {
            stream.content.visit(|raw| {
                let packed = Packed::decode(doc, dict, resources, fill, (w, h), raw)?;
                let read = |r: Range<usize>, out: &mut [u8]| packed.expand(r.start, out);
                if stencil {
                    // A failed partial draw must not darken a translucent edge.
                    let mut staged = dest.clone();
                    scan.draw(ctm, &mut staged, read)?;
                    *dest = staged;
                    Some(())
                } else {
                    scan.draw(ctm, dest, read)
                }
            })
        });
    }
    if bits != 8 || dict.has(b"Decode") || dict.has(b"ImageMask") {
        return None;
    }
    let channels = match dict.get(b"ColorSpace").ok()?.as_name().ok()? {
        b"DeviceRGB" => 3,
        b"DeviceGray" => 1,
        _ => return None,
    };
    let bytes = w * h * channels;
    let scan = Scan { w, h, channels };
    axes::with_axes(ctm, dest, count, |ctm, dest| {
        let params = dict.get(b"DecodeParms").or_else(|_| dict.get(b"DP")).ok();
        match dict.get(b"Filter") {
            Err(_) if params.is_none() && stream.content.len() == bytes => {
                scan.draw(ctm, dest, |range, out| {
                    stream
                        .content
                        .visit_range(range, |raw| expand(raw, channels, out));
                    Some(())
                })
            }
            Ok(filter) => {
                let name = match filter {
                    Object::Array(arr) if arr.len() == 1 => arr[0].as_name().ok()?,
                    _ => filter.as_name().ok()?,
                };
                match name {
                    b"FlateDecode" | b"Fl" => stream
                        .content
                        .visit(|raw| flate::paint(doc, params, scan, raw, ctm, dest)),
                    b"DCTDecode" | b"DCT" if params.is_none() => {
                        if dest.data().len() <= axes::MAX_CANVAS_BYTES
                            && dest.data().len() < bytes
                            && stream
                                .content
                                .visit(|raw| scan.draw_jpeg(raw, ctm, dest))
                                .is_some()
                        {
                            return Some(());
                        }
                        // Unsupported sampling, large canvas or incomplete input:
                        // keep the ordinary JPEG recovery and color conversion.
                        let jpeg = stream
                            .content
                            .visit(|raw| scan_jpeg(doc, raw, w, h, channels))?;
                        scan.draw(ctm, dest, |range, out| {
                            expand(jpeg.get(range)?, channels, out);
                            Some(())
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    })
}

fn expand(samples: &[u8], channels: usize, rgba: &mut [u8]) {
    if channels == 3 {
        for (out, rgb) in rgba.chunks_exact_mut(4).zip(samples.chunks_exact(3)) {
            out[..3].copy_from_slice(rgb);
        }
    } else {
        for (out, &v) in rgba.chunks_exact_mut(4).zip(samples) {
            out[..3].fill(v);
        }
    }
}

/// A sequential decoder consumes any leading cropped rows, then reads
/// only the new part of each band. Reuse samples needed on both sides of
/// the boundary for bilinear filtering.
#[derive(Default)]
struct OverlappingRows {
    previous: Range<usize>,
    samples: Vec<u8>,
}

impl OverlappingRows {
    fn samples(
        &mut self,
        range: Range<usize>,
        read: impl FnOnce(usize, &mut [u8]) -> Option<()>,
    ) -> Option<&[u8]> {
        if range.start < self.previous.start || range.end < self.previous.end {
            return None;
        }
        let retained = self.previous.end.saturating_sub(range.start);
        if retained != 0 {
            self.samples
                .copy_within(range.start - self.previous.start.., 0);
        }
        self.samples.resize(range.len(), 0);
        read(
            range.start.saturating_sub(self.previous.end),
            &mut self.samples[retained..],
        )?;
        self.previous = range;
        Some(&self.samples)
    }
}

#[derive(Clone, Copy)]
struct Scan {
    w: usize,
    h: usize,
    channels: usize,
}

impl Scan {
    fn draw_jpeg(self, raw: &[u8], ctm: Transform, dest: &mut Pixmap) -> Option<()> {
        let Self { w, h, channels } = self;
        let mut decoder = scan_jpeg_decoder(raw, w, h, channels)?;
        if decoder.buffers_all_coefficients()? {
            let mut reader = progressive::FinalRows::new(&mut decoder, w, h, channels)?;
            let mut staged = dest.clone();
            let mut input = OverlappingRows::default();
            self.draw(ctm, &mut staged, |range, out| {
                let data = input.samples(range, |skip, output| reader.read(skip, output))?;
                expand(data, channels, out);
                Some(())
            })?;
            *dest = staged;
            return Some(());
        }
        let mut reader = decoder.scanline_output();
        let stride = w * channels;
        if !matches!(reader.start().ok()?, ScanlineStatus::Ready)
            || reader.output_row_bytes()? != stride
        {
            return None;
        }
        // Stage only the small destination, so the general decoder can
        // recover from a broken JPEG without any rows left on the canvas.
        let mut staged = dest.clone();
        let mut input = OverlappingRows::default();
        self.draw(ctm, &mut staged, |range, out| {
            let data = input.samples(range, |skip, mut output| {
                let mut skip = skip / stride;
                while skip != 0 {
                    match reader.skip_scanlines(skip).ok()? {
                        ScanlineReadStatus::RowsProcessed { rows } if rows > 0 => {
                            skip = skip.checked_sub(rows)?
                        }
                        _ => return None,
                    }
                }
                while !output.is_empty() {
                    match reader.read_scanlines(output, stride).ok()? {
                        ScanlineReadStatus::RowsProcessed { rows } if rows > 0 => {
                            output = output.get_mut(rows * stride..)?
                        }
                        _ => return None,
                    }
                }
                Some(())
            })?;
            expand(data, channels, out);
            Some(())
        })?;
        if !matches!(reader.finish().ok()?, ScanlineStatus::Complete) {
            return None;
        }
        *dest = staged;
        Some(())
    }

    fn draw(
        self,
        ctm: Transform,
        dest: &mut Pixmap,
        mut read: impl FnMut(Range<usize>, &mut [u8]) -> Option<()>,
    ) -> Option<()> {
        let Self { w, h, channels } = self;
        // Preserve the renderer's exact coordinate convention and bilinear
        // sampler. Each destination row is drawn once. Read a spare source row
        // on each side, so an internal boundary never clamps a sample.
        let unit = Transform::from_row(1.0 / w as f32, 0., 0., -1.0 / h as f32, 0., 1.);
        let map = pdf_concat(unit, ctm);
        let rows = (((BAND_PIXELS / w - 4) as f32 * map.sy).floor() as usize).min(256);
        if rows == 0 || !map.is_finite() || map.invert().is_none() {
            return None;
        }
        let width = dest.width();
        let stride = 4 * width as usize;
        let bottom = dest.height() as usize;
        let first = (map.ty.floor() as usize).min(bottom);
        let end = (((h as f32 * map.sy) + map.ty).ceil() as usize).min(bottom);
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        let mut rgba = Vec::new();
        let row = |y: usize| (y as f32 - map.ty) / map.sy;
        for y0 in (first..end).step_by(rows) {
            let y1 = (y0 + rows).min(end);
            let a = (row(y0).floor() as usize).saturating_sub(1).min(h);
            let b = (row(y1).ceil() as usize).saturating_add(1).min(h);
            if a >= b || (b - a) * w > BAND_PIXELS {
                return None;
            }
            rgba.resize((b - a) * w * 4, 255);
            let bytes = a * w * channels..b * w * channels;
            read(bytes, &mut rgba)?;
            let from = PixmapRef::from_bytes(&rgba, w as u32, (b - a) as u32)?;
            let mut to = PixmapMut::from_bytes(
                &mut dest.data_mut()[y0 * stride..y1 * stride],
                width,
                (y1 - y0) as u32,
            )?;
            let mut transform = map;
            transform.ty = map.ty + a as f32 * map.sy - y0 as f32;
            to.draw_pixmap(0, 0, from, &paint, transform, None);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{PageRenderer, draw_image_pixmap};
    use super::*;
    use crate::render::image::decode_image_xobject;

    fn paint(doc: &Document, stream: &Stream, ctm: Transform, dest: &mut Pixmap) -> Option<()> {
        super::paint(doc, stream, &[], [0.; 3], ctm, dest)
    }

    fn scan(channels: usize) -> Stream {
        let mut dict = Dictionary::new();
        dict.set("Width", 1024i64);
        dict.set("Height", 1536i64);
        dict.set("BitsPerComponent", 8i64);
        let space = if channels == 3 {
            "DeviceRGB"
        } else {
            "DeviceGray"
        };
        dict.set("ColorSpace", Object::Name(space.as_bytes().to_vec()));
        let samples = (0..1024 * 1536 * channels)
            .map(|i| ((i + 53 * (i / 1024)) % 251) as u8)
            .collect::<Vec<_>>();
        Stream::new(dict, samples)
    }

    #[test]
    fn strips_match_full_decode_at_seams_and_partial_page_edges() {
        let doc = Document::new();
        for channels in [1, 3] {
            let stream = scan(channels);
            let decoded = decode_image_xobject(&doc, &stream, &[], [0.; 3], 1.0)
                .unwrap()
                .unwrap();
            for (w, h, x, y) in [
                (512., 768., 2., 774.),
                (768., 1152., -112., 990.),
                (323., 511., 20., 531.),
            ] {
                let mut actual = Pixmap::new(542, 810).unwrap();
                let mut full = actual.clone();
                let ctm = Transform::from_row(w, 0., 0., -h, x, y);
                let mut state = PageRenderer::new(&doc).default_state(ctm);
                draw_image_pixmap(&decoded, &mut state, &mut full);
                paint(&doc, &stream, ctm, &mut actual).unwrap();
                assert!(full.data().iter().any(|&n| n != 0));
                let delta = full
                    .data()
                    .iter()
                    .zip(actual.data())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                // A fractional transform can round a sample onto the next
                // intensity level. Exact binary scales must match bit for bit.
                assert!(
                    delta <= u8::from(w != 512.),
                    "w={w} n={channels} diff={delta}"
                );
            }
        }
    }

    #[test]
    fn compressed_scans_keep_crop_pixels_and_reject_corrupt_data_without_drawing() {
        use crate::pdf::filter::encode_flate;
        use jpeg_encoder::{ColorType, Encoder};
        let doc = Document::new();
        let ctm = Transform::from_row(512., 0., 0., -768., -12., 696.);
        for n in [1, 3] {
            let original = scan(n);
            let mut jpeg = Vec::new();
            let colors = if n == 3 {
                ColorType::Rgb
            } else {
                ColorType::Luma
            };
            Encoder::new(&mut jpeg, 92)
                .encode(&original.content, 1024, 1536, colors)
                .unwrap();
            let mut progressive = Vec::new();
            let mut encoder = Encoder::new(&mut progressive, 92);
            encoder.set_progressive(true);
            encoder
                .encode(&original.content, 1024, 1536, colors)
                .unwrap();
            let flate = encode_flate(&original.content).unwrap();
            for (name, samples) in [
                ("DCTDecode", jpeg),
                ("DCTDecode", progressive),
                ("FlateDecode", flate),
            ] {
                let mut dict = original.dict.clone();
                dict.set(
                    "Filter",
                    Object::Array(vec![Object::Name(name.as_bytes().to_vec())]),
                );
                let stream = Stream::new(dict, samples);
                let decoded = decode_image_xobject(&doc, &stream, &[], [0.; 3], 1.0)
                    .unwrap()
                    .unwrap();
                let mut actual = Pixmap::new(470, 680).unwrap();
                let mut full = actual.clone();
                let mut state = PageRenderer::new(&doc).default_state(ctm);
                draw_image_pixmap(&decoded, &mut state, &mut full);
                paint(&doc, &stream, ctm, &mut actual).unwrap();
                assert!(
                    actual.data() == full.data(),
                    "different pixels in {n}-channel {name}"
                );
            }
            let mut dict = original.dict.clone();
            dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
            let short = Stream::new(
                dict,
                encode_flate(&original.content[..original.content.len() - 1]).unwrap(),
            );
            let mut empty = Pixmap::new(510, 715).unwrap();
            assert!(paint(&doc, &short, ctm, &mut empty).is_none());
            assert!(empty.data().iter().all(|&n| n == 0));
        }
    }

    #[test]
    fn predicted_scans_carry_skipped_and_overlapping_rows_across_bands() {
        use crate::pdf::filter::encode_flate;
        let mut doc = Document::new();
        for n in [1, 3] {
            let original = scan(n);
            let stride = 1024 * n;
            let decoded = decode_image_xobject(&doc, &original, &[], [0.; 3], 1.0)
                .unwrap()
                .unwrap();
            let ctm = Transform::from_row(512., 0., 0., -768., -17., 630.);
            let mut full = Pixmap::new(470, 610).unwrap();
            let mut state = PageRenderer::new(&doc).default_state(ctm);
            draw_image_pixmap(&decoded, &mut state, &mut full);
            for predictor in [2, 15] {
                let mut params = Dictionary::new();
                params.set("Columns", 1024);
                params.set("Colors", n as i64);
                params.set("Predictor", predictor);
                let mut dict = original.dict.clone();
                dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
                if predictor == 2 {
                    dict.set("DP", params);
                } else {
                    let id = doc.add_object(params);
                    dict.set("DecodeParms", Object::Array(vec![Object::Reference(id)]));
                }
                let mut data = Vec::new();
                for (y, row) in original.content.chunks_exact(stride).enumerate() {
                    let tag = if predictor == 2 { 1 } else { (y % 5) as u8 };
                    if predictor == 15 {
                        data.push(tag);
                    }
                    for (x, &sample) in row.iter().enumerate() {
                        let above = |x: usize| {
                            if y == 0 {
                                0
                            } else {
                                original.content[(y - 1) * stride + x]
                            }
                        };
                        let a = if x < n { 0 } else { row[x - n] };
                        let b = above(x);
                        let c = if x < n { 0 } else { above(x - n) };
                        let delta = match tag {
                            0 => 0,
                            1 => a,
                            2 => b,
                            3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                            4 => {
                                let p = i32::from(a) + i32::from(b) - i32::from(c);
                                [a, b, c]
                                    .into_iter()
                                    .min_by_key(|v| (p - i32::from(*v)).abs())
                                    .unwrap()
                            }
                            _ => unreachable!(),
                        };
                        data.push(sample.wrapping_sub(delta));
                    }
                }
                let stream = Stream::new(dict.clone(), encode_flate(&data).unwrap());
                let mut actual = Pixmap::new(470, 610).unwrap();
                paint(&doc, &stream, ctm, &mut actual).unwrap();
                assert!(actual.data() == full.data(), "predictor {predictor}, n={n}");
                let fallback = decode_image_xobject(&doc, &stream, &[], [0.; 3], 1.0)
                    .unwrap()
                    .unwrap();
                assert!(fallback.data() == decoded.data());
                // Invalidate the last row outside the crop. Even if the first
                // bands were valid, the destination must remain untouched.
                if predictor == 15 {
                    data[1535 * (stride + 1)] = 5;
                } else {
                    data.pop();
                }
                let broken = Stream::new(dict, encode_flate(&data).unwrap());
                let mut untouched = Pixmap::new(470, 610).unwrap();
                assert!(paint(&doc, &broken, ctm, &mut untouched).is_none());
                assert!(untouched.data().iter().all(|&c| c == 0));
            }
        }
    }

    #[test]
    fn quarter_turns_and_mirroring_match_full_image_paint_over_a_background() {
        use tiny_skia::Color;
        let doc = Document::new();
        let stream = scan(3);
        let decoded = decode_image_xobject(&doc, &stream, &[], [0.; 3], 1.0)
            .unwrap()
            .unwrap();
        for (w, h) in [(512., 768.), (349., 473.)] {
            for swap in [true, false] {
                for fx in [true, false] {
                    for fy in [true, false] {
                        let (x, y) = (-17., 13.);
                        let tx = if fx { x + w } else { x };
                        let ty = if fy { y } else { y + h };
                        let sx = if fx { -w } else { w };
                        let sy = if fy { h } else { -h };
                        let ctm = if swap {
                            Transform::from_row(0., sx, sy, 0., ty, tx)
                        } else {
                            Transform::from_row(sx, 0., 0., sy, tx, ty)
                        };
                        let mut actual = Pixmap::new(650, 550).unwrap();
                        actual.fill(Color::from_rgba8(53, 181, 0, 123));
                        let mut full = actual.clone();
                        let mut state = PageRenderer::new(&doc).default_state(ctm);
                        draw_image_pixmap(&decoded, &mut state, &mut full);
                        paint(&doc, &stream, ctm, &mut actual).unwrap();
                        let delta = full
                            .data()
                            .iter()
                            .zip(actual.data())
                            .map(|(a, b)| a.abs_diff(*b))
                            .max()
                            .unwrap();
                        assert!(delta <= u8::from(w != 512.), "map={ctm:?}, delta={delta}");
                    }
                }
            }
        }
    }

    #[test]
    fn packed_rows_match_full_paint_at_odd_widths_and_across_bands() {
        let doc = Document::new();
        let (w, h) = (1027usize, 1040usize);
        let ink = [0.31, 0.5, 0.87];
        for (bpc, mask) in [
            (1usize, false),
            (1, true),
            (2, false),
            (4, false),
            (8, false),
        ] {
            let mut dict = Dictionary::new();
            dict.set("Width", w as i64);
            dict.set("Height", h as i64);
            if mask {
                // BitsPerComponent is optional for stencils.
                dict.set("ImageMask", Object::Boolean(true));
                dict.set("Decode", Object::Array(vec![1i64.into(), 0i64.into()]));
            } else {
                dict.set("BitsPerComponent", bpc as i64);
                if bpc == 8 {
                    let bytes = (0..=255u8)
                        .flat_map(|i| [i, 255 - i, i / 2])
                        .collect::<Vec<_>>();
                    dict.set(
                        "ColorSpace",
                        Object::Array(vec![
                            Object::Name(b"Indexed".to_vec()),
                            Object::Name(b"DeviceRGB".to_vec()),
                            255i64.into(),
                            Object::string_hex(bytes),
                        ]),
                    );
                } else {
                    dict.set("ColorSpace", Object::Name(b"DeviceGray".to_vec()));
                    dict.set("Decode", Object::Array(vec![1i64.into(), 0i64.into()]));
                }
            }
            let len = (w * bpc).div_ceil(8) * h;
            let data = (0..len)
                .map(|i| (i * 17 + i / 59) as u8)
                .collect::<Vec<_>>();
            let mut broken = Stream::new(dict.clone(), data[..len - 1].to_vec());
            let stream = Stream::new(dict, data);
            let decoded = decode_image_xobject(&doc, &stream, &[], ink, 1.0)
                .unwrap()
                .unwrap();
            let ctm = Transform::from_row(513.5, 0., 0., -520., -7., 515.);
            let mut actual = Pixmap::new(503, 501).unwrap();
            actual.fill(tiny_skia::Color::from_rgba8(75, 141, 203, 180));
            let mut full = actual.clone();
            assert!(super::paint(&doc, &broken, &[], ink, ctm, &mut actual).is_none());
            broken.dict.set("Mask", Object::Null);
            assert!(super::paint(&doc, &broken, &[], ink, ctm, &mut actual).is_none());
            assert!(actual.data() == full.data());
            let mut state = PageRenderer::new(&doc).default_state(ctm);
            draw_image_pixmap(&decoded, &mut state, &mut full);
            super::paint(&doc, &stream, &[], ink, ctm, &mut actual).unwrap();
            assert!(actual.data() == full.data(), "bpc={bpc}, mask={mask}");
        }
    }

    #[test]
    fn masks_decodes_filters_truncation_and_skew_require_the_general_path() {
        let mut dest = Pixmap::new(64, 64).unwrap();
        let ctm = Transform::from_row(64., 0., 0., -64., 0., 64.);
        let original = scan(3);
        let doc = Document::new();
        for name in ["Mask", "Decode", "SMask", "ImageMask", "Filter"] {
            let mut stream = original.clone();
            stream.dict.set(name, Object::Null);
            assert!(paint(&doc, &stream, ctm, &mut dest).is_none());
        }
        let mut stream = original.clone();
        stream.dict.set("Height", 1537i64);
        assert!(paint(&doc, &stream, ctm, &mut dest).is_none());
        assert!(paint(&doc, &original, Transform::from_rotate(75.), &mut dest).is_none());
        assert!(dest.data().iter().all(|&n| n == 0));
    }
}
