//! The turn a source session's account stopped, which a restart that moves
//! the conversation to another account continues (#2790).
//!
//! A turn that ends at its account's limit, or at a sign-in that expired,
//! goes on only once the conversation gets another prompt. A person who moves
//! the Agent to another account for that reason expects it to go on there,
//! unasked, as automatic account recovery's own moves do. The restart records
//! why its source's turn stopped, as the source's Host reported it, and its
//! target is told to continue.

use super::{
    AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSourceStopPolicyV1,
    AgentRuntimeTransitionIntentV1, DomainStoreErrorV1, invalid,
};
use crate::AgentTurnFailureReasonV1;

const FIELD: &str = "continuesTurnStoppedBy";

impl AgentRuntimeTransitionIntentV1 {
    /// This restart, continuing the turn its source stopped on for `stopped`
    /// when it can: when moving to another account continues that turn, and
    /// this is a requested restart of a terminal session in place that moves
    /// its conversation to another account. Nothing for any other. The
    /// policy is applied here, where the intent is made, never when a stored
    /// one is read.
    #[must_use]
    pub fn continuing_turn_stopped_by(mut self, stopped: Option<AgentTurnFailureReasonV1>) -> Self {
        self.continues_turn_stopped_by = stopped.filter(|reason| {
            reason.account_recovery_cause().is_some()
                && self.moves_account()
                && self.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Preserve
                && self.restarts_a_terminal_in_place()
        });
        self
    }

    /// The shape of a change that can tell its target to continue: a terminal
    /// session restarted as one, with no workspace move.
    fn restarts_a_terminal_in_place(&self) -> bool {
        self.workspace_move.is_none()
            && self.target_interaction_profile == AgentInteractionProfileV1::NativeCli
            && matches!(
                self.source_authority,
                AgentRuntimeBindingAuthorityV1::NativeCli { .. }
            )
    }
}

/// Refuses only a wrong shape, so a stored change stays readable whatever
/// later becomes of the policy that recorded it.
pub(super) fn validate_continued_turn(
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    if intent.continues_turn_stopped_by.is_some() && !intent.restarts_a_terminal_in_place() {
        return Err(invalid(
            FIELD,
            "only a terminal session restarted in place continues the turn it stopped",
        ));
    }
    Ok(())
}
