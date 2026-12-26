use super::Tracer;
use crate::pdf::{Dictionary, Document, Object, ObjectId, Stream, edit, redact};
use crate::rawdict;

fn fixture(content: &[u8]) -> (Document, ObjectId) {
    let mut doc = Document::new();
    let page = edit::new_page(&mut doc, 320.0, 400.0).unwrap();
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    let mut fonts = Dictionary::new();
    fonts.set("F", doc.add_object(font));

    let mut effects = Dictionary::new();
    for (name, fill, stroke) in [("Zero", 0., 0.), ("Outline", 0., 1.)] {
        let mut effect = Dictionary::new();
        effect.set("ca", Object::Real(fill));
        effect.set("CA", Object::Real(stroke));
        effects.set(name, doc.add_object(effect));
    }
    let mut props = Dictionary::new();
    let mut prop = Dictionary::new();
    prop.set("MCID", 11i64);
    prop.set("ActualText", Object::string_literal("Named alternative"));
    props.set("P", doc.add_object(prop));
    let mut resources = Dictionary::new();
    resources.set("Font", fonts);
    resources.set("ExtGState", effects);
    resources.set("Properties", props);
    doc.get_dictionary_mut(page)
        .unwrap()
        .set("Resources", resources);
    doc.change_page_content(page, content.to_vec()).unwrap();
    (doc, page)
}

fn plain(blocks: &[rawdict::Block]) -> String {
    blocks
        .iter()
        .flat_map(|b| &b.lines)
        .flat_map(|l| &l.spans)
        .flat_map(|s| &s.chars)
        .filter_map(|c| char::from_u32(c.c))
        .filter(|c| !c.is_whitespace())
        .collect()
}

#[test]
fn text_clip_takes_effect_at_et_until_graphics_state_is_restored() {
    let (doc, page) = fixture(
        br"
        q BT /F 12 Tf 20 380 Td 7 Tr [(Mask)] TJ 0 Tr 0 -30 Td (BeforeET) Tj ET
        q BT /F 12 Tf 20 310 Td (UnderMask) Tj ET Q
        BT /F 12 Tf 20 280 Td (StillMasked) Tj ET Q
        BT /F 12 Tf 20 240 Td (AfterQ) Tj ET",
    );
    let trace = Tracer::for_translation(&doc).page(page);
    assert_eq!(
        plain(&rawdict::translation_page(&trace, false)),
        "BeforeETAfterQ"
    );
    let masked: String = trace
        .glyphs
        .iter()
        .filter(|g| g.in_text_clip)
        .filter_map(|g| char::from_u32(g.code))
        .collect();
    assert_eq!(masked, "UnderMaskStillMasked");
}

#[test]
fn annotation_and_tiling_text_do_not_enter_body_or_term_extraction() {
    let (mut doc, page) = fixture(
        br"q /Pattern cs /P1 scn 0 0 90 80 re f Q
        BT /F 12 Tf 20 320 Td (Body) Tj ET",
    );
    let bbox = Object::Array([0, 0, 100, 30].map(Object::Integer).to_vec());
    let mut pattern = Dictionary::new();
    pattern.set("Type", Object::Name(b"Pattern".to_vec()));
    pattern.set("PatternType", 1i64);
    pattern.set("PaintType", 1i64);
    pattern.set("TilingType", 1i64);
    pattern.set("BBox", bbox.clone());
    pattern.set("XStep", 100i64);
    pattern.set("YStep", 30i64);
    let mut patterns = Dictionary::new();
    patterns.set(
        "P1",
        doc.add_object(Stream::new(
            pattern,
            b"BT /F 12 Tf 5 10 Td (Tile) Tj ET".to_vec(),
        )),
    );
    let mut appearance = Dictionary::new();
    appearance.set("Type", Object::Name(b"XObject".to_vec()));
    appearance.set("Subtype", Object::Name(b"Form".to_vec()));
    appearance.set("BBox", bbox.clone());
    let mut ap = Dictionary::new();
    ap.set(
        "N",
        doc.add_object(Stream::new(
            appearance,
            b"BT /F 12 Tf 5 10 Td (Comment) Tj ET".to_vec(),
        )),
    );
    let mut annotation = Dictionary::new();
    annotation.set("Type", Object::Name(b"Annot".to_vec()));
    annotation.set("Subtype", Object::Name(b"FreeText".to_vec()));
    annotation.set("Rect", bbox);
    annotation.set("AP", ap);
    let id = doc.add_object(annotation);
    let d = doc.get_dictionary_mut(page).unwrap();
    d.set("Annots", Object::Array(vec![Object::Reference(id)]));
    d.get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Pattern", patterns);

    let raw = Tracer::new(&doc).page(page);
    let original: String = raw
        .glyphs
        .iter()
        .filter_map(|g| char::from_u32(g.code))
        .collect();
    assert_eq!(original, "TileBodyComment");
    assert_eq!(plain(&rawdict::translation_page(&raw, false)), "Body");
    let body = Tracer::for_translation(&doc).page(page);
    assert_eq!(body.glyphs.len(), "TileBody".len());
    assert_eq!(plain(&rawdict::translation_page(&body, false)), "Body");
    let drop = (4..8).collect();
    let erased = redact::erase_glyphs(&mut doc, page, drop).unwrap();
    assert_eq!(erased.glyphs.len(), body.glyphs.len());
    assert_eq!(erased.skipped_drops, 0);
}

