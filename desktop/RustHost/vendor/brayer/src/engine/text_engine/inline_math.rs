//! Locate inline expressions set in ordinary prose fonts. As in BabelDOC
//! 0.6.2's formular_helper, a Unicode math symbol or Greek variable is a
//! strong cue. Extend over the operands and decimals too: protecting just
//! the comparison sign would let a provider change the inequality's value.
//!
//! Byte offsets refer to the original runs; glyphs, coordinates and font
//! choices stay with Span and are copied by the usual Region path.
use super::{Span, identifier_re, is_math_symbol};
use std::ops::Range;

fn candidate(s: &str) -> bool {
    s.bytes().any(|b| {
        !b.is_ascii()
            || matches!(
                b,
                b'+' | b'=' | b'<' | b'>' | b'^' | b'~' | b'|' | b'*' | b'/' | b'-' | b'_' | b'('
            )
    })
}

/// A style change can split a decimal or variable across two spans. Never
/// infer a relationship across table cells, a column break or a font run
/// that the PDF extractor already knows to be math or code.
pub(super) fn in_line(spans: &[Span]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut offset = 0;
    let mut joined = String::new();
    for run in spans.chunk_by(|a, b| {
        !a.formula
            && !a.keep
            && !b.formula
            && !b.keep
            && a.cell == b.cell
            && (b.rect[0] - a.rect[2]).abs() <= 0.55 * a.size.max(b.size)
    }) {
        if !run[0].formula && !run[0].keep && run.iter().any(|s| candidate(&s.text)) {
            let line = if run.len() == 1 {
                &run[0].text
            } else {
                joined.clear();
                for s in run {
                    joined.push_str(&s.text);
                }
                &joined
            };
            find(line, offset, &mut ranges);
        }
        offset += run.iter().map(|s| s.text.len()).sum::<usize>();
    }
    ranges
}

fn greek(c: char) -> bool {
    matches!(c, '\u{0370}'..='\u{03ff}' | '\u{1f00}'..='\u{1fff}') && c.is_alphabetic()
}

fn script(c: char) -> bool {
    matches!(c, '¹' | '²' | '³' | '′' | '″' | '\u{2070}'..='\u{209c}' | '\u{20d0}'..='\u{20f0}')
}

// Short products in a plain font may have no explicit multiplication
// sign (F = ma, y = mx + b). They are weak candidates, never evidence
// on their own. In particular "as a result" cannot start a formula.
fn compact_operand(word: &str) -> bool {
    word.is_ascii()
        && (word.len() <= 3 && word.bytes().skip(1).any(|b| b.is_ascii_uppercase())
            || word.len() == 2
                && !matches!(
                    word,
                    "if" | "is"
                        | "as"
                        | "an"
                        | "in"
                        | "on"
                        | "of"
                        | "at"
                        | "to"
                        | "by"
                        | "or"
                        | "it"
                        | "be"
                        | "we"
                        | "do"
                        | "no"
                        | "so"
                        | "et"
                        | "le"
                        | "de"
                        | "la"
                        | "en"
                        | "un"
                ))
}

fn find(text: &str, offset: usize, ranges: &mut Vec<Range<usize>>) {
    // A Greek sentence contains one-letter articles. Keep them translatable
    // unless an operator or an exponent supplies independent math evidence.
    let mut consecutive = 0;
    let greek_prose = text.chars().any(|ch| {
        consecutive = if greek(ch) { consecutive + 1 } else { 0 };
        consecutive >= 3
    });
    // The later identifier pass keeps URLs and e-mail addresses as a whole.
    // Do not split them at '=', '~' or '+', or take digits out of a citation.
    let mut start = 0;
    for m in identifier_re().find_iter(text) {
        scan(&text[start..m.start()], offset + start, greek_prose, ranges);
        start = m.end();
    }
    scan(&text[start..], offset + start, greek_prose, ranges);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Atom,
    Function,
    Open,
    Close,
    Operation,
    Connector,
}

