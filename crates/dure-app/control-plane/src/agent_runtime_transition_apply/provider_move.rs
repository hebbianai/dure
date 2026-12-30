//! A move to another provider (#2857): the Agent goes on in a new
//! conversation on one of that provider's logins, in the kind of view it has
//! (Chat or terminal), and stays the same Agent.

use super::admission::TargetActivation;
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
    activation: TargetActivation,
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
    manual_override: Option<&crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
) -> Result<AgentRuntimeLaunchSelectionV1, crate::BackendDispatchError> {
    // Another provider runs one of its own logins, never the source's.
    let Some(target_execution_profile) = &body.target_execution_profile else {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        ));
    };
    if activation.defers_target() || source.interaction_profile != body.target_interaction_profile {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        )
        .with_message(
            "An agent moves to another provider in the view it has, Chat to Chat or terminal \
                     to terminal, and only right away. Nothing was stopped or changed.",
        ));
    }
    if !starts_moved_agents(state, source, target_provider) {
        let (code, message) = match source.interaction_profile {
            AgentInteractionProfileV1::StructuredProtocol => (
                "agent_runtime_structured_profile_unavailable",
                "That provider's Chat here can't take an agent from another provider yet. \
                 Nothing was stopped or changed.",
            ),
            AgentInteractionProfileV1::NativeCli => (
                "agent_runtime_native_profile_unavailable",
                "A terminal agent goes on with another provider only between Claude Code and \
                 Codex so far. Nothing was stopped or changed.",
            ),
        };
        return Err(crate::BackendDispatchError::terminal(code).with_message(message));
    }
    let observed_at_ms = now_ms().map_err(|_| "agent_runtime_clock_unavailable")?;
    let project_set =
        crate::project_accounts::effective_set_for_agent(state, &source.agent_id).await?;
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
    let mut target_identities = if project_set.needs_check() {
        crate::project_accounts::observe_identities(
            state,
            target_provider,
            &target_registered,
            &[target_execution_profile],
            observed_at_ms,
        )
        .await
    } else {
        match target_policy.as_ref() {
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
        }
    };
    if target_policy.as_ref().is_some_and(|p| !p.groups.is_empty()) || project_set.needs_check() {
        target_identities.insert_login(
            target_execution_profile,
            target_obs
                .as_ref()
                .and_then(|obs| obs.group_identity.as_deref()),
        );
    }
    match dure_app::decide_account_move(dure_app::AccountMoveBoundaryRequestV1 {
        set: &project_set,
        source_provider: &source.provider_id,
        source: dure_app::CrossProviderMoveSideV1 {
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
        target_provider,
        target: dure_app::CrossProviderMoveSideV1 {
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
    }) {
        dure_app::AccountMoveBoundaryV1::Allowed => {}
        dure_app::AccountMoveBoundaryV1::OutsideProjectSet => {
            let target = dure_provider_profile::ManualMovePermitTargetV1::Account {
                provider_id: target_provider.clone(),
                account_id: target_execution_profile
                    .reference_id()
                    .unwrap_or(dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1)
                    .to_owned(),
            };
            if !crate::project_accounts::verify_manual_move_override(
                state,
                &source.agent_id,
                &target,
                manual_override,
                false,
            )
            .await?
            {
                if let Some(reason) = project_set.keep_refusal(
                    target_provider,
                    target_execution_profile,
                    &target_registered,
                    &target_identities,
                ) {
                    return Err(crate::project_accounts::keep_error(
                        state,
                        target_provider,
                        target_execution_profile,
                        reason,
                    )
                    .await);
                }
                return Err(crate::project_accounts::not_allowed_for_set(
                    &project_set,
                    false,
                ));
            }
        }
        dure_app::AccountMoveBoundaryV1::OutsideGroup => {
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
        dure_app::AccountMoveBoundaryV1::OtherOrganization => {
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
    // Recovery has read the login itself, and takes a refusal for the login's
    // own fault.
    if activation != TargetActivation::Recovery
        && let Some(reading) = target_obs
        && reading.used_up_until(observed_at_ms).is_some()
    {
        still_at_limit(state, target_provider, target_execution_profile).await?;
    }
    launch_selection(
        &state.agent_providers,
        source,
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

/// Refuses a move onto a login that is still at its limit. It was so when last
/// read, which may be a while ago, so it is read again first. One that can't be
/// read says nothing of today: a plan changes, or a provider resets early.
async fn still_at_limit(
    state: &ServiceState,
    target_provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
) -> Result<(), crate::BackendDispatchError> {
    crate::account_usage::read_again(state, target_provider).await;
    let now_ms = now_ms().map_err(|_| "agent_runtime_clock_unavailable")?;
    let reading = state
        .credential_profiles
        .observe_profile_login(target_provider, login, now_ms)
        .await;
    let still = reading.is_some_and(|reading| {
        reading.used_up_until(now_ms).is_some()
            && reading.usage.captured_at_ms.is_some_and(|read_at_ms| {
                now_ms - read_at_ms < crate::account_usage::READ_WITHIN_MS
            })
    });
    if !still {
        return Ok(());
    }
    let target = dure_app::provider_display_name(target_provider.as_str());
    Err(
        crate::BackendDispatchError::terminal(super::deferred::AT_LIMIT).with_message(&format!(
            "{target} is still at its limit, so the agent did not go there."
        )),
    )
}

/// What a terminal must show before a move stops it: no unsent text of its
/// person, where `unsent_in` is asked for it, and a conversation Dure can read,
/// since the other provider is told nothing else of the work.
pub(super) async fn admit_terminal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
    unsent_in: Option<&HmuxSessionInspection>,
    conversation: Option<&str>,
) -> Result<(), crate::BackendDispatchError> {
    let target = dure_app::provider_display_name(target_provider.as_str());
    if unsent_in.is_some_and(|shown| !shown.is_exited_exact() && shown.holds_unsent_text()) {
        return Err(
            source_busy(AgentBusyReason::InputPending, None).with_message(&format!(
                "The agent's terminal has unsent text. Send or clear it, then go on with \
                 {target}. Nothing was stopped or changed."
            )),
        );
    }
    admit_conversation(state, source, target_provider, conversation).await
}

/// Why the conversation `inspection` shows can't go on with `target_provider`,
/// whatever stands unsent in its terminal.
pub(crate) async fn conversation_refusal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
    conversation: Option<&str>,
) -> Option<String> {
    let admitted = admit_conversation(state, source, target_provider, conversation).await;
    admitted.err().map(|error| error.code.to_string())
}

/// The second half of [`admit_terminal`], which holds for a terminal that has
/// already stopped too.
pub(super) async fn admit_conversation(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
    conversation: Option<&str>,
) -> Result<(), crate::BackendDispatchError> {
    let Some(conversation) = conversation else {
        return Ok(());
    };
    let target = dure_app::provider_display_name(target_provider.as_str());
    if provider_handover::read_terminal(state, source, conversation)
        .await
        .is_some()
    {
        return Ok(());
    }
    let current = dure_app::provider_display_name(source.provider_id.as_str());
    Err(crate::BackendDispatchError::terminal(
        "agent_runtime_provider_conversation_unavailable",
    )
    .with_message(&format!(
        "Dure can't read this agent's {current} conversation, so {target} would start without \
         it. Nothing was stopped or changed."
    )))
}

/// Whether `provider` takes the Agent of `source` in the view it has. Between
/// terminals that is Claude Code and Codex alone so far.
fn starts_moved_agents(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    provider: &ProviderIdV1,
) -> bool {
    match source.interaction_profile {
        AgentInteractionProfileV1::NativeCli => {
            matches!(
                (source.provider_id.as_str(), provider.as_str()),
                ("claude", "codex") | ("codex", "claude")
            )
        }
        AgentInteractionProfileV1::StructuredProtocol => state
            .structured_runtimes
            .resolve(provider)
            .is_some_and(|runtime| runtime.starts_moved_conversations()),
    }
}

/// Whether recovery can move the Agent of `source` to `provider` on `login` by
/// itself: it takes a moved Agent, and has the Agent's permission mode or a
/// stricter one. Recovery asks before it stops anything; `admit` checks the
/// organizations too. Agents go both ways between Claude Code and Codex.
pub(crate) fn takes_agent(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
) -> bool {
    matches!(
        (source.provider_id.as_str(), provider.as_str()),
        ("claude", _) | ("codex", "claude")
    ) && starts_moved_agents(state, source, provider)
        && launch_selection(&state.agent_providers, source, provider, login, None).is_ok()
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
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
    target_execution_profile: &AgentExecutionProfileV1,
    asked: Option<&AgentRuntimeLaunchSelectionV1>,
) -> Result<AgentRuntimeLaunchSelectionV1, String> {
    let model = asked.and_then(|launch| launch.model.clone());
    let effort = asked.and_then(|launch| launch.effort.clone());
    let candidates: Vec<_> = match asked.and_then(|launch| launch.permission_mode.clone()) {
        Some(permission_mode) => vec![permission_mode],
        None => source.permission_mode.this_or_stricter().collect(),
    };
    let conversation = AgentProviderConversationPlanV1::fresh();
    for permission_mode in candidates {
        let planned = match source.interaction_profile {
            AgentInteractionProfileV1::StructuredProtocol => providers
                .structured_session_plan(dure_app::AgentProviderStructuredSessionRequestV1 {
                    provider_id: target_provider,
                    execution_profile: target_execution_profile,
                    permission_mode: &permission_mode,
                    model: model.as_ref(),
                    effort: effort.as_ref(),
                    has_setup_command: false,
                    provider_conversation_ref: &conversation,
                })
                .map(|plan| plan.is_some()),
            AgentInteractionProfileV1::NativeCli => providers
                .session_launch_plan(dure_app::AgentProviderSessionLaunchRequestV1 {
                    provider_id: target_provider,
                    permission_mode: &permission_mode,
                    model: model.as_ref(),
                    effort: effort.as_ref(),
                    provider_conversation_ref: None,
                    conversation_placeholder:
                        hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                    account_moved: false,
                    launch_features: &Default::default(),
                    names_default_mode: false,
                })
                .map(|plan| plan.is_some()),
        };
        match planned {
            Ok(true) => {
                return Ok(AgentRuntimeLaunchSelectionV1 {
                    model,
                    effort,
                    permission_mode: Some(permission_mode),
                });
            }
            Ok(false) => {
                return Err(match source.interaction_profile {
                    AgentInteractionProfileV1::StructuredProtocol => {
                        "agent_runtime_structured_profile_unavailable"
                    }
                    AgentInteractionProfileV1::NativeCli => {
                        "agent_runtime_native_profile_unavailable"
                    }
                }
                .to_owned());
            }
            // The next stricter mode may be one it has.
            Err(error) if error.code.as_str() == PERMISSION_UNSUPPORTED => {}
            Err(error) => return Err(error.code.as_str().to_owned()),
        }
    }
    Err(PERMISSION_UNSUPPORTED.to_owned())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use dure_app::{AgentSpawnModelSelectionV1, ProviderPermissionModeV1};

    use super::*;

    fn pick(
        chat: &[&str],
        source: ProviderPermissionModeV1,
        asked: Option<AgentRuntimeLaunchSelectionV1>,
    ) -> Result<AgentRuntimeLaunchSelectionV1, String> {
        pick_in(
            AgentInteractionProfileV1::StructuredProtocol,
            chat,
            source,
            asked,
        )
    }

    fn pick_in(
        view: AgentInteractionProfileV1,
        chat: &[&str],
        permission_mode: ProviderPermissionModeV1,
        asked: Option<AgentRuntimeLaunchSelectionV1>,
    ) -> Result<AgentRuntimeLaunchSelectionV1, String> {
        launch_selection(
            &crate::provider_extension::test_local_agent_provider_registry_with_chat(chat),
            &AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: dure_app::AgentIdV1::new("agent-1").unwrap(),
                provider_id: ProviderIdV1::new("claude").unwrap(),
                interaction_profile: view,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            },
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

    /// A terminal needs no Chat of the other provider.
    #[test]
    fn a_terminals_move_is_planned_as_a_terminal() {
        let terminal = AgentInteractionProfileV1::NativeCli;
        let kept = ProviderPermissionModeV1::AutoEdit;
        assert_eq!(
            pick_in(terminal, &["claude"], kept.clone(), None),
            Ok(mode(kept))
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
