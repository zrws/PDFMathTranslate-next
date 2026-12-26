//! [INPUT]: depends on `super::*`, `crate::{interp, metrics, pdf, rawdict}`, and `crate::engine::glossary`
//! [OUTPUT]: provides `page_texts`, `page_texts_doc`, `glossaries`, `Brief`, `brief_text`, `brief_text_doc`, `ask_brief`, `Session::extracted_glossary_csv`, and `own_engine` unit tests
//! [POS]: document brief, terminology extraction, and test suite inside `engine/own_engine/`
//! [PROTOCOL]: Update this header on change, then check ../../../README.md

use super::*;

// ============================================================================
// Term Extraction (`page_texts`, `glossaries`)
// ============================================================================

pub(super) fn load_pdf_doc(source: &Path) -> Result<Document, BridgeError> {
    if !source.is_file() {
        return Err(BridgeError::FileNotFound(format!(
            "no such PDF: {}",
            source.display()
        )));
    }
    Document::load(source).map_err(|err| match err {
        PdfError::Encrypted(msg) => {
            BridgeError::Engine(EngineError::new("EncryptedPdfError", msg))
        }
        other => BridgeError::from(other),
    })
}

/// Extracts word-bearing text blocks for each 1-based page in `pages` (for auto term extraction).
pub fn page_texts(source: &Path, pages: &[usize]) -> Result<Vec<Vec<String>>, BridgeError> {
    let doc = load_pdf_doc(source)?;
    Ok(page_texts_doc(&doc, pages))
}

/// Same as page_texts, operating on an already-loaded document.
pub fn page_texts_doc(doc: &Document, pages: &[usize]) -> Vec<Vec<String>> {
    let page_ids: Vec<_> = doc.get_pages().into_values().collect();
    metrics::READ_ALL_FACES.store(true, Ordering::Relaxed);
    pdf_ops::par_map_bounded(pages, pdf_ops::MAX_TRACE_WORKERS, |&number| {
        term_page(doc, &page_ids, number)
    })
}

fn term_page(doc: &Document, page_ids: &[crate::pdf::ObjectId], number: usize) -> Vec<String> {
    if number == 0 || number > page_ids.len() {
        return Vec::new();
    }
    let trace = interp::Tracer::new(doc).page(page_ids[number - 1]);
    let blocks = rawdict::page_with_options(
        &trace.glyphs,
        &trace.rules,
        &trace.metatext,
        trace.size.0 as f32,
        trace.size.1 as f32,
        false,
    );
    let mut page_blocks = Vec::new();
    for block in &blocks {
        let mut raw = String::new();
        for (li, line) in block.lines.iter().enumerate() {
            if li > 0 {
                raw.push('\n');
            }
            for span in &line.spans {
                for ch in &span.chars {
                    raw.push(char::from_u32(ch.c).unwrap_or('\u{fffd}'));
                }
            }
        }
        let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if word_re().is_match(&collapsed) {
            page_blocks.push(collapsed);
        }
    }
    page_blocks
}

/// Load user CSV glossaries and optionally extract terms from precomputed text.
pub fn glossaries(
    session: &mut Session,
    settings: &Settings,
    texts: &[Vec<String>],
    ignore_cache: bool,
    stop: &AtomicBool,
) -> Result<(), BridgeError> {
    read_glossaries(
        session,
        settings,
        texts,
        session.most_out,
        ignore_cache,
        stop,
    )
}

/// Desktop jobs share the worker's immutable input document. Only trace
/// the next page when the bounded request queue has room for it.
pub(super) fn page_glossaries(
    session: &mut Session,
    settings: &Settings,
    source: (Arc<Document>, Vec<usize>, usize),
    ignore_cache: bool,
    stop: &AtomicBool,
) -> Result<(), BridgeError> {
    let (doc, pages, workers) = source;
    session.term_workers = workers;
    let page_ids: Vec<_> = doc.get_pages().into_values().collect();
    metrics::READ_ALL_FACES.store(true, Ordering::Relaxed);
    let rows = pages
        .into_iter()
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .map(|number| term_page(&doc, &page_ids, number));
    read_glossaries(session, settings, rows, workers, ignore_cache, stop)
}

fn read_glossaries<P: AsRef<[String]>>(
    session: &mut Session,
    settings: &Settings,
    texts: impl IntoIterator<Item = P>,
    workers: usize,
    ignore_cache: bool,
    stop: &AtomicBool,
) -> Result<(), BridgeError> {
    let mut user = Vec::new();
    for path in settings
        .translation
        .glossaries
        .as_deref()
        .unwrap_or("")
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if stop.load(Ordering::Relaxed) {
            return Err(BridgeError::Cancelled);
        }
        user.push(Glossary::for_matching(
            Path::new(path),
            &settings.translation.lang_out,
        )?);
    }
    // The active user glossary is also needed for single-paragraph fallback.
    session.glossaries = user;
    session.found = None;
    if !wants_terms(settings) {
        return Ok(());
    }

    let found = match find_terms(session, texts, workers, ignore_cache, stop) {
        Ok(pairs) => pairs,
        Err(BridgeError::Cancelled) => return Err(BridgeError::Cancelled),
        Err(err) => {
            crate::engine::translator::INCOMPLETE_TERMS.store(true, Ordering::Relaxed);
            eprintln!("WARNING finding terms failed ({err}); keeping the user glossary");
            return Ok(());
        }
    };
    if found.is_empty() {
        return Ok(());
    }
    let entries: Vec<GlossaryEntry> = found
        .into_iter()
        .filter(|(src, _)| {
            let key = Glossary::normalize_source(src);
            !session.glossaries.iter().any(|g| g.contains_key(&key))
        })
        .map(|(src, tgt)| GlossaryEntry::new(src, tgt, None))
        .collect();
    if !entries.is_empty() {
        let mut name = String::from("auto_extracted_glossary");
        let mut suffix = 0;
        while session.glossaries.iter().any(|g| g.name == name) {
            suffix += 1;
            name = format!("auto_extracted_glossary#{suffix}");
        }
        let auto_glossary = Glossary::new(name, entries);
        session.found = Some(auto_glossary.clone());
        session.glossaries.push(auto_glossary);
    }
    Ok(())
}

/// Store only fingerprints of previously seen blocks and known terms.
/// This prevents a repeating page header (or an OCR copy of native text)
/// from triggering the same extraction again when caching is disabled.
#[derive(Default)]
pub(super) struct PageTerms {
    stopped: bool,
    seen: HashSet<[u8; 16]>,
    known: HashSet<[u8; 16]>,
    additional: Arc<Vec<Glossary>>,
}

impl PageTerms {
    fn append(&mut self, mut entries: Vec<GlossaryEntry>) {
        if entries.is_empty() {
            return;
        }
        // Bin by powers of two so irregular page sizes cannot leave a long
        // tail of near-identical indexes. A reader may still own an older
        // snapshot. Defer that merge rather than copying its term strings.
        let indexes = Arc::make_mut(&mut self.additional);
        while let Some(index) = indexes.last_mut() {
            if index.entries.len().checked_ilog2() > entries.len().checked_ilog2() {
                break;
            }
            let Some(rows) = Arc::get_mut(&mut index.entries) else {
                break;
            };
            let mut previous = std::mem::take(rows);
            indexes.pop();
            previous.append(&mut entries);
            entries = previous;
        }
        indexes.push(Glossary::new("ocr_extracted_glossary", entries));
    }
}

fn fingerprint(text: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let mut state = Sha256::new();
    for word in text.split_whitespace() {
        state.update(word.as_bytes());
        state.update([0]);
    }
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&state.finalize()[..16]);
    bytes
}

impl Session {
    pub(super) fn ocr_snapshot(&self) -> Arc<Vec<Glossary>> {
        let terms = self.page_terms.lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(&terms.additional)
    }

    /// Export all automatically extracted terms, excluding user-supplied
    /// CSV rows. No additional search index or copy of the terms is built.
    pub fn extracted_glossary_csv(&self) -> Option<String> {
        let extra = self.ocr_snapshot();
        if self.found.is_none() && extra.is_empty() {
            return None;
        }
        Some(Glossary::rows_csv(
            self.found
                .iter()
                .chain(extra.iter())
                .flat_map(|g| g.entries.iter()),
        ))
    }

