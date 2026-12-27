//! A sender's message that its Enter left on the line (#4487).
//!
//! A sender's text and Enter reach the program in one write, but the program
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
//! once, as for a fresh brief (`brief_submit`). A second Enter that reached a
//! program slow to take the first finds an empty prompt and does nothing.
//! Text that begins with `/` is left alone: a slow command may open a picker,
//! which would take that Enter. So is a program that reports no status of its
//! own, and a line whose prompt no rule closes, which the Host cannot tell
//! from other text.
//!
//! While the message stands, it holds other senders back as a person's unsent
//! text does: also after the Host's Enter, and once a key left it to the
//! person.
//!
//! The prompt shows empty until large pictures are read, so the Host goes on
//! looking until it has been empty for `MESSAGE_TAKEN`.
use std::time::{Duration, Instant};

use super::TerminalReplay;
use super::agent_runtime::SubmitWrite;
use super::line_reading::{LineAnchor, MessageLine, PromptFrame, SteadyLooks};

/// How long the message must have stood at the prompt before the Host takes
/// its Enter for one the program dropped.
pub(super) const LEFT_MESSAGE_SETTLE: Duration = Duration::from_secs(3);

/// How long the prompt must have shown empty before the program has surely
/// taken the message. Claude Code read two pictures of 18 MB in about 1 s.
pub(super) const MESSAGE_TAKEN: Duration = Duration::from_secs(10);

/// The last message a sender submitted, until the program has taken it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SentMessage {
    /// The prompt it was typed at, if a rule closes it there.
    typed_at: Option<PromptFrame>,
    /// Since when every look found it standing at the prompt.
    stands_since: Option<Instant>,
    empty_looks: SteadyLooks,
    enter: HostEnter,
}

/// The Host's own Enter for the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostEnter {
    /// Not written: the message may still need it.
    Unwritten,
    /// Claimed, and on its way.
    Claimed,
    /// Written, or a key left the message to the person.
    Spent,
}

impl TerminalReplay {
    /// Follows the message a sender's `write` submitted at `typed_at`. The
    /// Host's own Enter goes on with the message it was for; an Enter of the
    /// person's ends what the Host follows.
    pub(super) fn follow_sent_message(
        &mut self,
        write: SubmitWrite,
        typed_at: Option<&LineAnchor>,
    ) {
        // Over a message that still stands, the cursor marks no line's start.
        let known = self.sent_message.take().and_then(|sent| sent.typed_at);
        let enter = match write {
            SubmitWrite::Admitted | SubmitWrite::Brief => HostEnter::Unwritten,
            SubmitWrite::Resubmit => HostEnter::Spent,
            SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText => return,
        };
        self.sent_message = Some(SentMessage {
            typed_at: known.or_else(|| typed_at.and_then(PromptFrame::around)),
            stands_since: None,
            empty_looks: SteadyLooks::default(),
            enter,
        });
    }

    /// A key reached the program: the Host writes no Enter for the message.
    pub(super) fn leave_sent_message_to_person(&mut self) {
        if let Some(sent) = &mut self.sent_message {
            sent.enter = HostEnter::Spent;
        }
    }

    /// Looks for the message at the prompt, once per periodic tick.
    pub(super) fn look_for_sent_message(&mut self, now: Instant) {
        let line = self.sent_message_line();
        let Some(sent) = &mut self.sent_message else {
            return;
        };
        sent.stands_since = match line {
            Some(MessageLine::Text { .. }) => sent.stands_since.or(Some(now)),
            Some(MessageLine::Empty) | None => None,
        };
        let empty = line == Some(MessageLine::Empty);
        if sent.empty_looks.seen_for(empty, MESSAGE_TAKEN, now) {
            self.sent_message = None;
        }
    }

    /// Whether a message was left on the line and still stands there.
    pub(super) fn message_left_on_line(&self) -> bool {
        self.sent_message
            .as_ref()
            .is_some_and(|sent| sent.stands_since.is_some())
            && matches!(self.sent_message_line(), Some(MessageLine::Text { .. }))
    }

    /// Claims the Host's own Enter for a message left on the line, if it is
    /// due; answers `true` only once.
    pub(super) fn claim_left_message(&mut self, now: Instant) -> bool {
        let due = self.sent_message.as_ref().is_some_and(|sent| {
            sent.enter == HostEnter::Unwritten
                && sent.stands_since.is_some_and(|since| {
                    now.saturating_duration_since(since) >= LEFT_MESSAGE_SETTLE
                })
        }) && self.left_message_takes_enter();
        if let Some(sent) = self.sent_message.as_mut().filter(|_| due) {
            sent.enter = HostEnter::Claimed;
        }
        due
    }

    /// Whether the claimed Enter may still be written.
    pub(super) fn left_message_admitted(&self) -> bool {
        self.sent_message
            .as_ref()
            .is_some_and(|sent| sent.enter == HostEnter::Claimed)
            && self.left_message_takes_enter()
    }

    /// Whether an Enter written now would submit the message and nothing else.
    fn left_message_takes_enter(&self) -> bool {
        self.program_state().is_some()
            && self.enter_reaches_agents_line()
            && self.sent_message_line() == Some(MessageLine::Text { command: false })
    }

    /// What the screen shows where the message was typed, if it shows that
    /// prompt.
    fn sent_message_line(&self) -> Option<MessageLine> {
        let typed_at = self.sent_message.as_ref()?.typed_at.as_ref();
        self.line_view
            .message_line(&self.cursor_row().ok()?, typed_at, |row| {
                self.terminal.row_cells(row).ok()
            })
    }
}
