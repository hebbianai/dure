//! What this backend's account recovery does for its agents, as the hub's
//! rows say it beside their state (`dure_phone_hub::watched_rows`,
//! #1246 S4): where it moves an expired sign-in, and when the same account
//! continues an agent after its usage limit resets or a passing fault
//! (#4529). Beside them, since when an agent rests (#3928), as
//! `agent_runtime.resting.list` says, and whose request is still its lead's to
//! answer (`lead_wait.rs`), and when the limit an agent stopped at resets: a
//! chat agent's (`chat_limits.rs`), and a terminal agent's with the episode it
//! names (#4708). All are the backend's records, not a Host's reading, read as
//! the recovery API lists them (`provider_recovery_api.rs`). The alert watch
//! reads a sign-out's move from the same record, by the same rule and from the
//! same first sight, so a row and its alert agree; like the watch, this does
//! not ask whether this process owns recovery now.

use super::chats::BackendChats;
use super::lead_wait::wait_for_leads;
use crate::ServiceState;
use crate::agent_recovery::{LimitEpisodes, passing_fault};
use dure_app::{
    AgentRecoveryHoldV1, AgentRecoveryStore as _, AgentRecoveryWaitV1, AgentSignedOutSwitchV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_hub_protocol::catalog::{HeavyTurnWait, SessionRecoveryFault};
use dure_phone_hub::host::AgentRecovery;
use dure_phone_hub::row_state::{FaultOver, LimitReached, SignOutMove};
use dure_phone_hub::seats::SessionKey;
use dure_phone_hub::watched_rows::{FaultWait, Recovery, Rest};
use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

impl AgentRecovery for BackendChats {
    fn read(&self, within: Duration) -> Recovery {
        let Ok(backend) = self.backend() else {
            return Recovery::default();
        };
        // A list that takes long costs only itself.
        let read = async {
            let resting = tokio::time::timeout(within / 2, resting_sessions(&backend.store));
            let leads = wait_for_leads(&backend, within / 2);
            let now_ms = super::alerts::now_ms();
            let recovery = recovery_within(&backend, now_ms, within / 2);
            let limits =
                crate::chat_limits::resets(&backend, i64::try_from(now_ms).unwrap_or(i64::MAX));
            let limits = tokio::time::timeout(within / 2, limits);
            let (recovery, resting, leads, limits) = tokio::join!(recovery, resting, leads, limits);
            Recovery {
                resting_sessions: resting.unwrap_or_default(),
                wait_for_leads: leads,
                limit_resets_at_ms: limits.unwrap_or_default(),
                ..recovery
            }
        };
        self.wait(within, read).unwrap_or_default()
    }
}

/// Recovery's records at `now_ms`, by Agent id. A list the store cannot
/// read now is empty.
#[cfg(test)]
pub(crate) async fn recovery(state: &ServiceState, now_ms: u64) -> Recovery {
    recovery_within(state, now_ms, Duration::from_secs(1)).await
}

/// Recovery's records at `now_ms`, giving wait hold reasons and any login
/// identity reads their own time limit `reasons_within`: a late read leaves
/// `continues_at_ms` and `sign_out_moves` intact. When no agent is signed out
/// and none is waiting for a reset, no login files are read (#4643).
pub(super) async fn recovery_within(
    state: &ServiceState,
    now_ms: u64,
    reasons_within: Duration,
) -> Recovery {
    let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
    recovery_with_identities(
        state,
        now_ms,
        reasons_within,
        || crate::agent_recovery::observe_grouped_provider_identities(state, now),
        |identities| held_reasons(state, identities, now),
    )
    .await
}

async fn recovery_with_identities<IF, RF>(
    state: &ServiceState,
    now_ms: u64,
    reasons_within: Duration,
    observe_identities: impl FnOnce() -> IF,
    reasons: impl FnOnce(
        HashMap<dure_app::ProviderIdV1, dure_app::ProviderRecoveryAccountIdentitiesV1>,
    ) -> RF,
) -> Recovery
where
    IF: Future<
        Output = HashMap<dure_app::ProviderIdV1, dure_app::ProviderRecoveryAccountIdentitiesV1>,
    >,
    RF: Future<Output = HashMap<String, (String, Option<String>)>>,
{
    let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let has_project_sets = crate::project_accounts::any_records_exist(&state.home);
    let mut sign_out_moves: HashMap<String, SignOutMove> = match has_project_sets {
        // Fast path when no project has a set, or untrusted folder (fails closed
        // without reading login files): read once before `reasons_within`.
        Ok(false) | Err(_) => {
            crate::project_accounts::signed_out_switches(state, now, &HashMap::new())
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|switch| (switch.agent_id.as_str().to_owned(), sign_out_move(switch)))
                .collect()
        }
        // When project sets exist, resolving them reads provider logins, so run
        // that look inside `reasons_within` below.
        Ok(true) => HashMap::new(),
    };
    let waits = crate::agent_recovery::other_reset::waits(state, now).await;
    let faults_over = match &waits {
        Ok(waits) => faults_over(state, waits, now).await,
        Err(_) => None,
    };
    let mut continues_at_ms = HashMap::new();
    let mut fault_waits = HashMap::new();
    for wait in waits.unwrap_or_default() {
        let agent_id = wait.agent_id.as_str().to_owned();
        if wait.repairs_passing_fault {
            fault_waits.insert(agent_id, fault_wait(state, &wait, now));
        } else if let Ok(at) = u64::try_from(wait.resume_at_ms) {
            continues_at_ms.insert(agent_id, at);
        }
    }
    let project_sets_present = matches!(has_project_sets, Ok(true));
    let has_signed_out = state.phone_hub.has_signed_out_terminal()
        || sign_out_moves.values().any(|move_| {
            move_.moving_attention_id.is_some() || move_.stopped_attention_id.is_some()
        });
    let has_wait = !continues_at_ms.is_empty();
    let held = if !has_signed_out && !has_wait && !project_sets_present {
        HashMap::new()
    } else {
        let resolved = tokio::time::timeout(reasons_within, async {
            let identities = if has_signed_out || has_wait {
                observe_identities().await
            } else {
                HashMap::new()
            };
            let refined_sign_outs =
                if project_sets_present || (has_signed_out && !identities.is_empty()) {
                    crate::project_accounts::signed_out_switches(state, now, &identities)
                        .await
                        .ok()
                        .map(|switches| {
                            switches
                                .into_iter()
                                .map(|switch| {
                                    (switch.agent_id.as_str().to_owned(), sign_out_move(switch))
                                })
                                .collect::<HashMap<_, _>>()
                        })
                } else {
                    None
                };
            let held = if has_wait {
                reasons(identities)
                    .await
                    .into_iter()
                    .filter(|(agent_id, _)| continues_at_ms.contains_key(agent_id))
                    .collect()
            } else {
                HashMap::new()
            };
            (refined_sign_outs, held)
        })
        .await;
        match resolved {
            Ok((refined_sign_outs, held)) => {
                if let Some(refined) = refined_sign_outs {
                    sign_out_moves = refined;
                }
                held
            }
            Err(_) => HashMap::new(),
        }
    };
    let heavy_turn_waits = state
        .heavy_turns
        .waiting_by_agent()
        .into_iter()
        .map(|(agent_id, wait)| {
            (
                agent_id,
                HeavyTurnWait {
                    program: wait.program,
                    ahead: wait.ahead,
                    since_ms: wait.since_ms,
                },
            )
        })
        .collect();
    Recovery {
        sign_out_moves,
        continues_at_ms,
        held,
        limits_reached: limits_reached(&state.native_limits, now),
        fault_waits,
        faults_over,
        heavy_turn_waits,
        ..Recovery::default()
    }
}

