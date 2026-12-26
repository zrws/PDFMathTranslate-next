//! [INPUT]: depends on `super::*` templates and `crate::engine::glossary`
//! [OUTPUT]: provides `batch_prompt_parts` (prefix-cacheable system/user split), `glossary_prompt`, `reusable_reply`, `reusable_reply_for`, `translate_batch`, JSON reply parsing, and flaw validation
//! [POS]: prompt construction and reply validation layer inside `engine/own_engine/`
//! [PROTOCOL]: Update this header on change, then check ../../../README.md

use super::*;

// ============================================================================
// Single & Batched Translation Prompts, Validation & Parsing
// ============================================================================

pub(super) fn clean_reply(reply: &str) -> Option<String> {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Render matching entries once. Earlier user glossaries take priority
/// over later files and over extracted terms, even when case differs.
pub fn glossary_prompt<'a>(
    glossaries: impl IntoIterator<Item = &'a Glossary>,
    text: &str,
) -> String {
    let mut glossaries = glossaries.into_iter().peekable();
    if glossaries.peek().is_none() {
        return String::new();
    }
    let bare = style_tag_re().replace_all(text, "");
    let mut sources = HashSet::new();
    let mut entries = BTreeSet::new();
    for glossary in glossaries {
        for (source, target) in glossary.get_active_entries_for_text(&bare) {
            if sources.insert(Glossary::normalize_source(&source)) {
                entries.insert((source, target));
            }
        }
    }
    if entries.is_empty() {
        return String::new();
    }
    let mut block = String::from(
        "## Glossary\n- Always use the exact target term, including inside style tags.\n\
         - If the glossary does not include a term, translate it naturally.\n\n\
         | Source Term | Target Term |\n|-------------|-------------|\n",
    );
    let cell = |s: &str| s.replace(['\r', '\n'], " ").replace('|', "\\|");
    for (source, target) in entries {
        block.push_str(&format!("| {} | {} |\n", cell(&source), cell(&target)));
    }
    block
}

fn markers_preserved(source: &str, translation: &str, pattern: &Regex) -> bool {
    let mut expected: Vec<_> = pattern.find_iter(source).map(|m| m.as_str()).collect();
    let mut found: Vec<_> = pattern.find_iter(translation).map(|m| m.as_str()).collect();
    expected.sort_unstable();
    found.sort_unstable();
    expected == found
}

/// BabelDOC accepts whitespace around placeholder components. Canonicalize
/// these replies before matching and restoring inline formula/style markers.
fn canonical_markers<'a>(source: &str, raw: &'a str) -> std::borrow::Cow<'a, str> {
    use std::borrow::Cow;
    static FLEXIBLE: OnceLock<Regex> = OnceLock::new();
    let formulas = source.contains("{v") || source.contains("{{");
    let styles = source.contains("<s");
    if !formulas && !styles {
        return Cow::Borrowed(raw);
    }

    // Always inspect spaced variants, even when the canonical markers
    // already match. A response may repeat one in both spellings.
    let pattern = FLEXIBLE.get_or_init(|| {
        Regex::new(concat!(
            r"\{\s*v\s*[0-9]+\s*\}|\{\s*\{\s*[0-9]+\s*\}\s*\}|",
            r"<\s*/?\s*s\s*[0-9]+\s*>",
        ))
        .expect("valid flexible placeholder pattern")
    });
    let mut out = String::new();
    let mut last = 0;
    for matched in pattern.find_iter(raw) {
        let marker = matched.as_str();
        if (marker.starts_with('<') && !styles)
            || (marker.starts_with('{') && !formulas)
            || !marker.contains(char::is_whitespace)
        {
            continue;
        }
        if last == 0 {
            out.reserve(raw.len());
        }
        out.push_str(&raw[last..matched.start()]);
        out.extend(marker.chars().filter(|ch| !ch.is_whitespace()));
        last = matched.end();
    }
    if last == 0 {
        return Cow::Borrowed(raw);
    }
    out.push_str(&raw[last..]);
    Cow::Owned(out)
}

fn styles_preserved(source: &str, translation: &str) -> bool {
    if !markers_preserved(source, translation, style_tag_re()) {
        return false;
    }
    let mut open = None;
    for capture in style_tag_re().captures_iter(translation) {
        let id = capture.get(2).expect("style number").as_str();
        if capture[1].is_empty() {
            if open.replace(id).is_some() {
                return false;
            }
        } else if open.take() != Some(id) {
            return false;
        }
    }
    open.is_none()
}

