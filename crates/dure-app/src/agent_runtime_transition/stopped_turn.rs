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
    /// its conversation to another account. Nothing for any other.
    #[must_use]
    pub fn continuing_turn_stopped_by(mut self, stopped: Option<AgentTurnFailureReasonV1>) -> Self {
        self.continues_turn_stopped_by = stopped.filter(|reason| self.continues(*reason));
        self
    }

    fn continues(&self, reason: AgentTurnFailureReasonV1) -> bool {
        reason.account_recovery_cause().is_some()
            && self.moves_account()
            && self.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Preserve
            && self.workspace_move.is_none()
            && self.target_interaction_profile == AgentInteractionProfileV1::NativeCli
            && matches!(
                self.source_authority,
                AgentRuntimeBindingAuthorityV1::NativeCli { .. }
            )
    }
}

pub(super) fn validate_continued_turn(
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    match intent.continues_turn_stopped_by {
        Some(reason) if !intent.continues(reason) => Err(invalid(
            FIELD,
            "only a move of a terminal session to another account continues a turn its account stopped",
        )),
        _ => Ok(()),
    }
}
