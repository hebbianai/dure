//! A move to another provider (#2857): the Agent goes on in a new Chat
//! conversation on one of that provider's logins, and stays the same Agent.

use super::*;
use dure_app::{ProviderCredentialProfileStore as _, ProviderRecoveryStore as _};

/// The target's launch selection for a move `body` asks of `source`, or a
/// refusal of a move this backend can't make, and of one the organization
/// rule forbids: work never moves from a company login to a personal one or
/// to another company.
///
/// The backend can't tell the person's own command from an agent's: the
/// caller an agent names is a claim, and every process here runs as the
/// same user. So the rule holds for every move asked of it, as it does for
/// a move recovery makes by itself.
///
/// The refusals reuse the switch's codes (#2877); their messages say which
/// rule refused.
pub(super) async fn admit(
    state: &ServiceState,
    body: &AgentRuntimeTransitionApplyBodyV1,
    immediate: bool,
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
) -> Result<AgentRuntimeLaunchSelectionV1, crate::BackendDispatchError> {
    // Another provider runs one of its own logins, never the source's.
    let Some(target_execution_profile) = &body.target_execution_profile else {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        ));
    };
    let chat = AgentInteractionProfileV1::StructuredProtocol;
    if !immediate || source.interaction_profile != chat || body.target_interaction_profile != chat {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        )
        .with_message(
            "Only a Chat agent moves to another provider's Chat, and only right away. \
                     Nothing was stopped or changed.",
        ));
    }
    if !starts_moved_agents(state, target_provider) {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_structured_profile_unavailable",
        )
        .with_message(
            "That provider's Chat here can't take an agent from another provider yet. \
                     Nothing was stopped or changed.",
        ));
    }
    let observed_at_ms = now_ms().map_err(|_| "agent_runtime_clock_unavailable")?;
    let read_refused = |error: dure_app::DomainStoreErrorV1| {
        crate::BackendDispatchError::retry_same(
            &store_error(error),
            "Could not read the recovery policy or registered accounts to check the group \
             boundary. Nothing was stopped or changed.",
        )
    };
    let source_policy = state
        .store
        .provider_recovery_policy(&source.provider_id)
        .await
        .map_err(read_refused)?;
    let source_registered = state
        .store
        .provider_credential_profiles(&source.provider_id)
        .await
        .map_err(read_refused)?;
    let target_policy = state
        .store
        .provider_recovery_policy(target_provider)
        .await
        .map_err(read_refused)?;
    let target_registered = state
        .store
        .provider_credential_profiles(target_provider)
        .await
        .map_err(read_refused)?;
    let source_obs = state
        .credential_profiles
        .observe_profile_login(
            &source.provider_id,
            &source.execution_profile,
            observed_at_ms,
        )
        .await;
    let target_obs = state
        .credential_profiles
        .observe_profile_login(target_provider, target_execution_profile, observed_at_ms)
        .await;
    let mut source_identities = match source_policy.as_ref() {
        Some(policy) => {
            state
                .credential_profiles
                .observe_group_identities(
                    &source.provider_id,
                    &source_registered,
                    policy,
                    observed_at_ms,
                )
                .await
        }
        None => dure_app::ProviderRecoveryAccountIdentitiesV1::default(),
    };
    if source_policy.as_ref().is_some_and(|p| !p.groups.is_empty()) {
        source_identities.insert_login(
            &source.execution_profile,
            source_obs
                .as_ref()
                .and_then(|obs| obs.group_identity.as_deref()),
        );
    }
    let mut target_identities = match target_policy.as_ref() {
        Some(policy) => {
            state
                .credential_profiles
                .observe_group_identities(
                    target_provider,
                    &target_registered,
                    policy,
                    observed_at_ms,
                )
                .await
        }
        None => dure_app::ProviderRecoveryAccountIdentitiesV1::default(),
    };
    if target_policy.as_ref().is_some_and(|p| !p.groups.is_empty()) {
        target_identities.insert_login(
            target_execution_profile,
            target_obs
                .as_ref()
                .and_then(|obs| obs.group_identity.as_deref()),
        );
    }
    match dure_app::cross_provider_move_boundary(
        dure_app::CrossProviderMoveSideV1 {
            policy: source_policy.as_ref(),
            registered: &source_registered,
            identities: &source_identities,
            login: dure_app::ProviderRecoveryLoginV1 {
                login: &source.execution_profile,
                organization: source_obs
                    .as_ref()
                    .and_then(|obs| obs.organization.as_ref()),
            },
        },
        dure_app::CrossProviderMoveSideV1 {
            policy: target_policy.as_ref(),
            registered: &target_registered,
            identities: &target_identities,
            login: dure_app::ProviderRecoveryLoginV1 {
                login: target_execution_profile,
                organization: target_obs
                    .as_ref()
                    .and_then(|obs| obs.organization.as_ref()),
            },
        },
    ) {
        dure_app::RecoveryMoveBoundaryV1::Allowed => {}
        dure_app::RecoveryMoveBoundaryV1::OutsideGroup => {
            let source_name = crate::agent_recovery::display_account_name(
                state,
                &source.provider_id,
                &source.execution_profile,
            )
            .await;
            let target_name = crate::agent_recovery::display_account_name(
                state,
                target_provider,
                target_execution_profile,
            )
            .await;
            return Err(crate::BackendDispatchError::terminal(
                "agent_runtime_transition_request_invalid",
            )
            .with_message(&dure_app::outside_group_refusal(&target_name, &source_name)));
        }
        dure_app::RecoveryMoveBoundaryV1::OtherOrganization => {
            return Err(crate::BackendDispatchError::terminal(
                "agent_runtime_transition_request_invalid",
            )
            .with_message(
                "Work moves to another provider only between personal logins: never from \
                     a company login to a personal one or to another company, and providers \
                     name a company differently. Nothing was stopped or changed.",
            ));
        }
    }
    launch_selection(
        &state.agent_providers,
        &source.permission_mode,
        target_provider,
        target_execution_profile,
        body.target_launch_selection.as_ref(),
    )
    .map_err(|code| {
        if code == PERMISSION_UNSUPPORTED {
            crate::BackendDispatchError::terminal(PERMISSION_UNSUPPORTED).with_message(
                "That provider has no permission mode as strict as the agent's. Nothing was \
                 stopped or changed.",
            )
        } else {
            code.into()
        }
    })
}