fn wrong_translation(source: &str, translation: &str) -> bool {
    translation.trim().is_empty()
        || (translation.contains('\u{fffd}') && !source.contains('\u{fffd}'))
        || !markers_preserved(source, translation, placeholder_re())
        || !styles_preserved(source, translation)
        || too_long(source, translation)
}

fn languages(target: &str) -> (&str, &str) {
    let source = crate::engine::desktop::options().map_or("auto", |job| job.lang_in.as_str());
    (source, target)
}

pub(super) fn translate_single<'a>(
    translator: &dyn TranslatorBackend,
    text: &str,
    ignore_cache: bool,
    note: &str,
    passage: &str,
    glossaries: impl IntoIterator<Item = &'a Glossary>,
    brief: &str,
) -> (Option<String>, bool) {
    let llm = translator.supports_prompt();
    let lang = translator_lang(translator);
    let mut prefix = String::new();
    let mut glossaries = glossaries.into_iter().peekable();
    let has_glossaries = glossaries.peek().is_some();
    if llm {
        if !brief.is_empty() {
            prefix.push_str(brief);
            prefix.push('\n');
        }
        if !note.is_empty() {
            prefix.push_str(&NOTE_PREFIX.replace("{note}", note));
        }
        if !passage.is_empty() {
            prefix.push_str(&PART_PREFIX.replace("{passage}", passage));
        }
        if style_tag_re().is_match(text) {
            prefix.push_str(STYLE_RULES);
        }
        if placeholder_re().is_match(text) {
            prefix.push_str("Keep each formula placeholder such as {v0} exactly once.\n");
        }
        prefix.push_str(&glossary_prompt(glossaries, text));
    }
    for retry in [false, true] {
        let result = if llm && (retry || !prefix.is_empty() || has_glossaries) {
            let instruction = RETRY_PROMPT.replace("{lang}", lang).replace("{text}", text);
            let prompt = format!("{prefix}{instruction}");
            translator.llm_translate(&prompt, ignore_cache || retry, false)
        } else {
            translator.translate(text, ignore_cache)
        };
        let raw = match result {
            Ok(raw) => raw,
            // A provider error may arrive after billing. Only retry a
            // response proven malformed, never a timed-out request.
            Err(_) => return (None, false),
        };
        let raw = canonical_markers(text, &raw);
        if let Some(value) = clean_reply(&raw)
            && !wrong_translation(text, &value)
            && quality::classify(text, &value, languages(lang)).flaw(false).is_none()
        {
            return (Some(keep_number(text, &value)), true);
        }
        if !llm {
            break;
        }
    }
    (None, true)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AskStatus {
    Replied,
    Invalid,
    Failed,
}

/// Translates `texts` in a single LLM JSON-array batch request, returning `None` for any item
/// whose reply fails validation (so callers can retry it individually).
#[allow(clippy::too_many_arguments)]
pub fn translate_batch(
    translator: &dyn TranslatorBackend,
    texts: &[String],
    context: &str,
    glossaries: &[Glossary],
    brief: &str,
    ignore_cache: bool,
    note: &str,
    continues: &[bool],
    shorter: &[Option<(String, usize)>],
) -> Vec<Option<String>> {
    translate_batch_with_status(
        translator,
        texts,
        context,
        glossaries,
        brief,
        ignore_cache,
        note,
        continues,
        shorter,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn translate_batch_with_status<'a>(
    translator: &dyn TranslatorBackend,
    texts: &[String],
    context: &str,
    glossaries: impl IntoIterator<Item = &'a Glossary>,
    brief: &str,
    ignore_cache: bool,
    note: &str,
    continues: &[bool],
    shorter: &[Option<(String, usize)>],
) -> (Vec<Option<String>>, AskStatus) {
    if texts.is_empty() {
        return (Vec::new(), AskStatus::Failed);
    }
    let lang = translator_lang(translator);
    let (system_prompt, user_prompt) = batch_prompt_parts(
        lang, texts, context, glossaries, brief, note, continues, shorter,
    );
    let found = match translator.llm_translate_messages(
        Some(&system_prompt),
        &user_prompt,
        ignore_cache,
        true,
    ) {
        Ok(reply) => match batch_reply(&reply) {
            Ok(map) => {
                let expected_ok =
                    map.len() == texts.len() && (0..texts.len()).all(|i| map.contains_key(&i));
                if !expected_ok {
                    let mut ids: Vec<usize> = map.keys().copied().collect();
                    ids.sort_unstable();
                    eprintln!(
                        "WARNING a batch of {} paragraphs failed (ValueError: ids {:?} for {} paragraphs); asking each alone",
                        texts.len(),
                        ids,
                        texts.len()
                    );
                    return (vec![None; texts.len()], AskStatus::Invalid);
                }
                map
            }
            Err(err) => {
                eprintln!(
                    "WARNING a batch of {} paragraphs failed ({err}); asking each alone",
                    texts.len()
                );
                return (vec![None; texts.len()], AskStatus::Invalid);
            }
        },
        Err(err) => {
            // Invalid JSON mode / context size can be fixed by splitting.
            // Connection failures, authorization errors, timeouts and
            // cancellation must not fan out into N more paid requests.
            let status = if matches!(
                err.error_type.as_str(),
                "APIResponseError" | "BadRequestError"
            ) {
                AskStatus::Invalid
            } else {
                AskStatus::Failed
            };
            return (vec![None; texts.len()], status);
        }
    };

    let mut translated = Vec::with_capacity(texts.len());
    for (index, text) in texts.iter().enumerate() {
        let output = &found[&index];
        if let Some(flaw) = batch_flaw_for(text, output, languages(lang), false) {
            let part = continues.get(index).copied().unwrap_or(false)
                || continues.get(index + 1).copied().unwrap_or(false);
            eprintln!(
                "INFO a batched {} is asked alone: {flaw}",
                if part {
                    "part of a paragraph"
                } else {
                    "paragraph"
                }
            );
            translated.push(None);
        } else {
            let out_str = output.as_str().unwrap_or("").trim();
            translated.push(Some(keep_number(text, &canonical_markers(text, out_str))));
        }
    }
    (translated, AskStatus::Replied)
}

/// Splits a batch translation request into a document-wide prefix-stable `system` prompt
/// (static rules + optional document brief — identical across every batch so provider KV
/// prefix caches hit) and a per-batch `user` prompt (note, local context, active glossary,
/// and JSON paragraph payload).
#[allow(clippy::too_many_arguments)]
pub(super) fn batch_prompt_parts<'a>(
    lang: &str,
    texts: &[String],
    context: &str,
    glossaries: impl IntoIterator<Item = &'a Glossary>,
    brief: &str,
    note: &str,
    continues: &[bool],
    shorter: &[Option<(String, usize)>],
) -> (String, String) {
    let mut sys_parts: Vec<String> = Vec::with_capacity(5);
    sys_parts.push(BATCH_RULES.replace("LANG", lang));
    // Always keep the concise rule blocks in the fixed system prefix so toggling them
    // per batch never busts the LLM provider's prefix KV cache.
    sys_parts.push(PARTS_RULES.to_string());
    sys_parts.push(STYLE_RULES.to_string());
    sys_parts.push(SHORTER_RULES.to_string());
    if !brief.is_empty() {
        sys_parts.push(brief.to_string());
    }

    let mut user_parts: Vec<String> = Vec::new();
    if !note.is_empty() {
        user_parts.push(format!("{}\n", NOTE_PREFIX.replace("{note}", note).trim()));
    }
    if !context.is_empty() {
        user_parts.push(format!(
            "## Context (to understand the paragraphs by; do not translate it)\n{context}\n"
        ));
    }
    let mut glossaries = glossaries.into_iter().peekable();
    if glossaries.peek().is_some() {
        let block = glossary_prompt(glossaries, &texts.join("\n\n"));
        if !block.is_empty() {
            user_parts.push(block);
        }
    }

    let items: Vec<Value> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let mut item = Map::new();
            item.insert("id".to_string(), json!(index));
            item.insert("input".to_string(), Value::String(text.clone()));
            if continues.get(index).copied().unwrap_or(false) {
                item.insert("continues".to_string(), Value::Bool(true));
            }
            if let Some(Some((prev, most))) = shorter.get(index) {
                item.insert("previous".to_string(), Value::String(prev.clone()));
                item.insert("most".to_string(), json!(*most));
            }
            Value::Object(item)
        })
        .collect();

    let payload = serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string());
    user_parts.push(format!("## Here is the input:\n\n{payload}"));
    (sys_parts.join("\n"), user_parts.join("\n"))
}

