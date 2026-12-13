"""Reuse only validated automatic terms belonging to this paper and translation profile."""
import csv
import hashlib
import io
import json
import re
from dataclasses import dataclass
from pathlib import Path

from .protected_config import owned_path
from .storage import atomic_json, file_identity, fingerprint

MAX_CSV = 8 * 1024 * 1024
CACHE_ERRORS = (OSError, ValueError, csv.Error, RecursionError)


def _valid_csv(data, language):
    if not data or len(data) > MAX_CSV or b"\0" in data:
        return False
    rows = csv.DictReader(io.StringIO(data.decode("utf-8-sig"), newline=""), strict=True)
    if rows.fieldnames not in (["source", "target"], ["source", "target", "tgt_lng"]):
        return False
    found = False
    for row in rows:
        source, target = row["source"], row["target"]
        if None in row or not source or not target or not source.strip() or not target.strip():
            return False
        # The locked extractor only accepts terms under 100 characters.
        if len(source) >= 100:
            return False
        lang = (row.get("tgt_lng") or "").strip().lower().replace("_", "-")
        if lang and lang != language.lower().replace("_", "-"):
            return False
        found = True
    return found


@dataclass(frozen=True)
class PaperGlossary:
    home: Path
    profile: str
    pages: str
    language: str

    @classmethod
    def for_task(cls, home, task):
        options = task["options"]
        snapshot = options.get("settings_snapshot") or {}
        tr = snapshot.get("translation") or {}
        sha = task.get("file_sha256", "")
        if (
            not options.get("auto_term_extraction")
            or not tr or tr.get("no_auto_extract_glossary") or tr.get("ignore_cache")
            or tr.get("glossaries") or options.get("glossary_fingerprints")
            or not re.fullmatch(r"[0-9a-f]{64}", sha)
        ):
            return None
        try:
            # An old task may point to an upload edited since it was imported.
            if file_identity(task["file_path"])["sha256"] != sha:
                return None
        except OSError:
            return None

        # Use the credential-free frozen profile. Output choices, save location and
        # execution limits do not affect term extraction. Bump the schema if the
        # locked extractor, prompt or CSV contract changes.
        pdf = dict(snapshot.get("pdf") or {})
        pages = re.sub(r"\s+", "", pdf.pop("pages", None) or options.get("pages") or "")
        for key in ("no_dual", "no_mono", "dual_translate_first", "use_alternating_pages_dual",
                    "watermark_output_mode", "only_include_translated_page"):
            pdf.pop(key, None)
        profile = fingerprint({
            "schema": 1, "paper": sha, "from": options["lang_in"], "to": options["lang_out"],
            "engine": snapshot.get("term_extraction_engine_settings") or snapshot.get("translate_engine_settings"),
            "layout": pdf, "min_text_length": tr.get("min_text_length"),
            "rpc_doclayout": tr.get("rpc_doclayout"), "prompt": tr.get("custom_system_prompt"),
        })
        return cls(Path(home), profile, pages, options["lang_out"])

    def _entry(self, pages):
        key = fingerprint([self.profile, pages])
        return owned_path(self.home, self.home / ".cache/pdf2zh/paper-glossaries" / f"{key}.json")

    def restore(self, ident):
        """Create a task-owned CSV so later cache changes cannot alter saved results."""
        for pages in (("", self.pages) if self.pages else ("",)):
            try:
                entry = self._entry(pages)
                if entry.stat().st_size > 2 * MAX_CSV:
                    continue
                from .native_jobs import core, restore_csv
                if core():
                    data = restore_csv(entry.read_bytes(), entry.stem, self.language)
                    if not data or not _valid_csv(data, self.language):
                        continue
                else:
                    record = json.loads(entry.read_text(encoding="utf-8"))
                    if not isinstance(record, dict) or record.get("key") != entry.stem:
                        continue
                    text = record.get("csv")
                    if not isinstance(text, str):
                        continue
                    data = text.encode("utf-8")
                    if hashlib.sha256(data).hexdigest() != record.get("sha256") or not _valid_csv(data, self.language):
                        continue
                # Same glossary name as BabelDOC's own automatic glossary, including
                # when the body translator builds its prompt and translation cache key.
                target = owned_path(self.home, self.home / "work/outputs" / ident / "auto_extracted_glossary.csv")
                if "," in str(target) or ";" in str(target):  # legacy CSV paths are delimiter-separated
                    return None
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as stream:
                    stream.write(data)
                return target, "selection" if pages else "document"
            except CACHE_ERRORS:
                continue  # Missing, stale or unreadable entries must never stop translation.
        return None

    def remember(self, output):
        """Only called after the task and all selected PDF outputs have committed."""
        try:
            source = owned_path(self.home, output["path"])
            with source.open("rb") as stream:
                data = stream.read(MAX_CSV + 1)
            if hashlib.sha256(data).hexdigest() != output["sha256"] or not _valid_csv(data, self.language):
                return
            entry = self._entry(self.pages)
            atomic_json(entry, {"key": entry.stem, "sha256": output["sha256"], "csv": data.decode("utf-8")})
        except CACHE_ERRORS:
            return  # This is an optional cache. The original task CSV remains exportable.
