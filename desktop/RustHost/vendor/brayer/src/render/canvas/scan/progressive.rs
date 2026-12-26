//! For multi-scan JPEGs the converted scanline API saves a second copy
//! of the coefficient planes for incremental input. The whole PDF stream
//! is available here. Pull final component rows instead and keep only one
//! set of coefficients. Two adjacent iMCU rows suffice for interpolation.
use zune_jpeg::{
    JpegDecoder, RawDecodeSession, RawImcuRowStatus,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace},
};

pub(super) struct FinalRows<'d, 'a> {
    source: RawDecodeSession<'d, ZCursor<&'a [u8]>>,
    stripes: [[Vec<u8>; 3]; 2],
    widths: [usize; 3],
    heights: [usize; 3],
    rows: [usize; 3],
    channels: usize,
    color: ColorSpace,
    loaded: usize,
    next: usize,
}

impl<'d, 'a> FinalRows<'d, 'a> {
    pub(super) fn new(
        decoder: &'d mut JpegDecoder<ZCursor<&'a [u8]>>,
        width: usize,
        height: usize,
        channels: usize,
    ) -> Option<Self> {
        let color = decoder.input_colorspace()?;
        if !matches!(
            (channels, color),
            (1, ColorSpace::Luma) | (3, ColorSpace::YCbCr | ColorSpace::RGB)
        ) {
            return None;
        }
        let source = decoder.raw_output();
        let layout = source.layout()?;
        let y = layout[0];
        if source.num_components()? != channels || y.width != width || y.height != height {
            return None;
        }
        let (h, v) = (y.horizontal_sampling_factor, y.vertical_sampling_factor);
        if !matches!((h, v), (1, 1) | (2, 1) | (2, 2)) {
            return None;
        }
        // With partial chroma blocks zune can interpolate against padding
        // beyond the logical plane. Keep its normal decoder for those edges.
        if h == 2 && (color != ColorSpace::YCbCr || width % 16 != 0 || height % (8 * v) != 0) {
            return None;
        }
        if layout[1..channels].iter().any(|p| {
            p.vertical_sampling_factor != 1
                || p.horizontal_sampling_factor != 1
                || p.width != width / h
                || p.height != height / v
        }) {
            return None;
        }
        let widths = [width, width / h, width / h];
        let heights = [height, height / v, height / v];
        let rows = [v * 8, 8, 8];
        let stripes = std::array::from_fn(|_| {
            std::array::from_fn(|i| {
                if i < channels {
                    vec![0; widths[i] * rows[i]]
                } else {
                    Vec::new()
                }
            })
        });
        Some(Self {
            source,
            stripes,
            widths,
            heights,
            rows,
            channels,
            color,
            loaded: 0,
            next: 0,
        })
    }

    fn ensure_stripe(&mut self, stripe: usize) -> Option<()> {
        while self.loaded <= stripe {
            let [a, b, c] = &mut self.stripes[self.loaded % 2];
            let mut planes = [a.as_mut_slice(), b.as_mut_slice(), c.as_mut_slice()];
            let status = self
                .source
                .decode_next_imcu_row(&mut planes[..self.channels], &self.widths[..self.channels])
                .ok()?;
            let RawImcuRowStatus::RowReady { rows_written } = status else {
                return None;
            };
            for (i, &written) in rows_written[..self.channels].iter().enumerate() {
                let left = self.heights[i].checked_sub(self.loaded * self.rows[i])?;
                if written != left.min(self.rows[i]) {
                    return None;
                }
            }
            self.loaded += 1;
        }
        Some(())
    }

    fn row(&self, plane: usize, y: usize) -> &[u8] {
        let rows = self.rows[plane];
        let stripe = y / rows;
        debug_assert!(stripe < self.loaded && self.loaded - stripe <= 2);
        let w = self.widths[plane];
        let start = y % rows * w;
        &self.stripes[stripe % 2][plane][start..start + w]
    }