    /// Feed the existing OCR driver's text to terminology extraction.
    /// Only one page of text is copied at a time. Run this before dispatch
    /// of this group's body requests, so token accounting stays disjoint.
    pub(super) fn extract_ocr_terms(
        &self,
        pages: &[Vec<TranslatableItem>],
        ignore_cache: bool,
        cancel: &AtomicBool,
    ) -> Result<(), BridgeError> {
        let rows = pages.iter().map(|page| {
            page.iter()
                .map(|item| &item.text)
                .filter(|text| word_re().is_match(text))
                .cloned()
                .collect::<Vec<_>>()
        });
        let found = find_terms(self, rows, self.term_workers, ignore_cache, cancel)?;
        if found.is_empty() {
            return Ok(());
        }
        let mut terms = self.page_terms.lock().unwrap_or_else(|p| p.into_inner());
        let mut entries = Vec::new();
        for (src, tgt) in found {
            let key = Glossary::normalize_source(&src);
            if !self.glossaries.iter().any(|g| g.contains_key(&key))
                && terms.known.insert(fingerprint(&key))
            {
                entries.push(GlossaryEntry::new(src, tgt, None));
            }
        }
        terms.append(entries);
        Ok(())
    }
}

/// Match BabelDOC's per-page flush after 600 estimated tokens or 12 paragraphs.
fn term_batches(page: &[String], mut keep: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut batches = Vec::new();
    let mut paragraphs = 0;
    let mut total = 0.;
    let mut batch = String::new();
    for text in page {
        if text.trim().is_empty() || !keep(text) {
            continue;
        }
        if !batch.is_empty() {
            batch.push_str("\n\n");
        }
        batch.push_str(text);
        total += tokens(text);
        paragraphs += 1;
        if total > TERM_TOKENS || paragraphs > 12 {
            batches.push(std::mem::take(&mut batch));
            total = 0.;
            paragraphs = 0;
        }
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

type TermOrder = (usize, usize);
struct Candidates {
    first: TermOrder,
    spelling: String,
    translations: HashMap<String, (usize, TermOrder)>,
}

/// Count answers as they arrive. Break ties by document order rather than
/// scheduler timing, including when a later response finishes first.
#[derive(Default)]
struct TermVotes(HashMap<String, Candidates>);

impl TermVotes {
    fn record(&mut self, request: usize, pairs: Vec<(String, String)>) {
        for (item, (src, tgt)) in pairs.into_iter().enumerate() {
            let order = (request, item);
            let key = Glossary::normalize_source(&src);
            let entry = self.0.entry(key).or_insert_with(|| Candidates {
                first: order,
                spelling: src.clone(),
                translations: HashMap::new(),
            });
            if order < entry.first {
                entry.first = order;
                entry.spelling = src;
            }
            let vote = entry.translations.entry(tgt).or_insert((0, order));
            vote.0 += 1;
            vote.1 = vote.1.min(order);
        }
    }

    fn finish(self) -> Vec<(String, String)> {
        let mut terms: Vec<_> = self.0.into_values().collect();
        terms.sort_unstable_by_key(|entry| entry.first);
        terms
            .into_iter()
            .filter_map(|entry| {
                let (target, _) = entry
                    .translations
                    .into_iter()
                    .min_by_key(|(_, (count, first))| (std::cmp::Reverse(*count), *first))?;
                Some((entry.spelling, target))
            })
            .collect()
    }
}

fn find_terms<P: AsRef<[String]>>(
    session: &Session,
    texts: impl IntoIterator<Item = P>,
    workers: usize,
    ignore_cache: bool,
    stop: &AtomicBool,
) -> Result<Vec<(String, String)>, BridgeError> {
    if stop.load(Ordering::Relaxed) {
        return Err(BridgeError::Cancelled);
    }
    if session
        .page_terms
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .stopped
    {
        return Ok(Vec::new());
    }
    let before = session.translator.token_usage();
    let began = Instant::now();
    let parallel = workers.clamp(1, MAX_AUTO_IN_FLIGHT);
    let workers = Workers::new(parallel);
    let stop_shared = Arc::new(AtomicBool::new(false));
    let desktop = crate::engine::translator::is_desktop();
    let (tx, rx) = mpsc::channel::<(usize, Option<Vec<(String, String)>>)>();
    let mut batches = texts.into_iter().flat_map(|page| {
        let mut terms = session.page_terms.lock().unwrap_or_else(|p| p.into_inner());
        term_batches(page.as_ref(), |text| terms.seen.insert(fingerprint(text)))
    });
    let mut votes = TermVotes::default();
    let mut total = 0;
    let mut outstanding = 0;
    let mut failed = 0;
    let mut finished = false;

    while !finished || outstanding > 0 {
        while !finished
            && outstanding < parallel * 2
            && !stop.load(Ordering::Relaxed)
            && !stop_shared.load(Ordering::Relaxed)
        {
            let Some(joined) = batches.next() else {
                finished = true;
                break;
            };
            let reference = build_term_reference(&session.glossaries, &joined);
            let prompt = TERM_PROMPT
                .replace(
                    "{target_language}",
                    translator_lang(session.translator.as_ref()),
                )
                .replace("{example_output}", TERM_EXAMPLE)
                .replace("{reference_glossary_section}", &reference)
                .replace("{text_to_process}", &joined);
            let pace = Arc::clone(&session.pace);
            let stop_ref = Arc::clone(&stop_shared);
            let send = tx.clone();
            let index = total;
            total += 1;
            outstanding += 1;
            workers.submit(Box::new(move || {
                // The desktop provider owns the independent terminology
                // rate limit and inflight budget. Its limits can differ
                // from the body channel's. Legacy jobs use their gate.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _guard = if desktop {
                        None
                    } else {
                        Some(pace.gate.acquire(&stop_ref)?)
                    };
                    if stop_ref.load(Ordering::Relaxed) {
                        return None;
                    }
                    let t0 = Instant::now();
                    let reply = match pace.translator.llm_translate_terms(&prompt, ignore_cache) {
                        Ok(reply) => reply,
                        Err(error) => {
                            // An immutable endpoint or credential failure applies to
                            // the entire channel. Do not keep scanning later pages
                            // or submit the same failing prompt on every OCR group.
                            if matches!(
                                error.error_type.as_str(),
                                "AuthenticationError"
                                    | "PaymentRequiredError"
                                    | "PermissionDeniedError"
                                    | "NotFoundError"
                                    | "ConfigurationError"
                            ) {
                                stop_ref.store(true, Ordering::Relaxed);
                            }
                            return None;
                        }
                    };
                    let parsed = term_reply(&reply).ok()?;
                    if !desktop {
                        pace.replied(t0.elapsed().as_secs_f64());
                    }
                    Some(parsed)
                }))
                .unwrap_or(None);
                let _ = send.send((index, outcome));
            }));
        }
        if stop.load(Ordering::Relaxed) {
            stop_shared.store(true, Ordering::Relaxed);
            workers.shutdown();
            session.record_term_usage(diff_usage(session.translator.token_usage(), before));
            return Err(BridgeError::Cancelled);
        }
        if outstanding == 0 {
            break;
        }
        match rx.recv_timeout(CANCEL_POLL) {
            Ok((index, result)) => {
                outstanding -= 1;
                if let Some(pairs) = result {
                    votes.record(index, pairs);
                } else {
                    failed += 1;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    workers.shutdown();
    session.record_term_usage(diff_usage(session.translator.token_usage(), before));
    if stop_shared.load(Ordering::Relaxed) {
        session
            .page_terms
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stopped = true;
    }
    if failed + outstanding > 0 {
        crate::engine::translator::INCOMPLETE_TERMS.store(true, Ordering::Relaxed);
    }
    let terms = votes.finish();
    eprintln!(
        "INFO terms: {total} requests, {outstanding} given up, {failed} failed, {} terms, {:.1} s",
        terms.len(),
        began.elapsed().as_secs_f64(),
    );
    Ok(terms)
}

pub(super) fn build_term_reference(user: &[Glossary], joined: &str) -> String {
    let mut blocks = Vec::new();
    for g in user {
        let active = g.get_active_entries_for_text(joined);
        if !active.is_empty() {
            let unique: BTreeSet<(String, String)> = active.into_iter().collect();
            let mut block = format!("\n{}:\n", g.name);
            for (src, tgt) in unique {
                block.push_str(&format!("- {src} → {tgt}\n"));
            }
            blocks.push(block);
        }
    }
    if blocks.is_empty() {
        return String::new();
    }
    let mut reference = String::from("Reference Glossaries (for consistency and quality):\n");
    for b in blocks {
        reference.push_str(&b);
    }
    reference.push_str(
        "\nPlease consider these existing translations for consistency when extracting new terms. \
         IMPORTANT: You should also extract terms that appear in the reference glossaries above if they \
         are found in the input text - don't skip them just because they already exist in the reference.",
    );
    reference
}

pub(super) fn term_reply(reply: &str) -> Result<Vec<(String, String)>, String> {
    let parsed: Value =
        serde_json::from_str(unfence(reply)).map_err(|e| format!("JSONDecodeError: {e}"))?;
    let items = match parsed {
        Value::Array(items) => items,
        Value::Object(map) if map.contains_key("error") || map.contains_key("errors") => {
            return Err("terminology endpoint returned an error object".into());
        }
        Value::Object(map) if map.values().filter(|v| v.is_array()).count() == 1 => {
            let Some(Value::Array(list)) = map.into_values().find(Value::is_array) else {
                unreachable!();
            };
            list
        }
        Value::Object(map) => vec![Value::Object(map)],
        _ => return Err("expected a terminology list".into()),
    };
    let mut pairs = Vec::new();
    let mut valid = items.is_empty();
    for item in items {
        let (Some(src), Some(tgt)) = (item["src"].as_str(), item["tgt"].as_str()) else {
            continue;
        };
        let (src, tgt) = (src.trim(), tgt.trim());
        if src.is_empty() || tgt.is_empty() || src.contains('\u{fffd}') || tgt.contains('\u{fffd}')
        {
            continue;
        }
        valid = true;
        let count = src.chars().count();
        if count < 100 && !(src == tgt && count < 3) {
            pairs.push((src.to_owned(), tgt.to_owned()));
        }
    }
    if !valid {
        return Err("no valid term objects".into());
    }
    Ok(pairs)
}

// ============================================================================
// Document Brief (`Brief`, `brief_text`, `ask_brief`)
// ============================================================================

/// Document domain summary, ambiguous field-specific terms, and keep-in-English abbreviations
/// shared identically across every batch prompt of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub field: String,
    pub terms: Vec<(String, String, String)>,
    pub keep: Vec<String>,
}

impl Brief {
    /// Renders the brief prompt section, yielding precedence to user glossary terms.
    pub fn section(&self, user: &[Glossary]) -> String {
        let rows: Vec<&(String, String, String)> = self
            .terms
            .iter()
            .filter(|(src, _, _)| {
                let key = Glossary::normalize_source(src);
                !user.iter().any(|g| g.contains_key(&key))
            })
            .collect();

        let mut lines = vec![
            "## The document (read before the paragraphs)".to_string(),
            format!("Field: {}", self.field),
        ];
        if !rows.is_empty() {
            lines.push("Render these terms this way in every paragraph:".to_string());
            lines.push("| Source Term | Target Term | Meaning here |".to_string());
            lines.push("|-------------|-------------|--------------|".to_string());
            for (source, target, sense) in rows {
                lines.push(format!("| {source} | {target} | {sense} |"));
            }
        }
        if !self.keep.is_empty() {
            lines.push(format!("Keep in English: {}", self.keep.join(", ")));
        }
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }

    /// Serializes `Brief` to UTF-8 JSON with 1-space indentation (matching `own_engine.py`).
    pub fn dump(&self) -> String {
        let payload = json!({
            "field": self.field,
            "terms": self.terms,
            "keep": self.keep,
        });
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
        let mut buf = Vec::new();
        let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
        if serde::Serialize::serialize(&payload, &mut ser).is_ok()
            && let Ok(s) = String::from_utf8(buf)
        {
            return s;
        }
        payload.to_string()
    }

    /// Deserializes a previously dumped `Brief` JSON string.
    pub fn load(text: &str) -> Result<Self, BridgeError> {
        let data: Value = serde_json::from_str(text)
            .map_err(|e| BridgeError::Value(format!("invalid brief JSON: {e}")))?;
        let obj = data
            .as_object()
            .ok_or_else(|| BridgeError::Value("brief JSON is not an object".to_string()))?;
        let field = obj
            .get("field")
            .and_then(Value::as_str)
            .ok_or_else(|| BridgeError::Value("brief JSON missing 'field'".to_string()))?
            .to_string();
        let terms_arr = obj
            .get("terms")
            .and_then(Value::as_array)
            .ok_or_else(|| BridgeError::Value("brief JSON missing 'terms'".to_string()))?;
        let mut terms = Vec::with_capacity(terms_arr.len());
        for entry in terms_arr {
            let arr = entry
                .as_array()
                .filter(|a| a.len() == 3)
                .ok_or_else(|| BridgeError::Value("brief term must be a 3-tuple".to_string()))?;
            let src = arr[0]
                .as_str()
                .ok_or_else(|| BridgeError::Value("brief term src must be a string".to_string()))?;
            let tgt = arr[1]
                .as_str()
                .ok_or_else(|| BridgeError::Value("brief term tgt must be a string".to_string()))?;
            let sense = arr[2]
                .as_str()
                .ok_or_else(|| BridgeError::Value("brief term sense must be a string".to_string()))?;
            terms.push((src.to_string(), tgt.to_string(), sense.to_string()));
        }
        let keep_arr = obj
            .get("keep")
            .and_then(Value::as_array)
            .ok_or_else(|| BridgeError::Value("brief JSON missing 'keep'".to_string()))?;
        let mut keep = Vec::with_capacity(keep_arr.len());
        for entry in keep_arr {
            let w = entry
                .as_str()
                .ok_or_else(|| BridgeError::Value("brief keep entry must be a string".to_string()))?;
            keep.push(w.to_string());
        }
        Ok(Self { field, terms, keep })
    }
}

/// Extracts a compact text summary of `source` (first page + page-by-page headings up to
/// `BRIEF_CHARS`) for [`ask_brief`]. Returns an empty string for textless scanned PDFs.
pub fn brief_text(source: &Path) -> Result<String, BridgeError> {
    let doc = load_pdf_doc(source)?;
    Ok(brief_text_doc(&doc))
}

/// Same as [`brief_text`], operating on an already-loaded [`Document`] with bounded parallel
/// page tracing.
pub fn brief_text_doc(doc: &Document) -> String {
    let page_ids: Vec<_> = doc.get_pages().into_values().collect();
    metrics::READ_ALL_FACES.store(true, Ordering::Relaxed);

    let per_page: Vec<Vec<(String, f32, i32, usize)>> =
        pdf_ops::par_map_bounded(&page_ids, pdf_ops::MAX_TRACE_WORKERS, |&page_id| {
            let trace = interp::Tracer::new(doc).page(page_id);
            let blocks = rawdict::page_with_options(
                &trace.glyphs,
                &trace.rules,
                &trace.metatext,
                trace.size.0 as f32,
                trace.size.1 as f32,
                false,
            );
            let mut lines = Vec::new();
            for block in &blocks {
                for line in &block.lines {
                    if line.spans.is_empty() {
                        continue;
                    }
                    let mut raw = String::new();
                    let mut max_size = 0.0f32;
                    for span in &line.spans {
                        if span.style.size.is_finite() && span.style.size > max_size {
                            max_size = span.style.size;
                        }
                        for ch in &span.chars {
                            raw.push(char::from_u32(ch.c).unwrap_or('\u{fffd}'));
                        }
                    }
                    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
                    if word_re().is_match(&text) {
                        let half_pt = (max_size * 2.0).round_ties_even() as i32;
                        let size = (half_pt as f32) / 2.0;
                        let char_len = text.chars().count();
                        lines.push((text, size, half_pt, char_len));
                    }
                }
            }
            lines
        });

    let mut pages: Vec<Vec<(String, f32)>> = Vec::with_capacity(per_page.len());
    let mut size_order: Vec<i32> = Vec::new();
    let mut size_counts: HashMap<i32, usize> = HashMap::new();
    for page_lines in per_page {
        let mut lines = Vec::with_capacity(page_lines.len());
        for (text, size, half_pt, char_len) in page_lines {
            lines.push((text, size));
            if !size_counts.contains_key(&half_pt) {
                size_order.push(half_pt);
            }
            *size_counts.entry(half_pt).or_insert(0) += char_len;
        }
        pages.push(lines);
    }

    if size_counts.is_empty() {
        return String::new();
    }

    let body_half = size_order
        .into_iter()
        .max_by_key(|k| size_counts[k])
        .unwrap_or(20);
    let body = (body_half as f32) / 2.0;

    let first = if let Some(first_lines) = pages.first() {
        let joined = first_lines
            .iter()
            .map(|(t, _)| t.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        pdf_ops::truncate_chars(&joined, BRIEF_FIRST_PAGE)
    } else {
        String::new()
    };

    let mut parts = if !first.is_empty() {
        vec![
            format!("First page:\n{first}"),
            "Headings, page by page:".to_string(),
        ]
    } else {
        vec!["Headings, page by page:".to_string()]
    };

    let mut seen: HashSet<String> = HashSet::new();
    let mut used: usize = parts.iter().map(|p| p.chars().count()).sum();

    for (offset, lines) in pages.iter().skip(1).enumerate() {
        let number = offset + 2;
        let top = lines
            .iter()
            .map(|(_, s)| *s)
            .fold(0.0f32, f32::max);
        let threshold = (HEADING_SIZE * body).max(HEADING_TIER * top);
        let heads: Vec<&str> = lines
            .iter()
            .filter(|(text, size)| *size >= threshold && !seen.contains(&text.to_lowercase()))
            .map(|(text, _)| text.as_str())
            .collect();
        if heads.is_empty() {
            continue;
        }
        for h in &heads {
            seen.insert(h.to_lowercase());
        }
        let line = format!("{number}: {}", heads.join(" / "));
        let line_len = line.chars().count();
        if used + line_len > BRIEF_CHARS {
            break;
        }
        parts.push(line);
        used += line_len;
    }

    parts.join("\n")
}

/// Asks the model once for the document [`Brief`] over `text` (output of [`brief_text`]).
/// Returns `Ok(None)` on non-cancellation failure or timeout so batches proceed without a brief.
pub fn ask_brief(
    session: &Session,
    text: &str,
    ignore_cache: bool,
    stop: &AtomicBool,
) -> Result<Option<Brief>, BridgeError> {
    let prompt = BRIEF_PROMPT
        .replace("{lang}", translator_lang(session.translator.as_ref()))
        .replace("{most}", &BRIEF_TERMS.to_string())
        .replace("{text}", text);

    let before_usage = session.translator.token_usage();
    let began = Instant::now();
    let (tx, rx) = mpsc::sync_channel::<Result<Option<String>, EngineError>>(1);
    let pace = Arc::clone(&session.pace);
    let brief_cancel = Arc::new(AtomicBool::new(stop.load(Ordering::Relaxed)));
    let stop_worker = Arc::clone(&brief_cancel);
    // Wire `brief_cancel` onto the translator during `ask_brief` (which runs before any batch
    // workers start) so a `BRIEF_SECONDS` timeout aborts the in-flight HTTP call within 50ms
    // instead of blocking `workers.shutdown()` until socket timeout.
    session.translator.set_cancel(Arc::clone(&brief_cancel));
    let workers = Workers::new(1);

    workers.submit(Box::new(move || {
        let Some(_guard) = pace.gate.acquire(&stop_worker) else {
            let _ = tx.send(Ok(None));
            return;
        };
        if stop_worker.load(Ordering::Relaxed) {
            let _ = tx.send(Ok(None));
            return;
        }
        let res = pace
            .translator
            .llm_translate_fast(&prompt, ignore_cache, true)
            .map(Some);
        let _ = tx.send(res);
    }));

    let mut cancelled = false;
    let outcome: Result<Option<String>, String> = loop {
        if stop.load(Ordering::Relaxed) {
            brief_cancel.store(true, Ordering::Relaxed);
            cancelled = true;
            break Ok(None);
        }
        if began.elapsed().as_secs_f64() > BRIEF_SECONDS {
            brief_cancel.store(true, Ordering::Relaxed);
            break Err(format!("TimeoutError: no reply in {BRIEF_SECONDS:.0} s"));
        }
        match rx.recv_timeout(WAIT_POLL) {
            Ok(Ok(reply)) => break Ok(reply),
            Ok(Err(err)) => break Err(format!("{}: {}", err.error_type, err.message)),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err("RuntimeError: brief worker exited unexpectedly".to_string());
            }
        }
    };

    workers.shutdown();
    if stop.load(Ordering::Relaxed) {
        session.job_stop.store(true, Ordering::Relaxed);
    }
    session.translator.set_cancel(Arc::clone(&session.job_stop));
    let spent = diff_usage(session.translator.token_usage(), before_usage);
    session.record_term_usage(spent);
    if cancelled {
        return Err(BridgeError::Cancelled);
    }

    let raw = match outcome {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(None),
        Err(err) => {
            eprintln!("WARNING the document's brief failed ({err}); the batches go without it");
            return Ok(None);
        }
    };

    let brief = match brief_reply(&raw) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("WARNING the document's brief failed ({err}); the batches go without it");
            return Ok(None);
        }
    };

    let took = began.elapsed().as_secs_f64();
    session.replied(took);
    eprintln!(
        "INFO brief: {}; {} terms, {} kept in English, {:.1} s",
        brief.field,
        brief.terms.len(),
        brief.keep.len(),
        took
    );
    Ok(Some(brief))
}

