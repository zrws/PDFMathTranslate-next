//! Regression fixtures are built in memory, without a TeX toolchain or a
//! translation service. They model a paragraph with two inline formulas.
use super::*;
use crate::interp::Tracer;

fn name(value: &str) -> Object {
    Object::Name(value.as_bytes().to_vec())
}

fn rect(values: [i64; 4]) -> Object {
    Object::Array(values.map(Object::Integer).to_vec())
}

fn sample(ops: &[u8]) -> (Document, ObjectId) {
    let mut doc = Document::new();
    let page = edit::new_page(&mut doc, 220., 140.).unwrap();
    let mut font = Dictionary::new();
    font.set("Type", name("Font"));
    font.set("Subtype", name("Type1"));
    font.set("BaseFont", name("Helvetica"));
    let mut fonts = Dictionary::new();
    fonts.set("F", doc.add_object(font));
    let mut alpha = Dictionary::new();
    alpha.set("ca", Object::Real(0.3));
    let mut effects = Dictionary::new();
    effects.set("Tint", doc.add_object(alpha));
    let mut resources = Dictionary::new();
    resources.set("Font", fonts);
    resources.set("ExtGState", effects);
    doc.get_dictionary_mut(page)
        .unwrap()
        .set("Resources", resources);
    doc.change_page_content(page, ops.to_vec()).unwrap();
    (doc, page)
}

fn region(rect: Rect) -> Region {
    Region {
        stamp_source: None,
        rect,
        baseline: rect[3],
        size: 12.,
        chars: Vec::new(),
        ink: Vec::new(),
        at: Vec::new(),
        rules: Vec::new(),
        image_rules: Vec::new(),
        color: [0.; 3],
    }
}

fn pair() -> [Region; 2] {
    [
        region([5., 10., 90., 110.]),
        region([105., 10., 200., 110.]),
    ]
}

fn stamp(doc: &Document, page: ObjectId, pair: &[Region; 2]) -> Trace {
    let mut out = Document::new();
    let target = edit::new_page(&mut out, 220., 140.).unwrap();
    let mut graft = Grafter::new(doc);
    for r in pair {
        graft
            .stamp_page(
                &mut out,
                target,
                r.rect,
                doc,
                r.stamp_source.unwrap_or(page),
                Some(r.rect),
                true,
            )
            .unwrap();
    }
    let bytes = out.save_to_bytes().unwrap();
    let reopened = Document::load_mem(&bytes).unwrap();
    Tracer::for_translation(&reopened).page(target)
}

fn chars(trace: &Trace) -> String {
    trace
        .glyphs
        .iter()
        .filter_map(|g| char::from_u32(g.code))
        .collect()
}

#[test]
fn two_formulas_in_one_paragraph_are_searchable_once() {
    let (mut doc, page) = sample(br"BT /F 12 Tf 20 80 Td [(x) 30 (+1)] TJ 100 0 Td (y+2) Tj ET");
    let mut pair = pair();
    // Like Poppler, a raw glyph trace sees text outside the placement clip.
    assert_eq!(chars(&stamp(&doc, page, &pair)), "x+1y+2x+1y+2");
    let [left, right] = &mut pair;
    assert!(prepare(&mut doc, page, &mut [left, right], &[], &[], |_| None).unwrap());
    assert_ne!(left.stamp_source, right.stamp_source);
    let trace = stamp(&doc, page, &pair);
    assert_eq!(chars(&trace), "x+1y+2");
    let font = trace.glyphs[0].font_id.unwrap();
    assert!(trace.glyphs.iter().all(|g| g.font_id == Some(font)));
}

