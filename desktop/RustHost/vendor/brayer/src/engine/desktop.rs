//! Read-only job options for the native pdf2zh worker. Each worker handles a
//! single document and is then reclaimed, including all font and model caches.
use super::formula_rule::FormulaRule;
use std::sync::OnceLock;

pub type Predict = fn(
    crate::vision::ImageView<'_>,
) -> Result<Vec<crate::vision::LayoutBox>, super::errors::BridgeError>;

pub struct Options {
    pub predict: Option<Predict>,
    pub threads: usize,
    pub lang_in: String,
    pub lang_out: String,
    pub min_length: usize,
    pub primary_font: String,
    pub tables: bool,
    pub rich_text: bool,
    pub image_ocr: bool,
    pub title_context: bool,
    pub ocr_workaround: bool,
    pub formula_font: Option<FormulaRule>,
    pub formula_char: Option<FormulaRule>,
    pub short_line_factor: Option<f32>,
    pub merge_line_numbers: bool,
    pub remove_lines: bool,
    pub line_threshold: f32,
    pub figure_threshold: f32,
    pub formula_offset: bool,
    pub extract_terms: bool,
    pub layout_rpc: Option<super::layout_rpc::LayoutRpc>,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

pub static JOB: OnceLock<Options> = OnceLock::new();

pub fn options() -> Option<&'static Options> {
    JOB.get()
}

/// The raw text pass has no layout, table geometry or formula markers.
/// When the user requests filtering, feed the terminology channel only
/// the exact first-wave paragraphs already admitted for translation.
pub fn terms_after_layout() -> bool {
    options().is_some_and(|job| {
        !job.tables
            || job.formula_font.is_some()
            || job.formula_char.is_some()
            || job.layout_rpc.is_some()
    })
}

pub fn threads(max: usize) -> usize {
    options().map_or(max, |job| job.threads.clamp(1, max.max(1)))
}

/// Names match the SHA3-locked BabelDOC assets shared with the previous
/// desktop installation. Use the destination language to select CJK variants.
pub fn font_name(lang: &str, serif: bool, bold: bool) -> String {
    let lang = lang.to_lowercase().replace('_', "-");
    let language = lang.split('-').next().unwrap_or("");
    let primary = options().map_or("", |job| job.primary_font.as_str());
    let serif = match primary {
        "serif" => true,
        "sans-serif" => false,
        _ => serif,
    };
    let family = if serif { "Serif" } else { "Sans" };
    let weight = if bold { "Bold" } else { "Regular" };
    let region = match language {
        "zh" | "cmn" | "yue" => match lang.as_str() {
            "zh-tw" | "zh-hant" | "zh-hant-tw" | "zh-mo" => "TW",
            "zh-hk" | "zh-hant-hk" | "yue" => "HK",
            _ => "CN",
        },
        "ja" | "jp" => "JP",
        "ko" | "kr" => "KR",
        _ => "",
    };
    if !region.is_empty() {
        if primary == "script" {
            return match region {
                "JP" => "KleeOne-Regular.ttf",
                "KR" => "MaruBuri-Regular.ttf",
                "TW" | "HK" => "LXGWWenKaiTC-Regular.1.520.ttf",
                _ => "LXGWWenKaiGB-Regular.1.520.ttf",
            }
            .to_string();
        }
        return format!("SourceHan{family}{region}-{weight}.ttf");
    }
    if matches!(
        language,
        "en" | "fr"
            | "de"
            | "es"
            | "pt"
            | "it"
            | "nl"
            | "ru"
            | "el"
            | "pl"
            | "cs"
            | "uk"
            | "sv"
            | "fi"
            | "no"
            | "da"
            | "ro"
            | "bg"
            | "tr"
            | "hu"
            | "vi"
            | "id"
            | "ms"
            | "ca"
            | "sk"
            | "sl"
            | "hr"
            | "et"
            | "lt"
            | "lv"
            | "af"
            | "is"
            | "eu"
            | "gl"
            | "la"
            | "sw"
    ) {
        let style = if primary == "script" {
            if bold { "BoldItalic" } else { "Italic" }
        } else {
            weight
        };
        format!("Noto{family}-{style}.ttf")
    } else {
        format!("GoNotoKurrent-{weight}.ttf")
    }
}
