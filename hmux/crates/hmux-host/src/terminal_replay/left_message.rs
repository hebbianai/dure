//! A sender's message that its Enter left on the line (#4487).
//!
//! A sender's text and Enter usually reach the program together, but it
//! may drop the Enter. Claude Code 2.1.358 reads the picture files a pasted
//! text names on lines of their own before it puts the text on its line
//! (`[Image #1] [Pasted text #2 +4 lines]`), and drops an Enter that arrives
//! meanwhile. It does so at rest and during a turn, and reports nothing. The
//! message then stands unsent, and the next one would join it.
//!
//! The screen tells: an Enter the program took empties its prompt, and a
//! local command puts a picker or a panel in the prompt's place. So a message
//! that has stood at the prompt for `LEFT_MESSAGE_SETTLE`, with no key since,
//! is one whose Enter was dropped. The Host then writes that Enter again,
//! as for a fresh brief (`brief_submit`), and never twice. A second Enter that reached a
//! program slow to take the first finds an empty prompt and does nothing.
//! Text that begins with `/` is left alone: a slow command may open a picker,
//! which would take that Enter. So is a program that reports no status of its
//! own, unless only the terminal keeps it from doing so, as a Windows ConPTY
//! does Claude Code (`ProgramStatusAdapter::silenced`, #4750), and a line
//! whose prompt no rule closes, which the Host cannot tell from other text.
//!
//! Gemini CLI 0.74.1 has no such status. Its identity and its exact editor
//! showing the submitted text or its single-paste label together take its
//! place (#5026). Ink can commit the transcript before restoring the
//! editor. A write in that gap can still match the next redraw, but an
//! unseen editor alone never reserves the line.
//! An empty editor with a queued message still holds senders: Gemini
//! would combine two into one request. OpenClaude drops the Enter during
//! paste handling. Qwen Code instead submits a literal placeholder when
//! the Enter precedes the paste map. In that case the same editor check
//! gates the original transaction's final byte (`HostEnter::Deferred`).
//!
//! The line is read as the program draws, and only once a frame is complete
//! (`synchronized_update`): half of one would show neither the message nor an
//! empty prompt.
//!
//! A message that still stands after that waits for a person: it counts as
//! one held at the prompt (`hold_left_message`).
//!
//! While the message stands, it holds other senders back as a person's unsent
//! text does: also after the Host's Enter, and once a key left it to the
//! person.
//!
//! Before the message shows, nothing on the screen says what became of it, and
//! another one written then would not stay a message of its own (#4546).
//! Claude Code 2.1.358 submits two that arrive together as one, and shows an
//! empty prompt for seconds while it reads large pictures: a second message
//! sent then went before the first. So other senders also wait until the
//! program has taken the message (`sent_message_untaken`): its prompt emptied
//! after it showed the message, or it was not busy at the Enter and has
//! reported work since, or that Enter was acknowledged (`turnless_submit`).
//! None of these counts while the program says that it is still reading. The
//! first two follow an ordinary message within milliseconds. Where none is
//! seen, such as after a command that opened a panel during a turn, they wait
//! `UNSEEN_MESSAGE_HOLD`. A prompt the Host cannot read this way holds nobody.
//!
//! The Host goes on looking for the message until its prompt has been empty
//! for `MESSAGE_TAKEN`, or until a key: what then stands there is the person's
//! text, which their draft holds.
use std::time::{Duration, Instant};

use super::agent_runtime::SubmitWrite;
use super::cli_editors::CliEditor;
use super::held_prompts::AgentPromptKey;
use super::line_reading::{
    Editor, LineAnchor, MessageLine, PromptFrame, SteadyLooks, says_pasting,
};
use super::{AgentProvider, TerminalReplay, TerminalReplayError, unix_ms_now};
use crate::local_protocol::{
    AgentRuntimeAttention, AgentRuntimeStateProjection, ProgramStatusState,
};

/// How long the message must have stood at the prompt before the Host takes
/// its Enter for one the program dropped.
pub(super) const LEFT_MESSAGE_SETTLE: Duration = Duration::from_secs(3);

/// Gemini 0.74.1 inserts a newline until InputPrompt's 40 ms paste guard
/// clears. Under load even a new brief gained a newline 190 ms after
/// redraw, and a follow-up did too. Allow ten intervals on every paste.
const GEMINI_SETTLE: Duration = Duration::from_millis(400);

