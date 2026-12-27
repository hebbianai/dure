use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1,
};
use serde::Deserialize;

use crate::ServiceState;
use crate::agent_conversation_api::{AgentConversationApiErrorV1, OwnLoginFailureV1};
use crate::agent_runtime_projection::AgentRuntimeObservedV1;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AgentConversationRecoverBodyV1 {
    schema_version: u16,
    expected_binding: AgentInteractionBindingV1,
}

/// Reattaches or relaunches the stable structured runtime behind
/// `expected_binding`. A provider the runtime no longer finds running is
/// relaunched on the same conversation; the build identity advertises that as
/// `agent_conversation.recover.provider_exit.v1`, which `dure runs resume`
/// requires before it reports an unchanged runtime as running.
pub(super) async fn recover(
    state: &ServiceState,
    body: AgentConversationRecoverBodyV1,
) -> Result<AgentInteractionBindingV1, AgentConversationApiErrorV1> {
    if body.schema_version != AGENT_TIMELINE_SCHEMA_VERSION_V1
        || body.expected_binding.validate().is_err()
    {
        return Err(AgentConversationApiErrorV1::RequestInvalid);
    }

    let expected = body.expected_binding;
    let _guard = state.agent_operations.acquire(&expected.agent_id).await;
    let (selection, current) = stable_structured_authority(state, &expected.agent_id).await?;
    if current != expected {
        return Err(AgentConversationApiErrorV1::Conflict);
    }
    if state
        .first_setup_on_resume(
            &expected.agent_id,
            &selection.provider_id,
            &selection.execution_profile,
        )
        .await
        .map_err(|_| AgentConversationApiErrorV1::StoreFailed)?
    {
        return Err(AgentConversationApiErrorV1::FirstSetupOpen(
            selection
                .execution_profile
                .reference_id()
                .map(str::to_owned),
        ));
    }
    let runtime = state
        .structured_runtimes
        .resolve(&selection.provider_id)
        .ok_or(AgentConversationApiErrorV1::RuntimeUnavailable)?;

    if let Err(error) = runtime.resume_existing(&selection, &expected).await {
        crate::agent_runtime_recovery::keep_refusal(state, &expected, &error).await;
        if error.kind.is_login_failure() {
            // A manual Resume can turn a park into a timed login check
            // without registering a runtime or changing the binding.
            state.goal_wakeup.notify_one();
        }
        return Err(recovery_runtime_error(error));
    }
    state.stable_runtime_requests.resumed(&expected.agent_id);
    let (current_selection, current_binding) =
        stable_structured_authority(state, &expected.agent_id).await?;
    if current_selection != selection {
        return Err(AgentConversationApiErrorV1::Conflict);
    }
    // What started the Agent stays unsaid (#3249): the person's Resume asks for
    // this, and so does the app by itself for an open Chat, in the same words.
    Ok(current_binding)
}

async fn stable_structured_authority(
    state: &ServiceState,
    agent_id: &dure_app::AgentIdV1,
) -> Result<
    (dure_app::AgentRuntimeSelectionV1, AgentInteractionBindingV1),
    AgentConversationApiErrorV1,
> {
    match crate::agent_runtime_projection::read_locked(state, agent_id)
        .await
        .map_err(|_| AgentConversationApiErrorV1::StoreFailed)?
    {
        AgentRuntimeObservedV1::Unmanaged => Err(AgentConversationApiErrorV1::NotFound),
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                Ok((*selection, binding))
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => {
                Err(AgentConversationApiErrorV1::Conflict)
            }
        },
        AgentRuntimeObservedV1::Closed { .. } | AgentRuntimeObservedV1::Transitioning { .. } => {
            Err(AgentConversationApiErrorV1::Conflict)
        }
    }
}

pub(super) const WORKSPACE_UNAVAILABLE: &str = "agent_runtime_workspace_unavailable";

