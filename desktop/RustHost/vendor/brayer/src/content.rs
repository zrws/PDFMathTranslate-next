//! A content stream as operators with the bytes they occupy, so that a rewrite can leave every
//! byte it does not change as it was (decoding and encoding a whole stream rounds numbers:
//! 0.1960784314 written back as an f32 renders one level darker).

use std::ops::Range;

#[derive(Debug, Clone)]
pub enum Arg {
    Num(f64),
    Name(Vec<u8>),
    Str(Vec<u8>),
    Arr(Vec<Arg>),
    /// an inline dictionary (used by `BDC` for `/MCID`, `/ActualText`, etc.)
    Dict(Vec<(Vec<u8>, Arg)>),
    /// anything else an operator takes that the tracer does not read
    Other,
}

#[derive(Debug)]
pub struct Op {
    pub name: String,
    pub args: Vec<Arg>,
    /// the bytes from the first operand to the end of the operator
    pub span: Range<usize>,
}

fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn delimiter(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn skip_space(&mut self) {
        while let Some(&b) = self.data.get(self.at) {
            if space(b) {
                self.at += 1;
            } else if b == b'%' {
                while self.data.get(self.at).is_some_and(|&c| c != 10 && c != 13) {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self.data.get(self.at).is_some_and(|&b| !space(b) && !delimiter(b)) {
            self.at += 1;
        }
        &self.data[start..self.at]
    }

    fn literal(&mut self) -> Vec<u8> {
        // after the opening parenthesis
        let mut out = Vec::new();
        let mut depth = 1;
        while let Some(&b) = self.data.get(self.at) {
            self.at += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(b);
                }
                b'\\' => {
                    let Some(&e) = self.data.get(self.at) else { break };
                    self.at += 1;
                    match e {
                        b'n' => out.push(10),
                        b'r' => out.push(13),
                        b't' => out.push(9),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'0'..=b'7' => {
                            let mut value = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.data.get(self.at) {
                                    Some(&d @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(d - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(value as u8);
                        }
                        b'\r' => {
                            if self.data.get(self.at) == Some(&b'\n') {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        other => out.push(other),
                    }
                }
                _ => out.push(b),
            }
        }
        out
    }

    fn hex(&mut self) -> Vec<u8> {
        // after '<'
        let mut digits = Vec::new();
        while let Some(&b) = self.data.get(self.at) {
            self.at += 1;
            if b == b'>' {
                break;
            }
            if let Some(d) = (b as char).to_digit(16) {
                digits.push(d as u8);
            }
        }
        if digits.len() % 2 == 1 {
            digits.push(0);
        }
        digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect()
    }

    /// parses an inline dictionary after its opening `<<`
    fn dictionary(
        &mut self,
        depth: usize,
        mut actual_text: Option<&mut Vec<Range<usize>>>,
    ) -> Vec<(Vec<u8>, Arg)> {
        if depth >= 32 {
            // Skip unbalanced or deeply nested dictionaries safely.
            let mut nest = 1;
            while nest > 0 && self.at < self.data.len() {
                match self.data[self.at] {
                    b'<' if self.data.get(self.at + 1) == Some(&b'<') => { nest += 1; self.at += 2; }
                    b'>' if self.data.get(self.at + 1) == Some(&b'>') => { nest -= 1; self.at += 2; }
                    b'(' => { self.at += 1; self.literal(); }
                    b'<' => { self.at += 1; self.hex(); }
                    _ => self.at += 1,
                }
            }
            return Vec::new();
        }
        let mut entries = Vec::new();
        loop {
            self.skip_space();
            if self.at >= self.data.len() {
                break;
            }
            if self.data[self.at] == b'>' && self.data.get(self.at + 1) == Some(&b'>') {
                self.at += 2;
                break;
            }
            if self.data[self.at] == b'/' {
                let start = self.at;
                self.at += 1;
                let key = self.name();
                self.skip_space();
                if self.at >= self.data.len()
                    || (self.data[self.at] == b'>' && self.data.get(self.at + 1) == Some(&b'>'))
                {
                    break;
                }
                let val = match self.arg_inner(depth + 1) {
                    Ok(v) => v,
                    Err(_) => Arg::Other,
                };
                if key == b"ActualText" && let Some(ranges) = actual_text.as_deref_mut() {
                    ranges.push(start..self.at);
                }
                entries.push((key, val));
            } else {
                // Skip stray token inside malformed inline dictionary
                let _ = self.arg_inner(depth + 1);
            }
        }
        entries
    }

    fn name(&mut self) -> Vec<u8> {
        // after '/'
        let raw = self.word();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'#' && i + 3 <= raw.len() {
                if let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&raw[i + 1..i + 3]), 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
            out.push(raw[i]);
            i += 1;
        }
        out
    }

    /// An operand, or None when the next token is an operator (returned as Err with its text).
    fn arg(&mut self) -> Result<Arg, &'a [u8]> {
        self.arg_inner(0)
    }

    fn arg_inner(&mut self, depth: usize) -> Result<Arg, &'a [u8]> {
        let b = self.data[self.at];
        match b {
            b'/' => {
                self.at += 1;
                Ok(Arg::Name(self.name()))
            }
            b'(' => {
                self.at += 1;
                Ok(Arg::Str(self.literal()))
            }
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                Ok(Arg::Dict(self.dictionary(depth, None)))
            }
            b'<' => {
                self.at += 1;
                Ok(Arg::Str(self.hex()))
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    match self.data.get(self.at) {
                        None => break,
                        Some(b']') => {
                            self.at += 1;
                            break;
                        }
                        Some(_) if depth < 32 => match self.arg_inner(depth + 1) {
                            Ok(item) => items.push(item),
                            Err(_) => items.push(Arg::Other),
                        },
                        Some(_) => {
                            self.at += 1;
                        }
                    }
                }
                Ok(Arg::Arr(items))
            }
            b'{' | b'}' | b')' | b'>' | b']' => {
                self.at += 1;
                Ok(Arg::Other)
            }
            _ => {
                let word = self.word();
                if word.is_empty() {
                    self.at += 1;
                    return Ok(Arg::Other);
                }
                match std::str::from_utf8(word).ok().and_then(content_float) {
                    Some(number) if !word.iter().any(|b| b.is_ascii_alphabetic() && *b != b'e') => Ok(Arg::Num(f64::from(number))),
                    _ => Err(word),
                }
            }
        }
    }
}

/// Content-stream number parser: matches MuPDF's `lex_number` where bare sign/dot tokens
/// (`-`, `+`, `.`) evaluate to `0.0` rather than being treated as operators.
fn content_float(text: &str) -> Option<f32> {
    if !text.is_empty() && text.bytes().all(|b| matches!(b, b'+' | b'-' | b'.')) {
        return Some(0.0);
    }
    crate::pdf::parse_pdf_float(text)
}

/// Hard cap on parsed content-stream operators to prevent OOM on adversarial inputs.
const MAX_CONTENT_OPS: usize = 5_000_000;

/// Strip the replacement text of one edited BDC span. Other inline properties
/// (including MCID), escapes and numeric precision stay byte-for-byte intact.
/// A named property dictionary may be shared by other sequences or pages, so
/// replace only this reference with a tag and its local structure identifier.
pub(crate) fn without_actual_text(data: &[u8], mcid: Option<i64>) -> Option<Vec<u8>> {
    if !data.starts_with(b"/") {
        return None;
    }
    let mut reader = Reader { data, at: 0 };
    let Arg::Name(tag) = reader.arg().ok()? else {
        return None;
    };
    let tag_end = reader.at;
    reader.skip_space();
    if data.get(reader.at..)?.starts_with(b"<<") {
        reader.at += 2;
        let mut ranges = Vec::new();
        reader.dictionary(0, Some(&mut ranges));
        if ranges.is_empty() {
            return None;
        }
        let edits = ranges.into_iter().map(|r| (r, Vec::new())).collect();
        return Some(apply(data, edits));
    }
    // Never disconnect an optional-content group from the catalog.
    if tag == b"OC" || data.get(reader.at) != Some(&b'/') {
        return None;
    }
    let mut replacement = data[..tag_end].to_vec();
    if let Some(id) = mcid {
        replacement.extend_from_slice(format!(" << /MCID {id} >> BDC").as_bytes());
    } else {
        replacement.extend_from_slice(b" BMC");
    }
    Some(replacement)
}

/// The operators of a content stream, leniently: what does not parse is skipped.
/// Keep only the current operands live. A plot can have hundreds of thousands
/// of path segments, and a nested Form executes before its caller can finish.
pub fn parse(data: &[u8]) -> impl Iterator<Item = Op> + '_ {
    let mut reader = Reader { data, at: 0 };
    std::iter::from_fn(move || {
        reader.skip_space();
        let start = reader.at;
        let mut args = Vec::new();
        while reader.at < data.len() {
            match reader.arg() {
                Ok(arg) => args.push(arg),
                Err(word) => {
                    let name = String::from_utf8_lossy(word).into_owned();
                    if name == "BI" {
                        // One operator, including the dictionary and the ID ... EI payload.
                        reader.at = inline_image_end(data, reader.at);
                    }
                    return Some(Op { name, args, span: start..reader.at });
                }
            }
            reader.skip_space();
        }
        // Tolerate incomplete streams ending with operands but no operator.
        None
    })
    .take(MAX_CONTENT_OPS)
}