/// How long the prompt must have shown empty before the program has surely
/// taken the message. Claude Code read two pictures of 18 MB in about 1 s.
pub(super) const MESSAGE_TAKEN: Duration = Duration::from_secs(10);

/// How long another sender waits, from the last message's Enter, for the
/// program to show what became of that message. Claude Code shows it within 30
/// ms, so this is time for a slow machine, and shorter than a prompt from a
/// chat waits for an Enter before it.
pub(super) const UNSEEN_MESSAGE_HOLD: Duration = Duration::from_secs(3);

/// How long the message must have stood there before nobody but a person can
/// be expected to submit it: the Host's own Enter had its time, and one it
/// writes starts this again.
const LEFT_MESSAGE_WAITS: Duration = LEFT_MESSAGE_SETTLE.saturating_mul(3);

/// Evidence that survives a writer timeout, without retaining the text.
#[derive(Clone, Copy)]
pub(super) struct UnseenPaste {
    pub(super) submitted: bool,
    occupied: bool,
}

/// The last message a sender submitted, until the program has taken it.
pub(super) struct SentMessage {
    /// Only the text to compare, discarded as soon as the Enter is spent.
    expected: Option<ExpectedPaste>,
    /// An earlier paste had not appeared when this one was written.
    requires_full_match: bool,
    /// A finished frame hid the editor, possibly before even the first
    /// draw. Its absence is not the unseen-message timeout.
    paused: bool,
    /// No editor yet, even at the write. Watch for the paste without
    /// holding anyone, only until a key, acknowledgement or unseen timeout.
    awaiting_editor: bool,
    /// The prompt it was typed at, if a rule closes it there.
    typed_at: Option<PromptFrame>,
    /// What its prompt showed in the last complete frame drawn since, if that
    /// frame showed the prompt.
    line: Option<MessageLine>,
    /// Since when every such frame showed the message standing there.
    stands_since: Option<Instant>,
    /// Whether any such frame showed it: a prompt that shows empty after that
    /// says the program has taken it.
    shown: bool,
    /// Whether the last one said that the program still reads what the message
    /// pasted.
    reading: bool,
    /// When text reached the program. Identifies the one writer still
    /// responsible for submitting a deferred paste.
    sent_at: Option<Instant>,
    /// How often the program had reported itself busy by then, unless it was
    /// busy: work, or a turn, that follows is then this message's.
    busy_reports_while_free: Option<u64>,
    /// Whether the provider was to report the turn it starts.
    awaits_report: bool,
    empty_looks: SteadyLooks,
    enter: HostEnter,
}

/// The Host's own Enter for the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostEnter {
    /// Not written: the message may still need it.
    Unwritten,
    /// The original writer still owes the submit. The periodic writer
    /// must never race it or complete a cancelled transaction.
    /// A failed turn can already be standing when the original prompt
    /// is admitted. Only that same failure may remain through its Enter.
    Deferred { admitted_error: Option<u64> },
    /// Claimed, and on its way. One refused at the writer is due again a
    /// while later: once written, it is `Spent`.
    Claimed { at: Instant },
    /// The working program takes this message into its own queue. Only
    /// the guarded queue key may follow this Enter.
    Queued { at: Instant },
    /// Written, or a key left the message to the person.
    Spent,
}

/// Editors whose own redraw can prove which message an Enter would send.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PasteEditor {
    Gemini,
    OpenClaude,
    Qwen,
    Hermes,
    Goose,
    Cli(CliEditor),
    /// Only the first write needs the screen. Never follow it with another Enter.
    Startup(AgentProvider),
}

pub(super) enum ExpectedPaste {
    Exact(Box<str>),
    CliText { text: Box<str>, close_picker: bool },
    Hermes { text: Box<str>, label: HermesLabel },
    OpenClaudeLabel { breaks: usize },
}

/// The editor evidence reserved for the original writer's Enter.
pub struct DeferredPaste {
    pub(super) expected: ExpectedPaste,
    pub padding: Option<PastePadding>,
}

/// Spaces the CLI trims after dismissing completion. A space outside
/// the paste does not count towards the CLI's paste label threshold.
#[derive(Clone, Copy)]
pub enum PastePadding {
    Inside(usize),
    After,
}

