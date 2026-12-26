//! Provider-specific language codes. Keep the original language pair on
//! desktop jobs and translate it to the wire format only for each channel.
use anyhow::{Result, bail};

pub(super) fn map(service: &str, language: &str, target: bool) -> Result<String> {
    let code = language.to_ascii_lowercase();
    // Only fold regional Chinese aliases for engines with fixed wire codes.
    // Free-form prompts, user settings and output names retain the full tag.
    let wire = match code.as_str() {
        "zh-hans-cn" => "zh-cn",
        "zh-hant-tw" => "zh-tw",
        "zh-hant-hk" => "zh-hk",
        other => other,
    };
    let result = match (service, wire) {
        ("DeepL", _) => return deepl(wire, target),
        ("QwenMt", _) => qwen(wire)?,
        ("Google", "zh" | "zh-cn") => "zh-CN",
        ("Google", "zh-tw" | "zh-hk") if wire != code => "zh-TW",
        ("Bing" | "Azure", "zh" | "zh-cn" | "zh-hans") => "zh-Hans",
        ("Bing" | "Azure", "zh-hk" | "zh-tw" | "zh-hant") => "zh-Hant",
        ("Bing", "auto") => "en",
        ("TencentMechineTranslation", "zh-cn" | "zh-hans") => "zh",
        ("TencentMechineTranslation", "zh-hk" | "zh-tw" | "zh-hant") => "zh-TW",
        _ => language,
    };
    Ok(result.to_owned())
}

fn deepl(code: &str, target: bool) -> Result<String> {
    let value = match (code, target) {
        ("auto", false) => return Ok("auto".into()),
        ("zh" | "zh-cn" | "zh-hans", true) => "ZH-HANS",
        ("zh-hk" | "zh-tw" | "zh-hant", true) => "ZH-HANT",
        ("zh" | "zh-cn" | "zh-tw" | "zh-hk" | "zh-hans" | "zh-hant", false) => "ZH",
        ("pt" | "pt-br" | "pt-pt", false) => "PT",
        ("pt", true) => "PT-PT",
        ("en", true) => "EN-US",
        ("en" | "en-gb" | "en-us", false) => "EN",
        ("en-us" | "en-gb" | "es-419" | "pt-br" | "pt-pt", true) => code,
        ("no", _) => "NB",
        (
            "ar" | "bg" | "cs" | "da" | "de" | "el" | "es" | "et" | "fi" | "fr" | "he" | "hu"
            | "id" | "it" | "ja" | "ko" | "lt" | "lv" | "nb" | "nl" | "pl" | "ro" | "ru" | "sk"
            | "sl" | "sv" | "th" | "tr" | "uk" | "vi",
            _,
        ) => code,
        _ => bail!("DeepL 不支持所选语言。"),
    };
    Ok(value.to_ascii_uppercase())
}

fn qwen(code: &str) -> Result<&'static str> {
    Ok(match code {
        "auto" => "auto",
        "zh" | "zh-cn" | "zh-tw" | "zh-hk" | "zh-hans" | "zh-hant" => "Chinese",
        "en" | "en-gb" | "en-us" => "English",
        "fr" => "French",
        "de" => "German",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ru" => "Russian",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" | "pt-br" | "pt-pt" => "Portuguese",
        "ar" => "Arabic",
        "nl" => "Dutch",
        "th" => "Thai",
        "vi" => "Vietnamese",
        "tr" => "Turkish",
        "id" => "Indonesian",
        "pl" => "Polish",
        "hi" => "Hindi",
        _ => bail!("Qwen-MT 不支持所选语言。"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_region_aliases_only_change_fixed_wire_codes() -> Result<()> {
        assert_eq!(map("DeepL", "zh-Hant-TW", true)?, "ZH-HANT");
        assert_eq!(map("DeepL", "zh-Hans-CN", false)?, "ZH");
        assert_eq!(map("Azure", "zh-Hant-HK", true)?, "zh-Hant");
        assert_eq!(map("Google", "zh-Hans-CN", true)?, "zh-CN");
        assert_eq!(map("Google", "zh-Hant-TW", true)?, "zh-TW");
        assert_eq!(map("QwenMt", "zh-Hant-HK", true)?, "Chinese");
        assert_eq!(map("OpenAI", "zh-Hant-HK", true)?, "zh-Hant-HK");
        assert_eq!(map("OpenAI", "sr-Latn-RS", true)?, "sr-Latn-RS");
        Ok(())
    }
}
