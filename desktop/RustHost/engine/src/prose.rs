//! Document-local evidence for line-end hyphens. The caller marks only real
//! line boundaries and supplies normalized, non-formula text. No retained state.
use std::{collections::HashSet, slice, str};

fn resolve(text: &str, candidates: &str, result: &mut [u8]) -> bool {
    let mut words = HashSet::new();
    let mut compounds = HashSet::new();
    for token in text.split(|c: char| !c.is_ascii_alphabetic() && c != '-') {
        let s = token.trim_matches('-');
        if !(4..=64).contains(&s.len()) {
            continue;
        }
        if s.contains('-') {
            compounds.insert(s.to_ascii_lowercase());
        } else {
            words.insert(s.to_ascii_lowercase());
        }
        if words.len() + compounds.len() > 200_000 {
            return false;
        }
    }
    let mut entries = candidates.split('\n');
    for code in result {
        let Some(entry) = entries.next() else {
            return false;
        };
        let Some((left, right)) = entry.split_once('-') else {
            return false;
        };
        if left.len() < 2
            || right.len() < 2
            || entry.len() > 65
            || !left.bytes().all(|x| x.is_ascii_alphabetic())
            || !right.bytes().all(|x| x.is_ascii_lowercase())
        {
            return false;
        }
        let joined = format!("{}{right}", left.to_ascii_lowercase());
        let derived = joined
            .strip_suffix("ly")
            .is_some_and(|stem| stem.len() >= 5 && stem.ends_with("al") && words.contains(stem));
        *code = if compounds.contains(&entry.to_ascii_lowercase()) {
            2
        } else if !left.bytes().all(|x| x.is_ascii_uppercase())
            && (words.contains(&joined) || derived)
        {
            1
        } else {
            0
        };
    }
    entries.next().is_none()
}

/// # Safety
/// src and pairs contain respectively size and len valid bytes; output
/// points to n exclusive bytes. 1 joins, 2 keeps a hard hyphen, 0 abstains.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_wrap_words_v1(
    src: *const u8,
    size: usize,
    pairs: *const u8,
    len: usize,
    out: *mut u8,
    n: usize,
) -> i32 {
    if src.is_null()
        || pairs.is_null()
        || out.is_null()
        || size > 8_388_608
        || !(1..=16384).contains(&n)
        || len > n * 66
    {
        return -1;
    }
    let (Ok(text), Ok(entries)) = (
        str::from_utf8(unsafe { slice::from_raw_parts(src, size) }),
        str::from_utf8(unsafe { slice::from_raw_parts(pairs, len) }),
    ) else {
        return -1;
    };
    if resolve(text, entries, unsafe { slice::from_raw_parts_mut(out, n) }) {
        0
    } else {
        -1
    }
}