/// Which submissions require a live, empty editor at the first byte.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum SenderEditor {
    Startup(AgentProvider),
    Bracketed,
    DeferredText,
}

impl PasteEditor {
    pub(super) fn for_provider(provider: AgentProvider) -> Option<Self> {
        match provider {
            AgentProvider::Gemini => Some(PasteEditor::Gemini),
            AgentProvider::Openclaude => Some(PasteEditor::OpenClaude),
            AgentProvider::QwenCode => Some(PasteEditor::Qwen),
            AgentProvider::Hermes => Some(PasteEditor::Hermes),
            AgentProvider::Goose => Some(PasteEditor::Goose),
            AgentProvider::Kimi
            | AgentProvider::OhMyPi
            | AgentProvider::Copilot
            | AgentProvider::Pi => Some(Self::Startup(provider)),
            other => CliEditor::for_provider(other).map(Self::Cli),
        }
    }

    pub(super) fn sender_editor(self) -> Option<SenderEditor> {
        match self {
            Self::Startup(agent) => Some(SenderEditor::Startup(agent)),
            Self::Goose | Self::Hermes => Some(SenderEditor::Bracketed),
            Self::Cli(_) => Some(SenderEditor::DeferredText),
            _ => None,
        }
    }

    fn settle(self) -> Duration {
        match self {
            Self::Gemini => GEMINI_SETTLE,
            // Hermes v1.1.2 resolves pastes asynchronously. Count from the
            // matching redraw, including the expansion hint for a token.
            Self::Hermes | Self::Cli(_) => Duration::from_millis(150),
            Self::Goose | Self::Startup(_) => LEFT_MESSAGE_SETTLE,
            // 0.32–0.40 finish the 100 ms paste timer before drawing the
            // text (115–288 ms in a Linux PTY). Allow another full window.
            Self::OpenClaude => Duration::from_millis(150),
            // 0.24 and 0.33 expanded the paste even 25 ms after the label
            // appeared. Give the React paste map four such intervals.
            Self::Qwen => Duration::from_millis(100),
        }
    }

    fn expected(self, text: &str, rows: u16) -> Option<ExpectedPaste> {
        if text.trim_start().starts_with('/') {
            return None;
        }
        let pairs = text.matches("\r\n").count();
        let breaks = text.matches(['\r', '\n']).count() - pairs;
        let units = text.encode_utf16().count() - pairs;
        let expected = match self {
            // Gemini 0.74.1 counts lines before UTF-16 units. Only a
            // single, unnumbered label can match, never a duplicate " #2".
            Self::Gemini if breaks >= 5 => format!("[Pasted Text: {} lines]", breaks + 1),
            Self::Gemini if units > 500 => format!("[Pasted Text: {units} chars]"),
            // OpenClaude counts line breaks, not lines. Its counter starts
            // above references in history and advances for images too.
            Self::OpenClaude
                if units > 800 || rows < 10 || breaks > usize::from((rows - 10).min(2)) =>
            {
                return Some(ExpectedPaste::OpenClaudeLabel { breaks });
            }
            // Qwen takes a short message in the original write. A collapsed
            // paste is followed only by the writer that reserved it below.
            // Hermes submits only through the deferred writer. Goose takes
            // its Enter in the original write and needs no recovery Enter.
            Self::Qwen | Self::Hermes | Self::Goose | Self::Cli(_) | Self::Startup(_) => {
                return None;
            }
            _ => text.replace("\r\n", "\n").replace('\r', "\n"),
        };
        Some(ExpectedPaste::Exact(expected.into_boxed_str()))
    }

    fn deferred(self, text: &str) -> Option<DeferredPaste> {
        if let Self::Cli(editor) = self {
            return editor.deferred(text);
        }
        if self == Self::Hermes {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            let text = text.trim_end_matches('\n');
            return Some(DeferredPaste {
                padding: None,
                expected: ExpectedPaste::Hermes {
                    label: hermes_label(text),
                    text: text.into(),
                },
            });
        }
        if self != Self::Qwen {
            return None;
        }
        // Qwen Code 0.24.0 and 0.33.1 use [...content].length and
        // content.split("\n").length. The label always counts code points.
        let chars = text.chars().count();
        (chars > 1000 || text.split('\n').count() > 10).then(|| DeferredPaste {
            padding: None,
            expected: ExpectedPaste::Exact(
                format!("[Pasted Content {chars} chars]").into_boxed_str(),
            ),
        })
    }

