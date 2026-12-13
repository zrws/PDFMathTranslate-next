//! Parse a decoded page/Form stream into a flat operation tape. Only publish
//! the tape on complete success: exotic operators, filtered images
//! and invalid streams must be interpreted by the compatibility parser in full.
use std::slice;

const MAX_BYTES: usize = 8 << 20;
const MAX_ROWS: usize = 1 << 18;
const WS: &[u8] = b" \t\n\r\x0c\0";
const DELIM: &[u8] = b"()<>[]{}/%";

// [kind, start, end), offsets into the source or (for strings) decoded bytes.
type Row = [u32; 3];
struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    decoded: &'a mut [u8],
    used: usize,
}

impl Parser<'_> {
    fn take(&mut self) -> Option<u8> {
        let b = *self.src.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn emit(&mut self, b: u8) -> Option<()> {
        *self.decoded.get_mut(self.used)? = b;
        self.used += 1;
        Some(())
    }

    fn literal(&mut self) -> Option<()> {
        let mut depth = 1;
        loop {
            let b = match self.take()? {
                b'(' => {
                    depth += 1;
                    b'('
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(());
                    }
                    b')'
                }
                b'\\' => match self.take()? {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'f' => 12,
                    b'\r' => {
                        if self.src.get(self.pos) == Some(&b'\n') {
                            self.pos += 1;
                        }
                        continue;
                    }
                    b'\n' => continue,
                    oct @ b'0'..=b'7' => {
                        let mut n = oct - b'0';
                        for _ in 0..2 {
                            if !matches!(self.src.get(self.pos), Some(b'0'..=b'7')) {
                                break;
                            }
                            n = n.checked_mul(8)? + (self.take()? - b'0');
                        }
                        n
                    }
                    raw => raw,
                },
                raw => raw,
            };
            self.emit(b)?;
        }
    }

    fn hex(&mut self) -> Option<()> {
        let mut high = None;
        loop {
            let byte = self.take()?;
            if byte == b'>' {
                if let Some(h) = high {
                    self.emit(h)?;
                }
                return Some(());
            }
            if byte.is_ascii_whitespace() || byte == 11 {
                continue;
            }
            let v = (byte as char).to_digit(16)? as u8;
            if let Some(h) = high.take() {
                self.emit(h | v)?;
            } else {
                high = Some(v << 4);
            }
        }
    }

    fn word(&mut self) {
        while self
            .src
            .get(self.pos)
            .is_some_and(|b| !WS.contains(b) && !DELIM.contains(b))
        {
            self.pos += 1;
        }
    }

    fn field(&mut self) -> Option<&[u8]> {
        while self.src.get(self.pos).is_some_and(|b| WS.contains(b)) {
            self.pos += 1;
        }
        let start = self.pos;
        if self.src.get(start) == Some(&b'/') {
            self.pos += 1;
        }
        self.word();
        (self.pos > start).then_some(&self.src[start..self.pos])
    }

    // Unfiltered 1-bit stencils (including rules from old dvips output).
    // Do not scan binary data for an apparent EI. Derive the exact byte
    // length from the raster dimensions and reject ambiguous encodings.
    fn stencil(&mut self) -> Option<(Row, Row)> {
        if self.field()? != b"/IM" || self.field()? != b"true" || self.field()? != b"/W" {
            return None;
        }
        let width = std::str::from_utf8(self.field()?)
            .ok()?
            .parse::<u32>()
            .ok()?;
        if self.field()? != b"/H" {
            return None;
        }
        let height = std::str::from_utf8(self.field()?)
            .ok()?
            .parse::<u32>()
            .ok()?;
        if width == 0
            || height == 0
            || self.field()? != b"/BPC"
            || self.field()? != b"1"
            || self.field()? != b"ID"
            || !WS.contains(&self.take()?)
        {
            return None;
        }
        let start = self.pos;
        self.pos = start.checked_add(width.div_ceil(8).checked_mul(height)? as usize)?;
        let pixels = self.src.get(start..self.pos)?;
        if pixels.windows(2).any(|b| b == b"EI")
            || !WS.contains(&self.take()?)
            || self.field()? != b"EI"
        {
            return None;
        }
        let end = self.pos - 2;
        if self.pos < self.src.len() {
            if !WS.contains(&self.src[self.pos]) {
                return None;
            }
            let old = self.pos;
            if self.field().is_some_and(|op| op != b"Q" && op != b"q") {
                return None;
            }
            self.pos = old;
        }
        Some(([8, width, height], [9, start as u32, end as u32]))
    }

    fn parse(&mut self, rows: &mut [Row]) -> Option<usize> {
        let mut count = 0;
        #[derive(Clone, Copy, PartialEq)]
        enum Frame {
            Array,
            Key,
            Value,
        }
        let mut stack = Vec::new();
        let mut committed = 0;
        while let Some(b) = self.take() {
            let mut start = self.pos - 1;
            let tag = match b {
                _ if WS.contains(&b) => continue,
                b'%' => {
                    while self
                        .src
                        .get(self.pos)
                        .is_some_and(|c| !matches!(c, b'\r' | b'\n'))
                    {
                        self.pos += 1;
                    }
                    continue;
                }
                b'/' => {
                    start += 1;
                    self.word();
                    2
                }
                b'<' if self.src.get(self.pos) == Some(&b'<') => {
                    self.pos += 1;
                    10
                }
                b'(' | b'<' => {
                    start = self.used;
                    if b == b'(' {
                        self.literal()?;
                        3
                    } else {
                        self.hex()?;
                        4
                    }
                }
                b'[' => 5,
                b']' => 6,
                b'>' if self.take()? == b'>' => 11,
                b'0'..=b'9' | b'.' | b'+' | b'-' => {
                    self.pos = start + usize::from(matches!(b, b'+' | b'-'));
                    let mut digits = 0;
                    let mut dot = false;
                    while let Some(&c) = self.src.get(self.pos) {
                        if c.is_ascii_digit() {
                            digits += 1;
                        } else if c == b'.' && !dot {
                            dot = true;
                        } else {
                            break;
                        }
                        self.pos += 1;
                    }
                    if digits == 0 || digits > 64 {
                        return None;
                    }
                    u32::from(dot)
                }
                _ if DELIM.contains(&b) || !stack.is_empty() => return None,
                _ => {
                    self.word();
                    let op = &self.src[start..self.pos];
                    if op == b"BI" {
                        if committed != count {
                            return None;
                        }
                        let (dims, bytes) = self.stencil()?;
                        *rows.get_mut(count)? = dims;
                        *rows.get_mut(count + 1)? = bytes;
                        count += 2;
                        committed = count;
                        continue;
                    }
                    // Leave glued operators/numbers to the recovery grammar.
                    if op.len() > 3
                        || !op
                            .iter()
                            .all(|b| b.is_ascii_alphabetic() || b"*'\"".contains(b))
                    {
                        return None;
                    }
                    committed = count + 1;
                    7
                }
            };
            // A composite consumes one value in its parent at open time.
            // Reject missing values and mismatched closers before publication.
            if matches!(tag, 6 | 11) {
                if stack.pop()? != (if tag == 6 { Frame::Array } else { Frame::Key }) {
                    return None;
                }
            } else {
                if let Some(frame) = stack.last_mut() {
                    *frame = match *frame {
                        Frame::Key if tag == 2 => Frame::Value,
                        Frame::Key => return None,
                        Frame::Value => Frame::Key,
                        Frame::Array => Frame::Array,
                    };
                }
                if matches!(tag, 5 | 10) {
                    if stack.len() >= 32 {
                        return None;
                    }
                    stack.push(if tag == 5 { Frame::Array } else { Frame::Key });
                }
            }
            let end = if matches!(tag, 3 | 4) {
                self.used
            } else {
                self.pos
            };
            *rows.get_mut(count)? = [tag, start as u32, end as u32];
            count += 1;
        }
        (stack.is_empty() && committed == count).then_some(count)
    }
}

