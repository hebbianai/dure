use hmux_host::terminal_replay::{ControllerDraftEdit, DraftText, PastePadding};

use crate::controller_input_effect::DraftFold;
use crate::input_transaction::InputAdmission;

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const MARKER_LEN: usize = PASTE_START.len();

const LEFT_OR_HOME: DraftFold = DraftFold::Edit(ControllerDraftEdit::EditedUncounted);
const BACKSPACE: DraftFold = DraftFold::Edit(ControllerDraftEdit::Erased(1));

/// What terminals send for keys that cannot put text into a line editor, with
/// the edit each makes to a draft. Legacy byte input carries no typed key, so
/// only a frame that is exactly one of these is that keypress; anything
/// longer may carry text.
const NON_INSERTING_KEY_CHUNKS: &[(&[u8], DraftFold)] = &[
    // Escape, which also asks a working agent turn to stop, and Shift+Tab.
    (b"\x1b", DraftFold::InterruptRequest),
    (b"\x1b[Z", DraftFold::NonInsertingKey),
    // Left and Home move the cursor into the line, in normal and application
    // cursor-key mode; Right and End leave a cursor at its end where it is,
    // though Right may accept a suggestion a line editor shows after it.
    (b"\x1b[D", LEFT_OR_HOME),
    (b"\x1bOD", LEFT_OR_HOME),
    (b"\x1b[H", LEFT_OR_HOME),
    (b"\x1bOH", LEFT_OR_HOME),
    (b"\x1b[1~", LEFT_OR_HOME),
    (b"\x1b[C", DraftFold::MayAcceptSuggestion),
    (b"\x1bOC", DraftFold::MayAcceptSuggestion),
    (b"\x1b[F", DraftFold::NonInsertingKey),
    (b"\x1bOF", DraftFold::NonInsertingKey),
    (b"\x1b[4~", DraftFold::NonInsertingKey),
    // Backspace in both encodings; Insert, Delete and Ctrl+C.
    (b"\x7f", BACKSPACE),
    (b"\x08", BACKSPACE),
    (b"\x1b[2~", DraftFold::NonInsertingKey),
    (b"\x1b[3~", DraftFold::NonInsertingKey),
    (b"\x03", DraftFold::NonInsertingKey),
    // F1-F12.
    (b"\x1bOP", DraftFold::NonInsertingKey),
    (b"\x1bOQ", DraftFold::NonInsertingKey),
    (b"\x1bOR", DraftFold::NonInsertingKey),
    (b"\x1bOS", DraftFold::NonInsertingKey),
    (b"\x1b[11~", DraftFold::NonInsertingKey),
    (b"\x1b[12~", DraftFold::NonInsertingKey),
    (b"\x1b[13~", DraftFold::NonInsertingKey),
    (b"\x1b[14~", DraftFold::NonInsertingKey),
    (b"\x1b[15~", DraftFold::NonInsertingKey),
    (b"\x1b[17~", DraftFold::NonInsertingKey),
    (b"\x1b[18~", DraftFold::NonInsertingKey),
    (b"\x1b[19~", DraftFold::NonInsertingKey),
    (b"\x1b[20~", DraftFold::NonInsertingKey),
    (b"\x1b[21~", DraftFold::NonInsertingKey),
    (b"\x1b[23~", DraftFold::NonInsertingKey),
    (b"\x1b[24~", DraftFold::NonInsertingKey),
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct SubmitScan {
    submitted: bool,
    /// The chunk put text into the line before its last submit, so that
    /// submit carries it.
    text_before_submit: bool,
    /// Edits before a single Enter. Multiple submits keep only the
    /// conservative text classification above.
    submitted_edits: Vec<ControllerDraftEdit>,
    /// Edits to the line after the chunk's last submit, or the whole chunk's
    /// when it has none, in order with runs of one kind merged.
    edits: Vec<ControllerDraftEdit>,
}

impl SubmitScan {
    fn submit(&mut self) {
        self.text_before_submit |= self.edits.iter().any(|edit| match edit {
            ControllerDraftEdit::Inserted(text) => text.chars() > 0,
            ControllerDraftEdit::InsertedUncounted => true,
            ControllerDraftEdit::Erased(_) | ControllerDraftEdit::EditedUncounted => false,
        });
        if self.submitted {
            self.submitted_edits.clear();
            self.edits.clear();
        } else {
            self.submitted_edits = std::mem::take(&mut self.edits);
            self.submitted = true;
        }
    }

    /// One byte of text written into the line, joining the text written just
    /// before it. `DraftText` counts its characters.
    fn insert(&mut self, byte: u8) {
        if let Some(ControllerDraftEdit::Inserted(text)) = self.edits.last_mut() {
            text.push(byte);
        } else {
            let mut text = DraftText::default();
            text.push(byte);
            self.edits.push(ControllerDraftEdit::Inserted(text));
        }
    }

    fn edit(&mut self, edit: ControllerDraftEdit) {
        match (self.edits.last_mut(), edit) {
            (Some(ControllerDraftEdit::Erased(run)), ControllerDraftEdit::Erased(count)) => {
                *run = run.saturating_add(count);
            }
            (Some(last), edit) if *last == edit => {}
            (_, edit) => self.edits.push(edit),
        }
    }
}

/// What one byte typed outside a paste does to the line.
enum TypedByte {
    /// A character, or a UTF-8 continuation byte completing one, so a
    /// character split across PTY writes counts once.
    Text,
    /// Backspace.
    Erase,
    /// Control bytes other than Backspace may complete, recall or yank text
    /// the Host cannot count.
    Uncounted,
}

fn typed_byte(byte: u8) -> TypedByte {
    match byte {
        0x7f | 0x08 => TypedByte::Erase,
        0x20..=0x7e | 0x80..=0xff => TypedByte::Text,
        0x00..=0x07 | 0x09..=0x1f => TypedByte::Uncounted,
    }
}

/// The length of the complete terminal report `bytes` starts with: a focus
/// report (`CSI I`, `CSI O`) or an SGR mouse report (`CSI < b ; x ; y M` or
/// `m`). A terminal sends these on its own once the application turns on
/// focus or SGR mouse reporting, and a terminal attached with `hmux attach`
/// forwards them as raw bytes. Structured clients send the same facts as
/// focus and pointer intents, which never edit the line either. No key
/// encodes as either report, so they put nothing into the line. X10
/// and urxvt mouse reports are not recognized: `CSI M` is also a function key
/// in SCO keyboard mode and their fields cannot be told from typed text.
fn terminal_report_len(bytes: &[u8]) -> Option<usize> {
    const CSI_LEN: usize = 2;
    match bytes {
        [0x1b, b'[', b'I' | b'O', ..] => Some(CSI_LEN + 1),
        [0x1b, b'[', b'<', fields @ ..] => {
            let mut length = 0;
            for final_bytes in [b";".as_slice(), b";", b"Mm"] {
                let digits = fields[length..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_digit())
                    .count();
                if digits == 0 || !final_bytes.contains(fields.get(length + digits)?) {
                    return None;
                }
                length += digits + 1;
            }
            Some(CSI_LEN + 1 + length)
        }
        _ => None,
    }
}

/// The length of the complete key sequence `bytes` starts with: a CSI
/// (`ESC [`, parameter and intermediate bytes, a final byte) or SS3 (`ESC O`
/// and one final byte) sequence, as terminals encode arrows, Home, Delete
/// and other cursor and function keys. Its bytes after `ESC` are part of the
/// key, not characters typed into the line. Paste markers and terminal
/// reports are matched before this. A sequence split across writes is not
/// reassembled and stays byte-wise input, which only counts more.
fn key_sequence_len(bytes: &[u8]) -> Option<usize> {
    const FINAL: std::ops::RangeInclusive<u8> = 0x40..=0x7e;
    match bytes {
        [0x1b, b'O', last, ..] if FINAL.contains(last) => Some(3),
        [0x1b, b'[', body @ ..] => {
            let parameters = body
                .iter()
                .take_while(|byte| (0x30..=0x3f).contains(*byte))
                .count();
            let intermediates = body[parameters..]
                .iter()
                .take_while(|byte| (0x20..=0x2f).contains(*byte))
                .count();
            let last = *body.get(parameters + intermediates)?;
            FINAL
                .contains(&last)
                .then_some(2 + parameters + intermediates + 1)
        }
        _ => None,
    }
}

/// Streaming classifier for controller input: reports whether a chunk carries
/// a submit keystroke and which edits its accepted bytes make to the line
/// after the last submit. Typed characters and Backspaces are counted;
/// completion, history recall and other control sequences are input the Host
/// cannot count, while complete focus and SGR mouse reports outside a paste
/// edit nothing. A bare CR/LF outside bracketed paste (and not the newline
/// half of Alt+Enter) submits input. Paste envelopes and Alt+Enter pairs may
/// split across input frames, so the scanner keeps the unfinished marker
/// prefix between calls. A report split across writes is not reassembled and
/// stays input the Host cannot count.
#[derive(Default)]
pub(crate) struct SubmitScanner {
    in_bracketed_paste: bool,
    carried: Vec<u8>,
}

impl SubmitScanner {
    #[cfg(test)]
    fn observe(&mut self, bytes: &[u8]) -> SubmitScan {
        self.observe_chunk(bytes, false)
    }

    fn observe_chunk(&mut self, bytes: &[u8], continues_frame: bool) -> SubmitScan {
        let mut buffer = std::mem::take(&mut self.carried);
        let carried_len = if continues_frame { 0 } else { buffer.len() };
        buffer.extend_from_slice(bytes);
        let mut scan = SubmitScan::default();
        let mut index = 0;
        while index < buffer.len() {
            let rest = &buffer[index..];
            if rest.starts_with(PASTE_START) {
                self.in_bracketed_paste = true;
                index += MARKER_LEN;
                continue;
            }
            if rest.starts_with(PASTE_END) {
                self.in_bracketed_paste = false;
                index += MARKER_LEN;
                continue;
            }
            if rest[0] == 0x1b {
                if !self.in_bracketed_paste {
                    if let Some(length) = terminal_report_len(rest) {
                        index += length;
                        continue;
                    }
                    // An arrow or other cursor key: one key whose effect on
                    // the line the Host cannot count, not typed characters.
                    if let Some(length) = key_sequence_len(rest) {
                        scan.edit(ControllerDraftEdit::InsertedUncounted);
                        index += length;
                        continue;
                    }
                }
                // The frame may end inside a paste envelope marker; defer
                // those bytes to the next chunk instead of misreading them
                // byte-wise.
                if rest.len() < MARKER_LEN
                    && (PASTE_START.starts_with(rest) || PASTE_END.starts_with(rest))
                {
                    self.carried = rest.to_vec();
                    return scan;
                }
                // Alt+Enter (newline insert, not a submit) always arrives as
                // one frame. A carried ESC completed by a later frame is two
                // keypresses — Esc, then a real Enter — so only pair fresh
                // bytes. Which line editors insert the newline is unknown.
                if index >= carried_len && matches!(rest.get(1), Some(b'\r') | Some(b'\n')) {
                    scan.edit(ControllerDraftEdit::InsertedUncounted);
                    index += 2;
                    continue;
                }
            }
            // A pasted byte is inserted literally.
            let byte = rest[0];
            if self.in_bracketed_paste {
                scan.insert(byte);
            } else if matches!(byte, b'\r' | b'\n') {
                scan.submit();
            } else {
                match typed_byte(byte) {
                    TypedByte::Text => scan.insert(byte),
                    TypedByte::Erase => scan.edit(ControllerDraftEdit::Erased(1)),
                    TypedByte::Uncounted => scan.edit(ControllerDraftEdit::InsertedUncounted),
                }
            }
            index += 1;
        }
        scan
    }

    /// The fold for a whole frame that is one keypress that cannot insert
    /// text, outside a bracketed paste. Inside one the same bytes are pasted
    /// content.
    fn non_inserting_key_fold(&self, bytes: &[u8]) -> Option<DraftFold> {
        if self.in_bracketed_paste {
            return None;
        }
        NON_INSERTING_KEY_CHUNKS
            .iter()
            .find(|(chunk, _)| *chunk == bytes)
            .map(|(_, fold)| fold.clone())
    }

    /// Track the envelope even if a short write leaves it open. The
    /// reserved paste belongs to the sender, not to the person's draft.
    pub(crate) fn observe_reserved_paste(&mut self, bytes: &[u8], continues: bool) {
        self.observe_chunk(bytes, continues);
    }

    /// Whether a paste is still open: keys written now are part of it.
    pub(crate) fn is_in_paste(&self) -> bool {
        self.in_bracketed_paste
    }

    /// Forget paste and carry state. Called when stream continuity breaks —
    /// a controller change or writer disconnect can strand an unclosed paste
    /// envelope, which would otherwise classify every later Enter as paste
    /// content and silently disable submit detection for the session.
    pub(crate) fn reset(&mut self) {
        self.in_bracketed_paste = false;
        self.carried.clear();
    }
}

/// One accepted PTY prefix of an input frame, and where it falls in it.
pub(crate) struct WrittenPrefix<'a> {
    pub(crate) bytes: &'a [u8],
    /// An earlier prefix of the same frame was written before it.
    pub(crate) continues_frame: bool,
    /// It ends the frame.
    pub(crate) completes_frame: bool,
}

