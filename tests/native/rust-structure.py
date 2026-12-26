"""Check conditional PDF layers, links, labels and text visibility.

Pass a native --bin, an isolated --home with the basic resources and an empty
--out directory. PyMuPDF reads both the independently authored fixture and the
final documents. The only translator is a local child recording its stdin.
Use --with-ocr when the isolated home also has the three OCR assets.
"""

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import threading
from pathlib import Path


def capture(path):
    request = sys.stdin.read()
    with path.open("a", encoding="utf-8") as stream:
        print(request, file=stream)
    text = re.sub(r"Useful\s+visible", "Edited visible", request)
    print(re.sub("observations", "findings", text, flags=re.IGNORECASE))


def fixture(path, base_off):
    import pymupdf as pdf

    with pdf.open() as doc:
        hidden = doc.add_ocg("Hidden draft", on=False)
        active = doc.add_ocg("Visible diagram", on=True)
        membership = doc.set_ocmd(ocgs=[active, hidden], policy="AllOn")
        catalog = doc.pdf_catalog()
        doc.xref_set_key(
            catalog, "OCProperties/D/Order", f"[[(Review) {hidden} 0 R {active} 0 R]]"
        )
        if base_off:
            doc.xref_set_key(catalog, "OCProperties/D/BaseState", "/OFF")
            doc.xref_set_key(catalog, "OCProperties/D/OFF", "[]")
        doc.xref_set_key(hidden, "AppData", "<< /Comment (source-only-graph) >>")
        for i in range(4):
            page = doc.new_page(width=320, height=480)
            page.insert_text(
                (30, 45), f"Useful visible text for page {i + 1}", fontsize=12
            )
            page.insert_text(
                (30, 120), "HIDDEN DRAFT IN LOWER LAYER", fontsize=12, oc=hidden
            )
            page.draw_rect(
                (30, 155, 190, 181), color=(1, 0, 0), fill=(1, 0, 0), oc=hidden
            )
            page.insert_text((30, 260), "VISIBLE DIAGRAM", fontsize=14, oc=active)
            page.insert_text(
                (30, 300), "RESTRICTED MEMBERSHIP", fontsize=12, oc=membership
            )
            page.draw_rect((90, 200, 125, 224), color=(0, 0, 1), fill=(0, 0, 1))
            if i == 3:
                page.set_cropbox(pdf.Rect(10, 6, 310, 467))
        bookmarks = [[1, "First page", 1]]
        for i in range(1, len(doc)):
            target = {
                "kind": pdf.LINK_GOTO,
                "page": i,
                "to": pdf.Point(90, 200),
                "zoom": 1.5,
            }
            doc[0].insert_link(
                {**target, "from": pdf.Rect(28, 30 * i, 180, 30 * i + 15)}
            )
            bookmarks.append([1, f"Blue square {i}", i + 1, target])
        doc[0].insert_link(
            {
                "kind": pdf.LINK_URI,
                "from": pdf.Rect(28, 186, 180, 196),
                "uri": "https://example.invalid/layer",
            }
        )
        doc.set_toc(bookmarks)
        doc.set_page_labels(
            [
                {"style": "r", "startpage": 0, "firstpagenum": 1},
                {"style": "D", "startpage": 1, "prefix": "A-", "firstpagenum": 7},
            ]
        )
        for i in range(1, len(doc)):
            doc[i].set_rotation(90 * i)
        doc.save(path, deflate=True)