#[allow(dead_code, clippy::too_many_arguments)]
pub(super) fn batch_prompt(
    lang: &str,
    texts: &[String],
    context: &str,
    glossaries: &[Glossary],
    brief: &str,
    note: &str,
    continues: &[bool],
    shorter: &[Option<(String, usize)>],
) -> String {
    let (sys, user) = batch_prompt_parts(
        lang, texts, context, glossaries, brief, note, continues, shorter,
    );
    format!("{sys}\n{user}")
}

pub(super) fn batch_reply(reply: &str) -> Result<HashMap<usize, Value>, String> {
    let mut data: Value =
        serde_json::from_str(unfence(reply)).map_err(|e| format!("JSONDecodeError: {e}"))?;

    if let Value::Object(map) = data {
        if map.values().filter(|v| v.is_array()).count() == 1 {
            data = map
                .into_values()
                .find(Value::is_array)
                .expect("one translation list");
        } else if map.contains_key("id") {
            data = Value::Array(vec![Value::Object(map)]);
        } else {
            let mut keyed = HashMap::new();
            for (k, v) in map {
                if let Some(id) = parse_nonneg_digits(&k) {
                    let out = match v {
                        Value::Object(mut inner) => inner.remove("output").unwrap_or(Value::Null),
                        other => other,
                    };
                    if keyed.insert(id, out).is_some() {
                        return Err("duplicate translation id".into());
                    }
                }
            }
            return Ok(keyed);
        }
    }

    let mut found = HashMap::new();
    if let Value::Array(items) = data {
        for item in items {
            if let Value::Object(mut obj) = item
                && let Some(id) = obj.get("id").and_then(value_to_id)
            {
                let out = obj.remove("output").unwrap_or(Value::Null);
                if found.insert(id, out).is_some() {
                    return Err("duplicate translation id".into());
                }
            } else {
                return Err("missing translation id".into());
            }
        }
    }
    Ok(found)
}