impl<'a> WrittenPrefix<'a> {
    /// Only a typed text submission may split an unbracketed paste.
    /// Leave its internal line endings in the encoded body.
    pub(crate) fn submitted_paste(bytes: &'a [u8], allow_plain: bool) -> Option<&'a str> {
        let frame = Self {
            bytes,
            continues_frame: false,
            completes_frame: true,
        };
        let text = frame.submitted_text()?;
        ((allow_plain || bytes.starts_with(PASTE_START)) && !text.contains('\x1b')).then_some(text)
    }

    /// omp 19.8.15 appends a space when it expands a paste chip. Keep the
    /// first submission in one write with one Enter, below the chip limits
    /// (1,000 JS string units or ten lines) in each bracketed segment.
    pub(crate) fn omp_paste(text: &str) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let (mut start, mut units, mut lines) = (0, 0, 1);
        for (i, ch) in text.char_indices() {
            let newline = usize::from(ch == '\n' || (ch == '\r' && !text[i..].starts_with("\r\n")));
            if units + ch.len_utf16() > 1000 || lines + newline > 10 {
                let end = if ch == '\n' && text[..i].ends_with('\r') {
                    i - 1
                } else {
                    i
                };
                bytes.extend_from_slice(PASTE_START);
                bytes.extend_from_slice(&text.as_bytes()[start..end]);
                bytes.extend_from_slice(PASTE_END);
                start = end;
                units = i - end;
                lines = 1;
            }
            units += ch.len_utf16();
            lines += newline;
        }
        if start == 0 {
            return None;
        }
        bytes.extend_from_slice(PASTE_START);
        bytes.extend_from_slice(&text.as_bytes()[start..]);
        bytes.extend_from_slice(PASTE_END);
        bytes.push(b'\r');
        Some(bytes)
    }

