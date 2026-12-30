//! Recovery configuration and observations shared by desktop and headless clients.

use dure_app::{
    AgentIdV1, AgentRecoveryStore, AgentRuntimeTransitionStore, DomainStore, DomainStoreErrorV1,
    ProviderCredentialProfileStore, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryPolicyV1,
    ProviderRecoveryStore, ProviderRecoveryUsageV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_spawn_preview::{Need, candidate};
use crate::{BackendDispatchError, ServiceState, now_ms};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Get {
    schema_version: u16,
    provider_id: ProviderIdV1,
    /// Also observe each registered login on this host. That asks the
    /// provider about every login, so only a caller that shows it asks.
    #[serde(default)]
    observe_logins: bool,
    /// Observe only this account's login, for a caller about to launch on it.
    #[serde(default)]
    observe_login: Option<String>,
}

impl Get {
    /// The registered accounts whose logins the caller asked to observe, or
    /// `None` when it asked for none. Every account ID of one login counts.
    fn observed(
        &self,
        registered: &[ProviderCredentialProfileV1],
    ) -> Option<Vec<ProviderCredentialProfileV1>> {
        let Some(reference_id) = &self.observe_login else {
            return self.observe_logins.then(|| registered.to_vec());
        };
        let generation = registered
            .iter()
            .find(|profile| profile.reference_id == *reference_id)
            .map(|profile| &profile.credential_generation);
        Some(
            registered
                .iter()
                .filter(|profile| Some(&profile.credential_generation) == generation)
                .cloned()
                .collect(),
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Read {
    schema_version: u16,
    agent_id: AgentIdV1,
    /// Also name the account a person's move at a limit goes to. That looks at
    /// every listed login, so only a caller that offers the move asks.
    #[serde(default)]
    suggest: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pin {
    schema_version: u16,
    agent_id: AgentIdV1,
    /// The pin to record; only `put` carries one.
    #[serde(default)]
    pinned: Option<bool>,
}

/// What a person chose for an Agent that waits to go on after a passing fault
/// (#4529): it goes on now, or it stays stopped.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SettleFault {
    schema_version: u16,
    agent_id: AgentIdV1,
    attempt_id: String,
    go_on: bool,
}

pub(crate) const FAULT_SETTLE_OPERATION: &str = "agent_recovery.fault.settle";
pub(crate) const PIN_GET_OPERATION: &str = "agent_recovery.pin.get";
pub(crate) const PIN_PUT_OPERATION: &str = "agent_recovery.pin.put";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Waits {
    schema_version: u16,
    limit_episode: Option<LimitEpisode>,
    /// Whether the answer names the other provider an Agent goes on with
    /// (#2857).
    #[serde(default)]
    resume_on: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LimitEpisode {
    agent_id: AgentIdV1,
    event_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observe {
    schema_version: u16,
    observations: Vec<ProviderRecoveryUsageV1>,
}

/// What an answer says beside the policy, whose shape older clients check:
/// the accounts of other providers that Chats and terminals go on with. Since
/// when terminals do is the store's alone.
fn beside_policy(
    policy: &mut ProviderRecoveryPolicyV1,
) -> (
    Vec<ProviderRecoveryAccountV1>,
    Vec<ProviderRecoveryAccountV1>,
) {
    policy.terminals_go_on_since_ms = None;
    (
        std::mem::take(&mut policy.go_on_with),
        std::mem::take(&mut policy.terminals_go_on_with),
    )
}

/// Why an Agent's move to another provider waits, among the `held` reasons:
/// its person typed text in the terminal and has not sent it (#2857).
const HELD_FOR_UNSENT_TEXT: &str = "unsent_text";

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::IdentityConflict { .. }
        | DomainStoreErrorV1::IdempotencyConflict { .. } => {
            BackendDispatchError::terminal("provider_recovery_conflict")
        }
        DomainStoreErrorV1::InvalidRecord { .. } => "provider_recovery_request_invalid".into(),
        _ => "provider_recovery_store_failed".into(),
    }
}

/// The listed account a move of `agent` from its own takes first; none where
/// Dure may not choose or finds none in time.
pub(crate) async fn suggested(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Option<ProviderCredentialProfileV1> {
    let selection = state
        .store
        .agent_runtime_selection(agent)
        .await
        .ok()
        .flatten()?;
    let now = now_ms().ok()?;
    let (provider, login) = (&selection.provider_id, &selection.execution_profile);
    let lookup = async {
        let models =
            [crate::agent_runtime_transition_apply::successor_model(state, &selection).await];
        let model = models[0].as_deref();
        // The target needs room in the window this login has used up.
        let window = state
            .credential_profiles
            .observe_profile_login(provider, login, now)
            .await
            .and_then(|login| login.launch_limit(model, now));
        let limit = window.as_ref().map(|window| (window, &models[..]));
        let need = Need::Move {
            agent,
            limit,
            offered: None,
            terminal: selection.interaction_profile
                == dure_app::AgentInteractionProfileV1::NativeCli,
        };
        candidate(state, provider, login, model, now, need).await
    };
    tokio::time::timeout(std::time::Duration::from_millis(650), lookup)
        .await
        .ok()?
        .map(|account| account.profile)
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        "provider_recovery.get" => {
            let request: Get = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1
                || (request.observe_logins && request.observe_login.is_some())
            {
                return Err("provider_recovery_request_invalid".into());
            }
            let mut policy = state
                .store
                .provider_recovery_policy(&request.provider_id)
                .await
                .map_err(store_error)?;
            let (go_on_with, terminals_go_on_with) =
                policy.as_mut().map(beside_policy).unwrap_or_default();
            let profiles = state
                .store
                .provider_credential_profiles(&request.provider_id)
                .await
                .map_err(store_error)?;
            // Logins an Agent found signed out since their last usage
            // reading, so an account picker can skip them as recovery does.
            let signed_out = state
                .store
                .provider_recovery_signed_out(&request.provider_id)
                .await
                .map_err(store_error)?;
            let (logins, signed_out) = match request.observed(&profiles) {
                Some(observed) => {
                    let (logins, standing) = state
                        .credential_profiles
                        .observe_registered_logins_with_reports(
                            &request.provider_id,
                            &observed,
                            signed_out,
                            request.observe_logins,
                            now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
                        )
                        .await;
                    (Some(logins), standing)
                }
                None => (None, signed_out),
            };
            // Logins Dure ran an Agent on. Clients say which one no Agent ran
            // on yet: it may open on its provider's one-time notices.
            let agent_ran = state
                .store
                .provider_recovery_agent_ran(&request.provider_id)
                .await
                .map_err(store_error)?;
            // The account each app selected for new Runs, which a client uses
            // while that app is closed.
            let selected_accounts = state
                .store
                .app_selected_accounts(&request.provider_id)
                .await
                .map_err(store_error)?;
            // Accounts whose folder a switch that keeps a conversation would
            // change, so a client says so before it asks for one (#2046).
            let own_conversations = state
                .credential_profiles
                .own_conversations(&request.provider_id, &profiles)
                .await;
            // Accounts whose folder holds conflicting own entries where Dure
            // links shared provider state, so previews disclose the conflict
            // before asking to stop work (#3530). Older clients ignore it.
            let blocked_profiles = state
                .credential_profiles
                .blocked_profiles(&request.provider_id, &profiles)
                .await;
            // What people call each login (#2659), by credential generation;
            // older clients ignore it.
            let names = state
                .store
                .provider_account_names(&request.provider_id)
                .await
                .map_err(store_error)?;
            let mut result = json!({
                "schemaVersion": 1,
                "policy": policy,
                "goOnWith": go_on_with,
                "terminalsGoOnWith": terminals_go_on_with,
                "profiles": profiles,
                "signedOut": signed_out,
                "agentRan": agent_ran,
                "selectedAccounts": selected_accounts,
                "ownConversations": own_conversations,
                "blockedProfiles": blocked_profiles,
                "names": names,
            });
            if request.observe_logins {
                // The default login has no registered credential generation.
                if let Some(open) = state
                    .credential_profiles
                    .first_setup_at(&request.provider_id, None)
                    .await
                {
                    result["defaultFirstSetupOpen"] = json!(open);
                }
                if let Some(identity) = state
                    .credential_profiles
                    .observe_profile_login(
                        &request.provider_id,
                        &dure_app::AgentExecutionProfileV1::ProviderDefault,
                        now_ms().unwrap_or(0),
                    )
                    .await
                    .and_then(|obs| obs.group_identity)
                {
                    result["defaultProviderIdentity"] = json!(identity);
                }
                let superseded =
                    crate::host_pass::superseded(state, &request.provider_id, None).await;
                let mut agents = std::collections::BTreeMap::<String, Vec<Value>>::new();
                let mut cloud_agent_ids = Vec::new();
                for (account, agent_id, name, cloud) in state
                    .store
                    .login_agent_names(&request.provider_id)
                    .await
                    .map_err(store_error)?
                {
                    let name = crate::account_usage::by_agent::agent_name(&agent_id, &name);
                    let mut agent = json!({"agentId":agent_id, "name":name});
                    if let Some(holder) = superseded.get(&agent_id) {
                        agent["supersededBy"] = json!(holder);
                    }
                    agents.entry(account).or_default().push(agent);
                    if cloud {
                        cloud_agent_ids.push(agent_id);
                    }
                }
                result["agents"] = json!(agents);
                result["cloudAgentIds"] = json!(cloud_agent_ids);
            }
            if let Some(logins) = logins {
                result["logins"] = json!(logins);
            }
            let keeps =
                crate::project_accounts::keeps_for_provider(&state.home, &request.provider_id)?;
            if !keeps.is_empty() {
                result["accountKeeps"] = json!(keeps);
            }
            Ok(result)
        }
        "provider_recovery.put" => {
            let request: ProviderRecoveryPolicyPutV1 = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            let mut policy = state
                .store
                .put_provider_recovery_policy(
                    &request,
                    now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
                )
                .await
                .map_err(store_error)?;
            crate::agent_recovery::other_reset::settings_changed(state);
            let (go_on_with, terminals_go_on_with) = beside_policy(&mut policy);
            let registered = state
                .store
                .provider_credential_profiles(&request.provider_id)
                .await
                .unwrap_or_default();
            let warnings: Vec<String> = policy
                .unlisted_group_accounts(&registered)
                .into_iter()
                .map(|entry| {
                    let groups = entry
                        .groups
                        .iter()
                        .map(|name| format!("\"{}\"", crate::agent_recovery::shown_name(name)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "Account {} in recovery group {} is not on the recovery list; automatic \
                         recovery won't move agents to it until it is added to --accounts.",
                        entry.account_id, groups
                    )
                })
                .collect();
            let mut result = json!({
                "schemaVersion": 1,
                "policy": policy,
                "goOnWith": go_on_with,
                "terminalsGoOnWith": terminals_go_on_with,
            });
            if !policy.groups.is_empty() {
                // Always include `warnings` when groups are present so the CLI
                // trusts the backend's alias-aware check instead of running a
                // raw-ID fallback.
                result["warnings"] = json!(warnings);
            }
            Ok(result)
        }
        "provider_recovery.observe_usage" => {
            let request: Observe = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            for observation in request.observations {
                state
                    .store
                    .observe_provider_recovery_usage(&observation)
                    .await
                    .map_err(store_error)?;
            }
            Ok(json!({ "schemaVersion": 1 }))
        }
        "agent_recovery.read" => {
            let request: Read = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            let mut recovery = state
                .store
                .latest_agent_recovery(&request.agent_id)
                .await
                .map_err(store_error)?;
            // A terminal Agent has no conversation observation, so its wait
            // is reported on its own; omitted when the Agent does not wait.
            let observed_at_ms = now_ms().map_err(|_| "provider_recovery_clock_unavailable")?;
            let wait = crate::agent_recovery::other_reset::waits(state, observed_at_ms)
                .await
                .map_err(store_error)?
                .into_iter()
                .find(|wait| wait.agent_id == request.agent_id);
            // Both name one time.
            if let Some(recovery) = &mut recovery
                && let Some(wait) = &wait
                && wait.attempt_id == recovery.attempt_id
                && recovery.resume_at_ms.is_some()
            {
                recovery.resume_at_ms = Some(wait.resume_at_ms);
            }
            // Why the attempt keeps the Agent on its own account, when it
            // does; omitted otherwise. A stopped native attempt (such as a
            // signed-out login, which has no reset to wait for) is also read
            // while the Agent still runs on the same login.
            let mut attempt_id = recovery
                .as_ref()
                .map(|recovery| recovery.attempt_id.clone())
                .or_else(|| wait.as_ref().map(|wait| wait.attempt_id.clone()));
            if attempt_id.is_none()
                && let Some(selection) = state
                    .store
                    .agent_runtime_selection(&request.agent_id)
                    .await
                    .map_err(store_error)?
                && selection.interaction_profile == dure_app::AgentInteractionProfileV1::NativeCli
            {
                let authority = state
                    .store
                    .agent_checkpoint_binding_authority(&request.agent_id)
                    .await
                    .map_err(store_error)?;
                let attempts = state
                    .store
                    .agent_recovery_attempts(&request.agent_id)
                    .await
                    .map_err(store_error)?;
                if let Some(dure_app::AgentRecoveryAttemptV1::Native(latest)) = attempts.last()
                    && latest.target.is_none()
                    && latest.stopped.is_some()
                    && !matches!(
                        latest.stopped,
                        Some(dure_app::AgentRecoveryStopV1::Superseded)
                    )
                    && latest.source_execution_profile == selection.execution_profile
                    && latest.source_selection_revision == selection.revision
                    && authority
                        .as_ref()
                        .is_none_or(|a| a.terminal_epoch == latest.native_failure.terminal_epoch)
                {
                    attempt_id = Some(latest.attempt_id.clone());
                }
            }
            let (held, held_detail) = match attempt_id.as_deref() {
                Some(attempt_id) => {
                    let observed_at_ms =
                        now_ms().map_err(|_| "provider_recovery_clock_unavailable")?;
                    crate::agent_recovery::agent_recovery_held_and_detail(
                        state,
                        attempt_id,
                        observed_at_ms,
                    )
                    .await
                    .map_err(|_| "provider_recovery_store_failed")?
                }
                None => (None, None),
            };
            // Every move recovery made for the Agent, naming both accounts
            // and their organizations; older clients ignore the list.
            let moves = crate::agent_recovery::agent_recovery_moves(state, &request.agent_id)
                .await
                .map_err(|_| "provider_recovery_store_failed")?;
            let mut result = json!({ "schemaVersion": 1, "recovery": recovery, "moves": moves });
            if let Some(wait) = wait {
                result["wait"] = json!(wait);
            }
            if let Some(held) = held {
                result["held"] = json!(held);
                if held == dure_app::AgentRecoveryHoldV1::ProjectAccounts
                    && let Some(id) = attempt_id.as_deref()
                    && let Ok(Some(attempt)) = state.store.agent_recovery(id).await
                    && let Some(error) = crate::project_accounts::held_keep(
                        state,
                        &attempt,
                        now_ms().unwrap_or_default(),
                    )
                    .await
                {
                    result["heldMessage"] = json!(error.message);
                    if let Some(details) = error.details {
                        result["heldDetail"] = details;
                    }
                }
            } else if state
                .native_limits
                .held_for_text()
                .contains(&request.agent_id)
            {
                result["held"] = json!(HELD_FOR_UNSENT_TEXT);
            }
            if let Some(held_detail) = held_detail {
                result["heldDetail"] = json!(held_detail);
            }
            if request.suggest {
                result["suggestion"] = json!(suggested(state, &request.agent_id).await);
            }
            Ok(result)
        }
        PIN_GET_OPERATION | PIN_PUT_OPERATION => {
            let request: Pin = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1
                || request.pinned.is_some() != (operation == PIN_PUT_OPERATION)
            {
                return Err("provider_recovery_request_invalid".into());
            }
            let pin = match request.pinned {
                Some(pinned) => Some(
                    state
                        .store
                        .put_agent_recovery_pin(
                            &request.agent_id,
                            pinned,
                            now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
                        )
                        .await
                        .map_err(store_error)?,
                ),
                None => state
                    .store
                    .agent_recovery_pin(&request.agent_id)
                    .await
                    .map_err(store_error)?,
            };
            if request.pinned.is_some() {
                crate::agent_recovery::other_reset::settings_changed(state);
            }
            let pinned_at_ms = pin.filter(|pin| pin.pinned).map(|pin| pin.chosen_at_ms);
            let mut result = json!({
                "schemaVersion": 1,
                "agentId": request.agent_id,
                "pinned": pinned_at_ms.is_some(),
                "pinnedAtMs": pinned_at_ms,
            });
            // Why recovery would keep the Agent on its account at its next
            // limit: its pin, or an account the recovery list leaves out.
            // Omitted when recovery may move it, which an older backend,
            // without the field, says the same way for an unpinned Agent.
            let effective_policy = if let Some(selection) = state
                .store
                .agent_runtime_selection(&request.agent_id)
                .await
                .map_err(store_error)?
            {
                let now = now_ms().map_err(|_| "provider_recovery_clock_unavailable")?;
                crate::project_accounts::effective_recovery_policy_for_agent(
                    state,
                    &request.agent_id,
                    &selection.provider_id,
                    now,
                )
                .await
                .ok()
                .and_then(|(set, policy)| policy.filter(|_| set.is_restricted()))
            } else {
                None
            };
            if let Some(kept) = state
                .store
                .agent_recovery_kept_with_policy(&request.agent_id, effective_policy.as_ref())
                .await
                .map_err(store_error)?
            {
                result["kept"] = json!(kept);
            }
            Ok(result)
        }
        "agent_recovery.waits" => {
            let request: Waits = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            // Only the process whose native scanner runs can say what it
            // moves. Another one does not know, which is not "nothing": it
            // refuses as any mutation is refused while authority switches
            // generations, so a client keeps the lists it last read. An older
            // backend omits the list, which clients read as no move.
            if !state.is_mutation_authority() {
                return Err("recovering".into());
            }
            let observed_at_ms = now_ms().map_err(|_| "provider_recovery_clock_unavailable")?;
            if let Some(episode) = request.limit_episode {
                let limit = crate::phone_hub::owns_limit(
                    state,
                    &episode.agent_id,
                    &episode.event_id,
                    observed_at_ms,
                )
                .await;
                return Ok(json!({"schemaVersion": 1, "limit": limit}));
            }
            let waits = crate::agent_recovery::other_reset::waits(state, observed_at_ms)
                .await
                .map_err(store_error)?;
            let identities =
                crate::agent_recovery::observe_grouped_provider_identities(state, observed_at_ms)
                    .await;
            let signed_out_switches =
                crate::project_accounts::signed_out_switches(state, observed_at_ms, &identities)
                    .await
                    .map_err(store_error)?;
            // Why a waiting Agent stays on its own account, when it does. A
            // list beside the waits, since a wait entry's keys are exact.
            let wait_attempts: std::collections::HashMap<&str, &dure_app::AgentRecoveryWaitV1> =
                waits
                    .iter()
                    .filter(|wait| !wait.repairs_passing_fault)
                    .map(|wait| (wait.attempt_id.as_str(), wait))
                    .collect();
            let mut held: Vec<_> = if wait_attempts.is_empty() {
                Vec::new()
            } else {
                let base_holds: std::collections::HashMap<String, dure_app::AgentRecoveryHoldV1> =
                    state
                        .store
                        .agent_recovery_wait_holds_with(&identities)
                        .await
                        .map_err(store_error)?
                        .into_iter()
                        .map(|hold| (hold.attempt_id, hold.reason))
                        .collect();
                let mut rows = Vec::new();
                for wait in waits.iter().filter(|wait| !wait.repairs_passing_fault) {
                    let base = base_holds.get(&wait.attempt_id).copied();
                    let reason = if let Ok(Some(attempt)) =
                        state.store.agent_recovery(&wait.attempt_id).await
                    {
                        crate::project_accounts::recovery_hold_for_attempt(
                            state,
                            &attempt,
                            base,
                            observed_at_ms,
                        )
                        .await
                    } else {
                        base
                    };
                    if let Some(reason) = reason {
                        let mut row = json!({ "agentId": wait.agent_id, "held": reason });
                        if reason == dure_app::AgentRecoveryHoldV1::ProjectAccounts
                            && let Ok(Some(attempt)) =
                                state.store.agent_recovery(&wait.attempt_id).await
                            && let Some(error) =
                                crate::project_accounts::held_keep(state, &attempt, observed_at_ms)
                                    .await
                        {
                            row["heldMessage"] = json!(error.message);
                            if let Some(details) = error.details {
                                row["accountKeep"] = details;
                            }
                        }
                        rows.push(row);
                    }
                }
                rows
            };
            // One that waits for its reset by now waits for nothing else.
            held.extend(
                state
                    .native_limits
                    .held_for_text()
                    .into_iter()
                    .filter(|agent_id| waits.iter().all(|wait| wait.agent_id != *agent_id))
                    .map(|agent_id| json!({ "agentId": agent_id, "held": HELD_FOR_UNSENT_TEXT })),
            );
            // Every Agent a person kept on its account, waiting or not, so a
            // client shows the pin without asking for each Agent.
            let pinned = state
                .store
                .agent_recovery_pinned()
                .await
                .map_err(store_error)?;
            // Every Agent recovery would keep on its account at its next
            // limit: the pinned ones, and those on an account the recovery
            // list leaves out. The switch every screen offers shows this.
            let kept = state
                .store
                .agent_recovery_kept_agents()
                .await
                .map_err(store_error)?;
            // Every terminal Agent a quota group's limit stopped that nothing
            // continues by itself, until the group runs again: shown, never
            // acted on. A list of its own, since clients read each wait's
            // keys exactly; an older client ignores it.
            let limits_reached = state.native_limits.reached(observed_at_ms);
            // The waits after a passing fault, with why the turn was cut off
            // and whether the provider is out of reach, where that is known.
            let faults: Vec<Value> = waits
                .iter()
                .filter(|wait| wait.repairs_passing_fault)
                .map(|wait| {
                    let fault = state.native_limits.fault(&wait.agent_id);
                    json!({
                        "agentId": wait.agent_id,
                        "attemptId": wait.attempt_id,
                        "cause": wait
                            .fault_cause
                            .or(fault.as_ref().and_then(|fault| fault.cause)),
                        "unreached": fault.is_some_and(|fault| fault.unreached),
                    })
                })
                .collect();
            let faults_over =
                crate::agent_recovery::passing_fault::over(state, &waits, observed_at_ms)
                    .await
                    .map_err(store_error)?;
            let mut response = json!({
                "schemaVersion": 1,
                "faults": faults,
                "faultsOver": faults_over,
                "faultProviders": dure_app::PASSING_FAULT_PROVIDERS,
                "waits": waits,
                "limitNotices": state.phone_hub.notices.subscribers() > 0,
                "signedOutSwitches": signed_out_switches,
                "held": held,
                "pinned": pinned,
                "kept": kept,
                "limitsReached": limits_reached,
            });
            let offers = state.limit_moves.list(state, observed_at_ms).await;
            if !offers.is_empty() {
                response["limitMoves"] = json!(offers);
            }
            // The Chat agents a limit stopped, for a phone's rows and the
            // desktop's card: terminal Agents are in `limitsReached`.
            let chat_limits = crate::chat_limits::reached(state, observed_at_ms).await;
            if !chat_limits.is_empty() {
                response["chatLimitsReached"] = json!(chat_limits);
            }
            // The episode each waiting terminal Agent stopped at: a client that
            // offers it another model must not take a newer error for it.
            let waited_limits: Vec<_> = waits
                .iter()
                .filter(|wait| !wait.repairs_passing_fault)
                .filter_map(|wait| {
                    let failure = wait.native_failure.as_ref()?;
                    Some(json!({
                        "agentId": wait.agent_id,
                        "terminalEpoch": failure.terminal_epoch,
                        "attentionId": failure.attention_id,
                        "resetsAtMs": failure.limit_resets_at_ms?,
                    }))
                })
                .collect();
            if !waited_limits.is_empty() {
                response["waitedLimits"] = json!(waited_limits);
            }
            // The other provider each Agent goes on with at the end of its wait,
            // where that provider's limit resets before its own.
            let resume_on: Vec<_> = waits
                .iter()
                .filter(|_| request.resume_on)
                .filter_map(|wait| {
                    let other = state.other_resets.ahead(
                        &wait.agent_id,
                        &wait.attempt_id,
                        observed_at_ms,
                    )?;
                    Some(json!({
                        "agentId": wait.agent_id,
                        "attemptId": wait.attempt_id,
                        "providerId": other.login.provider_id,
                    }))
                })
                .collect();
            if !resume_on.is_empty() {
                response["resumeOn"] = json!(resume_on);
            }
            let limit_menus = state.native_limits.limit_menus(observed_at_ms);
            if !limit_menus.is_empty() {
                response["limitMenus"] = json!(limit_menus);
            }
            Ok(response)
        }
        FAULT_SETTLE_OPERATION => {
            let request: SettleFault = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            let settled = crate::agent_recovery::passing_fault::settle(
                state,
                &request.agent_id,
                &request.attempt_id,
                request.go_on,
                now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
            )
            .await
            .map_err(store_error)?;
            Ok(json!({ "schemaVersion": 1, "settled": settled }))
        }
        _ => Err("provider_recovery_operation_unsupported".into()),
    }
}