#[test]
fn crop_rotation_nested_form_rise_and_shear_keep_original_coordinates() {
    let (mut doc, page) = sample(b"/Inner Do");
    let mut form = Dictionary::new();
    form.set("Type", name("XObject"));
    form.set("Subtype", name("Form"));
    form.set("BBox", rect([0, 0, 200, 120]));
    form.set(
        "Matrix",
        Object::Array([1, 0, 0, 1, 7, 13].map(Object::Integer).to_vec()),
    );
    let ops = br"q 2 2 195 114 re W n 0.85 0.1 -0.15 0.9 16 2 cm
        BT /F 15 Tf 85 Tz 3 Ts 0.8 0.6 -0.6 0.8 18 72 Tm (X) Tj
        0 1 -1 0 145 54 Tm (Y) Tj ET Q";
    let mut children = Dictionary::new();
    children.set("Inner", doc.add_object(Stream::new(form, ops.to_vec())));
    let page_dict = doc.get_dictionary_mut(page).unwrap();
    page_dict.set("CropBox", rect([7, 13, 207, 133]));
    page_dict.set("Rotate", 90i64);
    page_dict
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("XObject", children);
    let source = Tracer::for_translation(&doc).page(page);
    assert_eq!(chars(&source), "XY");
    let mut pair = pair();
    for (r, g) in pair.iter_mut().zip(&source.glyphs) {
        r.at.push((
            round_tenth_i32(g.x as f32),
            round_tenth_i32(g.y as f32),
            char::from_u32(g.code).unwrap(),
        ));
    }
    let [a, b] = &mut pair;
    assert!(prepare(&mut doc, page, &mut [a, b], &[], &[], |_| None).unwrap());
    for (r, want) in pair.iter().zip(&source.glyphs) {
        let out = Tracer::for_translation(&doc).page(r.stamp_source.unwrap());
        assert_eq!(out.size, source.size);
        assert_eq!(out.glyphs.len(), 1);
        let actual = &out.glyphs[0];
        assert_eq!(
            (actual.font_id, actual.raw_code),
            (want.font_id, want.raw_code)
        );
        for (x, y) in actual
            .matrix
            .iter()
            .chain(&actual.scissor)
            .zip(want.matrix.iter().chain(&want.scissor))
        {
            assert!((x - y).abs() < 0.001, "coordinate {x} should be {y}");
        }
    }
}

#[test]
fn composite_stamp_reuses_encoded_bytes_not_unicode_or_cid() {
    let (mut doc, page) = sample(b"BT /F 12 Tf 20 80 Td <0010> Tj 100 0 Td <01A0> Tj ET");
    let mut desc = Dictionary::new();
    desc.set("Type", name("Font"));
    desc.set("Subtype", name("CIDFontType2"));
    desc.set("DW", 1000i64);
    let mut font = Dictionary::new();
    font.set("Type", name("Font"));
    font.set("Subtype", name("Type0"));
    font.set("BaseFont", name("TestMath"));
    let encoding = b"/Identity-H usecmap 2 begincidchar <0010> 43 <01A0> 47 endcidchar";
    let unicode = b"2 beginbfchar <0010> <03C8> <01A0> <2264> endbfchar";
    font.set(
        "Encoding",
        doc.add_object(Stream::new(Dictionary::new(), encoding.to_vec())),
    );
    font.set(
        "ToUnicode",
        doc.add_object(Stream::new(Dictionary::new(), unicode.to_vec())),
    );
    font.set(
        "DescendantFonts",
        Object::Array(vec![Object::Dictionary(desc)]),
    );
    let mut fonts = Dictionary::new();
    fonts.set("F", doc.add_object(font));
    let mut res = Dictionary::new();
    res.set("Font", fonts);
    doc.get_dictionary_mut(page).unwrap().set("Resources", res);
    let mut pair = pair();
    let [a, b] = &mut pair;
    assert!(prepare(&mut doc, page, &mut [a, b], &[], &[], |_| None).unwrap());
    for (r, code) in pair.iter().zip(["<0010>", "<01A0>"]) {
        let stream = doc.get_page_content(r.stamp_source.unwrap());
        assert!(String::from_utf8(stream).unwrap().contains(code));
    }
    assert_eq!(chars(&stamp(&doc, page, &pair)), "ψ≤");
}

