import copy
import json
import logging
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace

import pytest

from pdf2zh_next.desktop.engine import Engine
from pdf2zh_next.desktop.paper_glossary import PaperGlossary
from pdf2zh_next.desktop.storage import Store, file_identity
from pdf2zh_next.desktop.worker import PrimitivePipe


CSV = 'source,target,tgt_lng\r\n"phase, shift",相移,\r\nvelocity,速度,zh_CN\r\n'.encode("utf-8-sig")


def make_task(home, pages="", content=b"%PDF-1.7 research article"):
    path = home / "paper.pdf"
    path.write_bytes(content)
    return {
        "file_path": str(path), "file_sha256": file_identity(path)["sha256"],
        "options": {
            "lang_in": "en", "lang_out": "zh-CN", "pages": pages,
            "auto_term_extraction": True,
            "settings_snapshot": {
                "translation": {"lang_in": "en", "lang_out": "zh-CN", "qps": 4},
                "pdf": {"pages": pages, "no_dual": False, "no_mono": True},
                "translate_engine_settings": {"model": "model-1", "api_key": None},
            },
        },
    }


def output(home, data=CSV):
    path = home / "first.csv"
    path.write_bytes(data)
    return {"path": str(path), **file_identity(path)}


def test_reuse_after_rename_restart_and_output_changes(tmp_path):
    task = make_task(tmp_path)
    cache = PaperGlossary.for_task(tmp_path, task)
    assert not cache.restore("first")
    original = output(tmp_path)
    cache.remember(original)
    Path(original["path"]).unlink()
    task["file_path"] = str(Path(task["file_path"]).rename(tmp_path / "重命名.pdf"))
    settings = task["options"]["settings_snapshot"]
    settings["pdf"].update(no_dual=True, no_mono=False, watermark_output_mode="no_watermark")
    settings["translation"].update(qps=8, output="other destination")
    after = PaperGlossary.for_task(tmp_path, task)
    path, scope = after.restore("second")
    assert scope == "document"
    assert path.parent == tmp_path / "work/outputs/second"
    assert path.read_bytes() == CSV
    cache.remember(output(tmp_path, CSV.replace(b"velocity", b"accuracy")))
    assert path.read_bytes() == CSV


def test_profile_isolation_and_explicit_glossary_priority(tmp_path):
    task = make_task(tmp_path)
    PaperGlossary.for_task(tmp_path, task).remember(output(tmp_path))
    for section, field, value in [
        ("translation", "glossaries", "existing.csv"),
        ("translation", "ignore_cache", True),
        ("translation", "no_auto_extract_glossary", True),
        ("translation", "custom_system_prompt", "another prompt"),
        ("pdf", "translate_table_text", True),
        ("translate_engine_settings", "model", "another model"),
        (None, "glossary_fingerprints", [{"sha256": "abc"}]),
        (None, "lang_in", "fr"), (None, "lang_out", "de"),
        (None, "auto_term_extraction", False),
    ]:
        changed = copy.deepcopy(task)
        options = changed["options"]
        target = options["settings_snapshot"][section] if section else options
        target[field] = value
        other = PaperGlossary.for_task(tmp_path, changed)
        assert not other or not other.restore(field)
    other = make_task(tmp_path, content=b"%PDF-1.7 different paper")
    assert not PaperGlossary.for_task(tmp_path, other).restore("different")
    assert not PaperGlossary.for_task(tmp_path, task)  # edited after upload


def test_partial_terms_do_not_poison_full_article(tmp_path):
    partial = PaperGlossary.for_task(tmp_path, make_task(tmp_path, "1, 3-5"))
    partial.remember(output(tmp_path))
    assert PaperGlossary.for_task(tmp_path, make_task(tmp_path, "1,3-5")).restore("same")[1] == "selection"
    assert not PaperGlossary.for_task(tmp_path, make_task(tmp_path, "1-7")).restore("different")
    full = PaperGlossary.for_task(tmp_path, make_task(tmp_path))
    assert not full.restore("full")
    full.remember(output(tmp_path, CSV.replace(b"velocity", b"document")))
    path, scope = partial.restore("preferred")
    assert scope == "document"
    assert b"document" in path.read_bytes()


@pytest.mark.parametrize("invalid", [
    b"", b"\xff", b"source,target\n", b"source,target\nword,\n", b"other,fields\nfoo,bar\n",
    b"source,target,tgt_lng\nword,foo,de\n", b'source,target\nword,"unclosed',
    b"source,target\nfoo,bar,extra", b"source,target\nfoo,\x00broken",
])
def test_empty_invalid_and_foreign_language_not_remembered(tmp_path, invalid):
    cache = PaperGlossary.for_task(tmp_path, make_task(tmp_path))
    cache.remember(output(tmp_path, invalid))
    assert not cache.restore("invalid")


