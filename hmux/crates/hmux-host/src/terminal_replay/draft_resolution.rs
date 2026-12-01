//! The person's decision about the unsent text that holds their agent's
//! prompts: send it with one Enter, or clear it with one Backspace per
//! character the Host counted.
//!
//! Both are person input. The Host shows the draft it counted beside the
//! held prompts (`held_prompts.draft`) and writes a decision only while that
//! exact draft stands and no dialog, question or approval holds the keys,
//! so a decision made on a stale view can neither submit nor erase other
//! text. The written keys then fold like a person's own: an Enter submits
//! the line and a Backspace erases one counted character, so the prompts
//! the draft held are released by the same rules as when a person sends or
//! erases the text in the terminal.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::{DraftText, TerminalReplay, TerminalReplayError};
use crate::local_protocol::{AgentRuntimeStateProjection, HeldDraftProjection};

/// The longest draft a decision may resolve. Clear writes one Backspace per
/// character; past this the person's paste is better erased by them in the
/// terminal than by a Host-generated write that size, so Dure offers Open.
pub const MAX_RESOLVABLE_DRAFT_CHARS: usize = 4096;

static NEXT_DRAFT_REVISION: AtomicU64 = AtomicU64::new(1);

/// A draft revision no other draft in this Host process has had, so a
/// decision made about one terminal's draft can never match another's, nor
/// a later replay's of the same terminal. Other Host processes have another
/// terminal epoch, which every structured input record names and the Host
/// checks before admission.
pub(super) fn next_draft_revision() -> u64 {
    NEXT_DRAFT_REVISION.fetch_add(1, Ordering::Relaxed)
}

impl TerminalReplay {
    /// The draft a person may decide about, if any: the Host counts every
    /// character of it, no key it does not follow reached the line since its
    /// last counted edit, it shows something to recognize, Send would submit
    /// it (it does not end in a backslash, which some line editors take as a
    /// newline), and Clear stays a bounded write. Otherwise Dure offers only
    /// Open: the person sends or clears it in the terminal.
    fn resolvable_draft(&self) -> Option<&DraftText> {
        self.unsubmitted_controller_draft.counted().filter(|text| {
            !self.draft_unfollowed_key
                && text.has_visible_text()
                && !text.may_end_in_backslash()
                && text.chars() <= MAX_RESOLVABLE_DRAFT_CHARS
        })
    }

    /// The draft that holds prompts, for a person to decide about: present
    /// only while it is resolvable, and never a projection that would not
    /// validate on the wire.
    pub(super) fn held_draft(&self) -> Option<HeldDraftProjection> {
        self.resolvable_draft()
            .map(|text| HeldDraftProjection {
                revision: self.draft_revision,
                preview: text.preview(),
            })
            .filter(HeldDraftProjection::is_valid)
    }

    /// Records a key the Host does not follow reaching the line: Escape,
    /// Ctrl+C or another key that inserts nothing. A counted draft stops
    /// being resolvable until the person edits it again, and its revision
    /// moves so a decision made before the key is refused.
    pub(super) fn record_unfollowed_draft_key(&mut self) {
        if !self.draft_unfollowed_key && self.unsubmitted_controller_draft.counted().is_some() {
            self.draft_revision = next_draft_revision();
        }
        self.draft_unfollowed_key = true;
    }

    /// A controller key that cannot insert text reached the PTY, such as
    /// Ctrl+C, Delete or a function key. Returns the projection to publish
    /// when that took a held draft's preview away.
    pub fn record_controller_non_inserting_key(
        &mut self,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.record_controller_write();
        self.record_unfollowed_draft_key();
        self.republish_presentation(Instant::now())
    }

    /// Whether a decision about the draft `expected_revision` names may be
    /// written now: it is still that exact, resolvable draft, and no dialog,
    /// question or approval would take its keys instead of the line editor.
    /// The caller checks under the serialized PTY writer, so nothing can
    /// interleave before the first byte.
    #[must_use]
    pub fn draft_resolution_admitted(&self, expected_revision: u64) -> bool {
        self.resolvable_draft().is_some()
            && self.draft_revision == expected_revision
            && !self.has_open_provider_prompt()
            && !self.terminal_dialog_open()
    }

    /// The keys a decision writes, each encoded from the terminal's current
    /// keyboard mode as a person's key would be: one Enter, or one Backspace
    /// per counted character. Nothing while the draft is not resolvable;
    /// admission then refuses before a byte is written.
    #[cfg(feature = "ghostty-core-proof")]
    pub(super) fn encode_draft_resolution(
        &mut self,
        intent: &terminal_state_protocol::DraftResolutionInputIntent,
    ) -> Result<Vec<u8>, TerminalReplayError> {
        use terminal_state_protocol::DraftResolution;

        let resolution = DraftResolution::try_from(intent.resolution)
            .map_err(|_| TerminalReplayError::InvalidStructuredInput)?;
        let Some(counted) = self.resolvable_draft().map(DraftText::chars) else {
            return Ok(Vec::new());
        };
        let (key, times) = match resolution {
            DraftResolution::Submit => ("Enter", 1),
            DraftResolution::Clear => ("Backspace", counted),
            DraftResolution::Unspecified => {
                return Err(TerminalReplayError::InvalidStructuredInput);
            }
        };
        let encoded = self
            .terminal
            .encode_input(&terminal_state_protocol::InputIntent {
                intent: Some(terminal_state_protocol::input_intent::Intent::Key(
                    terminal_state_protocol::KeyInputIntent {
                        key: key.to_string(),
                        code: key.to_string(),
                        modifiers: 0,
                        repeat: false,
                    },
                )),
            })?;
        Ok(encoded.repeat(times))
    }
}