async fn held_reasons(
    state: &ServiceState,
    identities: HashMap<dure_app::ProviderIdV1, dure_app::ProviderRecoveryAccountIdentitiesV1>,
    now: i64,
) -> HashMap<String, (String, Option<String>)> {
    let store = &state.store;
    let Ok(holds) = store.agent_recovery_wait_holds_with(&identities).await else {
        return HashMap::new();
    };
    let mut base_by_attempt: HashMap<String, (AgentRecoveryHoldV1, Option<String>)> = holds
        .into_iter()
        .map(|hold| {
            let account = hold
                .account
                .map(|raw| crate::agent_recovery::shown_name(&raw))
                .filter(|name| !name.is_empty());
            (hold.attempt_id, (hold.reason, account))
        })
        .collect();
    let mut out = HashMap::new();
    let waits = store.agent_recovery_waits().await.unwrap_or_default();
    for wait in waits.into_iter().filter(|w| !w.repairs_passing_fault) {
        let (base_reason, mut account) = base_by_attempt
            .remove(&wait.attempt_id)
            .map(|(r, a)| (Some(r), a))
            .unwrap_or((None, None));
        let reason = if let Ok(Some(attempt)) = store.agent_recovery(&wait.attempt_id).await {
            let resolved = crate::project_accounts::recovery_hold_for_attempt(
                state,
                &attempt,
                base_reason,
                now,
            )
            .await;
            if resolved.is_some() && account.is_none() {
                let name = crate::agent_recovery::display_account_name(
                    state,
                    attempt.provider_id(),
                    &attempt.source_login(),
                )
                .await;
                if !name.is_empty() {
                    account = Some(name);
                }
            }
            resolved
        } else {
            base_reason
        };
        let Some(reason) = reason else {
            continue;
        };
        let reason_word = match reason {
            AgentRecoveryHoldV1::Pinned => "pinned",
            AgentRecoveryHoldV1::Unlisted => "unlisted",
            AgentRecoveryHoldV1::OutsideGroup => "outside_group",
            AgentRecoveryHoldV1::OtherOrganization => "other_organization",
            AgentRecoveryHoldV1::ProjectAccounts => "project_accounts",
        };
        out.insert(
            wait.agent_id.as_str().to_owned(),
            (reason_word.to_owned(), account),
        );
    }
    out
}