fn inline_image_end(data: &[u8], from: usize) -> usize {
    let mut at = from;
    while at + 2 <= data.len() {
        if space(data[at.saturating_sub(1)]) || at == from {
            if &data[at..at + 2] == b"ID" && data.get(at + 2).is_some_and(|b| space(*b)) {
                at += 3;
                break;
            }
        }
        at += 1;
    }
    while at + 2 <= data.len() {
        if &data[at..at + 2] == b"EI"
            && space(data[at - 1])
            && data.get(at + 2).is_none_or(|b| space(*b) || delimiter(*b))
        {
            return at + 2;
        }
        at += 1;
    }
    data.len()
}

/// `data` with the byte ranges of `edits` replaced.
pub fn apply(data: &[u8], mut edits: Vec<(Range<usize>, Vec<u8>)>) -> Vec<u8> {
    edits.sort_by_key(|(span, _)| span.start);
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    for (span, bytes) in edits {
        out.extend_from_slice(&data[at..span.start]);
        out.extend_from_slice(&bytes);
        at = span.end;
    }
    out.extend_from_slice(&data[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_survive_inline_images_comments_and_nested_parsing() {
        let data = b" q % line\n 10 % x\n 20 m BI /W 1 /H 1 /CS /RGB /BPC 8 ID \0Q\xff EI Q 99 ";
        let mut ops = parse(data);
        let q = ops.next().unwrap();
        assert_eq!(&data[q.span], b"q");
        let mov = ops.next().unwrap();
        assert_eq!(&data[mov.span], b"10 % x\n 20 m");
        assert!(matches!(&mov.args[..], [Arg::Num(10.), Arg::Num(20.)]));

        // A nested content stream cannot consume or renumber its caller's bytes.
        let inner = b"/Span << /ActualText (Q) /MCID 8 >> BDC [(A) -2 <42>] TJ EMC";
        let mut nested = parse(inner);
        let begin = nested.next().unwrap().span;
        assert_eq!(nested.next().unwrap().name, "TJ");
        assert_eq!(nested.next().unwrap().name, "EMC");
        let replacement = without_actual_text(&inner[begin], Some(8)).unwrap();
        assert_eq!(replacement, b"/Span <<  /MCID 8 >> BDC");

        let image = ops.next().unwrap();
        assert_eq!(image.name, "BI");
        assert_eq!(&data[image.span], b"BI /W 1 /H 1 /CS /RGB /BPC 8 ID \0Q\xff EI");
        assert_eq!(ops.next().unwrap().name, "Q");
        assert!(ops.next().is_none());
        assert!(ops.next().is_none());
    }

    #[test]
    fn lenient_parser_keeps_unknown_operators_and_drops_unfinished_operands() {
        let data = b"% ignored\n ] *bad\xff [ (str) 8 ] TJ /orphan (truncated";
        let mut ops = parse(data);
        let first = ops.next().unwrap();
        assert_eq!(first.name, "*bad\u{fffd}");
        assert!(matches!(&first.args[..], [Arg::Other]));
        assert_eq!(&data[first.span], b"] *bad\xff");
        let tj = ops.next().unwrap();
        assert_eq!(&data[tj.span], b"[ (str) 8 ] TJ");
        assert!(ops.next().is_none());
        let image = b"BI /W 2 /H 1 ID \x80Q\0";
        assert_eq!(parse(image).next().unwrap().span, 0..image.len());
    }
}
