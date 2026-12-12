//! Convert the verified CPU layout model's padded OpenCV input directly
//! into the final contiguous NCHW tensor. Remove only synthetic padding in
//! complete stride blocks, symmetrically, never a pixel of the page.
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

#[cfg(test)]
mod tests {
    use super::*;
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
