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

fn equation_id(text: &str) -> bool {
    number(text)
        || text.split_once('.').is_some_and(|(part, n)| {
            matches!(
                part,
                "I" | "II" | "III" | "IV" | "V" | "VI" | "VII" | "VIII" | "IX" | "X"
            ) && number(n)
        })
}

fn term(text: &str, context: u8) -> Option<String> {
    // A complete numbered reference can also follow a formula or be
    // sandwiched between two placeholders. Never match a prose substring.
    let (prefix, reference) = if let Some(rest) = text.strip_prefix("in Eq. ") {
        ("见式", Some(rest))
    } else {
        (
            "式",
            text.strip_prefix("Eq. ")
                .or_else(|| text.strip_prefix("Equation ")),
        )
    };
    if let Some(rest) = reference {
        let n = rest.strip_prefix('(')?.strip_suffix(')')?;
        return equation_id(n).then(|| format!("{prefix}（{n}）"));
    }
    if context & 3 == 3 && !text.as_bytes().iter().any(u8::is_ascii_digit) {
        let s = match text {
            "and" => "和",
            ", and" => "，以及",
            "or" => "或",
            ", or" => "，或",
            "where" => "其中",
            ", where" => "，其中",
            "equals" | "is equal to" | "equal to" => "等于",
            "is defined by" | "be defined by" => "定义为",
            "is denoted by" => "记作",
            "is written as" => "写作",
            "has rank" => "的秩为",
            "of degree" => "的次数为",
            "is given by" => "由下式给出",
            ", then" => "，则",
            "and let" => "并设",
            "let" => "设",
            ", we obtain" => "，得到",
            ", which leads to" => "，由此得到",
            "becomes" => "变为",
            "for any" => "对任意",
            "and for" => "且对",
            "and replace" => "并将",
            ", and we replace" => "，并将",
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
    let (label, rest) = text.split_once(' ')?;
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
        assert_eq!(term("Eq. (III.18)", 3).as_deref(), Some("式（III.18）"));
        assert_eq!(term("in Eq. (4.7)", 1).as_deref(), Some("见式（4.7）"));
        assert_eq!(term("Lemma 5.", 3).as_deref(), Some("引理 5。"));
        for s in [
            "Lemma 1. Let",
            "Lemma 1.1 describes",
            "Lemma a.",
            "Eq. (6..6)",
            "Eq. (IIII.6)",
            "in Eq. (2) below",
            "by",
            "or",
        ] {
            assert!(term(s, 0).is_none());
        }
        assert!(term("by", 3).is_none());
        assert_eq!(term("by", 7).as_deref(), Some("替换为"));
        assert_eq!(term("has rank", 3).as_deref(), Some("的秩为"));
        assert!(term("has rank", 2).is_none());
        assert!(term("equals zero", 3).is_none());
    }
}