    pub(super) fn queued(self, replay: &TerminalReplay) -> bool {
        self == Self::Gemini && replay.gemini_queued()
    }
}

// Hermes ui-tui/src/lib/text.ts (edgePreview and pasteTokenLabel).
// The head and tail are JavaScript string slices, measured in UTF-16
// units. Only the unit in the compact line count is translated.
pub(super) struct HermesLabel {
    pub(super) before: String,
    pub(super) count: String,
    pub(super) after: String,
}

fn hermes_label(text: &str) -> HermesLabel {
    let lines = text.split('\n').count();
    let count = if lines < 1000 {
        lines.to_string()
    } else {
        let (scale, suffix) = if lines < 999_950 {
            (1000, 'k')
        } else {
            (1_000_000, 'M')
        };
        let value = format!("{:.1}", lines as f64 / f64::from(scale));
        format!("{}{suffix}", value.strip_suffix(".0").unwrap_or(&value))
    };
    let one = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("]]", "] ]");
    let units: Vec<_> = one.encode_utf16().collect();
    let preview = if units.len() <= 48 {
        one
    } else {
        let head = String::from_utf16_lossy(&units[..16]);
        let tail = String::from_utf16_lossy(&units[units.len() - 28..]);
        format!("{}.. {}", head.trim_end(), tail.trim_start())
    };
    let mut parts = preview.split(".. ");
    let head = parts.next().unwrap_or_default();
    let (before, after) = match parts.next() {
        Some(tail) if !tail.is_empty() => (
            format!("[[ {}.. ", head.trim_end()),
            format!(" .. {} ]]", tail.trim_start()),
        ),
        _ if preview.is_empty() => ("[[ ".into(), " ]]".into()),
        _ => (format!("[[ {preview} "), " ]]".into()),
    };
    HermesLabel {
        before,
        count,
        after,
    }
}

impl SentMessage {
    fn editor_line(&self, editor: &Editor, replay: &TerminalReplay) -> MessageLine {
        // A clipped editor can hide a previous paste or keys typed while
        // the editor was hidden. Recheck the live draft at the writer too.
        let allow_partial = !self.requires_full_match && !replay.has_unsubmitted_controller_draft();
        editor.line(self.expected.as_ref(), allow_partial)
    }

    fn spend_enter(&mut self) {
        self.enter = HostEnter::Spent;
        self.expected = None;
    }
}

impl TerminalReplay {
    pub(super) fn paste_editor(&self) -> Option<PasteEditor> {
        let current = self.current_agent_provider();
        if let Some(identity) = &self.provider_conversation_identity {
            let editor = PasteEditor::for_provider(AgentProvider::from_id(&identity.provider_id)?)?;
            // A sender's editor belongs to the running program. Its old
            // conversation can stay attached after a return to the shell.
            if current.is_none() || editor.sender_editor().is_none() {
                return Some(editor);
            }
        }
        if let Some(provider) = current {
            return PasteEditor::for_provider(provider);
        }
        let launch = PasteEditor::for_provider(self.launch_provider?)?;
        (self.start_held() || launch.sender_editor().is_some()).then_some(launch)
    }

    pub(crate) fn deferred_paste(&self, text: &str) -> Option<DeferredPaste> {
        self.paste_editor()?.deferred(text)
    }

    /// Reserve the empty line at the first byte. No submit, turn or
    /// acknowledgement is recorded until the writer actually writes Enter.
    pub(crate) fn record_deferred_paste(&mut self, paste: DeferredPaste) -> Option<Instant> {
        self.record_controller_write();
        if self.has_unsubmitted_controller_draft() {
            return None;
        }
        self.follow_sent_message(SubmitWrite::Admitted, None, None);
        let sent = self.sent_message.as_mut()?;
        sent.enter = HostEnter::Deferred {
            admitted_error: self
                .agent_runtime_state
                .as_ref()
                .filter(|state| state.attention == AgentRuntimeAttention::Error)
                .map(|state| state.revision),
        };
        sent.expected = Some(paste.expected);
        sent.sent_at
    }

