//! Keep the source scan in its original row order for quarter turns and
//! reflections. A small preview can change axes without touching the source
//! pixels. Copy back only after the complete draw succeeded.
use tiny_skia::{Pixmap, Transform};

pub(super) const MAX_CANVAS_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn with_axes(
    ctm: Transform,
    dest: &mut Pixmap,
    source_pixels: u64,
    paint: impl FnOnce(Transform, &mut Pixmap) -> Option<()>,
) -> Option<()> {
    if !ctm.is_finite() {
        return None;
    }
    let (w, h) = (dest.width(), dest.height());
    let (swap, width, height, sx, sy, tx, ty) = if ctm.kx == 0. && ctm.ky == 0. {
        if ctm.sx > 0. && ctm.sy < 0. {
            return paint(ctm, dest);
        }
        (false, w, h, ctm.sx, ctm.sy, ctm.tx, ctm.ty)
    } else if ctm.sx == 0. && ctm.sy == 0. {
        (true, h, w, ctm.ky, ctm.kx, ctm.ty, ctm.tx)
    } else {
        return None;
    };
    if sx == 0.
        || sy == 0.
        || dest.data().len() > MAX_CANVAS_BYTES
        || dest.pixels().len() as u64 >= source_pixels
    {
        return None;
    }
    let (flip_x, flip_y) = (sx < 0., sy > 0.);
    let upright = Transform::from_row(
        sx.abs(),
        0.,
        0.,
        -sy.abs(),
        if flip_x { width as f32 - tx } else { tx },
        if flip_y { height as f32 - ty } else { ty },
    );
    let mut tmp = Pixmap::new(width, height)?;
    let indices = || {
        (0..height).flat_map(move |y| {
            let y = if flip_y { height - 1 - y } else { y };
            (0..width).map(move |x| {
                let x = if flip_x { width - 1 - x } else { x };
                let (col, row) = if swap { (y, x) } else { (x, y) };
                (row * w + col) as usize
            })
        })
    };
    let original = dest.pixels_mut();
    for (pixel, i) in tmp.pixels_mut().iter_mut().zip(indices()) {
        *pixel = original[i];
    }
    paint(upright, &mut tmp)?;
    for (pixel, i) in tmp.pixels().iter().zip(indices()) {
        original[i] = *pixel;
    }
    Some(())
}