#[test]
fn visibility_keeps_stream_indices_and_leaves_clips_in_place() {
    let (mut doc, page) = fixture(
        br"
        q BT /F 12 Tf 20 370 Td 3 Tr (Search) Tj ET Q
        q /Zero gs BT /F 12 Tf 20 340 Td (Fill) Tj ET Q
        q /Zero gs BT /F 12 Tf 20 310 Td 1 Tr (Stroke) Tj ET Q
        q /Zero gs BT /F 12 Tf 20 280 Td 2 Tr (Both) Tj ET Q
        q BT /F 12 Tf 20 250 Td 4 Tr (ClipFill) Tj ET Q
        q BT /F 12 Tf 20 220 Td 5 Tr (ClipStroke) Tj ET Q
        q BT /F 12 Tf 20 190 Td 6 Tr (ClipBoth) Tj ET Q
        q BT /F 12 Tf 20 160 Td 7 Tr (Stencil) Tj ET 0 0 320 400 re f Q
        q /Outline gs BT /F 12 Tf 20 130 Td 2 Tr (Outline) Tj ET Q
        BT /F 12 Tf 20 100 Td (Visible) Tj ET
        q 140 30 30 30 re W n BT /F 12 Tf 20 40 Td (Outside) Tj ET Q",
    );
    let trace = Tracer::new(&doc).page(page);
    let shown = rawdict::translation_visibility(&trace);
    assert_eq!(shown.len(), trace.glyphs.len());
    for ink in [true, false] {
        let blocks = rawdict::translation_layer(&trace, &shown, ink);
        assert_eq!(plain(&blocks), "OutlineVisible");
    }
    assert_eq!(
        plain(&rawdict::ocr_search_layer(&trace)),
        "SearchOutlineVisible"
    );
    let drop = shown
        .iter()
        .enumerate()
        .filter_map(|(n, visible)| visible.then_some(n))
        .collect();
    let result = redact::erase_glyphs(&mut doc, page, drop).unwrap();
    assert_eq!(result.glyphs.len(), trace.glyphs.len());
    assert_eq!(result.skipped_drops, 0);
    let remaining = Tracer::new(&doc).page(page);
    let raw: String = remaining
        .glyphs
        .iter()
        .filter_map(|g| char::from_u32(g.code))
        .collect();
    assert_eq!(
        raw,
        "SearchFillStrokeBothClipFillClipStrokeClipBothStencilOutside"
    );
}

#[test]
fn edited_actual_text_never_substitutes_hidden_words_or_leaves_a_tail() {
    let (mut doc, page) = fixture(
        br"
        /Span << /MCID 3 /Lang (en) /#41ctualText (Collapsed) >> BDC
          BT /F 12 Tf 20 350 Td (Visible    words) Tj ET
        EMC
        /Span /P BDC BT /F 12 Tf 20 320 Td (Public) Tj ET EMC
        /Span << /ActualText (SECRET) >> BDC BT /F 12 Tf 20 290 Td (public) Tj ET EMC
        /Span /P BDC BT /F 12 Tf 20 260 Td (Kept) Tj ET EMC",
    );
    let trace = Tracer::new(&doc).page(page);
    assert_eq!(trace.metatext.len(), 4);
    assert_eq!(
        plain(&rawdict::translation_page(&trace, false)),
        "VisiblewordsPublicpublicKept"
    );
    let drop = (0.."Visible    wordsPublicpublic".len()).collect();
    redact::erase_glyphs(&mut doc, page, drop).unwrap();
    let content = String::from_utf8(doc.get_page_content(page)).unwrap();
    for keep in ["/MCID 3", "/Lang (en)", "/MCID 11", "/Span /P BDC"] {
        assert!(content.contains(keep), "{content}");
    }
    assert_eq!(content.matches("/Span /P BDC").count(), 1);
    assert!(!content.contains("Collapsed") && !content.contains("SECRET"));
    let remaining = Tracer::new(&doc).page(page);
    assert_eq!(remaining.metatext.len(), 1);
    assert_eq!(remaining.metatext[0].text, "Named alternative");
    assert_eq!(plain(&rawdict::translation_page(&remaining, false)), "Kept");
}

#[test]
fn editing_a_form_invalidates_only_its_own_replacement_text_and_parent() {
    let (mut doc, page) = fixture(
        br"
        /Span << /ActualText (First) >> BDC /Inner Do EMC
        q 1 0 0 1 0 100 cm /Span << /ActualText (Second) >> BDC /Inner Do EMC Q",
    );
    let mut form = Dictionary::new();
    form.set("Type", Object::Name(b"XObject".to_vec()));
    form.set("Subtype", Object::Name(b"Form".to_vec()));
    form.set(
        "BBox",
        Object::Array([0, 0, 300, 100].map(Object::Integer).to_vec()),
    );
    let mut forms = Dictionary::new();
    forms.set(
        "Inner",
        doc.add_object(Stream::new(
            form,
            br"/Span << /ActualText (Inner) >> BDC BT /F 12 Tf 20 40 Td (Word) Tj ET EMC".to_vec(),
        )),
    );
    doc.get_dictionary_mut(page)
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("XObject", forms);
    let trace = Tracer::new(&doc).page(page);
    assert_eq!(trace.metatext.len(), 4);
    redact::erase_glyphs(&mut doc, page, (0..4).collect()).unwrap();
    let after = Tracer::new(&doc).page(page);
    assert_eq!(plain(&rawdict::translation_page(&after, false)), "Word");
    assert_eq!(
        after.metatext.iter().map(|s| &*s.text).collect::<Vec<_>>(),
        ["Second", "Inner"]
    );
}
