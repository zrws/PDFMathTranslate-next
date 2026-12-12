//! Protect balanced TeX delimiters accidentally classified as ordinary
//! punctuation. A real math-font glyph is required, not just a digit.
const MATH: u8 = 1;
const ANCHOR: u8 = 2;
const CONGRUENT: u8 = 4;
const DIGIT: u8 = 5;
#[cfg(test)]
const BARRIER: u8 = 3;

// Roman operators in TeX are frequently typeset in the paragraph's own
// typeface. Preserve only whole names followed by a mathematical argument.
// Never scan past a prose word, sentence boundary or a closing delimiter.
fn operators(tags: &mut [u8]) {
    // A congruence may wrap after "mod", or before "mod 2.".
    // The latter needs a leading standalone modulus, a tagged digit
    // and a closing delimiter. Never interpret a general prose "mod".
    if tags.starts_with(b"mod ") {
        let end = 4 + tags[4..].iter().take_while(|&&v| v == DIGIT).count();
        if end > 4 && matches!(tags.get(end), None | Some(b'.' | b')' | b']')) {
            tags[..end].fill(MATH);
        }
    }
    if let Some(prefix) = tags.strip_suffix(b"mod")
        && matches!(prefix.last().copied(), Some(b' ' | MATH | DIGIT))
        && prefix
            .iter()
            .rev()
            .take(12)
            .take_while(|&&v| matches!(v, ANCHOR | MATH | DIGIT | CONGRUENT | b' '))
            .any(|&v| v == CONGRUENT)
    {
        let start = prefix.len();
        tags[start..].fill(MATH);
    }
    for v in tags.iter_mut() {
        *v = match *v {
            DIGIT => MATH,
            CONGRUENT => ANCHOR,
            other => other,
        };
    }
    for i in 0..tags.len().saturating_sub(3) {
        if i > 0 && (tags[i - 1].is_ascii_alphabetic() || tags[i - 1] == 3) {
            continue;
        }
        if !matches!(
            &tags[i..i + 3],
            b"det"
                | b"lim"
                | b"max"
                | b"min"
                | b"log"
                | b"exp"
                | b"sin"
                | b"cos"
                | b"tan"
                | b"gcd"
                | b"sgn"
                | b"mod"
        ) {
            continue;
        }
        let mut j = i + 3;
        if tags.get(j) == Some(&b' ') {
            j += 1;
        }
        let end = j;
        if matches!(tags.get(j), Some(b'(' | b'[')) {
            j += 1;
        }
        if tags.get(j) == Some(&b' ') {
            j += 1;
        }
        // In a determinant subscript such as 1≤i≤n, the leading number
        // is a regular-font glyph. Require two following math-font glyphs.
        let indexed =
            &tags[i..i + 3] == b"det" && tags.get(j..j + 3) == Some(&[MATH, ANCHOR, ANCHOR]);
        if indexed || matches!(tags.get(j).copied(), Some(ANCHOR | b'|')) {
            tags[i..end].fill(MATH);
        }
    }
}

fn expand(tags: &mut [u8]) {
    operators(tags);
    // A lone bold variable in |k| is often encoded in a text face.
    // Only accept a single letter with math-font bars on both sides.
    for i in 1..tags.len().saturating_sub(1) {
        if tags[i].is_ascii_alphabetic() && tags[i - 1] == b'|' && tags[i + 1] == b'|' {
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
/// formula tags by the caller. v2 also preserves ASCII letters to recognize
/// TeX operators. This call retains no document data.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_enclose_v2(data: *mut u8, n: usize) -> i32 {
    if data.is_null() || !(1..=32768).contains(&n) {
        return -1;
    }
    let tags = unsafe { std::slice::from_raw_parts_mut(data, n) };
    if tags.contains(&ANCHOR)
        || tags.contains(&b'|')
        || tags.contains(&CONGRUENT)
        || tags.starts_with(b"mod ")
    {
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
    fn wrapped_congruence() {
        let mut tail = *b"\x02\x04\x05 mod";
        expand(&mut tail);
        assert_eq!(&tail[4..], &[1; 3]);
        let mut head = *b"mod \x05.)";
        expand(&mut head);
        assert_eq!(head, [1, 1, 1, 1, 1, 0, 0]);
        let mut prose = *b"mod \x05 posts";
        expand(&mut prose);
        assert_eq!(&prose[..3], &[0; 3]);
    }
    #[test]
    fn roman_operators_require_a_math_argument() {
        let mut indices = *b"det\x01\x02\x02";
        expand(&mut indices);
        assert_eq!(indices, [1; 6]);
        let mut prose = *b"det\x01 and \x02";
        expand(&mut prose);
        assert_eq!(&prose[..3], &[0; 3]);
        let mut t = *b"det (\x02) max\x02 lim \x02 cos[\x02]";
        expand(&mut t);
        assert_eq!(t.iter().filter(|&&b| b == 0).count(), 3);
        for example in [
            &b"determinant \x02"[..],
            b"maximum \x02",
            b"cosine \x02",
            b"redet \x02",
            b"det (and \x02)",
            b"det (12)",
            b"limit (\x02)",
        ] {
            let mut t = example.to_vec();
            expand(&mut t);
            assert_eq!(t[0], 0);
            assert_eq!(t[2], 0);
        }
    }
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