    /// Some(false) waits for another frame. None ends the original write
    /// with only its paste delivered. A later writer cannot inherit its Enter.
    pub(crate) fn deferred_enter(&mut self, id: Instant, now: Instant) -> Option<bool> {
        let sent = self.sent_message.as_mut()?;
        if !matches!(sent.enter, HostEnter::Deferred { .. }) || sent.sent_at != Some(id) {
            return None;
        }
        if now.saturating_duration_since(id) >= LEFT_MESSAGE_WAITS {
            sent.spend_enter();
            return None;
        }
        let since = sent.stands_since;
        Some(self.message_settled(now, since) && self.left_message_takes_enter())
    }

    /// Follows the message a sender's `write` submitted at `typed_at`. The
    /// Host's own Enter goes on with the message it was for; an Enter of the
    /// person's ends what the Host follows.
    pub(super) fn follow_sent_message(
        &mut self,
        write: SubmitWrite,
        typed_at: Option<&LineAnchor>,
        text: Option<&str>,
    ) {
        // An answer goes to the dialog. The Host's own Enter also keeps
        // following the original rows until the editor clears or changes them.
        let provider = self.paste_editor();
        // These programs take text and Enter together once started. Tracking
        // an unseen paste here would stall the next sender for three seconds.
        if let Some(PasteEditor::Startup(agent)) = provider {
            self.sent_message = None;
            if matches!(
                write,
                SubmitWrite::Brief | SubmitWrite::Admitted | SubmitWrite::Queueable
            ) {
                self.line_view.startup.submitted = Some(agent);
            }
            return;
        }
        if provider.is_some()
            && let Some(sent) = &mut self.sent_message
        {
            if sent.paused
                && matches!(
                    write,
                    SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText
                )
            {
                return;
            }
            if write == SubmitWrite::Resubmit
                || (matches!(sent.enter, HostEnter::Deferred { .. })
                    && matches!(write, SubmitWrite::Admitted | SubmitWrite::Brief))
            {
                sent.spend_enter();
                return;
            }
        }
        // An Enter alone on an empty line sends nothing to wait for. A message
        // the program still reads may yet need the Host's Enter.
        let sends_text =
            write != SubmitWrite::AdmittedEnter || self.has_unsubmitted_controller_draft();
        // Over a message that still stands, the cursor marks no line's start.
        let known = self.sent_message.take().and_then(|sent| sent.typed_at);
        let enter = match write {
            SubmitWrite::Admitted | SubmitWrite::AdmittedEnter | SubmitWrite::Brief => {
                HostEnter::Unwritten
            }
            // A working program may still show text it has already queued.
            // Keep the hold on that line even if the queue key was refused.
            SubmitWrite::Queueable => HostEnter::Queued { at: Instant::now() },
            SubmitWrite::Resubmit => HostEnter::Spent,
            SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText => {
                return;
            }
        };
        let expected = text
            .filter(|_| {
                matches!(write, SubmitWrite::Admitted | SubmitWrite::Brief)
                    && !self.has_unsubmitted_controller_draft()
            })
            .and_then(|text| provider?.expected(text, self.terminal.size().0));
        // The previous turn can end between Ink's transcript and editor
        // frames. Only a recoverable paste may wait for that first editor.
        // Qwen's deferred writer still needs an empty line at reservation.
        let awaiting_editor = if let Some(editor) = provider
            && write != SubmitWrite::Resubmit
        {
            if editor.queued(self) {
                return;
            }
            match editor.read(self) {
                Some(Editor::Empty) => false,
                None if expected.is_some() => true,
                _ => return,
            }
        } else {
            false
        };
        // Expiry releases the next sender, but an unchanged empty screen
        // cannot prove the program read the first paste. Remember that
        // uncertainty even if the timer or a key discards SentMessage.
        // A paste written while no editor was seen may have joined text
        // that the visible part of a tall draft would not show either.
        let requires_full_match = self.unseen_paste.is_some() || awaiting_editor;
        // A deferred writer has not sent Enter. A report for a previous
        // turn cannot account for its paste, even after the writer expires.
        let submitted = match provider {
            Some(PasteEditor::Hermes | PasteEditor::Cli(_)) => Some(false),
            Some(PasteEditor::OpenClaude | PasteEditor::Gemini) => Some(true),
            _ => None,
        };
        if let Some(submitted) = submitted
            && matches!(write, SubmitWrite::Admitted | SubmitWrite::Brief)
        {
            self.unseen_paste = Some(UnseenPaste {
                submitted,
                occupied: false,
            });
        }
        self.sent_message = Some(SentMessage {
            expected,
            requires_full_match,
            paused: false,
            awaiting_editor,
            typed_at: known.or_else(|| typed_at.and_then(PromptFrame::around)),
            line: None,
            stands_since: None,
            // The Host's own Enter is for a message that showed.
            shown: write == SubmitWrite::Resubmit,
            reading: false,
            sent_at: sends_text.then(Instant::now),
            busy_reports_while_free: (self.program_state() != Some(ProgramStatusState::Working))
                .then(|| self.program_status.busy_reports()),
            // OpenClaude draws the paste only after its timer. A Stop
            // before that frame belongs to the preceding turn.
            awaits_report: self.provider_reports_turns()
                && provider != Some(PasteEditor::OpenClaude),
            empty_looks: SteadyLooks::default(),
            enter,
        });
    }

