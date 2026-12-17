"""One document at a time; no scientific imports in the control process."""
import json
import os
import queue
import secrets
import subprocess
import sys
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from .storage import file_identity
from .native_jobs import NativeQueue, core, transition
from .exports import Exports
from .call_history import CallHistory
from .paper_glossary import PaperGlossary


def chinese_stage(stage):
    text = stage.lower()
    for token, label in (("parse pdf", "解析 PDF"), ("scanned", "检查扫描页"), ("layout", "分析页面布局"), ("table", "分析表格"), ("paragraph", "整理段落"), ("formula", "识别公式与样式"), ("term", "提取术语"), ("translat", "翻译正文"), ("typeset", "排版译文"), ("font", "整理字体"), ("save", "生成 PDF"), ("create", "生成 PDF"), ("merge", "合并输出")):
        if token in text: return label
    return "处理文档"


def worker_command(settings, *, restored=False):
    """Preview payloads opt in by shipping a marker beside the pinned worker.
    Choose once before any model request. Never retry a paid job on another engine.
    """
    legacy = [sys.executable, "-u", "-m", "pdf2zh_next.desktop.worker", "--translate"]
    here = Path(__file__).resolve().parent
    preview = here / "rust-preview"
    if not (preview / "enabled").is_file() or preview.is_symlink():
        return legacy
    tr = settings["translation"]
    pdf = settings["pdf"]
    service = settings.get("translate_engine_settings") or {}
    # Existing per-paper glossary, CSV and term extraction behavior is mandatory.
    extract = not tr.get("no_auto_extract_glossary")
    separate = settings.get("term_extraction_engine_settings")
    if ((extract and ((separate and separate != service) or tr.get("term_qps") or tr.get("term_pool_max_workers")))
            or (tr.get("glossaries") and not restored)
            or tr.get("save_auto_extracted_glossary") or tr.get("rpc_doclayout")
            or pdf.get("watermark_output_mode") != "no_watermark"):
        return legacy
    worker = preview / "pdfmath-brayer.exe"
    if (worker.is_file() and not worker.is_symlink()
            and service.get("translate_engine_type") == "OpenAICompatible"
            and service.get("openai_compatible_model") and service.get("openai_compatible_api_key")
            and service.get("openai_compatible_base_url")
            and tr.get("lang_in") == "en" and tr.get("lang_out") == "zh-CN"
            and not tr.get("primary_font_family") and not tr.get("custom_system_prompt")
            and ((pdf.get("no_mono") is True and pdf.get("no_dual") is False)
                 or (pdf.get("no_mono") is False and type(pdf.get("no_dual")) is bool
                     and (preview / "native-mono-enabled").is_file()))
            and not any(pdf.get(k) for k in (
                "pages", "use_alternating_pages_dual", "dual_translate_first", "enhance_compatibility",
                "max_pages_per_part", "only_include_translated_page", "ocr_workaround",
                "auto_enable_ocr_workaround", "skip_scanned_detection", "skip_clean",
                "formular_font_pattern", "formular_char_pattern", "split_short_lines",
                "disable_rich_text_translate", "skip_formula_offset_calculation",
                "no_merge_alternating_line_numbers", "no_remove_non_formula_lines"))
            and pdf.get("non_formula_line_iou_threshold", .9) == .9
            and pdf.get("figure_table_protection_threshold", .9) == .9):
        from urllib.parse import urlsplit

        url = urlsplit(service["openai_compatible_base_url"])
        if (url.hostname and not (url.username or url.password or url.query or url.fragment)
                and not url.path.rstrip("/").endswith("/chat/completions")
                and (url.scheme == "https" or (url.scheme == "http"
                     and url.hostname in {"127.0.0.1", "localhost", "::1"}))):
            return [str(worker)]
    if extract or restored:
        return legacy
    # 0.8.2 explicitly ignores the old RapidOCR table option.
    if (not pdf.get("translate_table_text", True)
            and all((preview / name).is_file() for name in (
                "rust-il-ready", "babeldoc/__init__.py", "babeldoc/_rust_il.pyd",
                "pymupdf/__init__.py", "pymupdf/_extra.pyd", "pymupdf/_mupdf.pyd",
                "pymupdf/mupdfcpp64.dll", "pymupdf-1.26.7.dist-info/METADATA"))):
        return [*legacy, "--rust-il"]
    return legacy