def run_worker(args, root, source, pages, alternating, *, visibility=False, scan=False):
    log = root / "translator.txt"
    command = shlex.join(
        [sys.executable, str(Path(__file__).resolve()), "--capture", str(log)]
    )
    settings = {
        "basic": {},
        "translation": {
            "output": str(root),
            "lang_in": "en",
            "lang_out": "de",
            "ignore_cache": True,
            "qps": 8,
            "pool_max_workers": 1,
            "min_text_length": 5,
            "no_auto_extract_glossary": True,
        },
        "pdf": {
            "pages": pages,
            "max_pages_per_part": 1,
            "skip_scanned_detection": not scan,
            "auto_enable_ocr_workaround": scan,
            "watermark_output_mode": "no_watermark",
            "use_alternating_pages_dual": alternating,
            "dual_translate_first": alternating,
            "only_include_translated_page": alternating,
        },
        "translate_engine_settings": {
            "translate_engine_type": "CLITranslator",
            "clitranslator_command": command,
        },
    }
    if visibility:
        settings["pdf"].update(
            no_remove_non_formula_lines=True, translate_table_text=True
        )
    payload = {
        "file": str(source),
        "event_nonce": "a" * 48,
        "settings": settings,
        "policy": {
            "tier": "eco",
            "local_compute_threads": 1,
            "api_inflight_limit": 1,
            "api_qps_cap": 8,
        },
    }
    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("PDF2ZH_", "OPENAI_"))
    }
    if os.environ.get("PDF2ZH_ORT_DYLIB"):
        env["PDF2ZH_ORT_DYLIB"] = os.environ["PDF2ZH_ORT_DYLIB"]
    env.update(
        HOME=str(args.home), PDF2ZH_HOME=str(args.home), NO_PROXY="", no_proxy=""
    )
    for proxy in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
        env[proxy] = env[proxy.lower()] = "http://127.0.0.1:9"
    events = []
    with (
        (root / "worker.err").open("w", encoding="utf-8") as err,
        subprocess.Popen(
            [args.bin, "worker"],
            env=env,
            text=True,
            encoding="utf-8",
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=err,
        ) as proc,
    ):
        timeout = threading.Timer(300, proc.kill)
        timeout.start()
        try:
            proc.stdin.write(json.dumps(payload) + "\n")
            proc.stdin.flush()
            for line in proc.stdout:
                if line.startswith("PDF2ZH_EVENT "):
                    events.append(json.loads(line.split(" ", 2)[2]))
        finally:
            timeout.cancel()
    (root / "events.json").write_text(json.dumps(events, indent=2), encoding="utf-8")
    assert proc.returncode == 0 and any(e and e["type"] == "finish" for e in events), (
        events[-3:]
    )
    requests = log.read_text(encoding="utf-8")
    if not visibility and not scan:
        assert "Useful visible" in requests and "VISIBLE DIAGRAM" in requests, requests
    assert not re.search(r"\b(?:HIDDEN|RESTRICTED)\b", requests, re.IGNORECASE), (
        requests
    )
    return requests


def close(actual, x, y):
    assert abs(actual.x - x) < 0.05 and abs(actual.y - y) < 0.05, (actual, x, y)