/// The terminal agents `agent_recovery.waits` lists at a usage limit, each
/// with the episode its limit began (#4708).
fn limits_reached(limits: &LimitEpisodes, now_ms: i64) -> HashMap<String, LimitReached> {
    limits
        .reached(now_ms)
        .into_iter()
        .filter_map(|limit| {
            let reached = LimitReached {
                resets_at_ms: u64::try_from(limit.resets_at_ms).ok()?,
                terminal_epoch: limit.terminal_epoch,
                attention_id: limit.attention_id,
            };
            Some((limit.agent_id.as_str().to_owned(), reached))
        })
        .collect()
}

fn fault_wait(state: &ServiceState, wait: &AgentRecoveryWaitV1, now_ms: i64) -> FaultWait {
    let fault = state.native_limits.fault(&wait.agent_id);
    let unreached = fault.as_ref().is_some_and(|fault| fault.unreached);
    FaultWait {
        continues_at_ms: u64::try_from(wait.resume_at_ms)
            .ok()
            .filter(|_| !unreached && wait.resume_at_ms > now_ms),
        fault: SessionRecoveryFault {
            cause: fault
                .and_then(|fault| fault.cause)
                .map(|cause| cause.as_str().to_owned()),
            attempt_id: None,
        },
    }
}

async fn faults_over(
    state: &ServiceState,
    waits: &[AgentRecoveryWaitV1],
    now_ms: i64,
) -> Option<HashMap<String, FaultOver>> {
    let over = passing_fault::over(state, waits, now_ms).await.ok()?;
    let named = over.into_iter().map(|over| {
        let went_on = over.went_on();
        (
            over.agent_id.as_str().to_owned(),
            FaultOver {
                terminal_epoch: over.terminal_epoch,
                attention_id: over.attention_id,
                went_on,
            },
        )
    });
    Some(named.collect())
}

/// The terminal Sessions whose Agent rests. Empty when the store cannot be
/// read now.
pub(crate) async fn resting_sessions(store: &SqliteDomainStore) -> HashMap<SessionKey, Rest> {
    crate::agent_runtime_resting::listed_sessions(store)
        .await
        .unwrap_or_default()
}

