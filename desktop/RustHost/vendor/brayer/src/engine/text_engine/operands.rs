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
    // Upright operators are typeset in the same font as the surrounding
    // sentence, e.g. "... an evaluation of det" + math italic M.
    if current
        .font
        .rsplit('+')
        .next()
        .is_some_and(|f| f.starts_with("CMR"))
        && math_italic(right)
        && c.is_alphabetic()
    {
        let prose = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let name = &text[prose.len()..];
        if matches!(
            name,
            "det"
                | "lim"
                | "sin"
                | "cos"
                | "tan"
                | "cot"
                | "log"
                | "ln"
                | "exp"
                | "max"
                | "min"
                | "gcd"
                | "sgn"
                | "mod"
                | "sup"
                | "inf"
        ) && !prose.ends_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            return Some(prose.chars().count());
        }
    }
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

// TeX may leave a thin space between an argument and a Roman closing
// delimiter ("det M( . ) and ..."). A parenthesis belonging to the prose
// must stay outside the formula, even across repeated gluing passes.
pub(super) fn spaced_close(out: &[Span], chars: &[char], current: &Span) -> Option<usize> {
    let k = chars.iter().position(|ch| !ch.is_whitespace())?;
    if k == 0 || k > 2 || !matches!(chars[k], ')' | ']') || !adjacent(out.last()?, current) {
        return None;
    }
    let close = chars[k];
    let open = if close == ')' { '(' } else { '[' };
    let mut depth = 0;
    for c in out
        .iter()
        .rev()
        .take_while(|s| s.formula)
        .flat_map(|s| s.text.chars().rev())
        .take(128)
    {
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return Some(k + 1);
            }
            depth -= 1;
        }
    }
    None
}

// A stacked binomial in a superscript can be split as "( r" then "2) ..."
// by the PDF extractor. Require both delimiters, a common column and two
// small, vertically separated arguments before overriding the list heuristic.
pub(super) fn binomial(upper: &TextLine, lower: &TextLine) -> bool {
    let [bottom, close, ..] = lower.body.as_slice() else {
        return false;
    };
    if lower.marker.is_some()
        || !close.text.trim_start().starts_with(')')
        || bottom.text.trim().is_empty()
        || !bottom.text.trim().chars().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    let Some((pos, open)) = upper
        .body
        .iter()
        .enumerate()
        .rev()
        .take(9)
        .find(|(_, s)| s.text.trim_end().ends_with('('))
    else {
        return false;
    };
    let top = &upper.body[pos + 1..];
    let (Some(first), Some(last)) = (top.first(), top.last()) else {
        return false;
    };
    let em = open.size.max(close.size);
    let offset = bottom.baseline - first.baseline;
    let center = (first.rect[0] + last.rect[2]) * 0.5;
    let lower_center = (bottom.rect[0] + bottom.rect[2]) * 0.5;
    open.formula
        && open.cell == bottom.cell
        && bottom.cell == close.cell
        && top
            .iter()
            .all(|s| s.formula && s.cell == open.cell && s.size < super::CORNER * em)
        && bottom.size < super::CORNER * em
        && (first.size - bottom.size).abs() <= 0.15 * em
        && (open.baseline - close.baseline).abs() < 0.15 * em
        && (0.2 * em..0.95 * em).contains(&offset)
        && (center - lower_center).abs() < 0.3 * em
        && (first.rect[0].min(bottom.rect[0]) - open.rect[2]).abs() < 0.4 * em
        && (last.rect[2].max(bottom.rect[2]) - close.rect[0]).abs() < 0.4 * em
}

// A TeX sum can be a separate raw block immediately before its own
// lower limit. CMEX stores the operator's origin near its top, well above
// the prose baseline. Never attach by reading order alone.
pub(super) fn attach_leading_operators(blocks: &mut Vec<(super::Rect, Vec<TextLine>)>) {
    for i in 1..blocks.len() {
        let (earlier, later) = blocks.split_at_mut(i);
        let (_, prev) = &mut earlier[i - 1];
        let (bounds, lines) = &mut later[0];
        let (Some(top), Some(next)) = (prev.last(), lines.first_mut()) else {
            continue;
        };
        let [sign] = top.body.as_slice() else {
            continue;
        };
        let Some(first) = next.body.first() else {
            continue;
        };
        let em = sign.size;
        if top.marker.is_none()
            && next.marker.is_none()
            && sign.formula
            && first.formula
            && sign.cell == first.cell
            && sign
                .font
                .rsplit('+')
                .next()
                .is_some_and(|name| name.starts_with("CMEX"))
            && matches!(sign.text.trim(), "P" | "Q" | "∑" | "∏")
            && first.size < super::CORNER * em
            && (first.rect[0] - sign.rect[2]).abs() < 0.25 * em
            && (0.7 * em..1.3 * em).contains(&(first.baseline - sign.baseline))
            && (0.4 * em..1.1 * em).contains(&(next.baseline - sign.baseline))
            && next
                .body
                .iter()
                .any(|s| !s.formula && s.text.chars().any(char::is_alphabetic))
        {
            let mut op = prev.pop().unwrap();
            next.rect = super::non_empty_rect_union(next.rect, op.rect);
            *bounds = super::non_empty_rect_union(*bounds, op.rect);
            next.body.insert(0, op.body.pop().unwrap());
        }
    }
    blocks.retain(|(_, lines)| !lines.is_empty());
}