/// Persistent cache validation must match the parser used by the
/// dispatcher. A successful HTTP status can carry duplicate IDs, missing
/// formula placeholders, or a JSON error object instead of a translation.
pub fn reusable_reply(user: &str, reply: &str, structured: bool, terms: bool) -> bool {
    let target = crate::engine::desktop::options().map_or("zh-CN", |job| job.lang_out.as_str());
    reusable_reply_for(user, reply, structured, terms, languages(target), false)
}

/// The text API does not install a PDF worker's process-wide job options.
/// Validate using the same source/target pair as the provider's cache key.
pub fn reusable_reply_for(
    user: &str,
    reply: &str,
    structured: bool,
    terms: bool,
    pair: (&str, &str),
    raw_text: bool,
) -> bool {
    if !structured {
        if reply.trim().is_empty() || (reply.contains('\u{fffd}') && !user.contains('\u{fffd}')) {
            return false;
        }
        let source = if raw_text {
            Some(user)
        } else {
            user.split_once("Output the translation only.\n\n")
                .or_else(|| {
                    user.split_once("proper nouns unchanged when translation is unnecessary.\n\n")
                })
                .map(|(_, text)| text)
        };
        return source.is_none_or(|text| {
            let canonical = canonical_markers(text, reply);
            !wrong_translation(text, &canonical)
                && quality::classify(text, &canonical, pair).flaw(true).is_none()
        });
    }
    if terms {
        return matches!(term_reply(reply, |_, _| {}), Ok(0));
    }
    let Some((_, payload)) = user.rsplit_once("## Here is the input:\n\n") else {
        let raw = unfence(reply);
        return raw.starts_with(['[', '{'])
            && serde_json::from_str::<serde::de::IgnoredAny>(raw).is_ok();
    };
    let Ok(inputs) = serde_json::from_str::<Vec<Value>>(payload) else {
        return false;
    };
    let Ok(outputs) = batch_reply(reply) else {
        return false;
    };
    inputs.len() == outputs.len()
        && inputs.iter().enumerate().all(|(index, input)| {
            input
                .get("input")
                .and_then(Value::as_str)
                .is_some_and(|text| {
                    outputs
                        .get(&index)
                        .is_some_and(|value| batch_flaw_for(text, value, pair, true).is_none())
                })
        })
}

