//! Source text may legitimately contain the marker syntax used on the wire.

use super::*;

#[test]
fn explicit_single_han_labels_keep_the_variable_guard() {
    for minimum in [0, 1] {
        for text in ["年", " 月 ", "日", "癌"] {
            assert!(desktop_prose(text, minimum), "{text}");
            assert!(!desktop_prose(text, 2), "{text}");
        }
        for token in ["", " ", "x", "A", "λ", "∑", "17", "{v0}", "年{v0}", "x{v0}"] {
            assert!(!desktop_prose(token, minimum), "{token}");
        }
    }
    assert!(desktop_prose("年度", 2));
    assert!(!desktop_prose("年度", 5));
}

fn paragraph(runs: &[&str]) -> TextParagraph {
    let mut x = 10.;
    let mut body = vec![];
    for &text in runs {
        let left = x;
        let mut chars = Vec::new();
        let mut at = Vec::new();
        for ch in text.chars() {
            at.push((round_tenth_i32(x), 210, ch));
            chars.push([x, 10., x + 6., 24.]);
            x += 6.;
        }
        body.push(Span {
            rect: [left, 10., x, 24.],
            text: text.to_owned(),
            font: "Helvetica".into(),
            size: 12.,
            color: 0,
            bold: false,
            keep: false,
            baseline: 21.,
            cell: -1,
            formula: false,
            ink: chars.clone(),
            chars,
            at,
        });
    }
    let rect = [10., 10., x, 24.];
    let line = TextLine {
        rect,
        marker: None,
        body,
        baseline: 21.,
        wrapped: false,
    };
    TextParagraph::new(vec![line], rect, false)
}

#[test]
fn cacheable_prompt_restores_only_this_paragraphs_literal_and_reference() {
    for (literal, citation) in [("{v0}", "[17]"), ("{v1}", "[3]"), ("{v999}", "[18, 19]")] {
        let source = format!("The signal {literal} was tested {citation}.");
        let mut p = paragraph(&[&source]);
        p.ensure_read();
        assert_eq!(p.text(), "The signal {v0} was tested {v1}.");
        // A cache may return the exact same translated prompt for each case.
        p.translation = Some("Das Signal {v0} wurde getestet {v1}.".into());
        assert_eq!(
            p.display_text(),
            format!("Das Signal {literal} wurde getestet {citation}.")
        );
        assert_eq!(p.restored().1, 0);
    }
}

#[test]
fn adjacent_literal_tags_and_generated_style_are_independent() {
    let mut p = paragraph(&["The level <s1>", "parameter", "</s1> is positive."]);
    p.lines[0].body[1].bold = true;
    p.ensure_read();
    assert_eq!(p.text(), "The level {v0}parameter{v1} is positive.");
    assert_eq!(
        p.styled(),
        "The level {v0}<s1>parameter</s1>{v1} is positive."
    );
    p.translation = Some("Der Stand {v0}<s1>Parameter</s1>{v1} ist positiv.".into());
    let marked = p.display_text();
    let plain: String = marked.chars().filter(|&c| !typeset::marked(c)).collect();
    assert_eq!(plain, "Der Stand <s1>Parameter</s1> ist positiv.");
    assert_eq!(marked.chars().filter(|&c| typeset::marked(c)).count(), 2);
    // Plain provider, and malformed generated markup falling back to plain.
    for reply in ["{v0}Parameter{v1}", "{v0}<s999>Parameter{v1}"] {
        p.translation = Some(reply.into());
        assert_eq!(p.display_text(), "<s1>Parameter</s1>");
    }
}

#[test]
fn font_and_underline_boundaries_cannot_split_literal_identifiers() {
    let mut p = paragraph(&["See also {", "v", "0} and www.", "example.com."]);
    p.lines[0].body[1].bold = true;
    p.underlined.insert(p.lines[0].body[2].at[0]);
    p.ensure_read();
    assert_eq!(p.text(), "See also {v0} and {v1}.");
    p.translation = Some("Siehe auch {v1} und {v0}.".into());
    assert_eq!(p.display_text(), "Siehe auch www.example.com und {v0}.");
}