    /// Apply padding to a validated submitted paste, keeping the final
    /// Enter separate. Return the inserted range for a zero-byte retry.
    pub(crate) fn pad_paste(bytes: &mut Vec<u8>, padding: PastePadding) -> std::ops::Range<usize> {
        let submit = bytes.len() - 1;
        let (at, count) = match padding {
            PastePadding::Inside(n) if bytes.starts_with(PASTE_START) => {
                (submit - PASTE_END.len(), n)
            }
            PastePadding::Inside(n) => (submit, n),
            PastePadding::After => (submit, 1),
        };
        bytes.splice(at..at, std::iter::repeat_n(b' ', count));
        at..at + count
    }

    /// Only a single complete text-and-Enter write can be compared with a
    /// whole editor. Never identify a message by a partial write or by the
    /// scanner's bounded draft preview.
    fn submitted_text(&self) -> Option<&'a str> {
        if self.continues_frame || !self.completes_frame {
            return None;
        }
        let body = self.bytes.strip_suffix(b"\r")?;
        let text = if let Some(paste) = body.strip_prefix(PASTE_START) {
            paste.strip_suffix(PASTE_END)?
        } else {
            body
        };
        std::str::from_utf8(text).ok()
    }
}

/// Applies the semantic effects of one accepted draft-capable PTY prefix of
/// input `admission` let through, decided on a `read` of the program's
/// status. Unix and Windows call this for complete and partial writes while
/// holding their serialized writer and Host state.
pub(crate) fn fold_written_input_prefix(
    host: &mut hmux_host::session_host::SessionHost,
    fence: &hmux_host::local_protocol::SessionFence,
    scanner: &mut SubmitScanner,
    prefix: WrittenPrefix<'_>,
    admission: &InputAdmission,
    person_override: Option<bool>,
    read: hmux_host::terminal_replay::ProgramStatusRead,
) -> Result<
    Option<hmux_host::local_protocol::AgentRuntimeStateProjection>,
    hmux_host::session_host::SessionHostError,