pub(super) fn brief_reply(reply: &str) -> Result<Brief, String> {
    let clean = |v: Option<&Value>, most: usize| -> String {
        let raw = match v {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => return String::new(),
        };
        let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        pdf_ops::truncate_chars(&collapsed, most)
    };

    let data: Value =
        serde_json::from_str(unfence(reply)).map_err(|e| format!("JSONDecodeError: {e}"))?;
    let obj = data
        .as_object()
        .ok_or_else(|| "ValueError: the brief is not a JSON object".to_string())?;

    let mut terms: Vec<(String, String, String)> = Vec::new();
    let mut keep: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Some(items) = obj.get("terms").and_then(Value::as_array) {
        for item in items {
            let Some(m) = item.as_object() else {
                continue;
            };
            let source = clean(m.get("src"), 100);
            let target = clean(m.get("tgt"), 100);
            if !source.is_empty() && source == target {
                keep.push(source);
                continue;
            }
            if source.is_empty()
                || target.is_empty()
                || source.split_whitespace().count() > 5
                || not_a_term_re().is_match(&source)
            {
                continue;
            }
            let key = source.to_lowercase();
            if !seen.insert(key) {
                continue;
            }
            terms.push((source, target, clean(m.get("sense"), 80)));
        }
    }

    if let Some(words) = obj.get("keep").and_then(Value::as_array) {
        for word_v in words {
            let word = clean(Some(word_v), 40);
            if !word.is_empty() && !not_a_term_re().is_match(&word) && !keep.contains(&word) {
                keep.push(word);
            }
        }
    }

    let field = clean(obj.get("field"), 300);
    if field.is_empty() && terms.is_empty() {
        return Err("ValueError: the brief names no field and no term".to_string());
    }
    terms.truncate(BRIEF_TERMS);
    keep.truncate(BRIEF_TERMS);
    Ok(Brief { field, terms, keep })
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::config::{BasicSettings, PdfSettings, TranslationSettings};
    use crate::engine::engines::OpenAIEngine;
    use crate::engine::shared::ChunkStats;
    use std::sync::atomic::AtomicU64;

    fn test_settings(qps: i64) -> Settings {
        Settings {
            basic: BasicSettings::default(),
            translation: TranslationSettings {
                qps,
                ..TranslationSettings::default()
            },
            pdf: PdfSettings::default(),
            engine: OpenAIEngine {
                model: "mock-model".to_string(),
                api_key: "sk-test".to_string(),
                base_url: Some("http://127.0.0.1:9999/v1".to_string()),
                timeout: Some(30.0),
                temperature: None,
                reasoning_effort: None,
                enable_json_mode: false,
                extra_body: Map::new(),
            },
            configured_engine: "OpenAICompatible".to_string(),
            config_file: PathBuf::from("/tmp/mock.toml"),
        }
    }

    struct MockTranslator {
        lang: String,
        supports_prompt: bool,
        qps_history: Mutex<Vec<u32>>,
        hook: Mutex<Option<crate::engine::translator::ResponseHook>>,
        calls: AtomicU64,
        fail_hello: bool,
        batch_handler: Option<Box<dyn Fn(&str) -> Result<String, EngineError> + Send + Sync>>,
    }

    impl MockTranslator {
        fn new() -> Self {
            Self {
                lang: "zh-CN".to_string(),
                supports_prompt: true,
                qps_history: Mutex::new(Vec::new()),
                hook: Mutex::new(None),
                calls: AtomicU64::new(0),
                fail_hello: false,
                batch_handler: None,
            }
        }

        fn with_handler<F>(mut self, f: F) -> Self
        where
            F: Fn(&str) -> Result<String, EngineError> + Send + Sync + 'static,
        {
            self.batch_handler = Some(Box::new(f));
            self
        }

        fn trigger_429(&self, retry_after: Option<f64>) {
            if let Some(cb) = self.hook.lock().unwrap().clone() {
                cb(429, retry_after);
            }
        }
    }

    impl TranslatorBackend for MockTranslator {
        fn lang_out(&self) -> &str {
            &self.lang
        }

        fn supports_prompt(&self) -> bool {
            self.supports_prompt
        }

        fn set_max_qps(&self, qps: u32) {
            self.qps_history.lock().unwrap().push(qps);
        }

        fn set_response_hook(&self, hook: crate::engine::translator::ResponseHook) {
            *self.hook.lock().unwrap() = Some(hook);
        }

        fn token_usage(&self) -> TokenUsage {
            let n = self.calls.load(Ordering::Relaxed);
            TokenUsage {
                prompt: n * 10,
                completion: n * 5,
                cached: 0,
                total: n * 15,
            }
        }

        fn translate(&self, text: &str, _ignore_cache: bool) -> Result<String, EngineError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if text == "Hello" && self.fail_hello {
                return Err(EngineError::new("AuthenticationError", "bad api key"));
            }
            Ok(format!("译文:{text}"))
        }

        fn llm_translate(
            &self,
            prompt: &str,
            _ignore_cache: bool,
            _request_json_mode: bool,
        ) -> Result<String, EngineError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if let Some(ref handler) = self.batch_handler {
                return handler(prompt);
            }
            // Parse the JSON array at the end of `## Here is the input:` and echo translated items.
            if let Some(pos) = prompt.rfind("## Here is the input:\n\n") {
                let raw = &prompt[pos + "## Here is the input:\n\n".len()..];
                if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) {
                    let out: Vec<Value> = items
                        .into_iter()
                        .map(|item| {
                            let id = item["id"].as_u64().unwrap_or(0);
                            let input = item["input"].as_str().unwrap_or("");
                            let most = item.get("most").and_then(Value::as_u64);
                            let translated = if let Some(limit) = most {
                                format!("短译{limit}")
                            } else {
                                format!("中文翻译:{input}")
                            };
                            json!({ "id": id, "output": translated })
                        })
                        .collect();
                    return Ok(serde_json::to_string(&out).unwrap());
                }
            }
            Ok("中文翻译".to_string())
        }
    }

    #[test]
    fn term_votes_follow_source_order_even_when_replies_arrive_out_of_order() {
        let mut votes = TermVotes::default();
        votes.record(2, vec![("Language model".into(), "语言模型".into())]);
        votes.record(
            1,
            vec![
                ("AI".into(), "智能".into()),
                ("language   MODEL".into(), "语言模型".into()),
            ],
        );
        votes.record(
            0,
            vec![
                ("Language Model".into(), "语文模型".into()),
                ("AI".into(), "人工智能".into()),
            ],
        );
        assert_eq!(
            votes.finish(),
            [
                ("Language Model".to_string(), "语言模型".to_string()),
                ("AI".to_string(), "人工智能".to_string()),
            ]
        );
    }

    #[test]
    fn terms_keep_page_boundaries_limits_and_user_references() {
        let sampled = vec!["word".to_string(); 26];
        let batches = term_batches(&sampled, |_| true);
        assert_eq!(batches.len(), 2);
        assert!(batches.iter().all(|b| b.split("\n\n").count() == 13));
        let long = vec!["图".repeat(601), "rest".into()];
        assert_eq!(term_batches(&long, |_| true), long);
        let mock = Arc::new(MockTranslator::new().with_handler(|prompt| {
            if !prompt.contains("attention → 注意力") {
                return Err(EngineError::new(
                    "InvalidPrompt",
                    "missing reference glossary",
                ));
            }
            Ok(r#"[{"src":"self-attention","tgt":"自注意力"}]"#.into())
        }));
        let mut session = Session::with_translator(mock.clone(), &test_settings(2), 2, "");
        session.glossaries.push(Glossary::new(
            "reference",
            [GlossaryEntry::new("attention", "注意力", None)],
        ));
        let pages = vec![
            vec!["attention on the first page".to_owned()],
            vec!["attention on the second page".to_owned()],
        ];
        let terms = find_terms(&session, &pages, 2, false, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            terms,
            [("self-attention".to_string(), "自注意力".to_string())]
        );
        assert_eq!(mock.calls.load(Ordering::Relaxed), 2);
        assert!(matches!(
            find_terms(&session, &pages, 1, false, &AtomicBool::new(true)),
            Err(BridgeError::Cancelled)
        ));
        assert_eq!(mock.calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn invalid_term_key_stops_later_scans_but_does_not_disable_body_translation() {
        let mock = Arc::new(
            MockTranslator::new()
                .with_handler(|_| Err(EngineError::new("AuthenticationError", "bad term key"))),
        );
        let session = Session::with_translator(mock.clone(), &test_settings(1), 1, "");
        let cancel = AtomicBool::new(false);
        let mut scanned = 0;
        let pages = (0..1_000).map(|page| {
            scanned += 1;
            vec![format!("Article {page}")]
        });
        assert!(
            find_terms(&session, pages, 1, true, &cancel)
                .unwrap()
                .is_empty()
        );
        assert!(scanned <= 2, "read {scanned} pages after key rejection");
        let later = std::iter::once_with(|| -> Vec<String> { panic!("restarted term extraction") });
        assert!(
            find_terms(&session, later, 1, true, &cancel)
                .unwrap()
                .is_empty()
        );
        assert_eq!(mock.calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            session.translator.translate("text", true).unwrap(),
            "译文:text"
        );
    }

    #[test]
    fn live_glossary_snapshots_share_rows_and_compact_irregular_batches_in_order() {
        let mut terms = PageTerms::default();
        let mut total = 0;
        let rows = |start: usize, count: usize| {
            (start..start + count)
                .map(|n| GlossaryEntry::new(format!("word-{n:04}"), format!("译文-{n}"), None))
                .collect()
        };
        terms.append(rows(total, 16));
        total += 16;
        let reader = Arc::clone(&terms.additional);
        terms.append(rows(total, 16));
        total += 16;
        assert_eq!(reader.len(), 1);
        assert_eq!(terms.additional.len(), 2);
        assert!(Arc::ptr_eq(
            &reader[0].entries,
            &terms.additional[0].entries
        ));
        assert!(
            reader[0]
                .get_active_entries_for_text("word-0017")
                .is_empty()
        );
        drop(reader);

        for n in [32, 17, 16, 15, 14, 13, 12, 9, 5, 3, 2, 1, 37, 4] {
            terms.append(rows(total, n));
            total += n;
            assert!(
                terms
                    .additional
                    .windows(2)
                    .all(|pair| { pair[0].entries.len().ilog2() > pair[1].entries.len().ilog2() })
            );
        }
        let rows: Vec<_> = terms
            .additional
            .iter()
            .flat_map(|g| g.entries.iter())
            .collect();
        assert_eq!(rows.len(), total);
        for (n, row) in rows.iter().enumerate() {
            assert_eq!(row.source, format!("word-{n:04}"));
        }
    }

    #[test]
    fn scanned_terms_reuse_recognized_blocks_and_export_one_ordered_csv() {
        let mock = Arc::new(MockTranslator::new().with_handler(|prompt| {
            if prompt.contains("Scanned article") {
                Ok(r#"[{"src":"attention","tgt":"注意力"},{"src":"CPU","tgt":"错误"},{"src":"native","tgt":"重复"}]"#.into())
            } else {
                Ok(r#"[{"src":"context","tgt":"上下文"},{"src":"ATTENTION","tgt":"同义重复"}]"#.into())
            }
        }));
        let mut session = Session::with_translator(mock.clone(), &test_settings(2), 2, "");
        let user = Glossary::new("user", [GlossaryEntry::new("CPU", "处理器", None)]);
        let native = Glossary::new("auto", [GlossaryEntry::new("native", "原生", None)]);
        session.found = Some(native.clone());
        session.glossaries = vec![user, native];
        let item = |text: &str| TranslatableItem {
            text: text.into(),
            styled: text.into(),
            translation: None,
            note: String::new(),
            limit: 0,
            continues: false,
        };
        let first = vec![vec![item("Scanned article about attention and CPU")]];
        let duplicate = vec![vec![
            item("Scanned  article about attention\nand CPU"),
            item("123.45"),
        ]];
        let next = vec![vec![item("More context for research about attention")]];
        let cancel = AtomicBool::new(false);
        for page in [&first, &duplicate, &next, &first] {
            session.extract_ocr_terms(page, true, &cancel).unwrap();
        }
        assert_eq!(mock.calls.load(Ordering::Relaxed), 2);
        let extra = session.ocr_snapshot();
        let active = glossary_prompt(
            session.glossaries.iter().chain(extra.iter()),
            "attention CPU native context",
        );
        for entry in [
            "| CPU | 处理器 |",
            "| native | 原生 |",
            "| attention | 注意力 |",
            "| context | 上下文 |",
        ] {
            assert!(active.contains(entry));
        }
        assert_eq!(
            session.extracted_glossary_csv().unwrap(),
            "source,target,tgt_lng\nnative,原生,\nattention,注意力,\ncontext,上下文,\n"
        );
        let usage = session.usage();
        assert_eq!(usage["main"]["total"], 0);
        assert_eq!(usage["term"]["total"], 30);
    }

    #[test]
    fn invalid_structured_replies_are_never_reusable() {
        let user = "## Here is the input:\n\n[{\"id\":0,\"input\":\"Scalar {v0}\"}]";
        for bad in [
            r#"{"error":"credentials"}"#,
            r#"[{"id":0,"output":"标量"}]"#,
            r#"[{"id":0,"output":"标量 {v0}"},{"id":0,"output":"标量 {v0}"}]"#,
            r#"[{"id":1,"output":"标量 {v0}"}]"#,
        ] {
            assert!(!reusable_reply(user, bad, true, false), "{bad}");
        }
        assert!(reusable_reply(
            user,
            r#"{"items":[{"id":"0","output":"标量 {v0}"}]}"#,
            true,
            false
        ));
        for bad in [
            "null",
            r#"{"error":"invalid"}"#,
            r#"[{"src":null,"tgt":"x"}]"#,
        ] {
            assert!(!reusable_reply("terms", bad, true, true));
        }
        assert!(reusable_reply("terms", "[]", true, true));
        assert!(reusable_reply(
            "terms",
            r#"{"src":"name","tgt":"名称"}"#,
            true,
            true
        ));
    }

    #[test]
    fn single_fallback_and_repair_reuse_the_first_glossary_context_and_markers() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let observer = Arc::clone(&captured);
        let mock = MockTranslator::new().with_handler(move |prompt| {
            let mut requests = observer.lock().unwrap();
            requests.push(prompt.to_owned());
            if requests.len() == 1 {
                Ok("语言模型".into())
            } else {
                Ok("语言<s1>模型</s1> {v0}".into())
            }
        });
        let glossaries = [
            Glossary::new(
                "user",
                [GlossaryEntry::new("Language model", "语言模型", None)],
            ),
            Glossary::new(
                "auto",
                [GlossaryEntry::new("language MODEL", "另一个术语", None)],
            ),
        ];
        let (result, ok) = translate_single(
            &mock,
            "Language <s1>model</s1> {v0}",
            false,
            "Formal",
            "Previous context",
            &glossaries,
            "Field: science",
        );
        assert!(ok);
        assert_eq!(result.as_deref(), Some("语言<s1>模型</s1> {v0}"));
        let prompts = captured.lock().unwrap();
        assert_eq!(prompts.len(), 2);
        for prompt in prompts.iter() {
            assert!(prompt.contains("| Language model | 语言模型 |"));
            assert!(!prompt.contains("另一个术语"));
            for required in [
                "Formal",
                "Previous context",
                "Field: science",
                "## Styles",
                "{v0}",
            ] {
                assert!(prompt.contains(required));
            }
        }
    }

    #[test]
    fn spacing_in_markers_is_repaired_but_malformed_tags_are_rejected() {
        let mock = MockTranslator::new()
            .with_handler(|_| Ok(r#"[{"id":0,"output":"< s 1 >标量< / s1 > { v 2 }"}]"#.into()));
        let source = "<s1>Scalar</s1> {v2}";
        let translated = translate_batch(
            &mock,
            &[source.into()],
            "",
            &[],
            "",
            false,
            "",
            &[false],
            &[None],
        );
        assert_eq!(translated[0].as_deref(), Some("<s1>标量</s1> {v2}"));
        assert!(batch_flaw(source, &json!("</s1>标量<s1> {v2}")).is_some());
        assert!(batch_flaw(source, &json!("<s1>标量</s1> {v2} {v2}")).is_some());
        assert!(batch_flaw(source, &json!("<s1>标量</s1> {v2} { v 2 }")).is_some());
        assert!(batch_flaw(source, &json!("<s1>标量</s1>< s1>标量< /s1 > {v2}")).is_some());
        let other = translate_batch(
            &MockTranslator::new().with_handler(|_| {
                Ok(r#"[{"id":0,"output":"{ v 93 } 和 {{ 42 }} 还有 { v 0 }"}]"#.into())
            }),
            &["{v0} and {{42}} then {v93}".into()],
            "",
            &[],
            "",
            false,
            "",
            &[false],
            &[None],
        );
        assert_eq!(other[0].as_deref(), Some("{v93} 和 {{42}} 还有 {v0}"));
    }

    #[test]
    fn timed_out_batch_is_not_replayed_as_single_requests_or_probe() {
        let mock = Arc::new(
            MockTranslator::new().with_handler(|_| Err(EngineError::new("APITimeoutError", "timeout"))),
        );
        let session = Arc::new(Session::with_translator(
            mock.clone(),
            &test_settings(2),
            2,
            "",
        ));
        let cancel = AtomicBool::new(false);
        let mut requests = Requests::new(session, false, &cancel);
        for word in ["First", "Second", "Third"] {
            requests.add(TranslatableItem {
                text: word.into(),
                styled: word.into(),
                translation: None,
                note: String::new(),
                limit: 0,
                continues: false,
            });
        }
        requests.flush();
        let settled = requests.settle(Duration::from_secs(5)).unwrap();
        assert_eq!(settled, [0, 1, 2]);
        assert!(requests.out.is_empty());
        assert!(requests.paragraphs.iter().all(|p| p.translation.is_none()));
        assert_eq!(mock.calls.load(Ordering::Relaxed), 1);
    }

    #[cfg(panic = "unwind")]
    #[test]
    fn panicking_backend_settles_once_and_worker_handles_the_next_batch() {
        let first = AtomicBool::new(true);
        let mock = Arc::new(MockTranslator::new().with_handler(move |_| {
            if first.swap(false, Ordering::Relaxed) {
                panic!("mock provider interrupted");
            }
            Ok(r#"[{"id":0,"output":"恢复翻译"}]"#.into())
        }));
        let session = Arc::new(Session::with_translator(
            mock.clone(),
            &test_settings(1),
            1,
            "",
        ));
        let cancel = AtomicBool::new(false);
        let mut requests = Requests::new(session, false, &cancel);
        for (index, word) in ["First", "Second"].into_iter().enumerate() {
            requests.add(TranslatableItem {
                text: word.into(),
                styled: word.into(),
                translation: None,
                note: String::new(),
                limit: 0,
                continues: false,
            });
            requests.flush();
            assert_eq!(requests.settle(Duration::from_secs(5)).unwrap(), [index]);
            assert!(requests.out.is_empty());
            assert!(requests.asks.is_empty());
        }
        assert_eq!(mock.calls.load(Ordering::Relaxed), 2);
        assert!(requests.paragraphs[0].translation.is_none());
        assert_eq!(requests.paragraphs[1].translation.as_deref(), Some("恢复翻译"));
    }

    #[test]
    fn asked_tag_matrix_matches_python() {
        assert_eq!(asked_tag_for(true, false, true), "s");
        assert_eq!(asked_tag_for(true, true, false), "s");
        assert_eq!(asked_tag_for(false, true, true), "b");
        assert_eq!(asked_tag_for(false, true, false), "");
        assert_eq!(asked_tag_for(false, false, true), "nb");
        assert_eq!(asked_tag_for(false, false, false), "n");
    }

    #[test]
    fn adaptive_qps_doubles_halves_on_429_and_disables_hedging() {
        let mock = Arc::new(MockTranslator::new());
        let settings = test_settings(i64::from(AUTO_QPS));
        let session = Session::with_translator(mock.clone(), &settings, 16, "");

        assert_eq!(session.qps(), 4);
        assert_eq!(session.patience(), None);

        // 4 replies at qps 4 -> doubles to 8, gate widens to 32.
        for _ in 0..4 {
            session.replied(1.0);
        }
        assert_eq!(session.qps(), 8);
        assert_eq!(session.gate_limit(), 32);

        // After 8 total samples with median 1.0, patience = max(8.0, 3 * 1.0) = 8.0.
        for _ in 0..4 {
            session.replied(1.0);
        }
        assert_eq!(session.patience(), Some(8.0));

        // Higher median scales patience linearly (clean ramp: 4->8 after 4, 8->16 after 8,
        // 16->32 after 8, 32->64 after 8; 4+4+20 = 28 total replies reaches 64).
        for _ in 0..20 {
            session.replied(6.0);
        }
        assert_eq!(session.patience(), Some(18.0));
        assert_eq!(session.qps(), 64);

        // 429 hook halves qps and disables hedging for the remainder of the job.
        mock.trigger_429(Some(0.01));
        assert_eq!(session.qps(), 32); // was 64 -> halved to 32
        assert_eq!(session.patience(), None);

        // Immediate second 429 within _HALVE_EVERY (2.0s) is debounced as same burst.
        mock.trigger_429(None);
        assert_eq!(session.qps(), 32);
    }

    #[test]
    fn keep_number_preserves_bullets_list_and_section_numbers() {
        assert_eq!(keep_number("2. Reviews the strengths", "审查优势"), "2. 审查优势");
        assert_eq!(keep_number("2. Reviews the strengths", "2. 审查优势"), "2. 审查优势");
        assert_eq!(keep_number("2. Reviews the strengths", "（2）审查优势"), "（2）审查优势");
        assert_eq!(keep_number("2. Reviews the strengths", "20 审查优势"), "2. 20 审查优势");
        assert_eq!(keep_number("(3) Another point", "另一点"), "(3) 另一点");
        assert_eq!(keep_number("4.2 Results", "结果"), "4.2 结果");
        assert_eq!(keep_number("4 Health and Safety", "健康与安全"), "4 健康与安全");
        // Decimal count followed by lowercase is NOT a section number.
        assert_eq!(keep_number("1.5 million people", "一百五十万人"), "一百五十万人");
        // Bullet restoration + middle-dot acceptance.
        assert_eq!(keep_number("• Our design works", "我们的设计有效"), "• 我们的设计有效");
        assert_eq!(keep_number("• Our design works", "· 我们的设计有效"), "· 我们的设计有效");
        // Style tags around leading numbers are ignored when checking.
        assert_eq!(
            keep_number("<s1>2.</s1> Reviews", "<s1>审查</s1>"),
            "2. <s1>审查</s1>"
        );
    }

    #[test]
    fn batch_reply_unfence_and_flaw_checks() {
        let fenced = "```json\n{\"items\": [{\"id\": 0, \"output\": \"你好 {v0}\"}]}\n```";
        let parsed = batch_reply(fenced).unwrap();
        assert_eq!(parsed[&0], json!("你好 {v0}"));

        let keyed = "{\"0\": \"甲\", \"1\": {\"output\": \"乙\"}}";
        let parsed_keyed = batch_reply(keyed).unwrap();
        assert_eq!(parsed_keyed[&0], json!("甲"));
        assert_eq!(parsed_keyed[&1], json!("乙"));

        // Flaw detection: placeholder loss, replacement char, handed-back prose, too long.
        assert_eq!(
            batch_flaw("See {v0} here.", &json!("见此处。")).as_deref(),
            Some("placeholders lost or added")
        );
        assert_eq!(
            batch_flaw("Hello world.", &json!("你好\u{fffd}")).as_deref(),
            Some("a character cut in two")
        );
        assert_eq!(
            batch_flaw("This is an English prose sentence.", &json!("This is an English prose sentence.")).as_deref(),
            Some("the source handed back")
        );
        // Code handed back is allowed.
        assert_eq!(
            batch_flaw("void foo() { return bar; }", &json!("void foo() { return bar; }")),
            None
        );
        // Way too long reply is rejected.
        let huge = "很长的无关回复内容".repeat(20);
        assert!(batch_flaw("Hi", &json!(huge)).is_some());
    }

    #[test]
    fn brief_parse_dump_load_and_user_glossary_precedence() {
        let raw = r#"<json>{
            "field": "Statistics lecture slides",
            "terms": [
                {"src": "power", "tgt": "检验效能", "sense": "probability of rejecting false H0"},
                {"src": "Power", "tgt": "重复项", "sense": "duplicate casefold"},
                {"src": "x1", "tgt": "变量", "sense": "filtered out by digit"},
                {"src": "ANOVA", "tgt": "ANOVA", "sense": "moves to keep"}
            ],
            "keep": ["SAS", "p-value", "x_1"]
        }</json>"#;
        let brief = brief_reply(raw).unwrap();
        assert_eq!(brief.field, "Statistics lecture slides");
        assert_eq!(brief.terms.len(), 1);
        assert_eq!(brief.terms[0].0, "power");
        assert_eq!(brief.keep, vec!["ANOVA", "SAS", "p-value"]);

        let dumped = brief.dump();
        let reloaded = Brief::load(&dumped).unwrap();
        assert_eq!(reloaded, brief);

        // User glossary overrides brief term.
        let user = vec![Glossary::new(
            "custom",
            [GlossaryEntry::new("power", "功效", None)],
        )];
        let sec = brief.section(&user);
        assert!(sec.contains("Field: Statistics lecture slides"));
        assert!(!sec.contains("检验效能"));
        assert!(sec.contains("Keep in English: ANOVA, SAS, p-value"));
    }

    struct TwoWaveDriver {
        pages: Vec<Vec<TranslatableItem>>,
        cursor: usize,
        wave0_received: Vec<Option<String>>,
        wave1_received: Vec<Option<String>>,
        need_shorter: bool,
    }

    impl ChunkDriver for TwoWaveDriver {
        fn stages(&self) -> &'static [(&'static str, f64)] {
            &[("Read", 30.0), ("Translate", 50.0), ("Draw", 20.0)]
        }

        fn read_next_page(&mut self) -> Result<Vec<TranslatableItem>, BridgeError> {
            let items = self.pages[self.cursor].clone();
            self.cursor += 1;
            Ok(items)
        }

        fn apply_translations(&mut self, wave: usize, translations: &[Option<String>]) {
            if wave == 0 {
                self.wave0_received = translations.to_vec();
            } else {
                self.wave1_received = translations.to_vec();
            }
        }

        fn finish_pass(
            &mut self,
            wave: usize,
            _cancel: &AtomicBool,
            progress: &Progress,
        ) -> Result<FinishStep, BridgeError> {
            if wave == 0 && self.need_shorter {
                return Ok(FinishStep::AskMore(vec![TranslatableItem {
                    text: "A long paragraph needing compression".to_string(),
                    styled: "A long paragraph needing compression".to_string(),
                    translation: self.wave0_received.first().cloned().flatten(),
                    note: String::new(),
                    limit: 12,
                    continues: false,
                }]));
            }
            progress.report(2, 1, 1);
            let mut extra = Map::new();
            extra.insert(
                "wave1_len".to_string(),
                json!(self.wave1_received.len()),
            );
            extra.insert(
                "wave1_first".to_string(),
                json!(self.wave1_received.first().cloned().flatten()),
            );
            Ok(FinishStep::Done(ChunkStats {
                extra,
                ..ChunkStats::default()
            }))
        }
    }

    #[test]
    fn run_groups_executes_two_wave_ask_more_and_emits_events() {
        let mock = Arc::new(MockTranslator::new());
        let settings = test_settings(4);
        let sessions = Sessions::with_translator(settings, mock, 4, false, "");

        let events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let events_sink = Arc::clone(&events);
        let emit: Emit = Arc::new(move |ev| events_sink.lock().unwrap().push(ev));

        let group = Group {
            engine: "native".to_string(),
            pages: vec![1, 2],
            target: PathBuf::from("/tmp/out.dual.pdf"),
            context: Map::new(),
            reused: None,
            revision: HashMap::new(),
        };
        let cancel = AtomicBool::new(false);

        let results = run_groups(
            &sessions,
            &[group],
            &mut |_g| {
                Ok(Box::new(TwoWaveDriver {
                    pages: vec![
                        vec![TranslatableItem {
                            text: "First page text.".to_string(),
                            styled: "First page text.".to_string(),
                            translation: None,
                            note: String::new(),
                            limit: 0,
                            continues: false,
                        }],
                        vec![TranslatableItem {
                            text: "Second page text.".to_string(),
                            styled: "Second page text.".to_string(),
                            translation: None,
                            note: String::new(),
                            limit: 0,
                            continues: false,
                        }],
                    ],
                    cursor: 0,
                    wave0_received: Vec::new(),
                    wave1_received: Vec::new(),
                    need_shorter: true,
                }))
            },
            false,
            &cancel,
            &emit,
        )
        .unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].extra["wave1_len"], json!(1));
        assert_eq!(results[0].extra["wave1_first"], json!("短译12"));
        assert_eq!(results[0].extra["failed_paragraphs"], json!(0));

        let evs = events.lock().unwrap();
        assert_eq!(evs.first().unwrap()["ev"], json!("chunk_start"));
        assert_eq!(evs.last().unwrap()["ev"], json!("chunk_done"));

        // Regression (P1 #5): dropping Requests after a normal run must NOT leave the shared
        // session translator permanently cancelled for post-pass model review.
        let sess = sessions.session().expect("session ready after run_groups");
        let probe = sess.translator.llm_translate("review probe", true, false);
        assert!(
            probe.is_ok(),
            "session translator must remain usable after run_groups completes: {probe:?}"
        );
    }

    #[test]
    fn run_groups_respects_cancellation_immediately() {
        let mock = Arc::new(MockTranslator::new().with_handler(|_| {
            std::thread::sleep(Duration::from_millis(200));
            Ok("[]".to_string())
        }));
        let settings = test_settings(4);
        let sessions = Sessions::with_translator(settings, mock, 2, false, "");
        let emit: Emit = Arc::new(|_| {});
        let group = Group {
            engine: "native".to_string(),
            pages: vec![1],
            target: PathBuf::from("/tmp/cancel.dual.pdf"),
            context: Map::new(),
            reused: None,
            revision: HashMap::new(),
        };
        let cancel = AtomicBool::new(true);

        let err = run_groups(
            &sessions,
            &[group],
            &mut |_g| {
                Ok(Box::new(TwoWaveDriver {
                    pages: vec![vec![]],
                    cursor: 0,
                    wave0_received: Vec::new(),
                    wave1_received: Vec::new(),
                    need_shorter: false,
                }))
            },
            false,
            &cancel,
            &emit,
        )
        .unwrap_err();
        assert!(matches!(err, BridgeError::Cancelled));
    }

    #[test]
    fn fixed_qps_refusal_halves_gate_only_and_hello_failure_propagates() {
        let mut mock = MockTranslator::new().with_handler(|_| {
            Err(EngineError::new("AuthenticationError", "invalid key"))
        });
        mock.fail_hello = true;
        let mock = Arc::new(mock);

        let settings = test_settings(8); // fixed QPS != AUTO_QPS
        let session = Session::with_translator(mock.clone(), &settings, 16, "");
        assert!(!session.auto);
        assert_eq!(session.qps(), 8);
        assert_eq!(session.gate_limit(), 16);

        mock.trigger_429(None);
        assert_eq!(session.qps(), 8);
        assert_eq!(session.gate_limit(), 8);

        let cancel = AtomicBool::new(false);
        let err = session.sound(&cancel).unwrap_err();
        assert_eq!(err.error_type(), "AuthenticationError");
        assert!(err.to_string().contains("translator setup failed"));
    }

    #[test]
    fn session_usage_splits_term_tokens_on_first_chunk_only() {
        let mock = Arc::new(MockTranslator::new());
        let settings = test_settings(4);
        let session = Session::with_translator(mock.clone(), &settings, 4, "");
        // Wait for Hello probe to finish so token count is stable.
        session.sound(&AtomicBool::new(false)).unwrap();
        let _baseline = session.usage();

        // Simulate 2 term calls (30 total tokens) + 3 main calls (45 total tokens).
        mock.calls.fetch_add(2, Ordering::Relaxed);
        session.record_term_usage(TokenUsage {
            prompt: 20,
            completion: 10,
            cached: 0,
            total: 30,
        });
        mock.calls.fetch_add(3, Ordering::Relaxed);

        let first = session.usage();
        assert_eq!(first["term"]["total"], json!(30));
        assert_eq!(first["main"]["total"], json!(45));

        mock.calls.fetch_add(1, Ordering::Relaxed);
        let second = session.usage();
        assert!(second.get("term").is_none());
        assert_eq!(second["main"]["total"], json!(15));
    }

    #[test]
    fn batch_prompt_keeps_system_prefix_stable_across_batches_for_kv_caching() {
        let brief = "## The document (read before the paragraphs)\nField: ML\n";
        let (sys_plain, user_plain) = batch_prompt_parts(
            "zh-CN",
            &["Hello world".to_string()],
            "",
            &[],
            brief,
            "",
            &[false],
            &[None],
        );
        assert!(sys_plain.contains("## Parts"));
        assert!(sys_plain.contains("## Styles"));
        assert!(sys_plain.contains("## Shorter"));
        assert!(sys_plain.contains("Field: ML"));
        assert!(!user_plain.contains("## Glossary"));
        assert!(!user_plain.contains("## Parts"));

        let glossary = Glossary::new("ml", [GlossaryEntry::new("attention", "注意力", None)]);
        let (sys_rich, user_rich) = batch_prompt_parts(
            "zh-CN",
            &[
                "The <s1>attention</s1> mechanism".to_string(),
                "continues here".to_string(),
            ],
            "Prior context.",
            &[glossary],
            brief,
            "Use formal tone.",
            &[false, true],
            &[Some(("太长的译文".to_string(), 8)), None],
        );
        assert_eq!(sys_plain, sys_rich);
        assert!(user_rich.contains("| attention | 注意力 |"));
        assert!(user_rich.contains("Use formal tone."));
        assert!(user_rich.contains("Prior context."));
        assert!(user_rich.contains("\"continues\": true"));
        assert!(user_rich.contains("\"most\": 8"));
    }

    #[test]
    fn learned_qps_persists_and_expires_across_reloads() {
        let path = std::env::temp_dir().join(format!(
            "pdf2zh_qps_pace_{}.json",
            std::process::id()
        ));
        let now = 1_750_000_000u64;
        let mut entries = HashMap::new();
        entries.insert(
            "fresh_key".to_string(),
            LearnedPace {
                qps: 16,
                ceiling: None,
                updated_at: now - 60,
            },
        );
        entries.insert(
            "capped_key".to_string(),
            LearnedPace {
                qps: 6,
                ceiling: Some(8),
                updated_at: now - 3600,
            },
        );
        entries.insert(
            "stale_key".to_string(),
            LearnedPace {
                qps: 12,
                ceiling: None,
                updated_at: now - (8 * 24 * 60 * 60),
            },
        );

        save_learned_to_path(&path, &entries);
        let loaded = load_learned_from_path(&path, now);
        assert_eq!(loaded.get("fresh_key").map(|p| (p.qps, p.ceiling)), Some((16, None)));
        assert_eq!(loaded.get("capped_key").map(|p| (p.qps, p.ceiling)), Some((6, Some(8))));
        assert!(!loaded.contains_key("stale_key"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn session_llm_telemetry_computes_p50_p95_and_kv_cache_ratio() {
        let mock = Arc::new(MockTranslator::new());
        let settings = test_settings(4);
        let session = Session::with_translator(mock.clone(), &settings, 4, "");
        for secs in [0.1, 0.2, 0.3, 0.4, 2.0] {
            session.replied(secs);
        }
        mock.calls.fetch_add(5, Ordering::Relaxed);
        let (usage, stats) = session.llm_telemetry();
        assert_eq!(usage.prompt, 50);
        assert_eq!(stats["requests"], json!(5));
        assert_eq!(stats["p50_ms"], json!(300.0));
        assert_eq!(stats["p95_ms"], json!(2000.0));
        assert_eq!(stats["qps"], json!(8));
        assert_eq!(stats["cache_hit_ratio"], json!(0.0));
    }
}
