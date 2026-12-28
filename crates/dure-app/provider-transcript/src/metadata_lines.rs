//! Bounded JSONL reads for metadata, never for displaying a transcript.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

const BLOCK: usize = 1024 * 1024;

/// Visit physical lines up to the opening length. The callback gets the text
/// (None for invalid UTF-8, empty for a skipped record) and whether the writer
/// finished the line. Return false to stop. Only complete lines advance the
/// returned byte offset, so a growing log can be resumed exactly once.
pub fn visit_metadata_lines(
    path: &Path,
    from: u64,
    visit: impl FnMut(Option<&str>, bool) -> bool,
) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let bytes = file.metadata()?.len().saturating_sub(from);
    if from != 0 {
        file.seek(SeekFrom::Start(from))?;
    }
    let reader = BufReader::with_capacity(bytes.clamp(8192, 128 * 1024) as usize, file.take(bytes));
    Ok(scan(reader, from, &mut Vec::new(), visit))
}

fn scan(
    mut reader: impl BufRead,
    mut offset: u64,
    buf: &mut Vec<u8>,
    mut visit: impl FnMut(Option<&str>, bool) -> bool,
) -> u64 {
    let mut warned = false;
    loop {
        buf.clear();
        let mut projection = Projection::default();
        let mut valid = true;
        let mut fits = true;
        let mut bytes = 0;
        loop {
            let space = BLOCK - buf.len();
            let read = reader.by_ref().take(space as u64).read_until(b'\n', buf);
            let Ok(n) = read else {
                // The caller may have already counted previous records.
                // Never rewind their resume offset on a later read failure.
                visit(None, false);
                return offset;
            };
            bytes += n as u64;
            if bytes == 0 {
                return offset;
            }
            if buf.len() < BLOCK || buf.ends_with(b"\n") {
                break;
            }
            if !warned {
                eprintln!(
                    "Large conversation record at byte {offset}: limiting strings for metadata"
                );
                warned = true;
            }
            // Carry an incomplete UTF-8 character into the next block.
            let len = match std::str::from_utf8(buf) {
                Ok(_) => buf.len(),
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                Err(_) => {
                    valid = false;
                    buf.len()
                }
            };
            fits = fits && projection.push(&buf[..len]);
            buf.drain(..len);
        }
        let terminated = buf.ends_with(b"\n");
        let raw = if bytes >= BLOCK as u64 && !projection.bytes.is_empty() {
            valid &= std::str::from_utf8(buf).is_ok();
            if fits && projection.push(buf) {
                &projection.bytes[..]
            } else {
                eprintln!("Skipping oversized conversation metadata at byte {offset}");
                &[]
            }
        } else {
            &buf[..]
        };
        let line = std::str::from_utf8(raw).ok().filter(|_| valid).map(|s| {
            let s = s.strip_suffix('\n').unwrap_or(s);
            s.strip_suffix('\r').unwrap_or(s)
        });
        if terminated {
            offset += bytes;
        }
        if !visit(line, terminated) || !terminated {
            return offset;
        }
    }
}

/// A tool output or image can dwarf the metadata following it. On oversized
/// records keep the JSON structure and the start of each string. The provider
/// parsers still decide which fields are meaningful. Never split an escape,
/// a surrogate pair or a UTF-8 character at the cut.
#[derive(Default)]
struct Projection {
    bytes: Vec<u8>,
    quoted: bool,
    escaped: bool,
    string_start: usize,
    skipping: bool,
}

impl Projection {
    fn push(&mut self, chunk: &[u8]) -> bool {
        // Most of a long tool result is in blocks with no quote at all.
        // Only the parity of trailing escapes can affect the next block.
        if self.skipping && !chunk.contains(&b'"') {
            let slashes = chunk.iter().rev().take_while(|&&b| b == b'\\').count();
            self.escaped = (slashes == chunk.len() && self.escaped) ^ (slashes % 2 == 1);
            return true;
        }
        for &byte in chunk {
            if self.quoted
                && !self.skipping
                && self.bytes.len() - self.string_start >= 16 * 1024
                && !self.bytes[self.bytes.len() - 12..].contains(&b'\\')
                && !matches!(byte, 0x80..=0xbf)
            {
                self.skipping = true;
            }
            if byte == b'"' && !self.escaped {
                self.quoted = !self.quoted;
                self.string_start = self.bytes.len();
                self.skipping = false;
            }
            self.escaped = byte == b'\\' && !self.escaped;
            if !self.skipping {
                if self.bytes.len() == BLOCK {
                    return false;
                }
                self.bytes.push(byte);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn first_record_does_not_read_the_following_payload() {
        let mut source = Cursor::new(
            b"{}\n"
                .iter()
                .copied()
                .chain(std::iter::repeat_n(b'x', BLOCK))
                .collect::<Vec<_>>(),
        );
        let mut buffer = Vec::new();
        let end = scan(&mut source, 0, &mut buffer, |line, _| {
            assert_eq!(line, Some("{}"));
            false
        });
        assert_eq!(end, 3);
        assert_eq!(source.position(), end);
    }

    #[test]
    fn projection_survives_split_unicode_and_escaped_quotes_at_the_block_edge() {
        let mut line = String::from(r#"{"blob":""#);
        line.push_str(&"a".repeat(BLOCK - line.len() - 1));
        line.push('🦀');
        // The crab's first byte moves on, so the second block ends one byte
        // before twice the size: with the backslash that escapes the quote.
        line.push_str(&"x".repeat(2 * BLOCK - line.len() - 2));
        line.push_str(r#"\"tail","id":"still here"}"#);
        let mut seen = 0;
        let mut buffer = Vec::new();
        let end = scan(line.as_bytes(), 0, &mut buffer, |text, complete| {
            let text = text.unwrap();
            assert!(text.len() <= BLOCK);
            assert!(!complete);
            let value: serde_json::Value = serde_json::from_str(text).unwrap();
            assert_eq!(value["id"], "still here");
            seen += 1;
            true
        });
        assert!(buffer.capacity() <= 2 * BLOCK);
        assert_eq!(seen, 1);
        assert_eq!(end, 0);
    }

    #[test]
    fn an_unrepresentable_record_costs_one_line_even_before_a_valid_title() {
        let input = format!("[{}0]\n{{}}\n", "0,".repeat(BLOCK));
        let mut lines = Vec::new();
        let mut buffer = Vec::new();
        let end = scan(input.as_bytes(), 0, &mut buffer, |text, _| {
            lines.push(text.unwrap().to_owned());
            true
        });
        assert_eq!(end, input.len() as u64);
        assert!(buffer.capacity() <= 2 * BLOCK);
        assert_eq!(lines, ["", "{}"]);
    }
}