// A candidate must be licensed by the source. Do not substitute in URLs,
// user glossary runs or arbitrary Chinese. Preserve marker numbering.
fn correct(src: &str, dst: &str, matrix_text: bool) -> Option<String> {
    let text = src.to_ascii_lowercase();
    let mut out = dst.to_owned();
    let mut lemmas = 0;
    let mut theorems = 0;
    let mut det = 0;
    let mut fruit = false;
    let mut theory = false;
    for word in text.split(|c: char| !c.is_alphabetic()) {
        match word {
            "lemon" | "lemons" => fruit = true,
            "lemma" | "lemmas" => lemmas += 1,
            "determinant" | "determinants" => det += 1,
            "theorem" | "theorems" => theorems += 1,
            "theory" | "theories" | "theoretical" => theory = true,
            _ => (),
        }
    }
    if lemmas > 0 && !fruit && !text.contains("lemmatiz") {
        let mut corrected = String::with_capacity(out.len());
        let mut rest = out.as_str();
        let mut replacements = 0;
        while let Some(i) = rest.find(['柠', 'L']) {
            corrected.push_str(&rest[..i]);
            let before = corrected.chars().next_back();
            rest = &rest[i..];
            let token = ["柠檬", "柠ma", "Lemmas", "Lemma"].into_iter().find(|s| {
                rest.starts_with(s)
                    && (!s.starts_with('L')
                        || (!before.is_some_and(|c| c.is_ascii_alphabetic())
                            && !rest[s.len()..]
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_alphabetic())))
            });
            if let Some(s) = token {
                corrected.push_str("引理");
                rest = &rest[s.len()..];
                replacements += 1;
            } else {
                let c = rest.chars().next()?;
                corrected.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        if replacements > 0 && replacements + out.matches("引理").count() <= lemmas {
            corrected.push_str(rest);
            out = corrected;
        }
    }
    if theorems > 0
        && !theory
        && out.matches("理论").count() + out.matches("定理").count() == theorems
    {
        out = out.replace("理论", "定理");
    }
    if matrix_text
        && det > 0
        && ![
            "risk",
            "social",
            "economic",
            "health",
            "behavior",
            "factor of",
            "factor for",
        ]
        .iter()
        .any(|s| text.contains(s))
    {
        let n = out.matches("决定因素").count() + out.matches("决定性因素").count();
        if n > 0 && n + out.matches("行列式").count() <= det {
            out = out
                .replace("决定因素", "行列式")
                .replace("决定性因素", "行列式");
        }
    }
    if text.contains("triple product identity") {
        for variant in ["三重产品特性", "三重产品身份", "三重产品特征"] {
            out = out.replace(variant, "三重积恒等式");
        }
    }
    if text.contains("product over ")
        && src.contains("{v")
        && !text.contains("products")
        && out.matches("产品").count() == 1
    {
        out = out.replace("产品", "乘积")
    }
    (out != dst).then_some(out)
}

/// # Safety
/// src contains size bytes and dst contains len initialized bytes in an
/// exclusive buffer of cap bytes. Return the new byte count or 0 to abstain.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_correct_zh_v1(
    src: *const u8,
    size: usize,
    dst: *mut u8,
    len: usize,
    cap: usize,
    context: u8,
) -> i32 {
    if src.is_null() || dst.is_null() || size > 65536 || len > 65536 || len > cap || context > 1 {
        return -1;
    }
    let (Ok(text), Ok(output)) = (
        str::from_utf8(unsafe { slice::from_raw_parts(src, size) }),
        str::from_utf8(unsafe { slice::from_raw_parts(dst, len) }),
    ) else {
        return -1;
    };
    if let Some(s) = correct(text, output, context == 1)
        && s.len() <= cap
    {
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), dst, s.len()) }
        return s.len() as i32;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_evidence_and_respect_hard_hyphens() {
        let mut out = [0; 6];
        assert!(resolve(
            "determinant Right-hand righthand. subinterval. ABCproject is not a token for test-ing.",
            "deter-minant\nright-hand\nsub-interval\nABC-project\nun-known\ntest-ing",
            &mut out
        ));
        assert_eq!(out, [1, 2, 1, 0, 0, 2]);
        assert!(!resolve("example", "abc-{v1}", &mut [0; 1]));
        assert!(resolve(
            "annual annual-reports formal",
            "annu-ally\nannu-reports\nusu-ally\nform-ally",
            &mut out[..4]
        ));
        assert_eq!(&out[..4], &[1, 0, 0, 1]);
    }
    #[test]
    fn require_consistent_sources() {
        assert_eq!(
            correct("A determinant of a matrix", "矩阵的决定因素", true).as_deref(),
            Some("矩阵的行列式")
        );
        assert!(correct("A determinant of health", "健康的决定因素", true).is_none());
        assert!(correct("A determinant of growth", "增长的决定因素", false).is_none());
        assert!(correct("A theorem in number theory", "数字理论中的定理", true).is_none());
        assert!(correct("Lemma 3", "LemmaList", true).is_none());
        assert_eq!(
            correct("By Lemma 3 and Lemma 5", "由柠檬3和引理5", false).as_deref(),
            Some("由引理3和引理5")
        );
        for s in ["Lemons", "Lemma and lemon", "Theory", "LemmaList"] {
            assert!(correct(s, "柠檬", false).is_none());
        }
    }
}
