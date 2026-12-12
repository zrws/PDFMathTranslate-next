//! Protect balanced TeX delimiters accidentally classified as ordinary
//! punctuation. A real math-font glyph is required, not just a digit.
const MATH: u8 = 1;
const ANCHOR: u8 = 2;
#[cfg(test)]
const BARRIER: u8 = 3;

fn expand(tags: &mut [u8]) {
    // A lone bold variable in |k| is often encoded in a text face.
    // Only accept a single letter with math-font bars on both sides.
    for i in 1..tags.len().saturating_sub(1) {
        if tags[i] == b'v' && tags[i - 1] == b'|' && tags[i + 1] == b'|' {
            tags[i] = MATH;
        }
    }
    for t in tags.iter_mut() {
        if *t == b'|' {
            *t = ANCHOR;
        }
    }
    let mut stack = Vec::with_capacity(8);
    let mut anchors = 0;
    for i in 0..tags.len() {
        match tags[i] {
            ANCHOR => anchors += 1,
            b'(' | b'[' => stack.push((i, tags[i], anchors)),
            b')' | b']' => {
                let Some((start, open, before)) = stack.pop() else {
                    continue;
                };
                if !matches!((open, tags[i]), (b'(', b')') | (b'[', b']')) {
                    stack.clear();
                } else if anchors > before && i - start <= 128 {
                    tags[start..=i].fill(MATH);
                }
            }
            MATH | b' ' | b',' | b';' | b'.' | b'/' | b'+' | b'-' | b':' => (),
            _ => stack.clear(),
        }
    }
    for t in tags {
        *t = u8::from(matches!(*t, MATH | ANCHOR));
    }
}

/// # Safety
/// The caller owns n exclusive bytes. Returns a bitmap unioned with original
/// formula tags by the caller. No text or font names cross this interface.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_enclose_v1(data: *mut u8, n: usize) -> i32 {
    if data.is_null() || !(1..=32768).contains(&n) {
        return -1;
    }
    let tags = unsafe { std::slice::from_raw_parts_mut(data, n) };
    if tags.contains(&ANCHOR) || tags.contains(&b'|') {
        expand(tags);
    } else {
        tags.fill(0);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn norm_cannot_swallow_prose() {
        let mut t = *b"|v| |vv| v";
        expand(&mut t);
        assert_eq!(t, [1, 1, 1, 0, 1, 0, 0, 1, 0, 0]);
    }
    #[test]
    fn nested_arguments_and_no_unanchored_numbers() {
        let mut t = *b"(\x01(\x02;\x02),\x01) (\x01)";
        expand(&mut t);
        assert!(t[..10].iter().all(|v| *v == 1));
        assert_eq!(&t[10..], &[0, 0, 1, 0]);
    }
    #[test]
    fn prose_wrong_closer_and_unclosed_are_barriers() {
        let mut t = [
            b'(', BARRIER, ANCHOR, b')', b'[', ANCHOR, b')', b'(', ANCHOR,
        ];
        expand(&mut t);
        assert_eq!(t, [0, 0, 1, 0, 0, 1, 0, 0, 1]);
    }
}
