//! Whether the program is in the middle of a synchronized update (DEC private
//! mode 2026): it changes its screen in several writes and asks terminals to
//! show the result only once it is whole. The terminal model applies each
//! write as it comes, so until the update ends the screen may be half of one
//! frame and half of the next.

/// Follows the mode in the program's output, also when a write splits its
/// sequence.
#[derive(Debug, Default)]
pub(super) struct SynchronizedUpdate {
    open: bool,
    sequence: Sequence,
}

#[derive(Debug, Default)]
enum Sequence {
    #[default]
    None,
    Escape,
    Csi,
    /// The mode being read in a private mode sequence (`CSI ?`), and whether
    /// an earlier one in it was this one.
    Modes {
        mode: u32,
        matched: bool,
    },
}

const SYNCHRONIZED_UPDATE: u32 = 2026;

impl SynchronizedUpdate {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn ingest(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.sequence = match (&self.sequence, byte) {
                (_, 0x1b) => Sequence::Escape,
                (Sequence::Escape, b'[') => Sequence::Csi,
                (Sequence::Escape, b'c') => {
                    self.open = false;
                    Sequence::None
                }
                (Sequence::Csi, b'?') => Sequence::Modes {
                    mode: 0,
                    matched: false,
                },
                (Sequence::Modes { mode, matched }, b'0'..=b'9') => Sequence::Modes {
                    mode: mode
                        .saturating_mul(10)
                        .saturating_add(u32::from(byte - b'0')),
                    matched: *matched,
                },
                (Sequence::Modes { mode, matched }, b';') => Sequence::Modes {
                    mode: 0,
                    matched: *matched || *mode == SYNCHRONIZED_UPDATE,
                },
                (Sequence::Modes { mode, matched }, b'h' | b'l') => {
                    if *matched || *mode == SYNCHRONIZED_UPDATE {
                        self.open = byte == b'h';
                    }
                    Sequence::None
                }
                _ => Sequence::None,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_is_open_from_its_start_to_its_end() {
        let mut update = SynchronizedUpdate::default();
        for (output, open) in [
            ("text\x1b[?25l", false),
            ("\x1b[?2026h\x1b[2Jhalf", true),
            ("a frame\x1b[?20", true),
            ("26l", false),
            ("\x1b[?2026$p", false),
            ("\x1b[?25;2026hx", true),
            ("\x1b[2026l", true),
            ("\x1bc", false),
        ] {
            update.ingest(output.as_bytes());
            assert_eq!(update.is_open(), open, "{output:?}");
        }
    }
}
