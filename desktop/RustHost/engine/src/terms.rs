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

// Accept only a complete, unambiguous Gregorian date. Ranges, partial
// dates and fragments inside sentences are left to the selected provider.
fn date_label(text: &str) -> Option<String> {
    let (month, rest) = text.split_once(' ')?;
    let (day, year) = rest.split_once(", ")?;
    if !(1..=2).contains(&day.len())
        || year.len() != 4
        || !day.bytes().chain(year.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let month = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ]
    .iter()
    .position(|s| s.eq_ignore_ascii_case(month))?
        + 1;
    let d = day.parse::<u32>().ok()?;
    let y = year.parse::<u32>().ok()?;
    let end = match month {
        2 if y % 400 == 0 || y % 4 == 0 && y % 100 != 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if d == 0 || d > end || y == 0 {
        return None;
    }
    Some(format!("{year}年{month}月{d}日"))
}

fn is_domain(text: &str) -> bool {
    let Some((host, tld)) = text.rsplit_once('.') else {
        return false;
    };
    matches!(
        tld.to_ascii_lowercase().as_str(),
        "gov" | "edu" | "com" | "org" | "net" | "int" | "cn" | "uk" | "io"
    ) && host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn term(text: &str, context: u8) -> Option<String> {
    if context == 0 {
        if text.contains(", ")
            && let Some(date) = date_label(text)
        {
            return Some(date);
        }
        if is_domain(text) {
            return Some(text.to_owned());
        }
        // Complete captions and standalone labels only. In particular never
        // interpret an isolated "May" or "March" as a month in running text.
        if let Some((n, rest)) = text.split_once(". ")
            && number(n)
            && matches!(
                rest,
                "Introduction"
                    | "Conclusion"
                    | "Conclusions"
                    | "References"
                    | "Discussion"
                    | "Results"
                    | "Methods"
                    | "Background"
            )
        {
            return term(rest, 0).map(|s| format!("{n}. {s}"));
        }
        let heading = match text {
            "Discussion" => Some("讨论"),
            "Surveys" | "SURVEYS" => Some("调查"),
            "Censuses" | "CENSUSES" => Some("普查"),
            "Key milestones" | "KEY MILESTONES" => Some("重要节点"),
            "Our Mission" => Some("我们的使命"),
            "Our Vision" => Some("我们的愿景"),
            "Committees" => Some("委员会"),
            "Partnership" => Some("合作关系"),
            "Results" => Some("结果"),
            "Methods" => Some("方法"),
            "Background" => Some("背景"),
            "Lemma" => Some("引理"),
            "Theorem" => Some("定理"),
            "January" => Some("一月"),
            "February" => Some("二月"),
            "April" => Some("四月"),
            "June" => Some("六月"),
            "July" => Some("七月"),
            "August" => Some("八月"),
            "September" => Some("九月"),
            "October" => Some("十月"),
            "November" => Some("十一月"),
            "December" => Some("十二月"),
            "District" => Some("地区"),
            "East" => Some("东部"),
            "West" => Some("西部"),
            "North" => Some("北部"),
            "South" => Some("南部"),
            "Total" => Some("合计"),
            "Average" => Some("平均值"),
            "Minimum" => Some("最小值"),
            "Maximum" => Some("最大值"),
            "Median" => Some("中位数"),
            "Standard deviation" => Some("标准差"),
            "Sample size" => Some("样本量"),
            "Abstract" | "ABSTRACT" => Some("摘要"),
            "Introduction" | "INTRODUCTION" => Some("引言"),
            "Conclusion" | "Conclusions" | "CONCLUSIONS" => Some("结论"),
            "Acknowledgements" | "Acknowledgments" => Some("致谢"),
            "References" | "REFERENCES" => Some("参考文献"),
            "Contents" | "Table of Contents" => Some("目录"),
            _ => None,
        };
        if let Some(s) = heading {
            return Some(s.into());
        }
    }
    if context & 2 != 0 {
        let s = match text {
            "Let" | "let" => Some("设"),
            "Then" => Some("则"),
            "If" => Some("若"),
            "For any" | "For all" => Some("对任意"),
            "where" | "Where" => Some("其中"),
            "The sign" => Some("符号"),
            "(The sign" => Some("（符号"),
            "Suppose that" | "Assume that" => Some("假设"),
            "We have" => Some("有"),
            "We obtain" => Some("得到"),
            "In particular," => Some("特别地，"),
            "Hence," => Some("因此，"),
            "It follows that" => Some("由此可得"),
            "there exists" => Some("存在"),
            "and let" => Some("并设"),
            _ => None,
        };
        if let Some(v) = s {
            return Some(v.into());
        }
    }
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
            "is of degree" | "has degree" => "的次数为",
            "is equivalent to" => "等价于",
            "is greater than" => "大于",
            "is less than" => "小于",
            "is at most" => "至多为",
            "is at least" => "至少为",
            "converges to" => "收敛于",
            "denotes" | "denote" => "表示",
            ", and let" => "，并设",
            ", if" => "，若",
            ", so that" => "，从而",
            ", for some" => "，其中存在",
            ", for all" => "，对任意",
            ". Then" => "。则",
            ". Let" => "。设",
            ". Hence" => "。因此",
            ", respectively" => "，分别为",
            "of degree" => "的次数为",
            "is given by" => "由下式给出",
            ", then" => "，则",
            ", we obtain" => "，得到",
            ", which leads to" => "，由此得到",
            "becomes" => "变为",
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
        "Theorem" | "Thm." => "定理",
        "Lemma" => "引理",
        "Proposition" | "Prop." => "命题",
        "Corollary" | "Cor." => "推论",
        "Fig." | "Figure" => "图",
        "Table" => "表",
        "Algorithm" => "算法",
        "Section" | "Sec." => "节",
        "Chapter" => "章",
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
    if !number(n) {
        return None;
    }
    if matches!(zh, "节" | "章") {
        Some(format!("第 {n} {zh}{suffix}"))
    } else {
        Some(format!("{zh} {n}{suffix}"))
    }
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
    fn closed_dates_and_domains() {
        assert_eq!(term("May 9, 1954", 0).as_deref(), Some("1954年5月9日"));
        assert_eq!(
            term("February 29, 2000", 0).as_deref(),
            Some("2000年2月29日")
        );
        assert_eq!(
            term("DEMO-42.EXAMPLE.ORG", 0).as_deref(),
            Some("DEMO-42.EXAMPLE.ORG")
        );
        for s in [
            "May",
            "April 31, 2029",
            "February 29, 1900",
            "June 0, 2011",
            "March 31",
            "September 1, 2000 UTC",
            "See also example.com",
            "foo..net",
            "-abc.edu",
            "a..b.io",
        ] {
            assert!(term(s, 0).is_none(), "{s}");
        }
        assert!(term("April 1, 2020", 1).is_none());
    }
    #[test]
    fn no_prose_or_unbound_connectors() {
        assert_eq!(term("3.2. Results", 0).as_deref(), Some("3.2. 结果"));
        assert_eq!(term("Figure 1.4", 0).as_deref(), Some("图 1.4"));
        assert_eq!(term("If", 2).as_deref(), Some("若"));
        assert!(term("Table of contents for", 0).is_none());
        assert!(term("May", 0).is_none());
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