def verify(source, path, order, mode):
    import pymupdf as pdf

    if reader := shutil.which("pdftotext"):
        text = subprocess.check_output([reader, "-enc", "UTF-8", path, "-"], timeout=30)
        assert b"HIDDEN" not in text and b"RESTRICTED" not in text, (path, text)

    with pdf.open(source) as src, pdf.open(path) as out:
        step = 2 if mode == "alternating" else 1
        sides = 2 if mode == "spread" else 1
        assert len(out) == len(order) * step, (path, len(out), order, step)
        layers = out.get_ocgs()
        assert len(layers) == 2, layers
        names = {v["name"]: v["on"] for v in layers.values()}
        assert names == {"Hidden draft": False, "Visible diagram": True}, names
        assert (
            "Review" in out.xref_get_key(out.pdf_catalog(), "OCProperties/D/Order")[1]
        )
        for ref in layers:
            assert out.xref_get_key(ref, "AppData")[0] == "null"
        # PyMuPDF 1.25 may itself show AllOn content when any member
        # is enabled. Check the actual membership graph and the translator
        # request independently of that viewer-specific behavior.
        memberships = set()
        for page in out:
            # Check reachable resources only. Compact PDFs may have free
            # object numbers, and a spread has separate Form XObjects.
            found = set()
            for ref in [page.xref, *(form[0] for form in page.get_xobjects())]:
                kind, props = out.xref_get_key(ref, "Resources/Properties")
                if kind == "xref":
                    props = out.xref_object(int(props.split()[0]))
                for n in re.findall(r"(\d+)\s+\d+\s+R", props):
                    if out.xref_get_key(int(n), "Type") == ("name", "/OCMD"):
                        found.add(int(n))
            assert found, (path, page.number)
            memberships.update(found)
        for ref in memberships:
            assert out.xref_get_key(ref, "P") == ("name", "/AllOn")
            groups = out.xref_get_key(ref, "OCGs")[1]
            assert {int(v) for v in re.findall(r"(\d+)\s+\d+\s+R", groups)} == set(
                layers
            )
        toc = {r[1]: r for r in out.get_toc(False)}
        for _, title, n, detail in src.get_toc(False):
            if n - 1 not in order:
                assert title not in toc
                continue
            chapter = toc[title]
            assert chapter[2] == order.index(n - 1) * step + 1, chapter
            close(chapter[3]["to"], detail["to"].x, detail["to"].y)
            assert abs(chapter[3]["zoom"] - detail["zoom"]) < 0.001
        for position, original in enumerate(order):
            previous = src[original]
            for copy in range(step):
                page = out[position * step + copy]
                assert page.get_label() == previous.get_label(), (
                    path,
                    page.number,
                    page.get_label(),
                    previous.get_label(),
                )
                assert page.rect.width == previous.rect.width * sides
                assert page.rect.height == previous.rect.height
                text = page.get_text()
                assert "HIDDEN DRAFT" not in text, (path, text)
                assert ("RESTRICTED MEMBERSHIP" in text) == (
                    "RESTRICTED MEMBERSHIP" in previous.get_text()
                ), (path, text)
                if position == 0 and (step == 1 or copy == 0):
                    assert "Edited visible" in text, (path, text)
                pix = page.get_pixmap(annots=False)
                for side in range(sides):
                    for x, y, expected in [
                        (64, 165, (255, 255, 255)),
                        (110, 210, (0, 0, 255)),
                    ]:
                        pt = (
                            pdf.Point(x - previous.cropbox.x0, y - previous.cropbox.y0)
                            * previous.rotation_matrix
                        )
                        pixel = pix.pixel(
                            round(pt.x + side * previous.rect.width), round(pt.y)
                        )
                        assert pixel == expected, (path, page.number, side, pt, pixel)
                if original != 0:
                    continue
                links = page.get_links()
                web = [link for link in links if link["kind"] == pdf.LINK_URI]
                assert len(web) == sides and all(
                    link["uri"] == "https://example.invalid/layer" for link in web
                )
                gotos = [link for link in links if link["kind"] == pdf.LINK_GOTO]
                assert len(gotos) == (len(order) - 1) * sides, gotos
                for ref in previous.get_links():
                    if ref["kind"] != pdf.LINK_GOTO or ref["page"] not in order:
                        continue
                    target = order.index(ref["page"]) * step + copy
                    actual = sorted(
                        (v for v in gotos if v["page"] == target),
                        key=lambda v: v["from"].x0,
                    )
                    assert len(actual) == sides, (path, target, gotos)
                    for side, v in enumerate(actual):
                        offset = side * src[ref["page"]].rect.width
                        close(v["to"], ref["to"].x + offset, ref["to"].y)
                        close(
                            v["from"].tl,
                            ref["from"].x0 + side * previous.rect.width,
                            ref["from"].y0,
                        )
        print(f"PASS {path} ({len(out)} pages, {len(layers)} layer switches)")


def visibility_fixture(path):
    import pymupdf as pdf

    with pdf.open() as doc:
        page = doc.new_page(width=440, height=555)

        def line(row, text, **style):
            page.insert_text((30, 38 + row * 43), text, fontsize=12, **style)
            return page.get_contents()[-1]

        line(0, "Useful visible text above the masks.")
        line(1, "HIDDEN stencil without paint.", render_mode=7)
        stencil = line(2, "HIDDEN mask paints a shape.", render_mode=7)
        stream = doc.xref_stream(stencil)
        assert b"ET" in stream
        # A later text object still has the stencil's outline clip. It lies
        # outside that outline, despite its normal rendering mode.
        under_mask = (
            b"ET\n0.8 0 0 rg 0 0 440 555 re f\n"
            b"BT /helv 12 Tf 0 Tr 30 340 Td (HIDDEN under a stencil.) Tj ET\n"
        )
        doc.update_stream(stencil, stream.replace(b"ET", under_mask, 1))
        line(3, "HIDDEN unrelated search layer.", render_mode=3)
        line(4, "HIDDEN fully transparent text.", fill_opacity=0)
        for row, mode in enumerate((4, 5, 6), start=5):
            line(row, f"Clip mode {mode} must be preserved.", render_mode=mode)

        def wrap(row, text, prop):
            ref = line(row, text)
            doc.update_stream(
                ref, b"/Span " + prop + b" BDC\n" + doc.xref_stream(ref) + b"\nEMC\n"
            )

        wrap(
            8,
            "Useful    visible    text    with    gaps.",
            b"<< /ActualText (Useful visible text with gaps.) >>",
        )
        wrap(
            9,
            "Useful visible public line.",
            b"<< /MCID 3 /ActualText (SECRET visible public line.) >>",
        )
        kind, res = doc.xref_get_key(page.xref, "Resources")
        assert kind == "xref", (kind, res)
        doc.xref_set_key(
            int(res.split()[0]),
            "Properties/Alt",
            "<< /MCID 4 /ActualText (SECRET replacement for a shared name.) >>",
        )
        wrap(10, "Useful visible tagged material.", b"/Alt")
        # The first glyph at every position is invisible. Exact source
        # redaction must select the painted occurrence, not the search layer.
        duplicate = "Useful visible duplicated text."
        line(11, duplicate, render_mode=3)
        line(11, duplicate)
        page.add_freetext_annot((30, 530, 310, 550), "HIDDEN private annotation.")
        doc.save(path, deflate=True)


