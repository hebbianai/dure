//! Output no program should print, and some that programs do: random bytes,
//! broken and unfinished control sequences, links that aren't text, piles of
//! combining marks, very long lines. The same seed gives the same bytes.
//!
//! Also used by hmux-runtime's `standalone_smoke`, which sends it through a
//! real Host, so this file depends on nothing but the standard library.

pub struct HostileOutput {
    state: u64,
}

/// Ends whatever the output before it left open, without clearing the screen
/// or the history, so that the line after it can be read. Cancels a sequence,
/// leaves the alternate screen, and resets margins, character sets, styles,
/// links, wrapping and held updates.
const READABLE_AGAIN: &str = "\x18\x1b\\\x1b[!p\x1b[?1049l\x1b[?2026l\x1b[?69l\x1b[r\x1b(B\x0f\
                              \x1b[?7h\x1b[0m\x1b]8;;\x1b\\\x1b[999;1H\r\n";

impl HostileOutput {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        }
    }

    pub fn below(&mut self, bound: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state % bound as u64) as usize
    }

    /// `pieces` of output for a terminal of `cells`, then a line that says
    /// `marker`, which a person must be able to read.
    pub fn round(&mut self, pieces: usize, cells: usize, marker: &str) -> Vec<u8> {
        let mut output = Vec::new();
        for _ in 0..pieces {
            self.piece(cells, &mut output);
        }
        output.extend_from_slice(READABLE_AGAIN.as_bytes());
        output.extend_from_slice(marker.as_bytes());
        output
    }

    fn piece(&mut self, cells: usize, output: &mut Vec<u8>) {
        match self.below(16) {
            0 | 1 => self.bytes(200, output),
            2 | 3 => self.text(60, output),
            4 | 5 => self.link(output),
            6 => {
                // More marks than a cell can hold.
                output.push(b'e');
                for _ in 0..self.below(1_500) {
                    let mark = [0x300, 0xfe0f, 0x200d, 0x20dd][self.below(4)];
                    character(mark + self.below(16) as u32, output);
                }
            }
            7 => {
                // One line of up to four screens.
                let character = b"y 0"[self.below(3)];
                output.resize(output.len() + self.below(cells * 4), character);
            }
            8 => {
                for _ in 0..self.below(40) {
                    self.parameters(b'm', output);
                    output.push(b's');
                }
            }
            9 | 10 => {
                let last = 0x40 + self.below(0x3f) as u8;
                self.parameters(last, output);
            }
            11 => {
                // A title, a folder, colors, a clipboard: an OSC of any number.
                output.extend_from_slice(format!("\x1b]{};", self.below(140)).as_bytes());
                self.bytes(6_000, output);
                self.end(output);
            }
            12 => {
                output.extend_from_slice(
                    [&b"\x1bP"[..], b"\x1b_", b"\x1b^", b"\x1bX"][self.below(4)],
                );
                self.bytes(300, output);
                self.end(output);
            }
            13 => output.extend_from_slice(
                [
                    &b"\x1b(0"[..],
                    b"\x0e",
                    b"\x1b)0",
                    b"\x1b7",
                    b"\x1b8",
                    b"\x1bM",
                ][self.below(6)],
            ),
            14 => {
                for _ in 0..self.below(60) {
                    self.text(6, output);
                    output.extend_from_slice(b"\r\n");
                }
            }
            // Cut characters, and bytes UTF-8 never has.
            _ => output.extend_from_slice(
                [
                    &b"\xc3"[..],
                    b"\xe2\x82",
                    b"\xf0\x9f\x98",
                    b"\xc0\x80",
                    b"\xed\xa0\x80",
                    b"\xff",
                ][self.below(6)],
            ),
        }
    }

    /// A link to anything, around text, sometimes never closed.
    fn link(&mut self, output: &mut Vec<u8>) {
        output.extend_from_slice(b"\x1b]8;");
        if self.below(2) == 0 {
            output.extend_from_slice(format!("id={}", self.below(9)).as_bytes());
        }
        output.extend_from_slice(b";file:///");
        match self.below(3) {
            // A file name in an older encoding.
            0 => output.extend_from_slice(b"caf\xe9"),
            1 => output.resize(output.len() + self.below(5_000), b'a'),
            _ => self.bytes(80, output),
        }
        self.end(output);
        self.text(20, output);
        if self.below(4) != 0 {
            output.extend_from_slice(b"\x1b]8;;\x1b\\");
        }
    }

    fn end(&mut self, output: &mut Vec<u8>) {
        output.extend_from_slice([&b"\x1b\\"[..], b"\x07", b"\x18", b""][self.below(4)]);
    }

    fn parameters(&mut self, last: u8, output: &mut Vec<u8>) {
        output.extend_from_slice(b"\x1b[");
        output.extend_from_slice([&b""[..], b"?", b">", b"="][self.below(8).min(3)]);
        for _ in 0..self.below(8) {
            let number = [self.below(10), self.below(300), self.below(100_000)][self.below(3)];
            output.extend_from_slice(number.to_string().as_bytes());
            output.push(b";:"[self.below(5) / 4]);
        }
        output.push(last);
    }

    fn bytes(&mut self, most: usize, output: &mut Vec<u8>) {
        for _ in 0..self.below(most) {
            output.push(self.below(256) as u8);
        }
    }

    fn text(&mut self, most: usize, output: &mut Vec<u8>) {
        for _ in 0..self.below(most) {
            let value = match self.below(6) {
                0..=2 => 0x20 + self.below(0x5f) as u32,
                3 => 0xac00 + self.below(11_172) as u32,
                4 => 0x1f300 + self.below(0x2ff) as u32,
                _ => self.below(0x11_0000) as u32,
            };
            character(value, output);
        }
    }
}

fn character(value: u32, output: &mut Vec<u8>) {
    let character = char::from_u32(value).unwrap_or('?');
    output.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
}