// A compact reference such as NIST SP 800-63B or an ISO date can
// contain short operands on both sides of a hyphen. Keep it in the
// surrounding prose. An operator, decimal or variable elsewhere in the
// expression still supplies independent evidence for a formula.
fn reference_number(s: &str) -> bool {
    let body = s.trim_end_matches(|c: char| c.is_ascii_uppercase());
    let mut fields = 0;
    for field in body.split('-') {
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        fields += 1;
    }
    fields >= 3 || (fields == 2 && body.len() < s.len())
}

fn scan(text: &str, offset: usize, greek_prose: bool, ranges: &mut Vec<Range<usize>>) {
    use Kind::*;
    if !candidate(text) {
        return;
    }
    let mut run: Range<usize> = 0..0;
    let mut strong = false;
    let mut prev = Word;
    let mut depth = 0_usize;
    let mut input = text.char_indices().peekable();
    while let Some((start, ch)) = input.next() {
        if ch.is_whitespace() {
            continue;
        }
        let mut cue = false;
        let kind = if script(ch)
            || matches!(
                ch,
                'ℂ' | 'ℍ'
                    | 'ℕ'
                    | 'ℙ'
                    | 'ℚ'
                    | 'ℝ'
                    | 'ℤ'
                    | 'ℓ'
                    | 'ℏ'
                    | 'ℇ'
                    | 'ℯ'
                    | 'ℎ'
                    | '\u{1d400}'..='\u{1d7ff}'
            ) {
            cue = true;
            Atom
        } else if ch.is_ascii_alphabetic() || greek(ch) || ch == 'µ' {
            let mut len = 1;
            let mut variable = greek(ch) || ch == 'µ';
            while let Some(&(_, c)) = input.peek() {
                if !(c.is_ascii_alphabetic() || greek(c)) || script(c) {
                    break;
                }
                len += 1;
                variable |= greek(c);
                input.next();
            }
            let end = input.peek().map_or(text.len(), |p| p.0);
            let word = &text[start..end];
            if matches!(
                word,
                "sin"
                    | "cos"
                    | "tan"
                    | "cot"
                    | "exp"
                    | "ln"
                    | "log"
                    | "lim"
                    | "min"
                    | "max"
                    | "argmin"
                    | "argmax"
                    | "sup"
                    | "inf"
                    | "sqrt"
                    | "det"
                    | "Pr"
            ) {
                Function
            } else if len == 1
                || compact_operand(word)
                || (len <= 3 && (variable || input.peek().is_some_and(|p| script(p.1))))
            {
                cue = variable
                    && !greek_prose
                    && (len == 1 || word.chars().any(|c| c.is_ascii_alphabetic()));
                Atom
            } else {
                Word
            }
        } else if ch.is_ascii_digit() || matches!(ch, '０'..='９') {
            while input
                .next_if(|&(_, c)| c.is_ascii_digit() || matches!(c, '０'..='９'))
                .is_some()
            {}
            if input.peek().is_some_and(|&(_, c)| matches!(c, '.' | ','))
                && input
                    .clone()
                    .nth(1)
                    .is_some_and(|(_, c)| c.is_ascii_digit())
            {
                input.next();
                while input.next_if(|&(_, c)| c.is_ascii_digit()).is_some() {}
            }
            input.next_if(|&(_, c)| matches!(c, '%' | '‰' | '％'));
            Atom
        } else if is_math_symbol(ch) || ch == '^' {
            cue = true;
            Operation
        } else {
            match ch {
                '(' | '[' | '{' => Open,
                ')' | ']' | '}' if depth != 0 => Close,
                '_' if prev == Operation => Operation,
                '-' if matches!(prev, Operation | Connector | Open) => Operation,
                '-' if prev == Word && input.peek().is_some_and(|p| p.1.is_ascii_digit()) => {
                    cue = true;
                    Operation
                }
                '-' | '/' | '*' | '_' | '·' if matches!(prev, Atom | Close) => Connector,
                ',' if depth != 0 => Operation,
                _ => Word,
            }
        };
        let end = input.peek().map_or(text.len(), |p| p.0);
        let separate = start > run.end
            && matches!(prev, Atom | Close)
            && matches!(kind, Atom | Function | Open);
        if separate || kind == Word {
            if strong && !reference_number(&text[run.clone()]) {
                ranges.push(offset + run.start..offset + run.end);
            }
            prev = Word;
            depth = 0;
            strong = false;
            if kind == Word {
                continue;
            }
        }
        if prev == Word {
            run.start = start;
        }
        if kind == Open {
            // A function call in prose can have no other operators.
            cue |= matches!(prev, Atom | Function) && start == run.end && ch == '(';
            depth += 1;
        } else if kind == Close {
            depth = depth.saturating_sub(1);
        }
        // A dash or slash is a weak cue. It needs short operands on
        // both sides. Ordinary hyphenated words never start a run.
        strong |= cue || (prev == Connector && matches!(kind, Atom | Function | Open));
        if kind != Connector {
            run.end = end;
        }
        prev = kind;
    }
    if strong && !reference_number(&text[run.clone()]) {
        ranges.push(offset + run.start..offset + run.end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regions(s: &str) -> Vec<&str> {
        let mut result = Vec::new();
        find(s, 0, &mut result);
        result.into_iter().map(|r| &s[r]).collect()
    }

    #[test]
    fn normal_fonts_protect_operators_greek_and_adjacent_operands() {
        for fragment in [
            "y = mx + b",
            "x ≥ -0.2",
            "x=-b",
            "10^-3",
            "y=800-63B",
            "p = 5-3-1",
            "n-1",
            "∫_0^1",
            "n=1e-5",
            "F = ma",
            "PV=nRT",
            "α = β + γ",
            "μ ± σ",
            "θ ≤ 0.05",
            "x² + y² = z²",
            "−1.5 × 10³",
            "p ≥ 0.9",
            "x^2+y^2=z^2",
            "a<b",
            "x/y",
            "a - b",
            "x + y - z",
            "f(x)",
            "H₂O",
            "E = mc²",
            "ℝⁿ ⊆ ℂⁿ",
            "x₁ + x₂",
            "Δt = 5",
            "0.5 ≤ p ≤ 1",
            "π",
            "∑_{i=1}^n",
            "(x,y) ∈ ℝ²",
        ] {
            let s = format!("The signal {fragment} was measured.");
            assert_eq!(regions(&s), [fragment], "{s}");
        }
        assert_eq!(regions("条件为θ≤0.05且p>0。"), ["θ≤0.05", "p>0"]);
        assert_eq!(
            regions("We set β and test μ ± σ, then α."),
            ["β", "μ ± σ", "α"]
        );
    }

    #[test]
    fn prose_and_identifiers_do_not_become_math() {
        for s in [
            "The H-index is low and the p-value is a useful indicator.",
            "The value {v0} and literal <s1>argument</s1> remain.",
            "Η τιμή του α και το β είναι γνωστά.",
            "Τα αποτελέσματα δείχνουν βελτίωση.",
            "A high-resolution self-reported result by O'Connor [12–15].",
            "See also https://example.org/~ann/?x=1+y and x+y@example.org.",
            "Use the definition in (3.14) or [1, 2].",
            "A p-value and/or a t-test.",
            "NIST SP 800-63B",
            "Report 02-15A on 2026-12-25.",
            "ISBN 978-3-16-148410-0",
            "L'état de l’art à l’échelle d'un produit.",
            "第１章 使用方法。",
            "التحقق من الفرضية",
        ] {
            assert_eq!(regions(s), Vec::<&str>::new(), "{s}");
        }
    }
}