def verify_visibility(args):
    import pymupdf as pdf

    root = args.out / "visibility"
    root.mkdir(exist_ok=False, parents=True)
    source = root / "visibility.pdf"
    visibility_fixture(source)
    requests = run_worker(args, root, source, "1", False, visibility=True)
    for excluded in ("SECRET", "Clip mode", "under a stencil", "private annotation"):
        assert excluded not in requests, requests
    assert len(re.findall(r"Useful\s+visible", requests)) == 5, requests
    with pdf.open(source) as original, pdf.open(root / "mono.pdf") as mono:
        before, after = original[0], mono[0]
        assert "SECRET" not in after.get_text(), after.get_text()
        for row in range(1, 8):
            y = 38 + row * 43
            clip = pdf.Rect(20, y - 18, 420, y + 8)
            initial = before.get_pixmap(clip=clip, colorspace=pdf.csGRAY).samples
            final = after.get_pixmap(clip=clip, colorspace=pdf.csGRAY).samples
            assert (min(initial) < 160) == (row in (2, 5, 6, 7)), row
            assert initial == final, (row, min(initial), min(final))
        for row in (0, 8, 9, 10, 11):
            y = 38 + row * 43
            text = "".join(
                chr(char[0])
                for span in after.get_texttrace()
                if span["type"] != 3
                and span["opacity"] > 0
                and y - 20 < span["bbox"][1] < y + 6
                for char in span["chars"]
            )
            assert "Edited visible" in text and "Useful" not in text, (row, text)
            if row == 8:
                assert text.count("gaps.") == 1, text
        print("PASS native text clips, transparent layers and ActualText")


def verify_scan(args):
    import pymupdf as pdf

    root = args.out / "searchable-scan"
    root.mkdir(exist_ok=False, parents=True)
    source = root / "searchable.pdf"
    with pdf.open() as doc, pdf.open() as template:
        image = template.new_page(width=360, height=430)
        lines = [
            "These observations improve the data.",
            "These measurements show the effect.",
        ]
        for i, text in enumerate(lines):
            image.insert_text((28, 68 + i * 23), text, fontsize=15)
        page = doc.new_page(width=360, height=430)
        page.insert_image(page.rect, pixmap=image.get_pixmap(dpi=216))
        page.insert_text((28, 68), lines[0], fontsize=15, render_mode=3)
        page.insert_text(
            (28, 91), "HIDDEN unrelated words.", fontsize=15, render_mode=3
        )
        page.insert_text(
            (28, 165), "HIDDEN fully transparent metadata.", fill_opacity=0
        )
        doc.save(source, deflate=True)
    requests = run_worker(args, root, source, "1", False, scan=True)
    for word in ("observations", "measurements"):
        assert word in requests.lower(), requests
    with pdf.open(root / "mono.pdf") as mono:
        assert "findings" in mono[0].get_text().lower(), mono[0].get_text()
    print("PASS searchable scan with unrelated hidden text")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ["--bin", "--home", "--out"]:
        parser.add_argument(arg, type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--with-ocr", action="store_true")
    parser.add_argument("--visibility-only", action="store_true")
    args = parser.parse_args()
    verify_visibility(args)
    if args.with_ocr:
        verify_scan(args)
    if args.visibility_only:
        return
    for name, base_off, pages, order in [
        ("spread", False, "1-2,4", [0, 1, 2, 3]),
        ("alternating", True, "1,3", [0, 2]),
    ]:
        root = args.out / name
        root.mkdir(exist_ok=False, parents=True)
        source = root / "fixture.pdf"
        fixture(source, base_off)
        run_worker(args, root, source, pages, base_off)
        verify(source, root / "mono.pdf", order, "mono")
        verify(source, root / "dual.pdf", order, name)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--capture"]:
        capture(Path(sys.argv[2]))
    else:
        main()
