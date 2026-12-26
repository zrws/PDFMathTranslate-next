//! Font classification for explicit desktop patterns. Name matching follows
//! BabelDOC 0.6.2, format/pdf/document_il/utils/formular_helper.py,
//! is_formulas_font (BabelDOC contributors, AGPL-3.0). The upstream Brayer
//! defaults use a different, broader list of common prose faces.
use aho_corasick::AhoCorasick;
use regex::Regex;
use std::sync::OnceLock;

fn contains_any(cache: &'static OnceLock<AhoCorasick>, words: &[&str], font: &str) -> bool {
    cache
        .get_or_init(|| AhoCorasick::new(words).expect("static font names"))
        .is_match(font)
}

/// The PDF parser already returns decoded PostScript font names. A subset
/// prefix belongs to the embedding PDF, not to the typeface.
pub(super) fn matches(name: &str, override_pattern: &Regex) -> bool {
    let font = name.rsplit('+').next().unwrap_or_default().trim();
    if font.is_empty() {
        return false;
    }
    static MATH: OnceLock<AhoCorasick> = OnceLock::new();
    static PROSE: OnceLock<AhoCorasick> = OnceLock::new();
    // Specific math fonts take priority over both prose exceptions and a
    // user expression (e.g. XCharter-Math also contains XCharter).
    #[rustfmt::skip]
    const MATH_NAMES: &[&str] = &[
        "Asana", "MiriamMonoCLM-BookOblique", "Miriam Mono CLM", "Logix",
        "AeBonum", "AeMRoman", "AePagella", "AeSchola", "Concrete",
        "LatinModernMathCompanion", "RalphSmithsFormalScriptCompanion",
        "Ralph Smiths Formal Script Companion", "TeX Gyre Bonum Companion",
        "Erewhon", "Euler-Math", "Euler Math", "FiraMath-Regular", "Fira Math",
        "Garamond-Math", "GFSNeohellenicMath", "KpMath", "Lete Sans Math",
        "LeteSansMath", "Linux Libertine O", "LibertinusMath-Regular",
        "Libertinus Math", "LatinModernMath-Regular", "Latin Modern Math",
        "Luciole", "NewCM", "NewComputerModern", "OldStandard-Math",
        "STIXMath-Regular", "STIX Math", "STIXTwoMath-Regular", "STIX Two Math",
        "TeXGyreBonumMath", "TeX Gyre Bonum Math", "TeXGyreDejaVuMath",
        "TeX Gyre DejaVu Math", "TeXGyrePagellaMath", "TeX Gyre Pagella Math",
        "TeXGyreScholaMath", "TeX Gyre Schola Math", "TeXGyreTermesMath",
        "TeX Gyre Termes Math", "XCharter-Math", "XCharter Math",
        "XITSMath", "XITS Math", "IBMPlexMath", "IBM Plex Math",
    ];
    if contains_any(&MATH, MATH_NAMES, font) {
        return true;
    }
    #[rustfmt::skip]
    const PROSE_PREFIXES: &[&str] = &[
        "BLKFort", "Cambria", "EUAlbertina", "NimbusRomNo9L", "GlosaMath",
        "URWPalladioL", "Arial", "SegoeUI", "CMTT9", "CMSL10", "CMTI10",
        "CMTT10", "CMTI12", "CMR12", "MeridienLTStd", "Calibri", "STIXMathJax_Main",
    ];
    #[rustfmt::skip]
    const PROSE_NAMES: &[&str] = &[
        "NewBaskerville", "FranklinGothic", "PalatinoItalCOR", "ITCSymbolStd",
        "PlantinStd", "DJ5EscrowCond", "ExchangeBook", "DJ5Exchange", "Times",
        "PalatinoLTStd", "EhrhardtMT", "HardingText", "GraphikNaturel",
        "HelveticaNeue", "GoudyOldStyleT", "Symbol", "ScalaSansLF", "ScalaLF",
        "ScalaSansPro", "PetersburgC", "ColiseumC", "Gantari", "OptimaLTStd",
        "CronosPro", "ACaslon", "Frutiger", "BrandonGrotesque", "FairfieldLH",
        "CaeciliaLTStd", "Whitney", "Mercury", "SabonLTStd", "AnonymousPro",
        "SabonLTPro", "ArnoPro", "CharisSIL", "MSReference", "CourierNewPS",
        "XCharter", "GillSans", "Perpetua", "GEInspira", "AGaramond", "BMath",
        "MSTT", "Bookinsanity", "ScalySans", "Code2000", "Minion", "JansonTextLT",
        "MathPack", "Macmillan", "NimbusSan", "Mincho", "Amerigo", "MSGloriolaIIStd",
        "LinLibertine", "txsys",
    ];
    if PROSE_PREFIXES.iter().any(|prefix| font.starts_with(prefix))
        || font
            .strip_prefix("CMSS")
            .is_some_and(|suffix| !suffix.is_empty())
        || font
            .split_once("CMU")
            .is_some_and(|(_, suffix)| !suffix.is_empty())
        || contains_any(&PROSE, PROSE_NAMES, font)
    {
        return false;
    }
    // Match from offset zero, like Python re.match. Reuse the validated
    // expression instead of re-compiling it inside a global lock per span.
    override_pattern.find(font).is_some_and(|m| m.start() == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_font_guard_uses_the_python_precedence() {
        let selected = Regex::new(r"Courier|Helvetica|Consolas").unwrap();
        assert!(matches("ABCDEF+ Courier ", &selected));
        assert!(matches("Helvetica", &selected));
        assert!(matches("XCharter-Math", &selected));
        assert!(matches("XITSMath", &selected));
        assert!(!matches("AdobeCourier", &selected));
        assert!(!matches("CourierNewPSMT", &selected));
        assert!(!matches("HelveticaNeue", &selected));
        assert!(!matches("Calibri", &Regex::new(".*").unwrap()));
    }
}
