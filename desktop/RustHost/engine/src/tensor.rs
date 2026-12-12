//! Pack the CPU layout model's input into contiguous NCHW planes.
//! v1 accepts a padded BGR square. v2 reads resized RGB, adds only the
//! retained grey margins and maps detections back to the original page.
use std::slice;
const SIDE: usize = 1024;

fn crop(short: usize) -> usize {
    let pad = (SIDE - short) / 2;
    // Leave at least one stride of context next to the actual page.
    (pad.saturating_sub(32) / 32 * 32).min(128)
}

fn pack(src: &[u8], dst: &mut [f32], dx: usize, dy: usize) {
    let (w, h) = (SIDE - 2 * dx, SIDE - 2 * dy);
    let (blue, rest) = dst.split_at_mut(w * h);
    let (green, red) = rest.split_at_mut(w * h);
    for y in 0..h {
        let start = ((dy + y) * SIDE + dx) * 3;
        let row = &src[start..start + w * 3];
        let b = &mut blue[y * w..(y + 1) * w];
        let g = &mut green[y * w..(y + 1) * w];
        let r = &mut red[y * w..(y + 1) * w];
        for x in 0..w {
            b[x] = f32::from(row[3 * x]) / 255.;
            g[x] = f32::from(row[3 * x + 1]) / 255.;
            r[x] = f32::from(row[3 * x + 2]) / 255.;
        }
    }
}

/// # Safety
/// image points to 1024*1024*3 packed BGR bytes, tensor to the same number
/// of exclusive aligned f32s. w,h are dimensions of the unpadded page in
/// the square input. Returns the per-side crop on the shorter dimension.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_tensor_v1(
    image: *const u8,
    tensor: *mut f32,
    w: usize,
    h: usize,
) -> i32 {
    if image.is_null() || tensor.is_null() || w.max(h) != SIDE || w.min(h) == 0 {
        return -1;
    }
    let n = SIDE * SIDE * 3;
    let dx = crop(w);
    let dy = crop(h);
    pack(
        unsafe { slice::from_raw_parts(image, n) },
        unsafe { slice::from_raw_parts_mut(tensor, n) },
        dx,
        dy,
    );
    (dx + dy) as i32
}

/// Geometry for the locked 1024-square CPU model. Keep OpenCV's rounded
/// resize separate from the YOLO inverse transform (which uses the original
/// floating-point scale). Rounding one from the other shifts some boxes by 1px.
struct Plan {
    rw: usize,
    rh: usize,
    width: usize,
    height: usize,
    gain: f64,
    pad: [f64; 2],
    offset: [f32; 2],
}

impl Plan {
    fn new(w: u32, h: u32) -> Option<Self> {
        if w.min(h) == 0 || w.max(h) > 16384 {
            return None;
        }
        let gain = SIDE as f64 / f64::from(w.max(h));
        let scaled = [w, h].map(|n| f64::from(n) * gain);
        let [rw, rh] = scaled.map(|n| n.round_ties_even() as usize);
        if rw.min(rh) == 0 || rw.max(rh) != SIDE {
            return None;
        }
        let [dx, dy] = [rw, rh].map(crop);
        Some(Self {
            rw,
            rh,
            width: SIDE - 2 * dx,
            height: SIDE - 2 * dy,
            gain,
            pad: scaled.map(|s| ((SIDE as f64 - s) * 0.5 - 0.1).round_ties_even()),
            offset: [dx as f32, dy as f32],
        })
    }

    fn pack_rgb(&self, src: &[u8], dst: &mut [f32]) {
        const GREY: f32 = 114. / 255.;
        let width = self.width;
        let left = (width - self.rw) / 2;
        let top = (self.height - self.rh) / 2;
        let plane = self.height * width;
        let (blue, rest) = dst.split_at_mut(plane);
        let (green, red) = rest.split_at_mut(plane);
        for channel in [&mut *blue, &mut *green, &mut *red] {
            channel[..top * width].fill(GREY);
            channel[(top + self.rh) * width..].fill(GREY);
        }
        for (y, row) in src.chunks_exact(3 * self.rw).enumerate() {
            let start = (top + y) * width;
            let [b, g, r] = [&mut *blue, &mut *green, &mut *red].map(|channel| {
                let line = &mut channel[start..start + width];
                line[..left].fill(GREY);
                line[left + self.rw..].fill(GREY);
                &mut line[left..left + self.rw]
            });
            for x in 0..self.rw {
                b[x] = f32::from(row[3 * x + 2]) / 255.;
                g[x] = f32::from(row[3 * x + 1]) / 255.;
                r[x] = f32::from(row[3 * x]) / 255.;
            }
        }
    }
}

/// # Safety
/// out points to four writable u32 values. Order is resized W,H and model W,H.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_tensor_plan_v2(w: u32, h: u32, out: *mut [u32; 4]) -> i32 {
    let Some(p) = Plan::new(w, h) else {
        return -1;
    };
    if out.is_null() {
        return -1;
    }
    unsafe { out.write([p.rw, p.rh, p.width, p.height].map(|v| v as u32)) };
    0
}

