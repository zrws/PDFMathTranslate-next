//! Conservative prose checks shared by PDF dispatch and the persistent cache.
//! Do not infer a failure merely from a short answer or a small edit distance.

use super::{placeholder_re, style_tag_re};
use std::borrow::Cow;
use unicode_script::{Script, UnicodeScript};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Quality {
    Good,
    Uncertain,
    Echo,
    Truncated,
}

impl Quality {
    pub(super) fn flaw(self, for_cache: bool) -> Option<&'static str> {
        match self {
            Self::Echo => Some("the source handed back"),
            Self::Truncated => Some("incomplete translation"),
            // Keep a plausible translation on this run without making it
            // permanent or sending another potentially billable request.
            Self::Uncertain if for_cache => Some("possible source echo"),
            _ => None,
        }
    }
}

fn primary(language: &str) -> &str {
    language.trim().split(['-', '_']).next().unwrap_or_default()
}

fn visible(text: &str) -> Cow<'_, str> {
    let text = if text.contains('{') {
        placeholder_re().replace_all(text, " ")
    } else {
        Cow::Borrowed(text)
    };
    if text.contains('<') && style_tag_re().is_match(&text) {
        return Cow::Owned(style_tag_re().replace_all(&text, "").into_owned());
    }
    text
}

fn east_asian(c: char) -> bool {
    matches!(
        c.script(),
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul
    )
}

fn letters(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

/// Compare alphanumeric content, ignoring case, punctuation and spacing.
/// Ordinary translations diverge immediately. Bound the lookahead and do
/// not build a normalized copy or a quadratic edit-distance matrix.
fn differences(text: &str, out: &str) -> usize {
    let mut a = letters(text);
    let mut b = letters(out);
    let mut changes = 0;
    while changes < 3 {
        let pair = (a.next(), b.next());
        if pair == (None, None) {
            break;
        }
        changes += usize::from(pair.0 != pair.1);
    }
    changes
}

pub(super) fn classify(source: &str, reply: &str, languages: (&str, &str)) -> Quality {
    use Quality::*;
    let from = primary(languages.0);
    let to = primary(languages.1);
    if to.is_empty() || to.eq_ignore_ascii_case("auto") || from.eq_ignore_ascii_case(to) {
        return Good;
    }
    let out = visible(reply);
    let tiny = letters(&out).take(5).count() <= 4;
    let text = visible(source);
    let changes = differences(&text, &out);
    if !tiny && changes > 2 {
        return Good;
    }

    // Ignore code, tables, quoted passages and bibliography entries. Check
    // syntax only *after* removing formula/style markup: a formula, or a
    // common English word like "new", does not turn prose into source code.
    let text = text.trim();
    if text.contains([
        '{', '}', '<', '>', '=', '_', '|', '｜', '\t', '`', '\\', '"', '“', '”', '«', '»', '「',
        '」',
    ]) || text.starts_with(['[', '#', '‘', '\''])
        || text.ends_with([';', ':'])
        || ["//", "::", "doi:", "et al.", "ISBN", "arXiv:"]
            .iter()
            .any(|s| text.contains(s))
    {
        return Good;
    }
    let mut count = 0;
    let mut east = 0;
    let mut latin = 0;
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        count += 1;
        east += usize::from(east_asian(c));
        latin += usize::from(c.script() == Script::Latin);
    }
    // A mixture of scripts is often a bilingual caption or a data row.
    let cjk = east >= 16 && east * 10 >= count * 9 && text.contains(['。', '！', '？']);
    let mut english = false;
    if !cjk {
        if count < 24 || latin * 10 < count * 9 {
            return Good;
        }
        let (mut words, mut lowercase) = (0, 0);
        // Two different function words, including a distinctive one.
        // "is" and "was" alone also occur in everyday Dutch, for example.
        let mut first = None;
        let mut distinctive = false;
        for word in text
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| w.chars().nth(1).is_some())
        {
            words += 1;
            lowercase += usize::from(word.starts_with(char::is_lowercase));
            if !english {
                let strong = [
                    "the", "this", "these", "that", "those", "which", "would", "with",
                ]
                .iter()
                .any(|w| word.eq_ignore_ascii_case(w));
                if strong
                    || ["our", "were", "from", "and", "is", "are", "was", "have"]
                        .iter()
                        .any(|w| word.eq_ignore_ascii_case(w))
                {
                    distinctive |= strong;
                    let first_word = first.get_or_insert(word);
                    english = distinctive && !word.eq_ignore_ascii_case(first_word);
                }
            }
        }
        if words < 6 || lowercase * 3 < words * 2 || (words < 10 && !text.contains(['.', '!', '?']))
        {
            return Good;
        }
    }

    // Reserve hard rejection for a full sentence reduced to a token. In
    // particular, short idiomatic Chinese translations can be correct.
    if tiny {
        let long = count >= if cjk { 32 } else { 85 };
        let concise = out.chars().any(east_asian) && letters(&out).count() >= 3;
        return if long && !concise { Truncated } else { Good };
    }
    let target = to.to_ascii_lowercase();
    let east_target = matches!(
        target.as_str(),
        "zh" | "ja" | "ko" | "jp" | "kr" | "yue" | "cmn" | "zho" | "jpn" | "kor"
    );
    if (cjk && east_target) || (english && matches!(target.as_str(), "en" | "eng")) {
        return Good;
    }
    if changes != 0 {
        return Uncertain;
    }
    if cjk || east_target || english {
        return Echo;
    }
    // E.g. French -> French in an auto-detected multilingual document.
    Uncertain
}