    pub(super) fn read(&mut self, skip: usize, output: &mut [u8]) -> Option<()> {
        let stride = self.widths[0] * self.channels;
        self.next = self.next.checked_add(skip / stride)?;
        for dst in output.chunks_exact_mut(stride) {
            let y = self.next;
            if y >= self.heights[0] {
                return None;
            }
            self.next += 1;
            let half_height = self.heights[1] != self.heights[0];
            let uy = if half_height { y / 2 } else { y };
            let near = if half_height {
                neighbor(y, self.heights[1])
            } else {
                uy
            };
            self.ensure_stripe((y / self.rows[0]).max(near / self.rows[1]))?;
            let luma = self.row(0, y);
            if self.channels == 1 {
                dst.copy_from_slice(luma);
                continue;
            }
            let u = self.row(1, uy);
            let v = self.row(2, uy);
            if self.color == ColorSpace::RGB {
                for (x, rgb) in dst.chunks_exact_mut(3).enumerate() {
                    rgb.copy_from_slice(&[luma[x], u[x], v[x]]);
                }
                continue;
            }
            let (un, vn) = (self.row(1, near), self.row(2, near));
            for (x, rgb) in dst.chunks_exact_mut(3).enumerate() {
                let sample = |a: &[u8], b: &[u8]| {
                    if a.len() == luma.len() {
                        return i32::from(a[x]);
                    }
                    let j = neighbor(x, a.len());
                    // 3:1 triangular interpolation. For 4:2:0 combine
                    // both dimensions before rounding, as in zune-jpeg.
                    let horizontal = |line: &[u8]| 3 * i32::from(line[x / 2]) + i32::from(line[j]);
                    let sum = horizontal(a);
                    if half_height {
                        (3 * sum + horizontal(b) + 8 - (x % 2) as i32) >> 4
                    } else {
                        (sum + 1 + (x % 2) as i32) >> 2
                    }
                };
                // Full-range BT.601, matching the decoder's integer rounding.
                let l = i32::from(luma[x]);
                let cb = sample(u, un) - 128;
                let cr = sample(v, vn) - 128;
                let byte = |n: i32| n.clamp(0, 255) as u8;
                rgb[0] = byte(l + ((91_881 * cr + 32_768) >> 16));
                rgb[1] = byte(l - ((11_277 * cb + 23_401 * cr + 16_383) >> 15));
                rgb[2] = byte(l + ((58_065 * cb + 16_384) >> 15));
            }
        }
        Some(())
    }
}

fn neighbor(full: usize, length: usize) -> usize {
    let pos = full / 2;
    if full % 2 == 0 {
        pos.saturating_sub(1)
    } else {
        (pos + 1).min(length - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::image::scan_jpeg_decoder;
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

    #[test]
    fn progressive_stripes_match_full_decoder_across_sampling_and_crops() {
        for (sampling, n, w, h) in [
            (SamplingFactor::F_1_1, 1, 169, 273),
            (SamplingFactor::F_1_1, 3, 343, 251),
            (SamplingFactor::F_2_1, 3, 320, 272),
            (SamplingFactor::F_2_2, 3, 320, 272),
        ] {
            let raw: Vec<u8> = (0..w * h * n)
                .map(|i| ((i * 97) ^ (i >> 7) ^ (i / w)) as u8)
                .collect();
            let mut data = Vec::new();
            let mut encoder = Encoder::new(&mut data, 93);
            encoder.set_sampling_factor(sampling);
            encoder.set_progressive(true);
            encoder
                .encode(
                    &raw,
                    w as u16,
                    h as u16,
                    if n == 1 {
                        ColorType::Luma
                    } else {
                        ColorType::Rgb
                    },
                )
                .unwrap();
            let expected = scan_jpeg_decoder(&data, w, h, n).unwrap().decode().unwrap();
            for first in [0, 17, 69] {
                let mut decoder = scan_jpeg_decoder(&data, w, h, n).unwrap();
                let mut rows = FinalRows::new(&mut decoder, w, h, n).unwrap();
                let stride = n * w;
                let mut actual = vec![0; stride * (h - first)];
                let mut skip = first * stride;
                for band in actual.chunks_mut(stride * 21) {
                    rows.read(skip, band).unwrap();
                    skip = 0;
                }
                let diff = actual
                    .iter()
                    .zip(&expected[first * stride..])
                    .position(|(a, b)| a != b);
                assert!(
                    diff.is_none(),
                    "{sampling:?} {n} channels, first row {first}, difference at {diff:?}"
                );
            }
        }
    }
}
