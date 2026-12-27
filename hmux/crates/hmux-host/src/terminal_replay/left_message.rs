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
//! as for a fresh brief (`brief_submit`), and never twice. A second Enter that reached a
//! program slow to take the first finds an empty prompt and does nothing.
//! Text that begins with `/` is left alone: a slow command may open a picker,
//! which would take that Enter. So is a program that reports no status of its
//! own, and a line whose prompt no rule closes, which the Host cannot tell
//! from other text.
//!
//! The line is read as the program draws, and only once a frame is complete
//! (`synchronized_update`): half of one would show neither the message nor an
//! empty prompt.
//!
//! While the message stands, it holds other senders back as a person's unsent
//! text does: also after the Host's Enter, and once a key left it to the
//! person. The Windows Host writes no Enter of its own, so there it holds them
//! until the person sends or clears it.
//!
//! The prompt shows empty until large pictures are read, so the Host goes on
//! looking until it has been empty for `MESSAGE_TAKEN`, or until a key: what
//! then stands there is the person's text, which their draft holds.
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
    /// What its prompt showed in the last complete frame drawn since, if that
    /// frame showed the prompt.
    line: Option<MessageLine>,
    /// Since when every such frame showed the message standing there.
    stands_since: Option<Instant>,
    empty_looks: SteadyLooks,
    enter: HostEnter,
}

/// The Host's own Enter for the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostEnter {
    /// Not written: the message may still need it.
    Unwritten,
    /// Claimed, and on its way. One refused at the writer is due again a
    /// while later: once written, it is `Spent`.
    Claimed { at: Instant },
    /// The working program takes this message into its own queue. Only
    /// the guarded queue key may follow this Enter.
    Queued { at: Instant },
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
            // A working program may still show text it has already queued.
            // Keep the hold on that line even if the queue key was refused.
            SubmitWrite::Queueable => HostEnter::Queued { at: Instant::now() },
            SubmitWrite::Resubmit => HostEnter::Spent,
            SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText | SubmitWrite::Automated => {
                return;
            }
        };
        self.sent_message = Some(SentMessage {
            typed_at: known.or_else(|| typed_at.and_then(PromptFrame::around)),
            line: None,
            stands_since: None,
            empty_looks: SteadyLooks::default(),
            enter,
        });
    }

    /// A key reached the program: the Host writes no Enter for the message. At
    /// a prompt that shows empty, the text that follows is the person's, not
    /// the message, so the Host stops following it.
    pub(super) fn leave_sent_message_to_person(&mut self) {
        self.sent_message
            .take_if(|sent| sent.line == Some(MessageLine::Empty));
        if let Some(sent) = &mut self.sent_message {
            sent.enter = HostEnter::Spent;
        }
    }

    /// Reads the line the message was typed at from what the program drew by
    /// `now`, unless it is still drawing a frame.
    pub(super) fn read_sent_message_line(&mut self, now: Instant) {
        if self.synchronized_update.is_open() {
            return;
        }
        let Some(sent) = &self.sent_message else {
            return;
        };
        let line = self.cursor_row().ok().and_then(|row| {
            self.line_view
                .message_line(&row, sent.typed_at.as_ref(), |above| {
                    self.terminal.row_cells(above).ok()
                })
        });
        if let Some(sent) = &mut self.sent_message {
            sent.line = line;
            sent.stands_since = match line {
                Some(MessageLine::Text { .. }) => sent.stands_since.or(Some(now)),
                Some(MessageLine::Empty) | None => None,
            };
        }
    }

    /// Stops following a message whose prompt has shown empty long enough,
    /// looking once per periodic tick.
    pub(super) fn settle_sent_message(&mut self, now: Instant) {
        if let Some(sent) = &mut self.sent_message {
            let empty = sent.line == Some(MessageLine::Empty);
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

    /// Claims the Host's own Enter for a message left on the line, if it is
    /// due.
    pub(super) fn claim_left_message(&mut self, now: Instant) -> bool {
        let settled = |since: Instant| now.saturating_duration_since(since) >= LEFT_MESSAGE_SETTLE;
        let due = self.sent_message.as_ref().is_some_and(|sent| {
            sent.stands_since.is_some_and(settled)
                && match sent.enter {
                    HostEnter::Unwritten => true,
                    HostEnter::Claimed { at } => settled(at),
                    HostEnter::Queued { .. } | HostEnter::Spent => false,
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
        self.program_state().is_some()
            && self.enter_reaches_agents_line()
            && self
                .sent_message
                .as_ref()
                .is_some_and(|sent| sent.line == Some(MessageLine::Text { command: false }))
    }
}