> {
    let WrittenPrefix {
        bytes,
        continues_frame,
        completes_frame,
    } = prefix;
    // Legacy byte input has no typed Key intent. A whole frame that is one
    // keypress that cannot insert text (a bare Escape, an arrow, Backspace,
    // Ctrl+C...) outside paste is that key, not typed text. It carries no
    // submit and no paste marker, so the scanner needs nothing from it. A
    // partial write of a longer sequence is not such a key and is scanned.
    if !continues_frame && completes_frame {
        if let Some(fold) = scanner.non_inserting_key_fold(bytes) {
            return match fold {
                DraftFold::Edit(edit) => host.record_controller_draft_edit(fence, edit, read),
                DraftFold::InterruptRequest => host.record_controller_interrupt_request(fence),
                DraftFold::NonInsertingKey => host.record_controller_non_inserting_key(fence),
                DraftFold::MayAcceptSuggestion => {
                    host.record_controller_suggestion_key(fence, read)
                }
                DraftFold::Bytes | DraftFold::WriteOnly => {
                    host.record_controller_write(fence)?;
                    Ok(None)
                }
            };
        }
    }
    let scan = scanner.observe_chunk(bytes, continues_frame);
    // A submit and each draft edit record their own write, and the Host
    // decides whether it consumes fresh-prompt authority (a key answering a
    // program's dialog does not). Only a write with neither is recorded here.
    let mut runtime_state = if scan.submitted {
        // A startup answer can arrive as one write (send-keys Down Enter).
        // Let the Host settle it exactly as it does separate keypresses.
        let mut carries_text = scan.text_before_submit;
        let text = if matches!(admission, InputAdmission::Ordinary)
            && !host.has_agent_runtime_state()
            && !scan.submitted_edits.is_empty()
        {
            for edit in scan.submitted_edits {
                host.record_controller_draft_edit(fence, edit, read)?;
            }
            carries_text = false;
            None
        } else if matches!(
            scan.submitted_edits.as_slice(),
            [ControllerDraftEdit::Inserted(_)]
        ) {
            prefix.submitted_text()
        } else {
            None
        };
        host.record_written_submit(
            fence,
            admission.submit_write(carries_text),
            read,
            person_override,
            text,
        )?
    } else {
        if scan.edits.is_empty() {
            host.record_controller_write(fence)?;
        }
        None
    };
    // Each projection is the Host's whole current state, so the newest one
    // supersedes any earlier one from the same chunk.
    for edit in scan.edits {
        if let Some(projection) = host.record_controller_draft_edit(fence, edit, read)? {
            runtime_state = Some(projection);
        }
    }
    Ok(runtime_state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ControllerDraftEdit::{EditedUncounted, Erased, Inserted, InsertedUncounted};

    fn text(text: &str) -> ControllerDraftEdit {
        ControllerDraftEdit::inserted(text)
    }

    #[test]
    fn only_a_whole_submitted_write_identifies_the_message() {
        let text = format!("{}\nlast", "한".repeat(220));
        let paste = format!("\x1b[200~{text}\x1b[201~\r");
        let whole = WrittenPrefix {
            bytes: paste.as_bytes(),
            continues_frame: false,
            completes_frame: true,
        };
        assert_eq!(whole.submitted_text(), Some(text.as_str()));
        assert_eq!(
            WrittenPrefix {
                continues_frame: true,
                ..whole
            }
            .submitted_text(),
            None
        );
        assert_eq!(
            WrittenPrefix {
                completes_frame: false,
                ..whole
            }
            .submitted_text(),
            None
        );
        assert_eq!(
            WrittenPrefix {
                bytes: b"plain\r",
                ..whole
            }
            .submitted_text(),
            Some("plain")
        );
        for bytes in [b"\x1b[200~open\r".as_slice(), b"\xff\r", b"no submit"] {
            assert_eq!(WrittenPrefix { bytes, ..whole }.submitted_text(), None);
        }
    }

    #[test]
    fn plain_typing_is_not_a_submit() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe("사가 4단계".as_bytes()).submitted);
        assert!(!scanner.observe(b"a").submitted);
        assert!(!scanner.observe(b"\x1b[A").submitted);
    }

    #[test]
    fn alt_enter_keeps_one_frame_semantics_across_partial_writes() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe_chunk(b"\x1b", false).submitted);
        assert!(!scanner.observe_chunk(b"\r", true).submitted);
        let mut separate_frames = SubmitScanner::default();
        assert!(!separate_frames.observe_chunk(b"\x1b", false).submitted);
        assert!(separate_frames.observe_chunk(b"\r", false).submitted);
    }

    #[test]
    fn a_non_inserting_key_is_one_whole_chunk_outside_paste() {
        let scanner = SubmitScanner::default();
        for (keypress, fold) in NON_INSERTING_KEY_CHUNKS {
            assert_eq!(
                scanner.non_inserting_key_fold(keypress),
                Some(fold.clone()),
                "{keypress:?}"
            );
            assert!(!SubmitScanner::default().observe(keypress).submitted);
        }
        assert_eq!(
            scanner.non_inserting_key_fold(b"\x1b"),
            Some(DraftFold::InterruptRequest)
        );
        assert_eq!(
            scanner.non_inserting_key_fold(b"\x1b[D"),
            Some(DraftFold::Edit(EditedUncounted))
        );
        assert_eq!(
            scanner.non_inserting_key_fold(b"\x7f"),
            Some(DraftFold::Edit(Erased(1)))
        );
        for chunk in [
            b"".as_slice(),
            b"\x1b[D\x1b[D",
            b"\x7fx",
            b"\x7f\x7f",
            b"\x1b[A",
            b"\x1b[5~",
            b"\x1b[1;2D",
            b"\x1bb",
            b"\t",
            b"\r",
        ] {
            assert_eq!(scanner.non_inserting_key_fold(chunk), None, "{chunk:?}");
        }
        let mut pasting = SubmitScanner::default();
        pasting.observe(b"\x1b[200~");
        assert_eq!(pasting.non_inserting_key_fold(b"\x7f"), None);
        pasting.observe(b"\x1b[201~");
        assert_eq!(
            pasting.non_inserting_key_fold(b"\x7f"),
            Some(DraftFold::Edit(Erased(1)))
        );
    }

    #[test]
    fn typed_characters_and_backspaces_are_counted_and_other_controls_are_not() {
        let mut scanner = SubmitScanner::default();
        assert_eq!(scanner.observe(b"ab").edits, vec![text("ab")]);
        assert_eq!(scanner.observe("한글".as_bytes()).edits, vec![text("한글")]);
        assert_eq!(scanner.observe(b"\x7f\x7f\x08").edits, vec![Erased(3)]);
        assert_eq!(
            scanner.observe(b"ab\x7f").edits,
            vec![text("ab"), Erased(1)]
        );
        assert_eq!(scanner.observe(b"\t").edits, vec![InsertedUncounted]);
        assert_eq!(scanner.observe(b"\x12\x19").edits, vec![InsertedUncounted]);
        assert_eq!(scanner.observe(b"\x1b[A").edits, vec![InsertedUncounted]);
        assert_eq!(scanner.observe(b"\x1b\r").edits, vec![InsertedUncounted]);
        assert_eq!(scanner.observe(b"").edits, Vec::new());
    }

    /// A cursor key is one key the Host cannot count, in normal and
    /// application cursor-key mode and with modifiers, wherever it falls in
    /// a write; Alt+letter stays Escape and a typed letter.
    #[test]
    fn a_cursor_key_sequence_is_one_uncounted_key() {
        let mut scanner = SubmitScanner::default();
        for key in [b"\x1b[B".as_slice(), b"\x1bOB", b"\x1b[1;5D", b"\x1b[3~"] {
            assert_eq!(
                scanner.observe(key).edits,
                vec![InsertedUncounted],
                "{key:?}"
            );
        }
        assert_eq!(
            scanner.observe(b"ab\x1b[Dc").edits,
            vec![text("ab"), InsertedUncounted, text("c")]
        );
        let down_then_enter = scanner.observe(b"\x1b[B\r");
        assert!(down_then_enter.submitted && down_then_enter.text_before_submit);
        assert_eq!(
            scanner.observe(b"\x1bb").edits,
            vec![InsertedUncounted, text("b")]
        );
        // A key split across writes is read byte-wise.
        assert_eq!(
            scanner.observe(b"\x1b[1;").edits,
            vec![InsertedUncounted, text("[1;")]
        );
    }

    #[test]
    fn a_character_split_across_pty_writes_counts_once() {
        let mut scanner = SubmitScanner::default();
        let syllable = "한".as_bytes();
        let written = |bytes: &[u8]| {
            let mut text = DraftText::default();
            bytes.iter().for_each(|byte| text.push(*byte));
            text
        };
        assert_eq!(
            scanner.observe_chunk(&syllable[..1], false).edits,
            vec![Inserted(written(&syllable[..1]))]
        );
        // The rest completes that character: its bytes, no new one.
        let rest = written(&syllable[1..]);
        assert_eq!(rest.chars(), 0);
        assert_eq!(
            scanner.observe_chunk(&syllable[1..], true).edits,
            vec![Inserted(rest)]
        );
    }

    #[test]
    fn pasted_bytes_are_inserted_text_newlines_included() {
        let mut scanner = SubmitScanner::default();
        let scan = scanner.observe(b"\x1b[200~a\nb\r\x1b[201~");
        assert!(!scan.submitted);
        assert_eq!(scan.edits, vec![text("a\nb\r")]);
        assert_eq!(scanner.observe(b"\x1b[200~\x1b[201~").edits, Vec::new());
    }

    #[test]
    fn enter_is_a_submit() {
        assert!(SubmitScanner::default().observe(b"\r").submitted);
        assert!(SubmitScanner::default().observe(b"\n").submitted);
        assert!(SubmitScanner::default().observe(b"fix it\r").submitted);
    }

    #[test]
    fn only_edits_after_the_last_submit_remain_pending() {
        let scan = SubmitScanner::default().observe(b"run\rnext draft");
        assert!(scan.submitted);
        assert_eq!(scan.edits, vec![text("next draft")]);

        let final_submit = SubmitScanner::default().observe(b"one\rtwo\r");
        assert!(final_submit.submitted);
        assert_eq!(final_submit.edits, Vec::new());
    }

    #[test]
    fn bracketed_paste_newlines_are_not_submits() {
        let mut scanner = SubmitScanner::default();
        assert!(
            !scanner
                .observe(b"\x1b[200~line1\nline2\r\x1b[201~")
                .submitted
        );
        assert!(scanner.observe(b"\r").submitted);
    }

    #[test]
    fn paste_markers_split_across_frames_are_tracked() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe(b"\x1b[2").submitted);
        assert!(!scanner.observe(b"00~pasted\r").submitted);
        assert!(!scanner.observe(b"still pasted\n\x1b").submitted);
        assert!(!scanner.observe(b"[201~").submitted);
        assert!(scanner.observe(b"\r").submitted);
    }

    #[test]
    fn alt_enter_inserts_a_newline_without_submitting() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe(b"\x1b\r").submitted);
        assert!(!scanner.observe(b"typing\x1b\ncontinued").submitted);
    }

    // Esc (its own frame) then Enter (a later frame) is two keypresses — an
    // interrupt followed by a real submit — not an Alt+Enter chord, which a
    // terminal always delivers in one frame.
    #[test]
    fn escape_keypress_then_enter_is_a_submit() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe(b"\x1b").submitted);
        assert!(scanner.observe(b"\r").submitted);
    }

    #[test]
    fn escape_sequence_before_enter_still_submits() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe(b"\x1b[").submitted);
        assert!(scanner.observe(b"A\r").submitted);
    }

    // A terminal attached with `hmux attach` reports focus changes and mouse
    // events on its own once the repaint turns those modes on. They are not
    // typing, so they leave the line as it was.
    #[test]
    fn focus_and_sgr_mouse_reports_are_not_typed_text() {
        for report in [
            b"\x1b[I".as_slice(),
            b"\x1b[O",
            b"\x1b[<0;10;5M",
            b"\x1b[<0;10;5m",
            b"\x1b[<35;120;48M",
            // A wheel turned quickly batches reports into one read.
            b"\x1b[<64;1;1M\x1b[<64;1;1M\x1b[<65;1;1M",
            b"\x1b[O\x1b[<0;3;4M\x1b[I",
        ] {
            let scan = SubmitScanner::default().observe(report);
            assert!(!scan.submitted, "{}", report.escape_ascii());
            assert_eq!(scan.edits, Vec::new(), "{}", report.escape_ascii());
        }
    }

    #[test]
    fn text_around_a_terminal_report_is_still_counted() {
        let mut scanner = SubmitScanner::default();
        assert_eq!(scanner.observe(b"\x1b[Iab").edits, vec![text("ab")]);
        assert_eq!(
            scanner.observe(b"a\x1b[<0;1;1Mb\x7f").edits,
            vec![text("ab"), Erased(1)]
        );
        let scan = scanner.observe(b"run\x1b[O\r");
        assert!(scan.submitted);
        assert_eq!(scan.edits, Vec::new());
    }

    #[test]
    fn report_shaped_bytes_inside_a_paste_are_pasted_text() {
        let mut scanner = SubmitScanner::default();
        assert_eq!(
            scanner.observe(b"\x1b[200~\x1b[I\x1b[201~").edits,
            vec![text("\x1b[I")]
        );
    }

    // Only complete reports are recognized. X10 and urxvt mouse encodings
    // cannot be told from a key or typed text, so they stay input the Host
    // cannot count.
    #[test]
    fn incomplete_or_ambiguous_reports_stay_uncounted_input() {
        for bytes in [
            b"\x1b[<0;10M".as_slice(),
            b"\x1b[<;1;1M",
            b"\x1b[<0;1;1;1M",
            b"\x1b[<0;1;1X",
            b"\x1b[M !!",
            b"\x1b[0;1;1M",
        ] {
            assert_eq!(
                SubmitScanner::default().observe(bytes).edits.first(),
                Some(&InsertedUncounted),
                "{}",
                bytes.escape_ascii()
            );
        }
    }

    // A writer can vanish mid-paste (crash, network drop); without a reset the
    // scanner would classify every later Enter as paste content forever.
    #[test]
    fn reset_recovers_from_an_unclosed_bracketed_paste() {
        let mut scanner = SubmitScanner::default();
        assert!(!scanner.observe(b"\x1b[200~orphaned").submitted);
        assert!(!scanner.observe(b"\r").submitted);
        scanner.reset();
        assert!(scanner.observe(b"\r").submitted);
    }
}