fn starts_moved_agents(state: &ServiceState, provider: &ProviderIdV1) -> bool {
    state
        .structured_runtimes
        .resolve(provider)
        .is_some_and(|runtime| runtime.starts_moved_conversations())
}

/// Whether `provider` can go on with the Agent `source` runs on `login`: its
/// Chat takes a moved Agent, and has the Agent's permission mode or a
/// stricter one. Recovery asks before it stops anything; `admit` checks the
/// organizations too.
pub(crate) fn takes_agent(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
) -> bool {
    starts_moved_agents(state, provider)
        && launch_selection(
            &state.agent_providers,
            &source.permission_mode,
            provider,
            login,
            None,
        )
        .is_ok()
}

/// The provider's own refusal of a mode it doesn't have.
const PERMISSION_UNSUPPORTED: &str = "permission_mode_unsupported";

/// What the target runs: the model and effort asked for, or else the other
/// provider's own; and the permission mode asked for, or else the source's,
/// or the nearest stricter one the other provider has. A wider one is never
/// picked for the person, so an Agent in Plan goes to a provider without one
/// only when its person names the mode.
fn launch_selection(
    providers: &dure_app::AgentProviderRegistry,
    source_permission: &dure_app::ProviderPermissionModeV1,
    target_provider: &ProviderIdV1,
    target_execution_profile: &AgentExecutionProfileV1,
    asked: Option<&AgentRuntimeLaunchSelectionV1>,
) -> Result<AgentRuntimeLaunchSelectionV1, String> {
    let model = asked.and_then(|launch| launch.model.clone());
    let effort = asked.and_then(|launch| launch.effort.clone());
    let candidates: Vec<_> = match asked.and_then(|launch| launch.permission_mode.clone()) {
        Some(permission_mode) => vec![permission_mode],
        None => source_permission.this_or_stricter().collect(),
    };
    let conversation = AgentProviderConversationPlanV1::fresh();
    for permission_mode in candidates {
        let plan =
            providers.structured_session_plan(dure_app::AgentProviderStructuredSessionRequestV1 {
                provider_id: target_provider,
                execution_profile: target_execution_profile,
                permission_mode: &permission_mode,
                model: model.as_ref(),
                effort: effort.as_ref(),
                has_setup_command: false,
                provider_conversation_ref: &conversation,
            });
        match plan {
            Ok(Some(_)) => {
                return Ok(AgentRuntimeLaunchSelectionV1 {
                    model,
                    effort,
                    permission_mode: Some(permission_mode),
                });
            }
            Ok(None) => return Err("agent_runtime_structured_profile_unavailable".to_owned()),
            // The next stricter mode may be one it has.
            Err(error) if error.code.as_str() == PERMISSION_UNSUPPORTED => {}
            Err(error) => return Err(error.code.as_str().to_owned()),
        }
    }
    Err(PERMISSION_UNSUPPORTED.to_owned())
}

