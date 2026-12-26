//! Decode explicitly marked UTF-16 glossary files in bounded chunks.
//! Leave all other bytes for the existing UTF-8 and legacy readers.

use encoding_rs::{Decoder, DecoderResult, UTF_16BE, UTF_16LE};
use std::io::{self, BufRead, BufReader, Cursor, Read};

/// Keep the original bytes available for fingerprinting and snapshots.
/// Reject malformed UTF-16 instead of silently changing a term or falling
/// back to another encoding after an explicit byte order mark.
pub fn csv_input<'a>(mut input: impl Read + 'a) -> io::Result<Box<dyn Read + 'a>> {
    // Include a complete UTF-8 BOM in the first read of the pass-through
    // path. Read up to four bytes even if the underlying reader fragments.
    let mut prefix = Vec::with_capacity(4);
    input.by_ref().take(4).read_to_end(&mut prefix)?;
    let encoding = match prefix.as_slice() {
        [0xff, 0xfe, 0, 0] | [0, 0, 0xfe, 0xff] => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "UTF-32 glossary",
            ));
        }
        [0xff, 0xfe, ..] => UTF_16LE,
        [0xfe, 0xff, ..] => UTF_16BE,
        _ => return Ok(Box::new(Cursor::new(prefix).chain(input))),
    };
    let mut prefix = Cursor::new(prefix);
    prefix.set_position(2);
    Ok(Box::new(Utf16 {
        input: BufReader::new(prefix.chain(input)),
        decoder: encoding.new_decoder_without_bom_handling(),
        output: [0; 8192],
        start: 0,
        end: 0,
        done: false,
    }))
}

struct Utf16<R> {
    input: BufReader<R>,
    decoder: Decoder,
    output: [u8; 8192],
    start: usize,
    end: usize,
    done: bool,
}

impl<R: Read> Read for Utf16<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.start == self.end {
            if self.done {
                return Ok(0);
            }
            let input = self.input.fill_buf()?;
            let last = input.is_empty();
            let (status, used, written) =
                self.decoder
                    .decode_to_utf8_without_replacement(input, &mut self.output, last);
            self.input.consume(used);
            match status {
                DecoderResult::InputEmpty => self.done = last,
                DecoderResult::OutputFull => {}
                DecoderResult::Malformed(..) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid UTF-16 glossary",
                    ));
                }
            }
            self.start = 0;
            self.end = written;
        }
        let n = (&self.output[self.start..self.end]).read(out)?;
        self.start += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct OneByte<'a>(&'a [u8]);
    impl Read for OneByte<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = out.len().min(1);
            self.0.read(&mut out[..n])
        }
    }

    #[test]
    fn split_surrogates_and_short_reads_are_lossless() -> io::Result<()> {
        let text = "source,target\r\n\"A, B\",\"📖文字\n😃\"\r\n";
        for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
            let input: Vec<_> = std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(bytes)
                .collect();
            let mut reader = csv_input(OneByte(&input))?;
            let mut result = Vec::new();
            let mut one = [0];
            assert_eq!(reader.read(&mut [])?, 0);
            while reader.read(&mut one)? != 0 {
                result.push(one[0]);
            }
            assert_eq!(result, text.as_bytes());
            assert_eq!(reader.read(&mut one)?, 0);
        }
        Ok(())
    }

    #[test]
    fn unmarked_bytes_and_utf8_bom_are_unchanged() -> io::Result<()> {
        for input in [
            &b"\xef\xbb\xbfsource,target"[..],
            b"\xe9",
            b"s\0o\0u\0r\0c\0e\0",
            b"a,b",
            b"",
        ] {
            let mut result = Vec::new();
            csv_input(OneByte(input))?.read_to_end(&mut result)?;
            assert_eq!(result, input);
        }
        Ok(())
    }

    #[test]
    fn a_broken_utf16_stream_never_falls_back_to_latin1() {
        for bytes in [
            &b"\xff\xfea\0x"[..],
            b"\xfe\xff\xd8\x01",
            b"\xff\xfe\x00\xdc",
            b"\xff\xfe\x00\x00",
            b"\0\0\xfe\xff",
        ] {
            let result = csv_input(OneByte(bytes))
                .and_then(|mut reader| reader.read_to_end(&mut Vec::new()));
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }
}
