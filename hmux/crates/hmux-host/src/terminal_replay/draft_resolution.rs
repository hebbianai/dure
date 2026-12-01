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
use super::TerminalReplay;
use crate::local_protocol::HeldDraftProjection;

impl TerminalReplay {
    /// The draft that holds prompts, for a person to decide about: present
    /// only while the Host counts every character of it.
    pub(super) fn held_draft(&self) -> Option<HeldDraftProjection> {
        self.unsubmitted_controller_draft
            .counted()
            .map(|text| HeldDraftProjection {
                revision: self.draft_revision,
                preview: text.preview(),
            })
    }

    /// Whether a decision about the draft `expected_revision` names may be
    /// written now: the Host still counts every character of that exact
    /// draft, and no dialog, question or approval would take its keys
    /// instead of the line editor. The caller checks under the serialized
    /// PTY writer, so nothing can interleave before the first byte.
    #[must_use]
    pub fn draft_resolution_admitted(&self, expected_revision: u64) -> bool {
        self.unsubmitted_controller_draft.counted().is_some()
            && self.draft_revision == expected_revision
            && !self.has_open_provider_prompt()
            && !self.terminal_dialog_open()
    }

    /// The keys a decision writes, each encoded from the terminal's current
    /// keyboard mode as a person's key would be: one Enter, or one Backspace
    /// per counted character. Nothing while the Host does not count the
    /// draft; admission then refuses before a byte is written.
    #[cfg(feature = "ghostty-core-proof")]
    pub(super) fn encode_draft_resolution(
        &mut self,
        intent: &terminal_state_protocol::DraftResolutionInputIntent,
    ) -> Result<Vec<u8>, super::TerminalReplayError> {
        use terminal_state_protocol::DraftResolution;

        let resolution = DraftResolution::try_from(intent.resolution)
            .map_err(|_| super::TerminalReplayError::InvalidStructuredInput)?;
        let Some(counted) = self
            .unsubmitted_controller_draft
            .counted()
            .map(super::DraftText::chars)
        else {
            return Ok(Vec::new());
        };
        let (key, times) = match resolution {
            DraftResolution::Submit => ("Enter", 1),
            DraftResolution::Clear => ("Backspace", counted),
            DraftResolution::Unspecified => {
                return Err(super::TerminalReplayError::InvalidStructuredInput);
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
