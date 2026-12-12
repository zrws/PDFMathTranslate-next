"""Check the staged Rust core and BabelDOC batch retry path without networking."""

import json
import logging
from types import SimpleNamespace as NS
from unittest.mock import Mock

from babeldoc.format.pdf.document_il import il_version_1 as il
from babeldoc.format.pdf.document_il.midend.il_translator import (
    ILTranslator,
    ParagraphTranslateTracker,
)
from babeldoc.format.pdf.document_il.midend.il_translator_llm_only import (
    ILTranslatorLLMOnly,
)
from babeldoc.format.pdf.document_il.midend.paragraph_finder import ParagraphFinder
from pdf2zh_next.desktop import native_engine, native_reading


def batch(response):
    cfg = NS(
        raise_if_cancelled=lambda: None,
        add_formula_placehold_hint=False,
        disable_same_text_fallback=False,
    )
    obj = object.__new__(ILTranslatorLLMOnly)
    obj.translation_config = cfg
    obj.total_count = obj.ok_count = obj.fallback_count = 0
    obj.calc_token_count = lambda t: 5
    obj._build_llm_prompt = lambda **kwargs: kwargs["json_input_str"]
    obj.translate_engine = NS(llm_translate=Mock(return_value=json.dumps(response)))
    obj.il_translator = Mock()
    paragraphs = [
        NS(unicode=t, layout_label="text", debug_id=i)
        for i, t in enumerate(["skip", "one", "two"])
    ]
    obj.il_translator.pre_translate_paragraph.side_effect = lambda p, *_: (
        (None, None)
        if p.unicode == "skip"
        else (p.unicode, ILTranslator.TranslateInput(p.unicode, []))
    )
    targets = []
    obj.il_translator.post_translate_paragraph.side_effect = (
        lambda p, tracker, source, v: targets.append((p.unicode, v))
    )
    retries = []
    executor = NS(
        submit=lambda fn, p, page, *a, **kw: retries.append((p.unicode, page))
    )
    tracker = Mock()
    group = NS(
        pages=[10, 11, 12],
        paragraphs=paragraphs,
        trackers=[ParagraphTranslateTracker() for _ in paragraphs],
    )
    obj.translate_paragraph(group, pbar=tracker, executor=executor)
    assert all(isinstance(p.unicode, str) for p in paragraphs)
    assert tracker.advance.call_count + len(retries) == 3
    return targets, retries, obj.translate_engine.llm_translate.call_args.args[0]


def batches():
    first = {"id": 0, "output": "甲"}
    last = {"id": "1", "output": "乙"}
    targets, retries, request = batch([last, first])
    assert targets == [("two", "乙"), ("one", "甲")] and not retries
    assert [row["input"] for row in json.loads(request)] == ["one", "two"]
    assert len(request) < len(json.dumps(json.loads(request), indent=2))
    targets, retries, _ = batch([first, {"id": 1, "output": None}])
    assert targets == [("one", "甲")] and retries == [("two", 12)]
    for key in [-1, 0, "0", "01", True, 1.0, 2, {}, None]:
        targets, retries, _ = batch([first, {"id": key, "output": "乙"}])
        assert not targets and retries == [("one", 11), ("two", 12)], key
    assert batch([first])[:2] == ([], [("one", 11), ("two", 12)])


def line_plan(core):
    p = il.PdfParagraph(layout_label="plain text", layout_id=1)
    seq = []
    for i in range(4):
        for x, word in [(25, "Apples"), (215, "Oranges")]:
            for j, c in enumerate(word):
                a = x + 6 * j
                y = 400 - 14 * i
                box = il.Box(a, y, a + 6, y + 10)
                char = il.PdfCharacter(
                    pdf_style=il.PdfStyle(font_id="R", font_size=10),
                    char_unicode=c,
                    box=box,
                    visual_bbox=il.VisualBbox(box=box),
                    vertical=False,
                )
                seq.append(il.PdfParagraphComposition(pdf_character=char))
    p.pdf_paragraph_composition = seq
    finder = object.__new__(ParagraphFinder)
    finder.translation_config = NS(native_math=core, ocr_workaround=False)
    assert len(native_reading.lines(core, p, {"R"}, set())) == 1
    p.layout_label = "table_cell"
    assert len(native_reading.lines(core, p, set(), set())) == 1
    p.layout_label = "text"
    groups = native_reading.plan_lines(finder, p, set(), lambda: "test", set())
    assert len(groups) == 2 and groups[0].box.x2 < groups[1].box.x
    assert core.column_blocks == 1
    for group, word in zip(groups, ["Apples", "Oranges"], strict=True):
        assert len(group.pdf_paragraph_composition) == 4
        for line in group.pdf_paragraph_composition:
            assert "".join(c.char_unicode for c in line.pdf_line.pdf_character) == word
    p.pdf_paragraph_composition = seq
    p.vertical = True
    assert native_reading.lines(core, p, set(), set()) is None
    p.vertical = False
    finder.translation_config.ocr_workaround = True
    assert native_reading.plan_lines(finder, p, set(), lambda: None, set()) is None


