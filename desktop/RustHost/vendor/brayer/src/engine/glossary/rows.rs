//! One CSV interpretation for imports, edits and both glossary matchers.
//! Each result borrows the reader's reusable record, including quoted fields.

use super::BridgeError;
use csv::StringRecord;

pub enum CsvRow<'a> {
    Header,
    Term {
        source: &'a str,
        target: &'a str,
        language: &'a str,
        /// A private normalized copy needs a header before this first row.
        implicit_header: bool,
    },
}

pub struct CsvRows {
    allow_headerless: bool,
    columns: Option<(usize, usize, Option<usize>)>,
}

impl CsvRows {
    pub fn user() -> Self {
        Self::new(true)
    }

    pub(super) fn new(allow_headerless: bool) -> Self {
        Self {
            allow_headerless,
            columns: None,
        }
    }

    pub(super) fn check_header(&self) -> Result<(), BridgeError> {
        self.columns
            .map(|_| ())
            .ok_or_else(|| BridgeError::Value("CSV has no rows".into()))
    }

    /// Accept source,target[,tgt_lng] in any order. Legacy unlabelled CSVs
    /// use the first two fields and an optional third language field.
    /// Preserve extra columns and don't reinterpret ordinary words as aliases.
    fn header(&mut self, row: &StringRecord) -> Result<bool, BridgeError> {
        let (mut source, mut target, mut language) = (None, None, None);
        for (i, field) in row.iter().enumerate() {
            let name = field.trim();
            let column = if name.eq_ignore_ascii_case("source") {
                &mut source
            } else if name.eq_ignore_ascii_case("target") {
                &mut target
            } else if name.eq_ignore_ascii_case("tgt_lng") {
                &mut language
            } else {
                continue;
            };
            if column.replace(i).is_some() {
                return Err(BridgeError::Value("duplicate CSV column".into()));
            }
        }
        match (source, target, language) {
            (Some(s), Some(t), lang) => {
                self.columns = Some((s, t, lang));
                Ok(true)
            }
            (None, None, None) if self.allow_headerless && row.len() >= 2 => {
                self.columns = Some((0, 1, (row.len() >= 3).then_some(2)));
                Ok(false)
            }
            _ => Err(BridgeError::Value(
                "CSV requires 'source' and 'target' columns".into(),
            )),
        }
    }

    pub fn read<'a>(&mut self, row: &'a StringRecord) -> Result<Option<CsvRow<'a>>, BridgeError> {
        if row.as_slice().contains('\0') {
            return Err(BridgeError::Value("NUL in CSV record".into()));
        }
        let first = row.get(0).unwrap_or_default().trim();
        // A separate translation makes "#" and "#tag" valid terms.
        let comment = first
            .strip_prefix('#')
            .is_some_and(|rest| row.len() == 1 || rest.starts_with(char::is_whitespace));
        if comment || (first.is_empty() && row.iter().all(|s| s.trim().is_empty())) {
            return Ok(None);
        }
        let implicit_header = self.columns.is_none();
        if implicit_header && self.header(row)? {
            return Ok(Some(CsvRow::Header));
        }
        let (s, t, lang) = self.columns.expect("validated CSV columns");
        let (Some(source), Some(target)) = (row.get(s), row.get(t)) else {
            return Err(BridgeError::Value("missing CSV source or target".into()));
        };
        Ok(Some(CsvRow::Term {
            source,
            target,
            language: lang.and_then(|i| row.get(i)).unwrap_or_default().trim(),
            implicit_header,
        }))
    }
}