#[cfg(test)]
mod tests {
    use dure_app::{AgentSpawnModelSelectionV1, ProviderPermissionModeV1};

    use super::*;

    fn pick(
        chat: &[&str],
        source: ProviderPermissionModeV1,
        asked: Option<AgentRuntimeLaunchSelectionV1>,
    ) -> Result<AgentRuntimeLaunchSelectionV1, String> {
        launch_selection(
            &crate::provider_extension::test_local_agent_provider_registry_with_chat(chat),
            &source,
            &ProviderIdV1::new("codex").unwrap(),
            &AgentExecutionProfileV1::ProviderDefault,
            asked.as_ref(),
        )
    }

    fn mode(permission_mode: ProviderPermissionModeV1) -> AgentRuntimeLaunchSelectionV1 {
        AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: Some(permission_mode),
        }
    }

    /// The source's mode carries over where the other provider has it; one
    /// it lacks, Plan on Codex, moves only by the mode its person names. The
    /// source's model and effort never do: they name another provider's.
    #[test]
    fn a_move_keeps_the_agents_mode_and_never_picks_a_wider_one() {
        let chat = ["claude", "codex"];
        for kept in [
            ProviderPermissionModeV1::Default,
            ProviderPermissionModeV1::AutoEdit,
            ProviderPermissionModeV1::SkipPermissions,
        ] {
            assert_eq!(pick(&chat, kept.clone(), None), Ok(mode(kept)));
        }
        assert_eq!(
            pick(&chat, ProviderPermissionModeV1::Plan, None),
            Err(PERMISSION_UNSUPPORTED.to_owned())
        );
        assert_eq!(
            pick(
                &chat,
                ProviderPermissionModeV1::Plan,
                Some(mode(ProviderPermissionModeV1::Default))
            ),
            Ok(mode(ProviderPermissionModeV1::Default))
        );
        let model = AgentSpawnModelSelectionV1::parse("gpt-5.6").unwrap();
        let asked = AgentRuntimeLaunchSelectionV1 {
            model: Some(model.clone()),
            effort: None,
            permission_mode: None,
        };
        let picked = pick(&chat, ProviderPermissionModeV1::AutoEdit, Some(asked)).unwrap();
        assert_eq!(picked.model, Some(model));
        assert_eq!(
            picked.permission_mode,
            Some(ProviderPermissionModeV1::AutoEdit)
        );
    }

    #[test]
    fn a_move_to_a_provider_without_chat_here_is_refused() {
        assert_eq!(
            pick(&["claude"], ProviderPermissionModeV1::Default, None),
            Err("agent_runtime_structured_profile_unavailable".to_owned())
        );
    }
}
