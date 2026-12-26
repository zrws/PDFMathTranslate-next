//! User formula expressions use Python's re.match convention on one Unicode
//! scalar or one subset-stripped font name. Keep ordinary rules on regex.

use fancy_regex::{Expr, LookAround, RegexInput};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering},
};

const MAX_PATTERN: usize = 64 * 1024;
const MAX_FANCY_PATTERN: usize = 2048;
const MAX_FANCY_INPUT: usize = 1024;
const MAX_BACKTRACKS: usize = 4096;
const MAX_PROGRAM: usize = 1024;
const MAX_REPEAT: usize = 1024;
const MAX_GROUPS: usize = 16;
const MAX_EXPANSION: usize = 4096;
const MAX_CHARACTERS: usize = 512;
const MAX_FONTS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleError {
    Syntax,
    Complexity,
    MatchLimit,
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Syntax => "invalid formula expression",
            Self::Complexity => "formula expression exceeds the size or complexity limit",
            Self::MatchLimit => "formula expression exceeded the matching limit",
        })
    }
}
impl std::error::Error for RuleError {}

impl From<fancy_regex::Error> for RuleError {
    fn from(error: fancy_regex::Error) -> Self {
        use fancy_regex::{CompileError, Error, ParseError};
        match error {
            Error::ParseError(_, ParseError::RecursionExceeded) => Self::Complexity,
            Error::CompileError(cause) => match *cause {
                CompileError::PatternTooComplex => Self::Complexity,
                CompileError::InnerError(e) if e.size_limit().is_some() => Self::Complexity,
                _ => Self::Syntax,
            },
            Error::RuntimeError(_) => Self::MatchLimit,
            _ => Self::Syntax,
        }
    }
}

impl From<RuleError> for super::errors::BridgeError {
    fn from(err: RuleError) -> Self {
        Self::Engine(super::errors::EngineError::new(
            "FormulaRuleLimit",
            err.to_string(),
        ))
    }
}

pub struct FormulaRule(Matcher);

enum Matcher {
    Regular(regex::Regex),
    Extended(Box<Extended>),
}

// Python \Z is the absolute end anchor. For expressions that need the
// compatibility engine, Python's Unicode word class uses letters, numbers
// and underscore. Quote escaped backslashes before converting any escape.
fn python_escapes(pattern: &str, extended: bool) -> Cow<'_, str> {
    if !pattern.contains('\\') || (!extended && !pattern.contains(r"\Z")) {
        return Cow::Borrowed(pattern);
    }
    let mut result = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(next) = chars.next()
        {
            match next {
                'Z' => result.push_str(r"\z"),
                'w' if extended => result.push_str(r"[\p{L}\p{N}_]"),
                'W' if extended => result.push_str(r"[^\p{L}\p{N}_]"),
                's' if extended => result.push_str(r"[\p{White_Space}\x1c-\x1f]"),
                'S' if extended => result.push_str(r"[^\p{White_Space}\x1c-\x1f]"),
                _ => {
                    result.push(c);
                    result.push(next);
                }
            }
        } else {
            result.push(c);
        }
    }
    Cow::Owned(result)
}

impl FormulaRule {
    pub fn new(source: &str) -> Result<Self, RuleError> {
        if source.len() > MAX_PATTERN {
            return Err(RuleError::Complexity);
        }
        let normalized = python_escapes(source, false);
        let source = normalized.as_ref();
        match regex::Regex::new(source) {
            Ok(re) => return Ok(Self(Matcher::Regular(re))),
            Err(regex::Error::Syntax(_)) => {}
            Err(_) => return Err(RuleError::Complexity),
        }
        if source.len() > MAX_FANCY_PATTERN {
            return Err(RuleError::Complexity);
        }
        let extended = python_escapes(source, true);
        if extended.len() > MAX_FANCY_PATTERN * 2 {
            return Err(RuleError::Complexity);
        }
        let source = extended.as_ref();
        // The parser has its own depth limit. Audit the resolved expression
        // before running the more expensive optimizer or compiling any DFA.
        let tree = Expr::parse_tree(source)?;
        if tree.contains_subroutines || tree.named_groups.values().any(|v| v.len() != 1) {
            return Err(RuleError::Syntax);
        }
        let mut budget = Budget::default();
        budget.check(&tree.expr, 0, 1, false, false)?;
        if budget.extensions == 0 {
            return Err(RuleError::Syntax);
        }
        drop(tree);
        let re = fancy_regex::RegexBuilder::new(source)
            .backref_fold(Some(|c| c.to_lowercase().next().unwrap_or(c)))
            .backtrack_limit(MAX_BACKTRACKS)
            .delegate_size_limit(256 * 1024)
            .delegate_dfa_size_limit(64 * 1024)
            .max_prog_size(MAX_PROGRAM)
            .build()?;
        Ok(Self(Matcher::Extended(Box::new(Extended {
            re,
            chars: [const { AtomicU32::new(0) }; MAX_CHARACTERS],
            fonts: Mutex::new(HashMap::new()),
        }))))
    }