    /// A key reaching the editor spends the Host's Enter. When the last
    /// complete frame hid the editor, the dialog took the key instead.
    /// A key over an empty prompt can recall a queued message for editing.
    pub(super) fn leave_sent_message_to_person(&mut self) {
        self.sent_message.take_if(|sent| {
            sent.awaiting_editor
                || matches!(sent.line, Some(MessageLine::Empty | MessageLine::Hint))
        });
        if let Some(sent) = &mut self.sent_message
            && !sent.paused
        {
            sent.spend_enter();
        }
    }

    /// Reads the line the message was typed at from what the program drew by
    /// `now`, unless it is still drawing a frame.
    pub(super) fn read_sent_message_line(&mut self, now: Instant) {
        if self.synchronized_update.is_open() {
            return;
        }
        if self.sent_message.is_none() && self.unseen_paste.is_none() {
            return;
        }
        let provider = self.paste_editor();
        let editor = provider.and_then(|provider| provider.read(self));
        // Even after the sender hold expired, an occupied editor that
        // clears proves the line was taken. Repeated empty frames do not.
        if let Some(paste) = &mut self.unseen_paste {
            match editor {
                Some(Editor::Empty) if paste.occupied => self.unseen_paste = None,
                Some(Editor::Draft { .. } | Editor::Scrolled { .. }) => paste.occupied = true,
                _ => {}
            }
        }
        let Some(sent) = &self.sent_message else {
            return;
        };
        if sent.awaiting_editor && !self.message_pending(now) {
            self.sent_message = None;
            return;
        }
        // Goose closes readline after taking Enter. It never shows the
        // submitted line as a draft. The next raw prompt can take a new
        // message without waiting out the unseen-message timeout.
        if provider == Some(PasteEditor::Goose) && !self.terminal.bracketed_paste() {
            self.sent_message = None;
            return;
        }
        let mut label = None;
        let line = if provider.is_some() {
            editor.map(|editor| {
                let line = sent.editor_line(&editor, self);
                if matches!(line, MessageLine::Text { .. })
                    && matches!(sent.expected, Some(ExpectedPaste::OpenClaudeLabel { .. }))
                {
                    label = editor.matched_label();
                }
                line
            })
        } else {
            self.cursor_row().ok().and_then(|row| {
                self.line_view
                    .message_line(&row, sent.typed_at.as_ref(), |above| {
                        self.terminal.row_cells(above).ok()
                    })
            })
        };
        // Ink can finish a clear and a transcript frame before restoring
        // the editor. A missing line interrupts the settle interval and
        // revokes a claim, but tells us nothing about the submitted text.
        let reading = matches!(line, Some(MessageLine::Empty | MessageLine::Hint))
            && if let Some(provider) = provider {
                provider.queued(self)
            } else {
                !sent.shown && self.pasting_below_prompt()
            };
        if let Some(sent) = &mut self.sent_message {
            if provider.is_some() && matches!(line, Some(MessageLine::Text { .. })) {
                self.unseen_paste = None;
            }
            if let Some(label) = label {
                sent.expected = Some(ExpectedPaste::Exact(label));
            }
            let first_editor = sent.awaiting_editor && line.is_some();
            sent.awaiting_editor &= line.is_none();
            sent.paused = provider.is_some() && line.is_none() && !sent.awaiting_editor;
            // A PTY read can end midway through a redraw, even after a
            // match. Keep the original writer's reservation until its
            // deadline. Only a fresh, settled match permits its Enter.
            // OpenClaude already received Enter, so a clear after any
            // occupied line ends recovery. Keep its bound label across
            // redraws but revoke a claim until that same label settles.
            let deferred = matches!(sent.enter, HostEnter::Deferred { .. });
            let occupied = line == Some(MessageLine::Different) && !deferred;
            // Nobody saw the line empty before a paste that awaited its
            // editor. Other text in the first one stood there before it.
            let replaced = occupied && (first_editor || provider != Some(PasteEditor::OpenClaude));
            if provider.is_some() && (sent.line != line || reading) {
                sent.stands_since = None;
                if replaced || (line == Some(MessageLine::Empty) && (sent.shown || reading)) {
                    sent.spend_enter();
                } else if matches!(sent.enter, HostEnter::Claimed { .. }) {
                    sent.enter = HostEnter::Unwritten;
                }
            }
            sent.line = line;
            sent.reading = reading;
            sent.shown |= occupied || matches!(line, Some(MessageLine::Text { .. }));
            sent.stands_since = match line {
                Some(MessageLine::Text { .. } | MessageLine::Different) => {
                    sent.stands_since.or(Some(now))
                }
                Some(MessageLine::Empty | MessageLine::Hint) | None => None,
            };
        }
    }