#[cfg(test)]
mod tests {
    use super::{Quality::*, classify};

    const SENTENCE: &str = "Several independent experiments confirmed that adding a small amount of salt to the mixture changes the initial speed of the chemical reaction.";
    const CHINESE: &str = "相关实验结果表明这种处理方法可以显著改善数据的质量并降低测量误差。";

    #[test]
    fn rejects_obvious_echoes_even_with_markup_or_punctuation_changes() {
        for source in [
            "This is an English prose sentence.",
            "The new method is a reliable way to estimate the final value.",
            "The new method {v0} is a reliable way to estimate the final value.",
            "The <s1>new method</s1> is a reliable way to estimate the final value.",
            CHINESE,
        ] {
            assert_eq!(classify(source, source, ("auto", "fr")), Echo, "{source}");
        }
        assert_eq!(
            classify(SENTENCE, &SENTENCE.replace('.', "!"), ("auto", "fr")),
            Echo
        );
        assert_eq!(classify(CHINESE, CHINESE, ("auto", "zh-Hant")), Good);
        assert_eq!(classify(SENTENCE, SENTENCE, ("auto", "en-GB")), Good);
        assert_eq!(classify(SENTENCE, SENTENCE, ("en", "en-US")), Good);
    }

    #[test]
    fn does_not_block_ambiguous_or_nonprose_content() {
        for source in [
            "void foo() { return bar; }",
            "select name from users where the first name is not null;",
            "University of California College of Engineering and Applied Sciences.",
            "2026 {v0} {v1} 12.50",
            "L1 | language | 语言 | 中文 | English | deutsche Sprache",
            "L'étude montre une diminution progressive de la taille des particules.",
            &format!("“{SENTENCE}”"),
            &format!("[21] {SENTENCE}"),
        ] {
            assert!(
                classify(source, source, ("auto", "fr"))
                    .flaw(false)
                    .is_none(),
                "{source}"
            );
        }
        let dutch = "Zij zeiden dat het niet duidelijk was of de woning te koop is.";
        assert!(classify(dutch, dutch, ("auto", "nl")).flaw(false).is_none());
        let uncertain = classify(SENTENCE, &SENTENCE.replace("salt", "selt"), ("en", "fr"));
        assert_eq!(uncertain, Uncertain);
        assert!(uncertain.flaw(false).is_none());
        assert!(uncertain.flaw(true).is_some());
    }

    #[test]
    fn catches_only_extreme_truncation() {
        assert_eq!(classify(SENTENCE, "Oui.", ("auto", "fr")), Truncated);
        assert_eq!(
            classify(&format!("{SENTENCE} {{v0}}"), "Oui. {v0}", ("en", "fr")),
            Truncated
        );
        assert_eq!(classify(SENTENCE, "盐促反应", ("en", "zh")), Good);
        assert_eq!(classify("Yes, it is.", "Oui.", ("en", "fr")), Good);
        assert_eq!(
            classify(
                CHINESE,
                "The experiments show improved data quality.",
                ("zh", "en")
            ),
            Good
        );
    }
}