def test_damaged_cache_and_output_collisions_fall_back_without_overwrite(tmp_path):
    cache = PaperGlossary.for_task(tmp_path, make_task(tmp_path))
    cache.remember(output(tmp_path))
    entry = next((tmp_path / ".cache/pdf2zh/paper-glossaries").glob("*.json"))
    path, _ = cache.restore("new")
    path.write_bytes(b"existing output")
    assert not cache.restore("new")
    assert path.read_bytes() == b"existing output"
    data = json.loads(entry.read_text(encoding="utf-8"))
    data["csv"] = "source,target\nbad,tampered"
    entry.write_text(json.dumps(data), encoding="utf-8")
    assert not cache.restore("damaged")
    entry.write_text("{", encoding="utf-8")
    assert not cache.restore("truncated")


def test_atomic_publication(tmp_path):
    cache = PaperGlossary.for_task(tmp_path, make_task(tmp_path))
    first = output(tmp_path)
    cache.remember(first)

    def publish_and_read(i):
        cache.remember(first)
        result = cache.restore(str(i))
        if result:
            assert result[0].read_bytes() == CSV

    with ThreadPoolExecutor(4) as pool:
        list(pool.map(publish_and_read, range(10)))
    assert not list((tmp_path / ".cache/pdf2zh/paper-glossaries").glob("*.partial"))
    assert cache.restore("new")[0].read_bytes() == CSV


def test_scan_error_is_actionable_without_forwarding_provider_text():
    events = []
    pipe = PrimitivePipe(SimpleNamespace(send=events.append))
    error = Exception("private response")
    error.original_error = "Scanned PDF detected."
    pipe.send(error)
    assert "OCR" in events[0]["error"]
    assert "private response" not in str(events)


def test_partial_extraction_warning_communicates_no_sensitive_text():
    events = []
    pipe = PrimitivePipe(SimpleNamespace(send=events.append))
    logger = logging.getLogger("test.extraction")
    logger.addFilter(pipe.observe_extraction)
    try:
        logger.warning("private response")
        pipe.send({"type": "finish", "translate_result": SimpleNamespace()})
    finally:
        logger.removeFilter(pipe.observe_extraction)
    assert events == [{"type": "finish", "outputs": {}, "extraction_complete": False}]


# Controlled child exercises real Engine stdin/stdout, Store, task restarts and export identities.
CHILD = r"""
import json
import sys
from pathlib import Path
boot = json.loads(sys.stdin.readline())
tr = boot['settings']['translation']
root = Path(tr['output'])
root.mkdir(parents=True, exist_ok=True)
(root/'dual.pdf').write_bytes(b'%PDF-1.7')
outputs = {'dual': str(root/'dual.pdf')}
if tr.get('no_auto_extract_glossary'):
    assert Path(tr['glossaries']).read_text(encoding='utf-8-sig').endswith('research,translation\n')
else:
    (root/'terms.csv').write_text('source,target\nresearch,translation\n', encoding='utf-8-sig')
    outputs['glossary'] = str(root/'terms.csv')
status = boot['policy']['status']
def send(e):
    print('PDF2ZH_EVENT '+boot['event_nonce']+' '+json.dumps(e), flush=True)
send({'type':'finish', 'outputs':outputs, 'extraction_complete':status!='partial'})
if status=='failed': sys.exit(1)
"""


@pytest.mark.parametrize("status", ["done", "failed", "partial"])
def test_engine_reuses_only_completed_extractions(tmp_path, monkeypatch, status):
    task = make_task(tmp_path)
    spawn = subprocess.Popen
    monkeypatch.setattr(subprocess, "Popen", lambda cmd, **kw: spawn([sys.executable, "-B", "-c", CHILD], **kw))
    file = {"filename": "paper.pdf", "path": task["file_path"], "page_count": 1, "sha256": task["file_sha256"]}
    for key, mode in [("first", status), ("second", "done")]:
        store = Store(tmp_path, tmp_path / "downloads")
        engine = Engine(tmp_path, store)
        try:
            item, _ = store.create(key, key, file, task["options"])
            ident = item["id"]
            settings = copy.deepcopy(task["options"]["settings_snapshot"])
            settings["translation"]["output"] = str(tmp_path / "work/outputs" / ident)
            engine.run(ident, settings, {"status": mode})
            current = store.get(ident)
            assert current["status"] == ("failed" if mode == "failed" else "done")
            assert not settings["translation"].get("glossaries")
        finally:
            engine.close()
    restarted = Store(tmp_path, tmp_path / "downloads")
    public = restarted.public(restarted.get(ident))
    assert public.get("glossary_reused", False) == (status == "done")
    assert public["options"]["auto_term_extraction"]
    assert set(public["outputs"]) == {"dual", "glossary"}
    csv_path = Path(public["outputs"]["glossary"])
    assert csv_path.parent == tmp_path / "work/outputs" / ident
    assert csv_path.name == ("auto_extracted_glossary.csv" if status == "done" else "terms.csv")
    assert "research,translation" in csv_path.read_text(encoding="utf-8-sig")