fn recovery_runtime_error(error: StructuredProviderRuntimeErrorV1) -> AgentConversationApiErrorV1 {
    match error.kind {
        StructuredProviderRuntimeErrorKindV1::RequestInvalid
            if error.code == WORKSPACE_UNAVAILABLE =>
        {
            AgentConversationApiErrorV1::WorkspaceUnavailable
        }
        StructuredProviderRuntimeErrorKindV1::RequestInvalid => {
            AgentConversationApiErrorV1::RequestInvalid
        }
        // The runtime's codes for these two kinds are a closed set, which
        // `agent-login-failures.mjs` lists or maps for the clients' words.
        StructuredProviderRuntimeErrorKindV1::CredentialStale => {
            AgentConversationApiErrorV1::OwnLogin {
                failure: OwnLoginFailureV1::Stale,
                reason_code: error.code,
                reason_check: None,
            }
        }
        // A login that can't be used because a check of its account's
        // folder failed names that check too.
        StructuredProviderRuntimeErrorKindV1::CredentialUnavailable => {
            AgentConversationApiErrorV1::OwnLogin {
                failure: OwnLoginFailureV1::Unavailable,
                reason_check: crate::agent_runtime_recovery::refused_check(&error),
                reason_code: error.code,
            }
        }
        StructuredProviderRuntimeErrorKindV1::SourceBusy
        | StructuredProviderRuntimeErrorKindV1::RuntimeConflict => {
            AgentConversationApiErrorV1::Conflict
        }
        StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable
        | StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired => {
            AgentConversationApiErrorV1::RuntimeUnavailable
        }
        StructuredProviderRuntimeErrorKindV1::LaunchFailed
        | StructuredProviderRuntimeErrorKindV1::StopFailed => {
            let detail = error.detail.unwrap_or_else(|| error.code.clone());
            AgentConversationApiErrorV1::ProviderFailed(
                crate::agent_conversation::AgentProviderCommandErrorV1::new(error.code, detail),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackendFailureDispositionV1 as Disposition;
    use StructuredProviderRuntimeErrorKindV1 as Kind;
    use serde_json::json;

    /// A Resume refused for the session's own login answers with the code
    /// and disposition it always had, so older clients read what they read
    /// before, and names the runtime's code beside it (#2662). The codes are
    /// the runtime's closed set: the clients' list and Claude's own.
    #[test]
    fn a_login_the_runtime_refused_is_named_beside_the_code_it_had() {
        let stale = [
            "managed_provider_credential_stale",
            "codex_app_server_credential_stale",
            "claude_conversation_credential_stale",
        ];
        let unavailable = [
            "managed_provider_credential_unavailable",
            "codex_app_server_credential_unavailable",
            "claude_conversation_credential_unavailable",
        ];
        for (kind, reasons, code, disposition) in [
            (
                Kind::CredentialStale,
                stale,
                "agent_conversation_conflict",
                Disposition::StaleGeneration,
            ),
            (
                Kind::CredentialUnavailable,
                unavailable,
                "agent_conversation_runtime_unavailable",
                Disposition::RetrySame,
            ),
        ] {
            for reason in reasons {
                assert!(reason.len() <= 64 && reason.is_ascii(), "{reason}");
                let refused = crate::agent_conversation_api_error(recovery_runtime_error(
                    StructuredProviderRuntimeErrorV1::new(kind, reason),
                ));
                assert_eq!(refused.code, code);
                assert_eq!(refused.message, code);
                assert_eq!(refused.disposition, disposition);
                assert_eq!(refused.details, Some(json!({ "reasonCode": reason })));
            }
        }
    }

    /// A login that can't be used because a check of its account's folder
    /// failed names that check beside the code, only from the closed list
    /// and never the rest of the detail; a login registered again names
    /// none (#2662).
    #[test]
    fn a_failed_check_of_the_account_folder_is_named_beside_the_code() {
        let detail = "codex account acc-1 could not be prepared for launch: provider_account_login_untrusted: This account's sign-in is not a private file of this user";
        let refused = |kind, detail: &str| {
            crate::agent_conversation_api_error(recovery_runtime_error(
                StructuredProviderRuntimeErrorV1::new(
                    kind,
                    "managed_provider_credential_unavailable",
                )
                .with_detail(Some(detail.to_owned())),
            ))
        };
        let linked = refused(Kind::CredentialUnavailable, detail);
        assert_eq!(linked.code, "agent_conversation_runtime_unavailable");
        assert_eq!(linked.message, "agent_conversation_runtime_unavailable");
        assert_eq!(
            linked.details,
            Some(json!({
                "reasonCode": "managed_provider_credential_unavailable",
                "reasonCheck": "provider_account_login_untrusted",
            }))
        );
        for (kind, detail) in [
            (
                Kind::CredentialUnavailable,
                "codex account acc-1 could not be prepared for launch: provider_profile_prepare_failed",
            ),
            (Kind::CredentialStale, detail),
        ] {
            let details = refused(kind, detail).details.unwrap();
            assert!(details.get("reasonCheck").is_none(), "{details}");
        }
    }

    #[test]
    fn only_a_missing_workspace_explains_an_invalid_resume() {
        let missing = "agent_runtime_workspace_unavailable";
        for (code, details) in [
            (missing, Some(json!({ "reasonCode": missing }))),
            ("managed_provider_request_invalid", None),
            ("agent_runtime_workspace_unavailable: private detail", None),
        ] {
            let refused = crate::agent_conversation_api_error(recovery_runtime_error(
                StructuredProviderRuntimeErrorV1::new(Kind::RequestInvalid, code),
            ));
            assert_eq!(refused.code, "agent_conversation_request_invalid");
            assert_eq!(refused.message, refused.code);
            assert_eq!(refused.disposition, Disposition::Terminal);
            assert_eq!(refused.details, details);
        }
    }

    /// Any other refusal names no reason, as before.
    #[test]
    fn other_refusals_name_no_reason() {
        for (kind, code) in [
            (Kind::SourceBusy, "agent_conversation_conflict"),
            (Kind::RuntimeConflict, "agent_conversation_conflict"),
            (
                Kind::RuntimeUnavailable,
                "agent_conversation_runtime_unavailable",
            ),
            (
                Kind::ExplicitRecoveryRequired,
                "agent_conversation_runtime_unavailable",
            ),
        ] {
            let refused = crate::agent_conversation_api_error(recovery_runtime_error(
                StructuredProviderRuntimeErrorV1::new(kind, "refused"),
            ));
            assert_eq!(refused.code, code);
            assert_eq!(refused.details, None);
        }
    }
}