#[test]
fn stroke_and_image_mask_rules_stay_in_their_respective_stamps() {
    let (mut doc, page) = sample(b"BT /F 12 Tf 20 80 Td (X) Tj 100 0 Td (Y) Tj ET");
    let (vector, vp) = sample(b"0.6 w 16 74 m 37 74 l S");
    let trace = Tracer::for_translation(&vector).page(vp);
    let paths = crate::draw::drawings(&trace.events, [0., 0., 220., 140.]);
    let mask = ([118., 66., 138., 66.4], [0.2, 0.3, 0.5], 0.8);
    let [mut a, mut b] = pair();
    assert!(
        prepare(
            &mut doc,
            page,
            &mut [&mut a, &mut b],
            &[&paths[0]],
            &[mask],
            |_| None
        )
        .unwrap()
    );
    let drawings = |r: &Region| {
        let trace = Tracer::for_translation(&doc).page(r.stamp_source.unwrap());
        assert_eq!(trace.glyphs.len(), 1);
        crate::draw::drawings(&trace.events, [0., 0., 220., 140.])
    };
    let left = drawings(&a);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].rect, paths[0].rect);
    assert_eq!(left[0].width, paths[0].width);
    let right = drawings(&b);
    assert_eq!(right.len(), 1);
    assert_eq!(right[0].rect, mask.0);
    assert_eq!(right[0].fill, Some(mask.1));
    assert_eq!(right[0].fill_opacity, Some(mask.2));
}

#[test]
fn reject_unsafe_effects_before_creating_any_stamp() {
    for op in [
        "1 0 0 rg",
        "/Tint gs",
        "0 0 m 100 140 l 210 0 l h W n",
        "BT /F 12 Tf 7 Tr 10 40 Td (clip) Tj ET",
        "/Span << /ActualText (semantic text) >> BDC",
        "0 0 10 12 re f",
    ] {
        let end = if op.ends_with("BDC") { "EMC" } else { "" };
        let ops = format!(
            "BT /F 12 Tf 20 80 Td (X) Tj ET q {op} BT /F 12 Tf 120 80 Td (Y) Tj ET {end} Q"
        );
        let (mut doc, page) = sample(ops.as_bytes());
        let old = doc.get_page_content(page);
        let [mut a, mut b] = pair();
        assert!(
            !prepare(&mut doc, page, &mut [&mut a, &mut b], &[], &[], |_| None).unwrap(),
            "{op}"
        );
        assert_eq!(doc.get_pages().len(), 1);
        assert_eq!(doc.get_page_content(page), old);
        assert_eq!((a.stamp_source, b.stamp_source), (None, None));
    }
}

#[test]
fn private_fraction_recovers_numerator_without_repeating_the_line_above() {
    // Emulate a detached numerator that was deliberately retained on the
    // stripped page. The line above overlaps the recovered vertical strip.
    let (mut doc, page) = sample(b"BT /F 7 Tf 20 90 Td (A) Tj 0 -10 Td (B) Tj 0 13 Td (Z) Tj ET");
    let mut pair = [region([15., 48., 48., 63.]), region([15., 39., 48., 47.8])];
    let [a, z] = &mut pair;
    a.at.push((200, 600, 'B'));
    z.at.push((200, 470, 'Z'));
    let kept = |key| match key {
        (200, 500, 'A') => Some([20., 45., 25., 50.]),
        (200, 600, 'B') => Some([20., 55., 25., 60.]),
        (200, 470, 'Z') => Some([20., 42., 25., 47.]),
        _ => None,
    };
    let bar = ([18., 52., 38., 52.5], [0.; 3], 1.);
    assert!(prepare(&mut doc, page, &mut [a, z], &[], &[bar], kept).unwrap());
    assert!(a.rect[1] <= 44.8 && a.rect[1] > 43.);
    assert_eq!((a.rect[0], a.rect[2], a.rect[3]), (15., 48., 63.));
    assert_ne!(a.stamp_source, z.stamp_source);
    let rendered = stamp(&doc, page, &pair);
    assert_eq!(chars(&rendered), "ABZ");
    assert!(rendered.glyphs[0].scissor[1] <= 45.);
    assert!((rendered.glyphs[0].y - 50.).abs() < 0.001);
}