/// Safe entry for the standalone page interpreter.
#[allow(dead_code)]
pub(crate) fn decode_rows(data: &[u8]) -> Option<(Vec<Row>, Vec<u8>)> {
    if data.len() > MAX_BYTES {
        return None;
    }
    let mut rows = vec![[0; 3]; data.len().min(MAX_ROWS)];
    let mut decoded = vec![0; data.len()];
    let n = Parser {
        src: data,
        pos: 0,
        decoded: &mut decoded,
        used: 0,
    }
    .parse(&mut rows)?;
    rows.truncate(n);
    Some((rows, decoded))
}

/// # Safety
/// src and decoded each span n bytes. rows spans cap initialized writable
/// aligned triples. No buffers overlap, and they live only for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_stream_v1(
    src: *const u8,
    n: usize,
    decoded: *mut u8,
    rows: *mut Row,
    cap: usize,
) -> i32 {
    // Older adapters have no dictionary tags.
    let result = unsafe { math_stream_v2(src, n, decoded, rows, cap) };
    if result > 0
        && unsafe { slice::from_raw_parts(rows, result as usize) }
            .iter()
            .any(|row| row[0] == 10)
    {
        return -1;
    }
    result
}

/// # Safety
/// src and decoded each span n bytes. rows spans cap initialized writable
/// aligned triples. No buffers overlap, and they live only for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_stream_v2(
    src: *const u8,
    n: usize,
    decoded: *mut u8,
    rows: *mut Row,
    cap: usize,
) -> i32 {
    if n > MAX_BYTES
        || cap > MAX_ROWS
        || src.is_null()
        || decoded.is_null()
        || rows.is_null()
        || !rows.is_aligned()
    {
        return -1;
    }
    unsafe {
        Parser {
            src: slice::from_raw_parts(src, n),
            pos: 0,
            decoded: slice::from_raw_parts_mut(decoded, n),
            used: 0,
        }
        .parse(slice::from_raw_parts_mut(rows, cap))
        .map_or(-1, |len| len as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_array() {
        let src = b"BT %abc\n/F1 11 Tf [(x\\050(a)\\\r\n\\))-.5<41 F>]TJ ET";
        let mut out = [0; 64];
        let mut rows = [[0; 3]; 11];
        assert_eq!(
            unsafe {
                math_stream_v1(
                    src.as_ptr(),
                    src.len(),
                    out.as_mut_ptr(),
                    rows.as_mut_ptr(),
                    11,
                )
            },
            11
        );
        assert_eq!(rows.map(|r| r[0]), [7, 2, 0, 7, 5, 3, 1, 4, 6, 7, 7]);
        assert_eq!(&out[..8], b"x((a))A\xf0");
    }
    #[test]
    fn inline_mask_uses_row_padding() {
        let src = b"BI /IM true /W 9 /H 2 /BPC 1 ID \0\xff\x01\0\nEI Q";
        let mut rows = [[0; 3]; 3];
        let mut data = [0; 64];
        let mut parser = Parser {
            src,
            decoded: &mut data,
            pos: 0,
            used: 0,
        };
        assert_eq!(parser.parse(&mut rows), Some(3));
        assert_eq!(rows[0], [8, 9, 2]);
        assert_eq!(
            &src[rows[1][1] as usize..rows[1][2] as usize],
            b"\0\xff\x01\0\n"
        );
    }
    #[test]
    fn marked_content() {
        let src = b"/Span <</MCID 2 /Attrs [<</Lang (en)>>]>> BDC EMC";
        let (rows, _) = decode_rows(src).unwrap();
        assert_eq!(
            rows.iter().map(|r| r[0]).collect::<Vec<_>>(),
            [2, 10, 2, 0, 2, 5, 10, 2, 3, 11, 6, 11, 7, 7]
        );
        for bad in [
            b"<< /A >> BDC".as_slice(),
            b"<< 1 2 >> DP",
            b"[>> TJ",
            b"<<] DP",
            b"<< /K [1 >> DP",
            b"<< /A true >> DP",
        ] {
            assert!(decode_rows(bad).is_none());
        }
    }
    #[test]
    fn no_partial_publication() {
        for &s in &[
            &b"BT BI"[..],
            b"Q <<",
            b"q [(x)",
            b"(\\777) Tj",
            b"q )",
            b"<x> Tj",
            b"/F1 12",
            b"q q q",
        ] {
            let mut arena = [0; 32];
            let mut rows = [[0; 3]; 2];
            assert_eq!(
                unsafe {
                    math_stream_v1(
                        s.as_ptr(),
                        s.len(),
                        arena.as_mut_ptr(),
                        rows.as_mut_ptr(),
                        2,
                    )
                },
                -1
            );
        }
    }
}