class Engine:
    def __init__(self, home, store):
        self.home = Path(home)
        self.store = store
        self.exports = Exports(store)
        self.calls = CallHistory(self.home)
        self.executor = NativeQueue() if core() else ThreadPoolExecutor(max_workers=1, thread_name_prefix="desktop-document")

    def submit(self, ident, settings, policy):
        def observed(future):
            try: future.result()
            except Exception: self.store.fail(ident,"任务启动或状态保存失败，请检查磁盘空间与运行环境。")
        try:self.executor.submit(self.run, ident, settings, policy).add_done_callback(observed)
        except Exception:
            self.store.fail(ident,"服务正在停止，任务未启动，请重试。")
            raise

    def cancel(self, ident):
        task = self.store.cancel(ident)
        if task["status"] == "cancelled" and isinstance(self.executor, NativeQueue):
            self.executor.discard(ident)
        return task

    def save_outputs(self, ident, options):
        # The job stays active until each copy is checked and its receipt persisted.
        # Disk IO must not hold the store lock or block progress on the UI thread.
        problem = ""
        try:
            self.exports.save(
                ident, options["export_dir"],
                str(uuid.uuid5(uuid.NAMESPACE_URL, "pdfmathtranslate:auto:" + ident)),
                alongside=options.get("save_mode") == "source", automatic=True,
            )
        except (ValueError, OSError, KeyError, RuntimeError):
            problem = "自动保存未完成。请检查目录权限、路径长度和剩余空间，或更换目录保存。译文仍在暂存目录。"
        self.store.update(
            ident, persist=True, status="done", saving=False, export_error=problem,
            stage="自动保存未完成" if problem else "已保存", message=problem or "译文已保存",
            progress=100, finished_at=time.time(),
        )

    def run(self, ident, settings, policy):
        if not self.store.start(ident): return
        task = self.store.get(ident)
        child = None
        messages = queue.Queue(maxsize=128)
        drained = threading.Event()
        stop_io = threading.Event()
        cancel_input = threading.Event()
        close_input = threading.Event()
        nonce = secrets.token_hex(24)
        prefix = "PDF2ZH_EVENT "+nonce+" "
        finished = None
        failure = None
        cancelled = False
        progress_closed = None
        try:
            # Look up here, not at enqueue time: the previous queued task can
            # produce the first usable glossary while this request is waiting.
            paper = PaperGlossary.for_task(self.home, task)
            reused = paper.restore(ident) if paper else None
            extraction_complete = True
            if reused:
                glossary, scope = reused
                # Keep the frozen request unmodified for retries and export.
                settings = {**settings, "translation": {
                    **settings["translation"], "no_auto_extract_glossary": True,
                    "glossaries": str(glossary),
                }}
                self.store.update(ident, persist=True, glossary_reused=True, glossary_scope=scope,
                                  stage="复用论文术语表", message="已加载本篇论文词表，跳过重复提取")
            command = worker_command(settings, restored=bool(reused))
            environment = None
            if len(command) == 1:
                environment = os.environ.copy()
                runtime = Path(__file__).resolve().parents[2] / "onnxruntime/capi/onnxruntime.dll"
                environment.update(PDF2ZH_NO_BRIEF="1", PDF2ZH_TERMS="0" if settings["translation"]["no_auto_extract_glossary"] else "1",
                                   PDF2ZH_NO_BATCH="0",
                                   PDF2ZH_ORT_DYLIB=str(runtime),
                                   RAYON_NUM_THREADS=str(policy["local_compute_threads"]))
            child = subprocess.Popen(command, env=environment, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, encoding="utf-8", creationflags=0x08000000 if os.name == "nt" else 0)
            started=time.monotonic();last_event=started;engine_started=False
            def write_input():
                try:
                    child.stdin.write(json.dumps({"settings": settings, "file": task["file_path"], "policy": policy, "event_nonce": nonce})+"\n");child.stdin.flush()
                    while not close_input.wait(.1):
                        if cancel_input.is_set():child.stdin.write("cancel\n");child.stdin.flush();break
                    close_input.wait()
                except (OSError,ValueError):pass
                finally:
                    try:child.stdin.close()
                    except OSError:pass
            threading.Thread(target=write_input,daemon=True).start()
            def collect():
                try:
                    while not stop_io.is_set():
                        line = child.stdout.readline(65536)
                        if not line: break
                        if not line.endswith("\n"):
                            while line and not line.endswith("\n"): line = child.stdout.readline(65536)
                            continue
                        if not line.startswith(prefix): continue
                        try: value = json.loads(line[len(prefix):])
                        except ValueError: continue
                        while not stop_io.is_set():
                            try:messages.put(value,timeout=.2);break
                            except queue.Full:pass
                finally:drained.set()
            threading.Thread(target=collect, daemon=True).start()
            while child.poll() is None or not drained.is_set() or not messages.empty():
                current = self.store.get(ident)
                if current["cancel_requested"]:
                    cancelled = True
                    cancel_input.set()
                    try: child.wait(5)
                    except subprocess.TimeoutExpired: child.kill()
                    break
                if progress_closed is not None and time.monotonic()-progress_closed>30:
                    failure="工作进程结束超时，暂存产物已保留，请重试。";child.kill();break
                if not engine_started and time.monotonic()-started>120 or time.monotonic()-last_event>300:
                    failure="引擎启动或响应超时，请检查服务设置后重试。";child.kill();break
                try: event = messages.get(timeout=0.2)
                except queue.Empty: continue
                last_event=time.monotonic()
                if event is None:
                    progress_closed=time.monotonic()
                    close_input.set()
                    continue
                kind = event.get("type")
                if kind == "model_call":
                    if event.get("status") == "error":
                        extraction_complete = False
                    options = task["options"]
                    separate_terms = event.get("kind") == "terminology"
                    channel = options.get("term_credential_provider") if separate_terms else None
                    self.calls.append("terminology" if separate_terms else "translation", channel or options.get("channel_name", ""),
                                      event.get("model") or ("" if separate_terms else options.get("engine", {}).get("model", "")),
                                      event, ident, task["filename"])
                elif kind == "startup": self.store.update(ident, persist=True, stage=event["stage"], message=event["stage"])
                elif kind == "finish":
                    finished = event["outputs"]
                    extraction_complete &= event.get("extraction_complete") is True
                elif kind == "error": failure = event.get("error", "翻译失败，请检查设置。")
                elif kind in {"progress_start", "progress_update", "progress_end"}:
                    engine_started=True
                    stage = chinese_stage(event.get("stage", ""))
                    finalizing = stage in {"生成 PDF", "合并输出", "整理字体", "排版译文"}
                    self.store.update(ident, phase="finalizing" if finalizing else "running", stage=stage, message=stage, progress=max(0, min(99, float(event.get("overall_progress") or 0))))
            close_input.set()  # release the cancellation listener before interpreter teardown
            try: child.wait(5)
            except subprocess.TimeoutExpired: child.kill(); child.wait(3)
            outputs = {}
            if finished and not failure and not cancelled and child.returncode==0:
                allowed=(self.home/"work/outputs"/ident).resolve()
                options=self.store.get(ident)['options']
                if reused:
                    finished["glossary"] = str(glossary)
                for kind,name in finished.items():
                    if kind=='dual' and options.get('no_dual') or kind=='mono' and options.get('no_mono') or kind=='glossary' and options.get('auto_term_extraction') is False:continue
                    path=Path(name).resolve()
                    if kind not in {"dual","mono","glossary"} or not path.is_relative_to(allowed) or not path.is_file():raise ValueError("引擎输出路径无效")
                    outputs[kind]={"path":str(path),"output_revision":1,**file_identity(path)}
                if not outputs:raise ValueError("翻译引擎未生成输出")
                required={kind for kind,flag in (('dual','no_dual'),('mono','no_mono')) if flag in options and not options[flag]}
                if not required.issubset(outputs):raise ValueError('翻译引擎没有生成全部勾选的 PDF 类型')
            saving = False
            with self.store.lock:
                current = self.store.get(ident)
                cancelled = cancelled or current["cancel_requested"]
                decision = transition(3, current, finished and not failure and child.returncode == 0,
                                      current["options"].get("auto_export") is True)
                if cancelled or decision == 4:
                    self.store.update(ident, persist=True, status="cancelled", stage="已取消", message="任务与工作进程已回收", finished_at=time.time())
                elif decision in (6, 7):
                    saving = decision == 6
                    if saving:
                        self.store.update(ident, persist=True, phase="finalizing", saving=True,
                                          stage="正在保存译文", message="正在校验保存文件", progress=99, outputs=outputs)
                    else:
                        self.store.update(ident, persist=True, status="done", phase="finalizing", stage="翻译完成 · 待保存", message="产物已生成，请保存到所选目录", progress=100, outputs=outputs, finished_at=time.time())
                else:
                    self.store.update(ident, persist=True, status="failed", stage="翻译失败", error=failure or "工作进程未正常完成，请检查服务、资源与 PDF 后重试。", message="可按原配置重试", worker_exit=child.returncode, worker_finish_received=bool(finished), finished_at=time.time())
            if saving:
                self.save_outputs(ident, options)
            if paper and not reused and extraction_complete and not cancelled and "glossary" in outputs:
                paper.remember(outputs["glossary"])
        except Exception:
            if child is not None and child.poll() is None: child.kill(); child.wait(3)
            self.store.fail(ident,"无法完成翻译或保存任务状态，请检查磁盘空间、资源与服务配置。")
        finally:
            stop_io.set();close_input.set()
            if child is not None:
                drained.wait(2)
                child.stdout.close()

    def close(self):
        with self.store.lock:active=[t["id"] for t in self.store.state["tasks"].values() if t["status"] in {"queued","running"}]
        for ident in active:
            try:self.store.cancel(ident)
            except OSError:self.store.fail(ident,"服务已退出，任务中断且状态尚未写入磁盘。")
        self.executor.shutdown(wait=True,cancel_futures=True)
        self.calls.close()
