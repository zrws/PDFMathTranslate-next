//! Font classification for explicit desktop patterns. Name matching follows
//! BabelDOC 0.6.2, format/pdf/document_il/utils/formular_helper.py,
//! is_formulas_font (BabelDOC contributors, AGPL-3.0). The upstream Brayer
//! defaults use a different, broader list of common prose faces.
use crate::engine::formula_rule::{FormulaRule, RuleError};
use aho_corasick::AhoCorasick;
use std::sync::OnceLock;

fn contains_any(cache: &'static OnceLock<AhoCorasick>, words: &[&str], font: &str) -> bool {
    cache
        .get_or_init(|| AhoCorasick::new(words).expect("static font names"))
        .is_match(font)
}

/// The PDF parser already returns decoded PostScript font names. A subset
/// prefix belongs to the embedding PDF, not to the typeface.
pub(super) fn matches(name: &str, override_pattern: &FormulaRule) -> Result<bool, RuleError> {
    let font = name.rsplit('+').next().unwrap_or_default().trim();
    if font.is_empty() {
        return Ok(false);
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
        return Ok(true);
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
        return Ok(false);
    }
    // Match from offset zero, like Python re.match. Reuse the validated
    // expression instead of re-compiling it inside a global lock per span.
    override_pattern.matches(font)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_font_guard_uses_the_python_precedence() {
        let selected = FormulaRule::new(r"Courier|Helvetica|Consolas").unwrap();
        assert!(matches("ABCDEF+ Courier ", &selected).unwrap());
        assert!(matches("Helvetica", &selected).unwrap());
        assert!(matches("XCharter-Math", &selected).unwrap());
        assert!(matches("XITSMath", &selected).unwrap());
        assert!(!matches("AdobeCourier", &selected).unwrap());
        assert!(!matches("CourierNewPSMT", &selected).unwrap());
        assert!(!matches("HelveticaNeue", &selected).unwrap());
        assert!(!matches("Calibri", &FormulaRule::new(".*").unwrap()).unwrap());
    }

    #[test]
    fn extended_rules_keep_the_generic_name_and_prose_guards() {
        let selected = FormulaRule::new(r"(?i)^(?!.*text).*math").unwrap();
        assert!(matches("ABCDEF+CustomMath", &selected).unwrap());
        assert!(!matches("ABCDEF+CustomMathText", &selected).unwrap());
        assert!(!matches("ABCDEF+ArialMath", &selected).unwrap());
        assert!(matches("ABCDEF+XCharter-Math", &FormulaRule::new("(?!)").unwrap()).unwrap());
        let limited = FormulaRule::new(r"^(a|aa)+\1$").unwrap();
        let text = format!("{}b", "a".repeat(24));
        assert_eq!(matches(&text, &limited), Err(RuleError::MatchLimit));
    }
}