#[test]
fn private_clip_never_uncovers_unowned_glyphs_or_extends_shared_rules() {
    for crossing in [false, true] {
        let (mut doc, page) = sample(b"BT /F 7 Tf 20 90 Td (A) Tj 8 0 Td (P) Tj 90 0 Td (Z) Tj ET");
        let clip = [15., 48., 48., 63.];
        let [mut a, mut z] = [region(clip), region([110., 39., 150., 65.])];
        let kept = |key| match key {
            (200, 500, 'A') => Some([20., 45., 25., 50.]),
            (280, 500, 'P') if crossing => Some([28., 45., 33., 50.]),
            (1180, 500, 'Z') => Some([118., 45., 123., 50.]),
            _ => None,
        };
        let bar = ([10., 52., 38., 52.5], [0.; 3], 1.);
        let bars = if crossing {
            std::slice::from_ref(&bar)
        } else {
            &[]
        };
        assert!(prepare(&mut doc, page, &mut [&mut a, &mut z], &[], bars, kept).unwrap());
        assert_eq!(a.rect, clip);
    }
}

#[test]
fn math_italic_overhang_uses_only_trailing_padding() {
    let (doc, page) = sample(b"BT /F 10 Tf 20 90 Td (M) Tj ET");
    let mut trace = Tracer::for_stamps(&doc).page(page);
    let g = &mut trace.glyphs[0];
    g.font = "SUBSET+CMMI10".to_owned();
    let clip = region([19.7, 42., 28.3, 52.]);
    let ink = |_| Some([20., 43., 28., 50.]);
    let font_id = g.font_id.unwrap();
    let bounds = private_clip(&clip, &[(&*g, font_id)], &ink);
    assert!((29.0..=29.31).contains(&bounds[2]));
    assert_eq!((bounds[0], bounds[1], bounds[3]), (19.7, 42., 52.));
    // The visible ink of a 12 pt capital P can overhang its advance
    // by more than 10 percent of its 8.76 pt high ink box.
    let cap = region([19.7, 41.54, 27.84, 50.3]);
    g.matrix[0] = 11.955;
    g.matrix[3] = -11.955;
    let visible = private_clip(&cap, &[(&*g, font_id)], &|_| Some([20., 41.84, 27.54, 50.]));
    assert!((1.08..=1.20).contains(&(visible[2] - cap.rect[2])));
    g.matrix[1] = 0.1;
    assert_eq!(private_clip(&clip, &[(&*g, font_id)], &ink), clip.rect);
}

#[test]
fn zero_advance_overlay_keeps_its_diagonal_without_widening_the_clip() {
    let (doc, page) = sample(b"BT /F 12 Tf 20 90 Td (/) Tj ET");
    let mut trace = Tracer::for_stamps(&doc).page(page);
    let g = &mut trace.glyphs[0];
    g.code = 0x0338;
    g.advance = 0.;
    let group = &[(&*g, g.font_id.unwrap())];
    let clip = region([18., 42., 31., 52.]);
    let ink = |_| Some([20., 41.4, 20., 52.6]);
    let bounds = private_clip(&clip, group, &ink);
    assert!(bounds[1] < 41.4 && bounds[3] > 52.6);
    assert_eq!((bounds[0], bounds[2]), (18., 31.));
    let outside = |_| Some([17., 41.4, 17., 52.6]);
    assert_eq!(private_clip(&clip, group, &outside), clip.rect);
}
