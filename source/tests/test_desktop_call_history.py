import asyncio
import json
from concurrent.futures import ThreadPoolExecutor

import httpx
import pytest

from pdf2zh_next.desktop import channels
from pdf2zh_next.desktop.call_history import CallHistory


def test_group_files_across_tasks_before_paging_and_keep_probes_separate(tmp_path):
    db = CallHistory(tmp_path)
    try:
        ids = {"a": "file-one", "b": "file-one", "c": "file-two"}
        for index, task in enumerate(["a", "c", "", "b", "a"]):
            db.append("translation" if task else "test", "渠道", "m",
                      {"started": index, "duration": 12, "status": "error" if index == 3 else "ok"},
                      task, "同名.pdf" if task else "")
        groups = db.by_document(ids, limit=1)["groups"]
        assert [(g["id"], g["tasks"], g["count"], g["failures"]) for g in groups] == [
            ("file-one", 2, 3, 1), ("probes", 0, 1, 0), ("file-two", 1, 1, 0)]
        first = db.by_document(ids, "file-one", limit=2)
        assert [r["id"] for r in first["rows"]] == [5, 4]
        assert [r["id"] for r in db.by_document(ids, "file-one", first["next"])["rows"]] == [1]
        assert [r["id"] for r in db.by_document(ids, "file-one", failures=True)["rows"]] == [4]
        assert db.by_document(ids, "probes")["rows"][0]["kind"] == "test"
    finally:
        db.close()


def test_bounded_history_paginates_filters_and_survives_restart(tmp_path):
    db = CallHistory(tmp_path)
    def append(n):
        db.append("translation", "论文渠道", "model", {"started": n, "status": "error" if n % 2 else "ok",
            "code": "http_401" if n % 2 else "", "duration": 9, "input_tokens": 0, "output_tokens": None,
            "api_key": "never-store-fixture", "body": "private-paper-fixture"}, str(n % 3), "论文.pdf")
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(append, range(12)))
    first_page = db.page(limit=4)
    assert first_page["next"] == 9
    assert [r["id"] for r in db.page(before=9,limit=2)["rows"]] == [8,7]
    # Exercise pruning at the production boundary without 2,000 fsyncs.
    with db.connection() as con:
        con.execute("UPDATE sqlite_sequence SET seq=2010 WHERE name='calls'")
    append(12)
    db.close()
    db = CallHistory(tmp_path)
    try:
        first = db.page(limit=2)
        assert [x["id"] for x in first["rows"]] == [2011,12]
        assert first["rows"][0]["input_tokens"] == 0 and first["rows"][0]["output_tokens"] is None
        assert first["next"] is None
        assert db.page(before=12)["rows"] == []
        append(13)
        assert [r["id"] for r in db.page("1", failures=True)["rows"]] == [2012]
        data = json.dumps(db.page(), ensure_ascii=False)
        assert "never-store-fixture" not in data and "private-paper-fixture" not in data
    finally:
        db.close()


def test_ollama_uses_native_endpoints_and_usage(monkeypatch):
    requests, events = [], []
    def respond(request):
        requests.append(request)
        if request.method == "GET":
            assert not request.content
            return httpx.Response(200,json={"models":[{"name":"local:8b"}]})
        assert json.loads(request.content)["stream"] is False
        return httpx.Response(200,json={"message":{"content":"OK"}, "prompt_eval_count":5,"eval_count":2})
    client=httpx.AsyncClient
    monkeypatch.setattr(httpx,"AsyncClient",lambda **opts:client(transport=httpx.MockTransport(respond),**opts))
    row={"service":"Ollama","base_url":"http://127.0.0.1:11434","model":"local:8b"}
    assert asyncio.run(channels.probe(row,"",True,events.append))["models"] == ["local:8b"]
    asyncio.run(channels.probe(row,"",record=events.append))
    assert [x.url.path for x in requests] == ["/api/tags","/api/chat"]
    assert events[-1]["input_tokens"]==5 and events[-1]["output_tokens"]==2
    assert all(x["status"]=="ok" for x in events)