/// # Safety
/// src points to count resized, packed RGB bytes. dst is a disjoint, aligned
/// buffer of capacity floats. w,h are the original dimensions before resize.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_tensor_v2(
    w: u32,
    h: u32,
    src: *const u8,
    count: usize,
    dst: *mut f32,
    capacity: usize,
) -> i32 {
    let Some(p) = Plan::new(w, h) else {
        return -1;
    };
    if src.is_null()
        || dst.is_null()
        || count != p.rw * p.rh * 3
        || capacity != p.width * p.height * 3
    {
        return -1;
    }
    p.pack_rgb(unsafe { slice::from_raw_parts(src, count) }, unsafe {
        slice::from_raw_parts_mut(dst, capacity)
    });
    0
}

/// # Safety
/// src and dst must be disjoint, aligned buffers of count and capacity
/// six-float rows respectively. Never mutate the ONNX runtime's output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_detections_v1(
    w: u32,
    h: u32,
    src: *const [f32; 6],
    count: usize,
    dst: *mut [f32; 6],
    capacity: usize,
    classes: u32,
) -> i32 {
    let Some(p) = Plan::new(w, h) else {
        return -1;
    };
    if src.is_null()
        || dst.is_null()
        || count > 65536
        || capacity > crate::cache::MAX_ROWS
        || !(1..=256).contains(&classes)
    {
        return -1;
    }
    let rows = unsafe { slice::from_raw_parts(src, count) };
    let output = unsafe { slice::from_raw_parts_mut(dst, capacity) };
    let mut n = 0;
    for row in rows {
        if row[4] <= 0.25 {
            continue;
        }
        let Some(result) = output.get_mut(n) else {
            return -1;
        };
        *result = *row;
        for (i, x) in result[..4].iter_mut().enumerate() {
            let axis = i % 2;
            *x = ((f64::from(*x + p.offset[axis]) - p.pad[axis]) / p.gain) as f32;
        }
        n += 1;
    }
    if !crate::cache::valid(output[..n].as_flattened(), classes) {
        return -1;
    }
    n as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_input_and_odd_padding() {
        for (w, h) in [(791, 1024), (1024, 753), (1024, 1024), (1024, 1), (5, 1024)] {
            let p = Plan::new(w, h).unwrap();
            let input = vec![[0u8, 114, 255]; p.rw * p.rh];
            let mut tensor = vec![-1.; p.width * p.height * 3];
            let copy = |out: &mut [f32]| unsafe {
                math_tensor_v2(
                    w,
                    h,
                    input.as_ptr().cast(),
                    input.len() * 3,
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            assert_eq!(copy(&mut tensor[1..]), -1);
            assert_eq!(copy(&mut tensor), 0);
            for (c, plane) in tensor.chunks_exact(p.width * p.height).enumerate() {
                let left = (p.width - p.rw) / 2;
                let top = (p.height - p.rh) / 2;
                for (i, &pixel) in plane.iter().enumerate() {
                    let inside = (left..left + p.rw).contains(&(i % p.width))
                        && (top..top + p.rh).contains(&(i / p.width));
                    assert_eq!(
                        pixel,
                        if inside {
                            [1., 114. / 255., 0.][c]
                        } else {
                            114. / 255.
                        }
                    );
                }
            }
        }
        assert!(Plan::new(0, 1).is_none());
        assert!(Plan::new(16384, 1).is_none());
        assert!(Plan::new(16385, 16385).is_none());
    }

    #[test]
    fn restore_crop_filter_and_validate() {
        let mut out = [[0.; 6]; 1];
        let mut rows = [[0., 1., 2., 3., 0.25, 0.], [70., 10., 90., 25., 0.8, 1.]];
        let mut infer = |src: &[[f32; 6]]| unsafe {
            math_detections_v1(
                768,
                1024,
                src.as_ptr(),
                src.len(),
                out.as_mut_ptr(),
                out.len(),
                2,
            )
        };
        assert_eq!(infer(&rows), 1);
        rows[0][4] = 0.251;
        assert_eq!(infer(&rows), -1);
        rows[0][4] = 0.;
        rows[1][5] = 2.;
        assert_eq!(infer(&rows), -1);
        rows[1][5] = 1.;
        rows[1][1] = f32::NAN;
        assert_eq!(infer(&rows), -1);
        rows[1][1] = 10.;
        assert_eq!(infer(&rows), 1);
        assert_eq!(out[0], [38., 10., 58., 25., 0.8, 1.]);
    }
    #[test]
    fn alignment_and_context() {
        for s in 1..=SIDE {
            assert!(2 * crop(s) + s <= SIDE);
            assert_eq!(crop(s) % 32, 0);
            if crop(s) > 0 {
                assert!(SIDE - s - 2 * crop(s) >= 64);
            }
        }
        assert_eq!(crop(791), 64);
        assert_eq!(crop(1024), 0);
    }
}
