//! What a switch that keeps a conversation does to the accounts' folders
//! (#2046). A provider such as Antigravity finds a conversation by its folder,
//! so both accounts must share the person's. One from before that is changed
//! only when the person agreed: the request says so, and is refused without
//! it before anything stops.

use super::*;

/// The refusal of a switch that would change an account nobody agreed to.
pub(super) const CONSENT_REQUIRED: &str = "account_switch_shares_conversations";

fn moved_conversation<'a>(
    source: &AgentRuntimeSelectionV1,
    target: &AgentExecutionProfileV1,
    conversation: &'a AgentProviderConversationPlanV1,
) -> Option<&'a str> {
    conversation
        .as_option()
        .filter(|_| source.execution_profile.reference_id() != target.reference_id())
}

/// Admission: nothing has stopped yet. A move to another provider starts a
/// new conversation (`conversation` is fresh), so no account shares one.
pub(super) async fn admit(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    target: &AgentExecutionProfileV1,
    conversation: &AgentProviderConversationPlanV1,
    source_already_stopped: bool,
    agreed: bool,
) -> Result<(), crate::BackendDispatchError> {
    let Some(moving) = moved_conversation(source, target, conversation) else {
        return Ok(());
    };
    let profiles = [&source.execution_profile, target];
    let accounts = &state.credential_profiles;
    if !accounts
        .switch_shares_conversations(&source.provider_id, profiles, moving)
        .await
        .map_err(refusal)?
    {
        return Ok(());
    }
    if !agreed {
        return Err(
            crate::BackendDispatchError::terminal(CONSENT_REQUIRED).with_message(
                "Keeping this conversation makes the account share its conversations with the \
                 others, which nobody agreed to yet. Nothing was stopped or changed. Switch with \
                 an updated Dure CLI, `dure runs switch-account`, to see what changes first.",
            ),
        );
    }
    accounts
        .check_switch_shares(
            &source.provider_id,
            profiles,
            moving,
            !source_already_stopped,
        )
        .await
        .map_err(refusal)
}

/// `admit` for a switch planned again after its source stopped.
pub(super) async fn admit_stopped(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
    agreed: bool,
) -> Result<(), crate::BackendDispatchError> {
    admit(
        state,
        &intent.source,
        &intent.target_execution_profile,
        &intent.target_conversation_plan(),
        true,
        agreed,
    )
    .await
}

/// The source has stopped: the target may start once nothing has the
/// conversation open and both accounts reach it.
pub(super) async fn share(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<(), TargetStartFailure> {
    let intent = &transition.intent;
    let target_conversation = intent.target_conversation_plan();
    let Some(moving) = moved_conversation(
        &intent.source,
        &intent.target_execution_profile,
        &target_conversation,
    ) else {
        return Ok(());
    };
    state
        .credential_profiles
        .share_for_switch(
            &intent.source.provider_id,
            [
                &intent.source.execution_profile,
                &intent.target_execution_profile,
            ],
            moving,
        )
        .await
        .map_err(|failure| {
            TargetStartFailure::repair(
                // Not the account's sign-in: its folder, or who still runs there.
                AgentRuntimeTargetFailureKindV1::RuntimeUnavailable,
                failure.check_code().to_owned(),
            )
        })
}

fn refusal(
    refusal: impl Into<crate::provider_credential_profile::SharingRefusalV1>,
) -> crate::BackendDispatchError {
    let crate::provider_credential_profile::SharingRefusalV1 { failure, details } = refusal.into();
    let mut refused = crate::BackendDispatchError::terminal(failure.check_code());
    if let Some(details) = details {
        refused = refused.with_details(details);
    }
    match failure.check_message() {
        Some(message) => refused.with_message(message),
        None => refused,
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    /// The code, the sentence and the disposition stay as they were; the
    /// facts stand beside them in `details`.
    #[test]
    fn a_refusal_carries_its_facts_on_the_wire() {
        let error = refusal(dure_provider_profile::conversation_sharing::Refusal {
            check: "account_conversations_no_space: make room".into(),
            fact: Some(
                dure_provider_profile::conversation_sharing::RefusalFact::Room {
                    needed: 34,
                    free: 12,
                },
            ),
        });
        assert_eq!(
            crate::backend_error_body(error),
            serde_json::json!({
                "code": "account_conversations_no_space",
                "message": "make room",
                "details": { "neededBytes": 34, "freeBytes": 12, "disposition": "terminal" },
            })
        );
    }
}
