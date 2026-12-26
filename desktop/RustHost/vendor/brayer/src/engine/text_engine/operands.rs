//! TeX alternates math italic, symbols, bold and Roman fonts inside a
//! single expression. Protect operands split off into neighbouring prose.
//! All return values are glyph (Unicode scalar) indices, never byte offsets.
use super::{Span, TextLine};
use regex::Regex;
use std::sync::LazyLock;

fn operator(c: char) -> bool {
    "=<>≤≥≦≧≡≠≈≃≅≪≫→←↦⇒⇔±∓−+×÷·∝∈∉∼∣/".contains(c)
}

fn adjacent(a: &Span, b: &Span) -> bool {
    let em = a.size.max(b.size);
    a.cell == b.cell
        && (b.rect[0] - a.rect[2]).abs() <= 0.7 * em
        && (a.baseline - b.baseline).abs() <= 0.3 * em
}

fn math_italic(s: &Span) -> bool {
    let font = s.font.rsplit('+').next().unwrap_or_default();
    font.starts_with("CMMI") || font.starts_with("LMMathItalic")
}

// Return the start of a left operand at the end of a prose run, e.g.
// "for 0" in "for 0 ≤ s", or a coefficient in "replace n by 2n".
pub(super) fn suffix(current: &Span, right: &Span) -> Option<usize> {
    if current.formula || !right.formula || !adjacent(current, right) {
        return None;
    }
    let c = right.text.trim_start().chars().next()?;
    let text = current.text.trim_end();
    if !text.as_bytes().last().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let coefficient = math_italic(right)
        && c.is_alphabetic()
        && right.text.starts_with(c)
        && text.len() == current.text.len()
        && (right.rect[0] - current.rect[2]).abs() <= 0.2 * right.size;
    if !(operator(c) || coefficient || (c == ',' && math_italic(right))) {
        return None;
    }
    static LEFT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[+−-]?[0-9]+(?:[.][0-9]+)?(?:[eE][+−-]?[0-9]+)?$").unwrap());
    let pos = LEFT.find(text)?.start();
    let prose = &text[..pos];
    if prose.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
        || (c == ',' && !prose.ends_with('('))
    {
        return None;
    }
    Some(prose.chars().count())
}

// Return the end of a right operand at the start of a prose run. Never
// protect a trailing sentence full stop, or consume a word after a digit.
pub(super) fn prefix(left: &Span, current: &Span) -> Option<usize> {
    if !left.formula || current.formula || !adjacent(left, current) {
        return None;
    }
    let c = left.text.trim_end().chars().next_back()?;
    if !(operator(c) || (c == ',' && math_italic(left))) {
        return None;
    }
    static RIGHT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*[+−-]?(?:[0-9]+(?:[.][0-9]+)?|[.][0-9]+)(?:[eE][+−-]?[0-9]+)?%?").unwrap()
    });
    let number = RIGHT.find(&current.text)?;
    let prose = &current.text[number.end()..];
    if prose.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        || (c == ',' && !prose.starts_with(')'))
    {
        return None;
    }
    Some(number.as_str().chars().count() + usize::from(c == ','))
}

// In TeX a vector between paired bars often uses an ordinary bold
// font. A word between arbitrary formulas (e.g. "x and y") is prose.
pub(super) fn enclosed(left: &Span, current: &Span, right: &Span) -> bool {
    let text = current.text.trim();
    left.formula
        && right.formula
        && !current.formula
        && adjacent(left, current)
        && adjacent(current, right)
        && left.text.trim_end().ends_with(['|', '‖', '∥'])
        && right.text.trim_start().starts_with(['|', '‖', '∥'])
        && !text.is_empty()
        && text.chars().count() <= 3
        && text.chars().all(char::is_alphabetic)
        && !matches!(text, "and" | "or" | "if" | "by" | "to" | "in" | "for")
}

// A stacked binomial in a superscript can be split as "( r" then "2) ..."
// by the PDF extractor. Require both delimiters, a common column and two
// small, vertically separated arguments before overriding the list heuristic.
pub(super) fn binomial(upper: &TextLine, lower: &TextLine) -> bool {
    let [.., open, top] = upper.body.as_slice() else {
        return false;
    };
    let [bottom, close, ..] = lower.body.as_slice() else {
        return false;
    };
    let em = open.size.max(close.size);
    let offset = bottom.baseline - top.baseline;
    open.formula
        && top.formula
        && open.text.trim_end().ends_with('(')
        && close.text.trim_start().starts_with(')')
        && open.cell == top.cell
        && top.cell == bottom.cell
        && bottom.cell == close.cell
        && bottom.text.trim().chars().all(|c| c.is_ascii_digit())
        && top.size.max(bottom.size) < 0.79 * em
        && (top.size - bottom.size).abs() <= 0.15 * em
        && (open.baseline - close.baseline).abs() < 0.15 * em
        && (0.2 * em..0.95 * em).contains(&offset)
        && (top.rect[0] - bottom.rect[0]).abs() < 0.3 * em
        && (top.rect[0] - open.rect[2]).abs() < 0.4 * em
        && (bottom.rect[2] - close.rect[0]).abs() < 0.4 * em
}