def corrections(core):
    cfg = NS(
        native_math=core, lang_in="en", lang_out="zh-cn", custom_system_prompt=None
    )
    tr = NS(translation_config=cfg, _cached_glossaries=[])

    def fix(src, dst):
        return native_reading.refine_output(
            tr, ILTranslator.TranslateInput(src, []), dst
        )

    assert fix("Lemma 4", "柠檬4") == "引理4"
    assert fix("Lemons in Lemma 2", "柠檬") == "柠檬"
    assert fix("Theorem 2 in number theory", "数字理论") == "数字理论"
    assert fix("A determinant", "决定因素") == "决定因素"
    core.matrix_text = True
    assert (
        fix("By Lemma 1 the determinant is {v1}", "由柠檬1，决定因素为{v1}")
        == "由引理1，行列式为{v1}"
    )
    assert fix("A social determinant", "决定因素") == "决定因素"
    assert fix("Lemma 1", "<code>柠檬</code>") == "<code>柠檬</code>"
    assert fix("Lemma 1", "https://example.org/柠檬") == "https://example.org/柠檬"
    cfg.custom_system_prompt = "custom"
    assert fix("Lemma 1", "柠檬1") == "柠檬1"
    cfg.custom_system_prompt = None
    tr._cached_glossaries = ["override"]
    assert fix("Lemma 1", "柠檬1") == "柠檬1"
    tr._cached_glossaries = []
    cfg.lang_out = "ja"
    assert fix("Lemma 1", "柠檬1") == "柠檬1"


def simple_pages(core):
    """Exercise actual fallback and progress with interleaved page classes."""
    from copy import deepcopy

    core.allow_vector = True
    cfg = NS(
        native_math=core,
        debug=False,
        ocr_workaround=False,
        table_model=None,
        raise_if_cancelled=Mock(),
    )
    chars = []
    for i in range(4):
        for j, letter in enumerate("The new project is ready."):
            x, y = 40 + j * 5, 500 - i * 14
            chars.append(
                il.PdfCharacter(
                    box=il.Box(x, y, x + 5, y + 10),
                    pdf_style=il.PdfStyle(font_id="R", font_size=10),
                    char_unicode=letter,
                    vertical=False,
                    xobj_id=-1,
                )
            )
    page = il.Page(
        page_number=0,
        pdf_character=chars,
        pdf_font=[il.PdfFont(font_id="R", name="Helvetica")],
    )
    empty = list
    face = NS(rotation=0, get_images=empty, get_drawings=empty, get_image_info=empty)
    doc = [face] * 6
    pages = [deepcopy(page) for _ in doc]
    for n, item in enumerate(pages):
        item.page_number = n
    pages[1].pdf_character[10].char_unicode = "∑"
    pages[2].pdf_font[0].name = "CMMI10"
    pages[3].pdf_character[5].vertical = True
    doc[4] = NS(
        rotation=0, get_images=empty, get_drawings=lambda: [1], get_image_info=empty
    )
    progress = Mock()
    before = core.vector_pages
    residual = native_reading.vision_pages(cfg, pages, doc, progress)
    assert [p.page_number for p in residual] == [1, 2, 3, 4]
    assert [len(p.page_layout) for p in pages] == [1, 0, 0, 0, 0, 1]
    assert core.vector_pages - before == progress.advance.call_count == 2
    assert cfg.raise_if_cancelled.call_count == len(doc)
    for flag in ("debug", "ocr_workaround", "table_model"):
        setattr(cfg, flag, True)
        assert native_reading.plain_layout(cfg, page, doc) is None
        setattr(cfg, flag, False)
    assert native_reading.plain_layout(cfg, page, [NS(rotation=90)]) is None
    assert (
        native_reading.plain_layout(
            cfg,
            page,
            [
                NS(
                    rotation=0,
                    get_images=empty,
                    get_drawings=empty,
                    get_image_info=lambda: [1],
                )
            ],
        )
        is None
    )


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    dll = native_engine._load()
    assert dll
    core = native_engine.Core(dll)
    line_plan(core)
    simple_pages(core)
    batches()
    corrections(core)
    print("Passed columns, mixed pages, 12 batch scenarios, source and glossary guards")
