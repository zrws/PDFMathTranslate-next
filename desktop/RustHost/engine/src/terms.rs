//! A small exact grammar for isolated EN -> Simplified Chinese math runs.
//! Never substitute inside prose. Connector rules require two known
//! neighboring formula placeholders and a fragment-oriented translator.
use std::slice;

fn number(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 24
        && text
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
}

fn term(text: &str, context: u8) -> Option<String> {
    if context & 3 == 3 {
        let s = match text {
            "and" => "和",
            ", and" => "，以及",
            "or" => "或",
            "where" => "其中",
            "implies" => "可推出",
            "if" => "若",
            "if and only if" => "当且仅当",
            "for" => "对",
            "mod" => "模",
            "by" if context & 4 != 0 => "替换为",
            _ => return None,
        };
        return Some(s.to_owned());
    }
    if context & 1 != 0 {
        return None;
    }
    let (label, rest) = text.split_once(' ')?;
    if matches!(label, "Eq." | "Equation") {
        let n = rest.strip_prefix('(')?.strip_suffix(')')?;
        return number(n).then(|| format!("式（{n}）"));
    }
    let zh = match label {
        "Theorem" => "定理",
        "Lemma" => "引理",
        "Proposition" => "命题",
        "Corollary" => "推论",
        "Definition" => "定义",
        "Conjecture" => "猜想",
        "Remark" => "注",
        "Example" => "例",
        _ => return None,
    };
    let (n, suffix) = if let Some(n) = rest.strip_suffix(". Let") {
        if context & 2 == 0 {
            return None;
        }
        (n, "　设")
    } else if let Some(n) = rest.strip_suffix('.') {
        (n, "。")
    } else {
        (rest, "")
    };
    number(n).then(|| format!("{zh} {n}{suffix}"))
}

/// # Safety
/// Caller provides len bytes and an exclusive 128-byte destination.
/// context bits: 1 after math, 2 before math, 4 preceding verb is "replace".
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_term_zh_v1(
    src: *const u8,
    len: usize,
    context: u8,
    dst: *mut u8,
) -> usize {
    if src.is_null() || dst.is_null() || !(1..=64).contains(&len) || context > 7 {
        return 0;
    }
    let Ok(s) = std::str::from_utf8(unsafe { slice::from_raw_parts(src, len) }) else {
        return 0;
    };
    let Some(t) = term(s, context) else { return 0 };
    if t.len() > 128 {
        return 0;
    }
    unsafe { std::ptr::copy_nonoverlapping(t.as_ptr(), dst, t.len()) };
    t.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_prose_or_unbound_connectors() {
        assert_eq!(term("Lemma 12.3. Let", 2).as_deref(), Some("引理 12.3　设"));
        assert_eq!(term("Eq. (6.6)", 0).as_deref(), Some("式（6.6）"));
        for s in [
            "Lemma 1. Let",
            "Lemma 1.1 describes",
            "Lemma a.",
            "Eq. (6..6)",
            "by",
            "or",
        ] {
            assert!(term(s, 0).is_none());
        }
        assert!(term("by", 3).is_none());
        assert_eq!(term("by", 7).as_deref(), Some("替换为"));
    }
}
