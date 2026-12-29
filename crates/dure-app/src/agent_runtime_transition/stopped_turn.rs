//! The turn a source's account stopped, which a restart that moves the
//! conversation to another account continues (#2790).
//!
//! A turn that ends at its account's limit, or at a sign-in that expired,
//! goes on only once the conversation gets another prompt. A person who moves
//! the Agent to another account for that reason expects it to go on there,
//! unasked, as automatic account recovery's own moves do. The restart records
//! why its source's turn stopped, as the source's Host or its Chat
//! conversation reported it, and its target, a terminal session or a Chat, is
//! told to continue.

use super::{
    AgentRuntimeSourceStopPolicyV1, AgentRuntimeTransitionIntentV1, DomainStoreErrorV1, invalid,
};
use crate::{AccountRecoveryCauseV1, AgentTurnFailureReasonV1};

const FIELD: &str = "continuesTurnStoppedBy";

impl AgentRuntimeTransitionIntentV1 {
    /// This restart, continuing the turn its source stopped on for `stopped`
    /// when it can: when moving to another account continues a limit stop, or
    /// when a requested restart in place continues a sign-out stop on another
    /// account or a renewed login of the same account (`!keeps_source_login`).
    /// Nothing for any other (including rollbacks back to the expired login).
    /// A move to another provider continues it also where its person let it
    /// stop the work that was left: they chose who goes on with it (#2857).
    /// The policy is applied here, where the intent is made, never when a
    /// stored one is read.
    #[must_use]
    pub fn continuing_turn_stopped_by(mut self, stopped: Option<AgentTurnFailureReasonV1>) -> Self {
        self.continues_turn_stopped_by = stopped.filter(|reason| {
            let can_continue = match reason.account_recovery_cause() {
                Some(AccountRecoveryCauseV1::Limit) => self.moves_account(),
                Some(AccountRecoveryCauseV1::SignedOut) => !self.keeps_source_login(),
                None => false,
            };
            can_continue
                && match self.source_stop_policy {
                    AgentRuntimeSourceStopPolicyV1::Preserve => true,
                    AgentRuntimeSourceStopPolicyV1::Discard => self.moves_provider(),
                    AgentRuntimeSourceStopPolicyV1::PreserveObserved { .. } => false,
                }
                && self.workspace_move.is_none()
        });
        self
    }

    /// This restart, continuing the turn its source stopped on at a limit
    /// with another model of the same login, as its person asked (#4621).
    /// Only that wish does so: a model picked for its own sake leaves the
    /// Agent where it stopped. Nothing without another model, which would
    /// stop at the same limit, such as on the way back from one that didn't
    /// start. It also holds where they then chose not to wait for the work
    /// that held the change.
    #[must_use]
    pub fn going_on_with_another_model(mut self, asked: Option<AgentTurnFailureReasonV1>) -> Self {
        let goes_on = asked.filter(|reason| {
            reason.account_recovery_cause() == Some(AccountRecoveryCauseV1::Limit)
                && !self.moves_account()
                && self.effective_launch_selection().model != self.source.model
                && !matches!(
                    self.source_stop_policy,
                    AgentRuntimeSourceStopPolicyV1::PreserveObserved { .. }
                )
                && self.workspace_move.is_none()
        });
        self.continues_turn_stopped_by = self.continues_turn_stopped_by.or(goes_on);
        self
    }
}

/// Refuses only a wrong shape, so a stored change stays readable whatever
/// later becomes of the policy that recorded it: a project move starts its
/// conversation somewhere else than where its turn stopped.
pub(super) fn validate_continued_turn(
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    if intent.continues_turn_stopped_by.is_some() && intent.workspace_move.is_some() {
        return Err(invalid(
            FIELD,
            "a project move does not continue the turn its source stopped",
        ));
    }
    Ok(())
}
