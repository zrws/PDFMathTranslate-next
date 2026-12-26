//! Per-page CPU layout memoization and inline math segmentation.
//! The host owns the buffers. No pointers, document text or pixels are retained.
pub mod cache;
mod cluster;
pub mod export;
mod flow;
mod fraction;
mod geometry;
mod glyphs;
mod inline;
pub mod jobs;
mod lines;
mod matrix;
mod plain;
mod prose;
mod reflow;
mod stream;
mod tensor;
mod terms;
mod tokens;
use std::{path::Path, slice, str};

/// One byte per glyph. '(' and ')' include the bracket CIDs recognized by
/// BabelDOC. 'm' is a comma typeset in a math font, ',' a regular comma.
/// Leave the glyphs on both sides of a TeX ellipsis in the same placeholder.
fn segment(tokens: &mut [u8]) {
    let mut depth = 0usize;
    let mut occupied = false;
    for token in tokens {
        let split = match *token {
            b'(' => {
                depth += 1;
                false
            }
            b')' => {
                depth = depth.saturating_sub(1);
                false
            }
            b',' => depth == 0 && occupied,
            _ => false,
        };
        occupied = !split;
        *token = u8::from(split);
    }
}

/// # Safety
/// Caller supplies an exclusive writable array of len token bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_breaks_v1(tokens: *mut u8, len: usize) -> i32 {
    if tokens.is_null() || len == 0 || len > 1_000_000 {
        return -1;
    }
    segment(unsafe { slice::from_raw_parts_mut(tokens, len) });
    0
}

/// Read with rows = -1. On a miss returns -1 and fills key for a later write.
/// Write with rows >= 0 and a key obtained from the corresponding read.
///
/// # Safety
/// dir must contain dir_len UTF-8 bytes. key points to 32 writable bytes,
/// boxes to MAX_ROWS * 6 writable f32 values. A read needs w*h*3 RGB bytes.
/// All buffers must be live and non-overlapping throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn layout_v1(
    dir: *const u8,
    dir_len: usize,
    pixels: *const u8,
    w: u32,
    h: u32,
    key: *mut u8,
    boxes: *mut f32,
    rows: i32,
    classes: u32,
) -> i32 {
    if dir.is_null()
        || key.is_null()
        || boxes.is_null()
        || dir_len == 0
        || dir_len > 32768
        || !(1..=16384).contains(&w)
        || !(1..=16384).contains(&h)
        || !(1..=256).contains(&classes)
        || !(-1..=cache::MAX_ROWS as i32).contains(&rows)
    {
        return -2;
    }
    let Ok(path) = str::from_utf8(unsafe { slice::from_raw_parts(dir, dir_len) }) else {
        return -2;
    };
    let dir = Path::new(path);
    if !dir.is_absolute() {
        return -2;
    }
    let key = unsafe { &mut *key.cast::<[u8; 32]>() };
    let boxes = unsafe { slice::from_raw_parts_mut(boxes, cache::MAX_ROWS * 6) };
    if rows == -1 {
        if pixels.is_null() {
            return -2;
        }
        let rgb = unsafe { slice::from_raw_parts(pixels, (w * h * 3) as usize) };
        *key = cache::fingerprint(w, h, classes, rgb);
        return cache::load(dir, key, boxes, classes).map_or(-1, |n| n as i32);
    }
    match cache::save(dir, key, &boxes[..rows as usize * 6], classes) {
        Ok(()) => 0,
        Err(_) => -2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tex_punctuation_is_not_a_word_break() {
        for (input, breaks) in [
            ("x1mx2m...mxn", vec![]),
            ("((x,y),z),q", vec![9]),
            ("a,b,c", vec![1, 3]),
            ("x1m...mxn,y", vec![9]),
            (",q", vec![]),
            (")a,b", vec![2]),
        ] {
            let mut t = input.as_bytes().to_vec();
            segment(&mut t);
            assert_eq!(
                t.iter()
                    .enumerate()
                    .filter_map(|(i, &b)| (b == 1).then_some(i))
                    .collect::<Vec<_>>(),
                breaks,
                "{input}"
            );
        }
    }
}