    /// Use the start position, including zero-width matches. A failed
    /// backtracking search must not silently become an ordinary non-match.
    pub fn matches(&self, text: &str) -> Result<bool, RuleError> {
        match &self.0 {
            Matcher::Regular(re) => Ok(re.find(text).is_some_and(|m| m.start() == 0)),
            Matcher::Extended(re) => re.matches(text),
        }
    }
}

struct Extended {
    re: fancy_regex::Regex,
    // Each slot encodes a full Unicode scalar plus one result bit. A cache
    // collision can only evict the old result. No user text is persisted.
    chars: [AtomicU32; MAX_CHARACTERS],
    fonts: Mutex<HashMap<Box<str>, bool>>,
}

impl Extended {
    fn matches(&self, text: &str) -> Result<bool, RuleError> {
        if text.len() > MAX_FANCY_INPUT {
            return Err(RuleError::MatchLimit);
        }
        let scalar = text.chars().next().filter(|c| c.len_utf8() == text.len());
        let slot = scalar.map(|c| {
            let key = (c as u32 + 1) << 1;
            (&self.chars[c as usize % MAX_CHARACTERS], key)
        });
        if let Some((place, key)) = slot {
            let value = place.load(Ordering::Relaxed);
            if value & !1 == key {
                return Ok(value & 1 != 0);
            }
        }
        // Serialize cold VM calls for this one pattern, bounding concurrent
        // scratch allocations even with several page prefetch threads.
        let mut fonts = self.fonts.lock().map_err(|_| RuleError::MatchLimit)?;
        if slot.is_none()
            && let Some(&value) = fonts.get(text)
        {
            return Ok(value);
        }
        let value = self
            .re
            .find_input(RegexInput::new(text).anchored(true))?
            .is_some_and(|hit| hit.start() == 0);
        if let Some((place, key)) = slot {
            place.store(key | u32::from(value), Ordering::Relaxed);
        } else {
            if fonts.len() == MAX_FONTS {
                fonts.clear();
            }
            fonts.insert(text.into(), value);
        }
        Ok(value)
    }
}

#[derive(Default)]
struct Budget {
    nodes: usize,
    groups: usize,
    delegates: usize,
    extensions: usize,
    widths: [Option<usize>; MAX_GROUPS],
    expanded: usize,
}