pub(super) fn parse_nonneg_digits(s: &str) -> Option<usize> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<usize>().ok()
}

pub(super) fn value_to_id(v: &Value) -> Option<usize> {
    match v {
        Value::Number(n) => n.as_u64().and_then(|u| usize::try_from(u).ok()),
        Value::String(s) => parse_nonneg_digits(s),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn batch_flaw(text: &str, output: &Value) -> Option<String> {
    batch_flaw_for(text, output, ("auto", "zh-CN"), false)
}

fn batch_flaw_for(text: &str, output: &Value, pair: (&str, &str), for_cache: bool) -> Option<String> {
    let Some(raw) = output.as_str() else {
        return Some("no translation".to_string());
    };
    let canonical = canonical_markers(text, raw);
    let out = canonical.trim();
    if out.is_empty() {
        return Some("no translation".to_string());
    }
    if out.contains('\u{fffd}') && !text.contains('\u{fffd}') {
        return Some("a character cut in two".to_string());
    }
    if !markers_preserved(text, out, placeholder_re()) {
        return Some("placeholders lost or added".to_string());
    }
    if !styles_preserved(text, out) {
        return Some("style tags lost or added".to_string());
    }
    if let Some(flaw) = quality::classify(text, out, pair).flaw(for_cache) {
        return Some(flaw.to_string());
    }
    let source = tokens(text);
    let tok = tokens(out);
    if (source > RATIO_FROM_TOKENS && !(0.3 < tok / source && tok / source < 3.0))
        || too_long(text, out)
    {
        return Some(format!("{tok:.0} tokens for {source:.0}"));
    }
    None
}

pub(super) fn tokens(text: &str) -> f64 {
    let cjk = pdf_ops::count_cjk(text);
    let total = text.chars().count();
    (cjk as f64) + ((total.saturating_sub(cjk)) as f64) / 4.0
}

pub(super) fn too_long(text: &str, translated: &str) -> bool {
    tokens(translated) > 3.0 * tokens(text) + LONGER_BY_TOKENS
}

pub(super) fn unfence(reply: &str) -> &str {
    let mut s = reply.trim();
    if let Some(rest) = s.strip_prefix("<json>") {
        s = rest.trim_start();
    } else if let Some(rest) = s.strip_prefix("```json") {
        s = rest.trim_start();
    } else if let Some(rest) = s.strip_prefix("```") {
        s = rest.trim_start();
    }
    if let Some(rest) = s.strip_suffix("</json>") {
        s = rest.trim_end();
    } else if let Some(rest) = s.strip_suffix("```") {
        s = rest.trim_end();
    }
    s
}

/// Restores a leading bullet, list number, or section number dropped by the translation model.
pub(super) fn keep_number(text: &str, translated: &str) -> String {
    let bare_src = style_tag_re().replace_all(text, "");
    let bare_out = style_tag_re().replace_all(translated, "");

    if let Some(caps) = leading_bullet_re().captures(&bare_src) {
        let bullet = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let first_out = bare_out.trim_start().chars().next();
        let kept = match first_out {
            None => true,
            Some(ch) => bullet.contains(ch) || matches!(ch, '·' | '・' | '‧'),
        };
        return if kept {
            translated.to_string()
        } else {
            format!("{bullet} {translated}")
        };
    }

    let number = leading_number_list_re()
        .captures(&bare_src)
        .or_else(|| leading_number_section_re().captures(&bare_src))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str());

    let Some(number) = number else {
        return translated.to_string();
    };

    let core = number.trim_matches(|c| matches!(c, '(' | ')' | '.'));
    if bare_starts_with_number(&bare_out, core) {
        translated.to_string()
    } else {
        format!("{number} {translated}")
    }
}

pub(super) fn bare_starts_with_number(bare: &str, core: &str) -> bool {
    let s = bare.trim_start();
    let s = s
        .strip_prefix('(')
        .or_else(|| s.strip_prefix('（'))
        .unwrap_or(s);
    let Some(rest) = s.strip_prefix(core) else {
        return false;
    };
    !rest
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || ('０'..='９').contains(&c))
}

pub(super) fn translator_lang(translator: &dyn TranslatorBackend) -> &str {
    let raw = translator.lang_out().trim();
    if raw.is_empty() { "zh-CN" } else { raw }
}