    /// Whether a row under the prompt and its rule says `says_pasting`. A
    /// status line of the person's own may stand between.
    fn pasting_below_prompt(&self) -> bool {
        let (row, _) = self.terminal.cursor_position();
        let (rows, _) = self.terminal.size();
        (row.saturating_add(2)..rows).any(|below| {
            self.terminal
                .row_cells(below)
                .is_ok_and(|cells| says_pasting(&cells))
        })
    }

    /// A report may acknowledge the message even before its first draw.
    /// While the editor is hidden, a report can be about the dialog.
    /// An empty editor, a different draft or a key at the editor ends the wait.
    pub(super) fn forget_taken_message(&mut self, now: Instant) {
        if self
            .sent_message
            .as_ref()
            .is_some_and(|sent| sent.expected.is_some() && !sent.shown && !sent.paused)
            && !self.message_pending(now)
        {
            self.sent_message = None;
        }
    }

    /// Stops following a message whose prompt has shown empty long enough,
    /// looking once per periodic tick.
    pub(super) fn settle_sent_message(&mut self, now: Instant) {
        self.forget_taken_message(now);
        if let Some(sent) = &mut self.sent_message {
            if sent.expected.is_some()
                && sent
                    .stands_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= LEFT_MESSAGE_WAITS)
            {
                sent.spend_enter();
            }
            let empty = sent.line == Some(MessageLine::Empty) && !sent.reading;
            if sent.empty_looks.seen_for(empty, MESSAGE_TAKEN, now) {
                self.sent_message = None;
            }
        }
    }

    /// Whether a sender's message stands on the line after its Enter.
    pub(super) fn message_left_on_line(&self) -> bool {
        self.sent_message
            .as_ref()
            .is_some_and(|sent| sent.stands_since.is_some())
    }

    /// Whether another sender's message written at `now` might join the last
    /// one or go before it: that one stands on the line, or the program has not
    /// shown yet that it took it.
    pub(super) fn sent_message_untaken(&self, now: Instant) -> bool {
        self.sent_message
            .as_ref()
            .is_some_and(|sent| !sent.awaiting_editor)
            && self.message_pending(now)
    }

    fn message_pending(&self, now: Instant) -> bool {
        self.sent_message.as_ref().is_some_and(|sent| {
            if matches!(sent.enter, HostEnter::Deferred { .. })
                && sent
                    .sent_at
                    .is_some_and(|at| now.saturating_duration_since(at) < LEFT_MESSAGE_WAITS)
            {
                return true;
            }
            let taken_up = sent.busy_reports_while_free.is_some_and(|reports| {
                reports != self.program_status.busy_reports()
                    || (sent.awaits_report
                        && self
                            .pending_controller_input
                            .unacknowledged_submit()
                            .is_none())
            });
            let gone =
                sent.shown && matches!(sent.line, Some(MessageLine::Empty | MessageLine::Hint));
            sent.stands_since.is_some()
                || sent.reading
                || (!(gone || taken_up)
                    && sent.sent_at.is_some_and(|sent_at| {
                        now.saturating_duration_since(sent_at) < UNSEEN_MESSAGE_HOLD
                    })
                    && (self.paste_editor().is_some()
                        || self.line_view.shows_messages(sent.typed_at.as_ref())))
        })
    }

    /// A provider may handle the next key before it processes the paste
    /// and Enter. Require a complete redraw of the empty prompt as well
    /// as a delay. An intervening key consumes the opportunity.
    pub(super) fn queued_line_cleared(&self, now: Instant) -> bool {
        !self.synchronized_update.is_open()
            && self.sent_message.as_ref().is_some_and(|sent| {
                let HostEnter::Queued { at } = sent.enter else {
                    return false;
                };
                sent.line == Some(MessageLine::Empty)
                    && (Duration::from_millis(250)..=Duration::from_secs(2))
                        .contains(&now.saturating_duration_since(at))
            })
    }

    /// Counts a message that stays on the line among those that wait there
    /// (`held_prompts`), as if the program had refused it. That wait becomes the
    /// person's after its grace, and the agent's lead hears of it, although
    /// the message was written and no later one was refused.
    pub(super) fn hold_left_message(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        // A program that queues messages itself may show a queued one there.
        let waits = self.sent_message.as_ref().is_some_and(|sent| {
            !matches!(sent.enter, HostEnter::Queued { .. })
                && sent
                    .stands_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= LEFT_MESSAGE_WAITS)
        });
        if !waits {
            return Ok(None);
        }
        // The line holds one message at a time.
        let message = AgentPromptKey::of(b"the message on the line");
        self.hold_agent_prompt_at(message.into(), unix_ms_now(), now)
    }

    fn message_settled(&self, now: Instant, since: Option<Instant>) -> bool {
        let wait = self
            .paste_editor()
            .map_or(LEFT_MESSAGE_SETTLE, PasteEditor::settle);
        since.is_some_and(|since| now.saturating_duration_since(since) >= wait)
    }

    /// Claims the Host's own Enter for a message left on the line, if due.
    pub(super) fn claim_left_message(&mut self, now: Instant) -> bool {
        let due = self.sent_message.as_ref().is_some_and(|sent| {
            self.message_settled(now, sent.stands_since)
                && match sent.enter {
                    HostEnter::Unwritten => true,
                    HostEnter::Claimed { at } => self.message_settled(now, Some(at)),
                    HostEnter::Deferred { .. } | HostEnter::Queued { .. } | HostEnter::Spent => {
                        false
                    }
                }
        }) && self.left_message_takes_enter();
        if let Some(sent) = self.sent_message.as_mut().filter(|_| due) {
            sent.enter = HostEnter::Claimed { at: now };
        }
        due
    }

    /// Whether the claimed Enter may still be written.
    pub(super) fn left_message_admitted(&self) -> bool {
        self.sent_message
            .as_ref()
            .is_some_and(|sent| matches!(sent.enter, HostEnter::Claimed { .. }))
            && self.left_message_takes_enter()
    }

    /// Whether an Enter written now would submit the message and nothing else.
    fn left_message_takes_enter(&self) -> bool {
        let Some(sent) = &self.sent_message else {
            return false;
        };
        let message = Some(MessageLine::Text { command: false });
        let admitted_error = match sent.enter {
            HostEnter::Deferred { admitted_error } => admitted_error,
            _ => None,
        };
        // A Python entry point need not be visible as an agent to process
        // inspection. Only the original writer may finish such a launch's
        // paste, with the same live editor and no intervening dialog.
        let launched_hermes = self.launch_provider == Some(AgentProvider::Hermes)
            && !self.has_agent_runtime_state()
            && matches!(sent.enter, HostEnter::Deferred { .. })
            && matches!(sent.expected, Some(ExpectedPaste::Hermes { .. }))
            && self.paste_editor() == Some(PasteEditor::Hermes)
            && self.keys_reach_line_editor()
            && !self.start_held();
        sent.line == message
            && (launched_hermes || self.enter_reaches_agents_line(admitted_error))
            && if let Some(provider) = self.paste_editor() {
                provider
                    .read(self)
                    .map(|editor| sent.editor_line(&editor, self))
                    == message
            } else {
                sent.expected.is_none() && self.program_speaks_status()
            }
    }
}