impl Budget {
    // Return the exact number of consumed Unicode scalars when known.
    // Python requires a fixed width for the complete lookbehind, including
    // alternatives and references to previously captured fixed-width groups.
    fn check(
        &mut self,
        node: &Expr,
        depth: usize,
        mut copies: usize,
        mut repeated: bool,
        mut repeated_assertion: bool,
    ) -> Result<Option<usize>, RuleError> {
        let group_index = self.groups;
        self.nodes += 1;
        self.expanded = self.expanded.saturating_add(copies);
        if depth > 24 || self.nodes > 256 || self.expanded > MAX_EXPANSION {
            return Err(RuleError::Complexity);
        }
        match node {
            Expr::Empty
            | Expr::Any { .. }
            | Expr::Assertion(_)
            | Expr::Literal { .. }
            | Expr::Concat(_)
            | Expr::Alt(_) => {}
            Expr::Group(_) => self.groups += 1,
            Expr::Delegate { .. } => self.delegates += 1,
            Expr::LookAround(..) => {
                self.extensions += 1;
                repeated_assertion |= repeated;
            }
            Expr::Repeat { lo, hi, .. } => {
                // Bound work spent on successful empty repetitions too.
                // A lookaround nested in a loop cannot itself scan freely.
                let count = if *hi == usize::MAX { *lo } else { *hi };
                if count > MAX_REPEAT || (repeated_assertion && *hi > 32) {
                    return Err(RuleError::Complexity);
                }
                copies = copies.saturating_mul(count.max(1));
                repeated |= *hi > 1;
            }
            Expr::Backref { .. } | Expr::AtomicGroup(_) => self.extensions += 1,
            Expr::Conditional { condition, .. }
                if matches!(
                    **condition,
                    Expr::BackrefExistsCondition {
                        relative_recursion_level: None,
                        ..
                    }
                ) =>
            {
                self.extensions += 1;
            }
            Expr::BackrefExistsCondition {
                relative_recursion_level: None,
                ..
            } => {}
            // No recursive subroutines, backtracking control verbs or
            // other non-Python VM primitives.
            _ => return Err(RuleError::Syntax),
        }
        if self.groups > MAX_GROUPS || self.delegates > 24 || self.extensions > 16 {
            return Err(RuleError::Complexity);
        }
        let mut width = Some(0usize);
        for (i, child) in node.children_iter().enumerate() {
            let size = self.check(child, depth + 1, copies, repeated, repeated_assertion)?;
            width = match node {
                Expr::Concat(_) => width.and_then(|n| n.checked_add(size?)),
                Expr::Alt(_) if i > 0 => width.filter(|&n| Some(n) == size),
                Expr::Conditional { .. } if i == 2 => width.filter(|&n| Some(n) == size),
                _ => size,
            };
        }
        match node {
            Expr::Literal { val, .. } => width = Some(val.chars().count()),
            Expr::Any { .. } | Expr::Delegate { .. } => width = Some(1),
            Expr::Group(_) => self.widths[group_index] = width,
            Expr::LookAround(_, kind) => {
                if matches!(kind, LookAround::LookBehind | LookAround::LookBehindNeg)
                    && width.is_none()
                {
                    return Err(RuleError::Syntax);
                }
                width = Some(0);
            }
            Expr::Repeat { lo, hi, .. } => {
                width = width
                    .filter(|&n| n == 0 || lo == hi)
                    .and_then(|n| n.checked_mul(*lo));
            }
            Expr::Backref { group, .. } => {
                width = group
                    .checked_sub(1)
                    .and_then(|i| self.widths.get(i))
                    .copied()
                    .flatten();
            }
            _ => {}
        }
        Ok(width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_rules_use_regex_and_python_end_anchors_preserve_literals() {
        for source in [r"^@$", r"(?i)^cm(?:sy|mi)", r"\p{Greek}", r"\Z", r"\\Z"] {
            assert!(matches!(
                FormulaRule::new(source).unwrap().0,
                Matcher::Regular(_)
            ));
        }
        let end = FormulaRule::new(r"X\Z").unwrap();
        assert!(end.matches("X").unwrap());
        assert!(!end.matches("X\n").unwrap());
        assert!(FormulaRule::new(r"\\Z").unwrap().matches(r"\Z").unwrap());
        assert!(FormulaRule::new("$").unwrap().matches("").unwrap());
        assert!(!FormulaRule::new("$").unwrap().matches("@").unwrap());
    }

    #[test]
    fn extended_patterns_follow_python_matching_from_position_zero() {
        for (source, yes, no) in [
            (r"(?i)^(?!.*text).*math", "GenericMath", "GenericMathText"),
            (r"(?=A)", "ABC", "MATH"),
            (r"(?<!B)A(?!Z)", "AX", "AZ"),
            (r"^..(?<=CM|ST)SY", "CMSY10", "NASY10"),
            (r"(?=.)[\w-]", "₀", "\u{0301}"),
            (r"(?=.)[^\W]", "⅓", "✉"),
            (r"(?=.)\s", "\u{1c}", "\u{200d}"),
            (r"(?=\\)\\w", r"\w", "w"),
            (r"^(?P<face>[A-Z]+)-(?P=face)$", "ABC-ABC", "ABC-abc"),
            (r"(?i)^([a-z]+)-\1$", "ABC-abc", "ABC-ABD"),
            (r"^(?:(Foo)|Bar)(?(1)Bold|Italic)$", "BarItalic", "BarBold"),
        ] {
            let re = FormulaRule::new(source).unwrap();
            assert!(matches!(re.0, Matcher::Extended(_)));
            assert!(re.matches(yes).unwrap(), "{source:?}");
            assert!(!re.matches(no).unwrap(), "{source:?}");
        }
    }

    #[test]
    fn reject_bad_references_variable_lookbehinds_and_excessive_programs() {
        for bad in [
            r"(?<=a+)b",
            r"(?<=a|bc)x",
            r"(a)\9",
            r"(?P<g>a)(?P<g>b)(?P=g)",
            r"(?P<g>a)(?P>g)",
            r"(?1)",
            r"(?=foo)\K",
            r"(?=a{100000000})",
            r"(?=(?:x{512}){512})",
            r"(?:(?=a*)a)*",
        ] {
            assert!(FormulaRule::new(bad).is_err(), "{bad:?}");
        }
        for large in [
            "x".repeat(MAX_PATTERN + 1),
            format!("(?=x){}", "x".repeat(MAX_FANCY_PATTERN)),
            "(?=x)".repeat(32),
            format!("(?={}x{})", "(".repeat(32), ")".repeat(32)),
        ] {
            assert!(FormulaRule::new(&large).is_err());
        }
    }

    #[test]
    fn failed_vm_calls_are_explicit_and_never_cached_as_nonmatches() {
        let re = FormulaRule::new(r"^(a|aa)+\1$").unwrap();
        let difficult = format!("{}b", "a".repeat(24));
        let oversized = "a".repeat(MAX_FANCY_INPUT + 1);
        for _ in 0..2 {
            assert_eq!(re.matches(&difficult), Err(RuleError::MatchLimit));
            assert_eq!(re.matches(&oversized), Err(RuleError::MatchLimit));
            assert_eq!(re.matches("aa"), Ok(true));
        }
    }

    #[test]
    fn cache_eviction_and_concurrent_unicode_collisions_keep_exact_results() {
        let re = FormulaRule::new(r"(?=A)").unwrap();
        let collision = char::from_u32('A' as u32 + MAX_CHARACTERS as u32)
            .unwrap()
            .to_string();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..200 {
                        assert_eq!(re.matches("A"), Ok(true));
                        assert_eq!(re.matches(&collision), Ok(false));
                    }
                });
            }
        });
        for i in 0..MAX_FONTS * 3 {
            assert_eq!(re.matches(&format!("A{i}")), Ok(true));
        }
        let Matcher::Extended(vm) = &re.0 else {
            panic!()
        };
        assert!(vm.fonts.lock().unwrap().len() <= MAX_FONTS);
    }
}