/// The move `switch` lists, as a row's rule reads it.
pub(super) fn sign_out_move(switch: AgentSignedOutSwitchV1) -> SignOutMove {
    SignOutMove {
        terminal_epoch: switch.terminal_epoch,
        moving_attention_id: switch.moving_attention_id,
        stopped_attention_id: switch.stopped_attention_id,
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentIdV1,
        AgentInteractionProfileV1, AgentNativeTurnFailureV1, AgentRecordV1,
        AgentRuntimeSelectionV1, AgentRuntimeTransitionStore as _, AgentTurnFailureReasonV1,
        DomainStore as _, ProjectIdV1, ProjectRecordV1, ProviderCredentialProfileV1, ProviderIdV1,
        ProviderPermissionModeV1, ProviderRecoveryAccountV1, ProviderRecoveryGroupV1,
        ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _, RuntimeKindIdV1,
        SessionBindingRecordV1, WorkspaceIdV1, WorkspaceRecordV1,
    };

    /// With 50 waiting Agents on one provider, `recovery_within` returns every
    /// `continues_at_ms` and `held` reason, and a late reason read leaves every
    /// `continues_at_ms` in place while dropping only `held` (#4643).
    #[tokio::test]
    async fn fifty_waiting_agents_keep_continues_at_when_reasons_time_out() {
        let (_root, state) = crate::service_fixture::goal_runtime_fixture().await;
        let store = &state.store;
        let provider = ProviderIdV1::new("claude").unwrap();
        let project_id = ProjectIdV1::new("phone-fifty-project-1").unwrap();
        let workspace_id = WorkspaceIdV1::new("phone-fifty-workspace-1").unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project_id.clone(),
                root_path: "/workspace/phone-fifty-project".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id,
                root_path: "/workspace/phone-fifty-project".into(),
                base_commit_sha: None,
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .await
            .unwrap();
        let account_a = ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                reference_id: "account-a".into(),
                credential_generation: "gen-a".into(),
            },
            name: "Account A".into(),
        };
        store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: provider.clone(),
                    expected_revision: 0,
                    idempotency_key: "phone-fifty-waits".into(),
                    enabled: true,
                    accounts: vec![account_a.clone()],
                    continue_after_reset: true,
                    groups: vec![ProviderRecoveryGroupV1 {
                        name: "Client X".into(),
                        accounts: vec!["account-a".into(), "account-b".into()],
                    }],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                100,
            )
            .await
            .unwrap();
        for index in 0..50usize {
            let agent_id = AgentIdV1::new(format!("phone-wait-{index:02}")).unwrap();
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent_id.clone(),
                    workspace_id: workspace_id.clone(),
                    provider_id: provider.clone(),
                    display_name: format!("Waiter {index}"),
                    created_at_ms: 10 + index as i64,
                    updated_at_ms: 10 + index as i64,
                })
                .await
                .unwrap();
            store
                .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                    schema_version: 1,
                    agent_id: agent_id.clone(),
                    provider_id: provider.clone(),
                    interaction_profile: AgentInteractionProfileV1::NativeCli,
                    execution_profile: account_a.execution_profile(),
                    permission_mode: ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    revision: 1,
                    selected_by_operation_id: None,
                    updated_at_ms: 100,
                })
                .await
                .unwrap();
            let binding = SessionBindingRecordV1 {
                agent_id: agent_id.clone(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: format!("session-{index}"),
                provider_conversation_id: Some(format!("conv-{index}")),
                credential_reference_id: Some("account-a".into()),
                binding_generation: 1,
                bound_at_ms: 4,
            };
            store.upsert_session_binding(&binding).await.unwrap();
            store
                .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                    schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                    binding,
                    runtime_workspace_id: "phone-fifty-workspace-1".into(),
                    runner_principal: "runner-principal-1".into(),
                    runner_instance: "runner-instance-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host-instance-1".into(),
                    terminal_epoch: format!("epoch-{index}"),
                    updated_at_ms: 100,
                })
                .await
                .unwrap();
            let failure = AgentNativeTurnFailureV1 {
                terminal_epoch: format!("epoch-{index}"),
                attention_id: format!("limit-{index}"),
                reason: AgentTurnFailureReasonV1::UsageLimit,
                observed_at_ms: 200,
                turn_completed_count: None,
                limit_resets_at_ms: Some(1_000_000),
                source_credential_generation: None,
                go_on_window: None,
            };
            store
                .prepare_agent_recovery(&agent_id, 200, Some((&failure).into()))
                .await
                .unwrap()
                .unwrap();
        }

        let complete = recovery_within(&state, 500, Duration::from_secs(2)).await;
        assert_eq!(complete.continues_at_ms.len(), 50);
        assert_eq!(complete.held.len(), 50);
        assert!(complete.held.values().all(|(reason, account)| {
            reason == "outside_group" && account.as_deref() == Some("Account A")
        }));

        let started = std::time::Instant::now();
        let timed_out = recovery_with_identities(
            &state,
            500,
            Duration::from_millis(20),
            std::future::pending,
            |_| std::future::pending(),
        )
        .await;
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "late login identities and reasons must stop at their own time limit"
        );
        assert_eq!(
            timed_out.continues_at_ms, complete.continues_at_ms,
            "continues_at_ms must stay intact when login identity/reason reads time out"
        );
        assert_eq!(
            timed_out.sign_out_moves, complete.sign_out_moves,
            "sign_out_moves must stay intact when login identity/reason reads time out"
        );
        assert!(timed_out.held.is_empty());
    }

    /// With a grouped provider and a running agent that is neither signed out
    /// nor waiting for a reset, `recovery_within` reads no login files (#4643).
    #[tokio::test]
    async fn recovery_skips_login_identity_reads_when_no_agent_is_signed_out_or_waiting() {
        let (_root, state) = crate::service_fixture::goal_runtime_fixture().await;
        let store = &state.store;
        let provider = ProviderIdV1::new("claude").unwrap();
        let project_id = ProjectIdV1::new("phone-quiet-project-1").unwrap();
        let workspace_id = WorkspaceIdV1::new("phone-quiet-workspace-1").unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project_id.clone(),
                root_path: "/workspace/phone-quiet-project".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id,
                root_path: "/workspace/phone-quiet-project".into(),
                base_commit_sha: None,
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .await
            .unwrap();
        let account_a = ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                reference_id: "account-a".into(),
                credential_generation: "gen-a".into(),
            },
            name: "Account A".into(),
        };
        let account_b = ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                reference_id: "account-b".into(),
                credential_generation: "gen-b".into(),
            },
            name: "Account B".into(),
        };
        store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: provider.clone(),
                    expected_revision: 0,
                    idempotency_key: "phone-quiet-grouped".into(),
                    enabled: true,
                    accounts: vec![account_a.clone(), account_b],
                    continue_after_reset: true,
                    groups: vec![ProviderRecoveryGroupV1 {
                        name: "Client X".into(),
                        accounts: vec!["account-a".into(), "account-b".into()],
                    }],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                100,
            )
            .await
            .unwrap();
        let agent_id = AgentIdV1::new("phone-quiet-agent-1").unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: workspace_id.clone(),
                provider_id: provider.clone(),
                display_name: "Quiet Agent".into(),
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                provider_id: provider.clone(),
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: account_a.execution_profile(),
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 100,
            })
            .await
            .unwrap();
        let binding = SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "quiet-session-1".into(),
            provider_conversation_id: Some("quiet-conv-1".into()),
            credential_reference_id: Some("account-a".into()),
            binding_generation: 1,
            bound_at_ms: 4,
        };
        store.upsert_session_binding(&binding).await.unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                binding,
                runtime_workspace_id: "phone-quiet-workspace-1".into(),
                runner_principal: "runner-principal-1".into(),
                runner_instance: "runner-instance-1".into(),
                channel_epoch: "1".into(),
                host_instance_id: "host-instance-1".into(),
                terminal_epoch: "epoch-quiet".into(),
                updated_at_ms: 100,
            })
            .await
            .unwrap();

        let identity_reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&identity_reads);
        let result = recovery_with_identities(
            &state,
            500,
            Duration::from_secs(1),
            move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::future::ready(HashMap::new())
            },
            |_| std::future::ready(HashMap::new()),
        )
        .await;
        assert_eq!(
            identity_reads.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "login identities must not be read when no agent is signed out or waiting"
        );
        assert!(result.continues_at_ms.is_empty());
        assert!(result.held.is_empty());
    }
}
