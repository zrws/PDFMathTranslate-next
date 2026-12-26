"""Local Marian EN→ZH benchmark translator. Never sends document contents to a service."""

import json
import os
import re
import threading
import time
from pathlib import Path

import numpy as np
import onnxruntime as ort
import sentencepiece as sp

ROOT = Path(os.environ["PDFMATH_BENCH_ROOT"]).resolve()


class Opus:
    name = "opus-local"
    lang_in = "en"
    lang_out = "zh-CN"
    model = "opus-mt-en-zh"

    def __init__(self, *, use_disk_cache=True):
        root = ROOT / "models"
        self.sp = sp.SentencePieceProcessor(
            model_proto=(root / "source.spm").read_bytes()
        )
        self.v = json.loads((root / "vocab.json").read_text(encoding="utf8"))
        self.rev = {v: k for k, v in self.v.items()}
        self.lock = threading.RLock()
        opts = ort.SessionOptions()
        opts.intra_op_num_threads = 2
        opts.inter_op_num_threads = 1
        opts.add_session_config_entry("session.intra_op.allow_spinning", "0")
        self.enc = ort.InferenceSession(
            str(root / "encoder_model_quantized.onnx"), opts
        )
        self.dec = ort.InferenceSession(
            str(root / "decoder_model_merged_quantized.onnx"), opts
        )
        self.state = [
            v.name for v in self.dec.get_inputs() if v.name.startswith("past_key")
        ]
        self.log = ROOT / "sentences.jsonl" if use_disk_cache else None
        self.cache = {}
        if self.log and self.log.exists():
            for l in self.log.read_text(encoding="utf8").splitlines():
                k, v = json.loads(l)
                self.cache[k] = v
        self.calls = 0
        self.hits = 0
        self.time = 0
        self.gate = threading.Semaphore(2)

    def infer(self, source):
        ids = [self.v.get(s, 1) for s in self.sp.encode(source, out_type=str)]
        if len(ids) > 395:
            k = source.rfind(" ", 0, len(source) // 2)
            if k <= 1:
                k = len(source) // 2
            return self.infer(source[:k]) + self.infer(source[k:])
        x = np.array([ids + [0]], dtype=np.int64)
        mask = np.ones_like(x)
        hidden = self.enc.run(None, {"input_ids": x, "attention_mask": mask})[0]
        past = {key: np.zeros((1, 8, 0, 64), np.float32) for key in self.state}
        out = []
        continuations = {}
        current = 65000
        for step in range(min(460, 3 * len(ids) + 12)):
            res = self.dec.run(
                None,
                dict(
                    input_ids=np.array([[current]], np.int64),
                    encoder_attention_mask=mask,
                    encoder_hidden_states=hidden,
                    use_cache_branch=np.array([step > 0], bool),
                    **past,
                ),
            )
            # Standard no_repeat_ngram_size=4. Mask repeated continuations
            # before greedy selection so decoding can continue through EOS.
            logits = res[0][0, -1, :65000]
            prefix = tuple(out[-3:])
            if banned := continuations.get(prefix):
                logits[list(banned)] = -np.inf
            current = int(logits.argmax())
            if current == 0:
                break
            if len(prefix) == 3:
                continuations.setdefault(prefix, set()).add(current)
            out.append(current)
            for k, v in zip(self.state, res[1:]):
                if step == 0 or ".decoder." in k:
                    past[k] = v
        decoded = "".join(self.rev.get(token, "") for token in out)
        return decoded.replace("▁", " ").replace("<unk>", "").strip()

    def part(self, source):
        source = source.strip()
        if not re.search(r"[a-zA-Z]{2,}", source):
            return source
        if source in self.cache:
            self.hits += 1
            return self.cache[source]
        with self.gate:
            t = time.perf_counter()
            val = self.infer(source) or source
            with self.lock:
                self.time += time.perf_counter() - t
                self.calls += 1
                self.cache[source] = val
                if self.log:
                    with self.log.open("a", encoding="utf8") as f:
                        f.write(json.dumps([source, val], ensure_ascii=False) + "\n")
        return val

    def translate(self, text, **kw):
        return self.translate_math_runs(text, None)

    def translate_math_runs(self, text, term):
        # OPUS has no placeholder vocabulary. Keep the full paragraph intact
        # for normal providers and only split in this local segment adapter.
        parts = re.split(r"(\{v\d+\}|</?style[^>]*>)", text)
        output = []
        for i, part in enumerate(parts):
            if i % 2:
                output.append(part)
                continue
            context = int(i > 0) | (2 if i + 1 < len(parts) else 0)
            if i >= 2 and re.search(r"\breplace\s*$", parts[i - 2], re.IGNORECASE):
                context |= 4
            value = term(part.strip(), context) if term else None
            output.append(value or self.part(part))
        return "".join(output)

    def do_llm_translate(self, *a, **k):
        raise NotImplementedError

    def get_formular_placeholder(self, i):
        return "{v" + str(i) + "}", r"{\s*v\s*" + str(i) + r"\s*}"

    def get_rich_text_left_placeholder(self, i):
        return f"<style id='{i}'>", rf"<\s*style\s*id\s*=\s*'\s*{i}\s*'\s*>"

    def get_rich_text_right_placeholder(self, i):
        return "</style>", r"<\s*\/\s*style\s*>"

    def __str__(self):
        return self.name