#[test]
fn literal_markers_in_code_and_math_are_not_recursively_substituted() {
    let mut p = paragraph(&["Read ", "<s1>{v1}</s1>", " with ", "x", "."]);
    p.lines[0].body[1].keep = true;
    p.lines[0].body[3].formula = true;
    p.ensure_read();
    assert_eq!(p.text(), "Read {v0} with {v1}.");
    p.translation = Some("Lies {v0} mit {v1}.".into());
    assert_eq!(
        p.display_text(),
        format!("Lies <s1>{{v1}}</s1> mit {}.", sentinel(1))
    );
}

#[test]
fn flexible_and_unpaired_literal_markers_survive_without_tag_validation() {
    let source = r#"Examples { v 0 } {{2}} < s 1 > <style id="2"> </style> </s3>."#;
    let mut p = paragraph(&[source]);
    p.ensure_read();
    assert_eq!(p.text(), "Examples {v0} {v1} {v2} {v3} {v4} {v5}.");
    p.translation = Some(p.text().to_owned());
    assert_eq!(p.display_text(), source);
}

#[test]
fn repeated_unknown_or_aliased_tokens_are_rejected_without_amplification() {
    let url = format!("https://example.com/{}", "x".repeat(2048));
    let mut p = paragraph(&[&format!("See also {url}.")]);
    p.ensure_read();
    assert_eq!(p.text(), "See also {v0}.");
    let repeated = "{v0}".repeat(4096);
    p.translation = Some(repeated.clone());
    let (output, errors) = p.restored();
    assert_eq!(errors, 4095);
    assert_eq!(lost_placeholders(Some(&repeated), 1), errors);
    assert_eq!(output.matches(&url).count(), 1);
    assert!(output.len() <= repeated.len() + url.len());
    for malformed in [
        "{v00}",
        "{v1}",
        "{v0}{v99}",
        "{v999999999999999999999999999}",
    ] {
        assert!(lost_placeholders(Some(malformed), 1) > 0);
        assert!(p.restore_tokens(malformed).1 > 0);
    }
}

#[test]
fn over_limit_formula_stays_in_the_source_and_text_only_runs_still_fit() {
    let limit = (typeset::SENTINEL_END - typeset::SENTINEL_START) as usize;
    let mut last = paragraph(&["The signal ", "x"]);
    last.lines[0].body[1].formula = true;
    last.ensure_read();
    let formula = last.placeholders.pop().unwrap();
    assert!(matches!(formula, Placeholder::Region(_)));
    last.placeholders = vec![Placeholder::Text(String::new()); limit - 1];
    last.placeholders.push(formula);
    let mut overflow = last.clone();
    overflow
        .placeholders
        .insert(0, Placeholder::Text("{v0}".into()));
    let mut text = paragraph(&["The signal remains stable."]);
    text.ensure_read();
    text.placeholders = vec![Placeholder::Text(String::new()); limit + 1];
    let (fitting, left) = layout_indices(&[last, overflow, text], &[0, 1, 2]);
    assert_eq!(fitting, [0, 2]);
    assert_eq!(left, [1]);
}

#[test]
fn extra_colours_fall_back_to_the_body_style_without_losing_text() {
    let mut runs = vec!["X"; typeset::MARKS as usize + 12];
    runs[0] = "The sample sentence carries the dominant body style: ";
    let mut p = paragraph(&runs);
    for (i, span) in p.lines[0].body.iter_mut().enumerate().skip(1) {
        span.color = 0xff0000 + i as i32;
    }
    p.ensure_read();
    assert_eq!(p.styles().len(), typeset::MARKS as usize - 1);
    assert!(p.styled().contains("<s255>"));
    assert!(!p.styled().contains("<s256>"));
    p.translation = Some(p.styled().to_owned());
    let plain: String = p
        .display_text()
        .chars()
        .filter(|&ch| !typeset::marked(ch))
        .collect();
    assert_eq!(plain, runs.concat());
}
