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

/// Admission: nothing has stopped yet.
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
        &intent.provider_conversation_ref,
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
    let Some(moving) = moved_conversation(
        &intent.source,
        &intent.target_execution_profile,
        &intent.provider_conversation_ref,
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
    failure: crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> crate::BackendDispatchError {
    let refused = crate::BackendDispatchError::terminal(failure.check_code());
    match failure.check_message() {
        Some(message) => refused.with_message(message),
        None => refused,
    }
}
