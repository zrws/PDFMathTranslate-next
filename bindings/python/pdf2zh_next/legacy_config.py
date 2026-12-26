"""Only loaded when an application explicitly needs a BabelDOC object."""

from pathlib import Path

from .high_level import SubprocessError, _split_glossary_paths
from .native_translator import NativeTranslator


def make_config(settings, file: Path):
    try:
        from babeldoc.format.pdf.translation_config import (
            TranslationConfig,
            WatermarkOutputMode,
        )
        from babeldoc.glossary import Glossary
    except ModuleNotFoundError as exc:
        raise ImportError(
            "The low-level create_babeldoc_config API requires the optional "
            "pdf2zh-next-native[babeldoc] dependency. The Rust translation "
            "APIs do not require it."
        ) from exc

    tr = settings.translation
    pdf = settings.pdf.model_dump()
    pages_per_part = pdf.pop("max_pages_per_part")
    pdf["split_strategy"] = (
        TranslationConfig.create_max_pages_per_part_split_strategy(pages_per_part)
        if pages_per_part
        else None
    )
    pdf["watermark_output_mode"] = WatermarkOutputMode(pdf["watermark_output_mode"])
    pdf["merge_alternating_line_numbers"] = not pdf.pop(
        "no_merge_alternating_line_numbers"
    )
    pdf["remove_non_formula_lines"] = not pdf.pop("no_remove_non_formula_lines")
    if pdf.pop("translate_table_text"):
        from babeldoc.docvision.table_detection.rapidocr import RapidOCRModel

        pdf["table_model"] = RapidOCRModel()
    glossaries = [
        Glossary.from_csv(Path(path), target_lang_out=tr.lang_out)
        for path in _split_glossary_paths(tr.glossaries)
    ]
    # BabelDOC also exposes a manual term translator. Its constructor silently
    # substitutes the body translator when given None. Keep the configured
    # route available on this one pipe without enabling extraction on the PDF.
    separate_terms = settings.term_extraction_engine_settings is not None and (
        settings.term_extraction_engine_settings != settings.translate_engine_settings
        or (tr.term_qps or tr.qps) != tr.qps
    )
    connection_settings = settings
    if separate_terms and tr.no_auto_extract_glossary:
        connection_settings = settings.model_copy(
            update={
                "translation": tr.model_copy(update={"no_auto_extract_glossary": False})
            }
        )
    body = NativeTranslator(connection_settings)
    try:
        terms = None
        if body._connection.terms:
            terms = NativeTranslator(
                settings, _connection=body._connection, _terms=True
            )
        elif separate_terms:
            raise SubprocessError("The configured terminology provider is unavailable.")
        return TranslationConfig(
            translator=body,
            input_file=file,
            lang_in=tr.lang_in,
            lang_out=tr.lang_out,
            doc_layout_model=None,
            output_dir=tr.output,
            debug=settings.basic.debug,
            qps=tr.qps,
            min_text_length=tr.min_text_length,
            report_interval=settings.report_interval,
            custom_system_prompt=tr.custom_system_prompt,
            glossaries=glossaries or None,
            pool_max_workers=tr.pool_max_workers,
            auto_extract_glossary=not tr.no_auto_extract_glossary and terms is not None,
            primary_font_family=tr.primary_font_family,
            save_auto_extracted_glossary=tr.save_auto_extracted_glossary,
            term_extraction_translator=terms,
            term_pool_max_workers=tr.term_pool_max_workers,
            **pdf,
        )
    except BaseException:
        body.close()
        raise
