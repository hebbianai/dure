mod chat_limits;
mod parent_account;
mod passing_fault;
mod provider_choice;
mod provider_lookup;
mod quota_group;
mod recovery_group_identity;

use super::*;
use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::agent_conversation_api::{AgentConversationApi, AgentConversationRuntimeRegistry};
use crate::limit_stop::{LimitRecovery, LimitStop, limit_stop};
use crate::structured_provider_runtime::{
    SourceDriver, StructuredProviderOpenRequestV1, StructuredProviderRuntime,
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
    StructuredProviderRuntimeFuture,
};
use dure_app::{
    AgentQueuedTurnStore, AgentRecoveryAttemptV1, AgentRecoveryRecordV1, AgentRecoveryStopV1,
    AgentRecoveryStore, AgentStartTurnIntentV1, AgentTimelineStore, ProviderRecoveryAccountV1,
    ProviderRecoveryPolicyPutV1, ProviderRecoveryStore, agent_runtime_transition_identity,
};
use std::path::Path;

#[derive(Default)]
pub(super) struct RecoveryCommands {
    inputs: StdMutex<Vec<AgentStartTurnIntentV1>>,
    observed: Notify,
}

impl AgentProviderCommands for RecoveryCommands {
    fn start_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.inputs.lock().unwrap().push(intent.clone());
            self.observed.notify_one();
            Ok(json!({"accepted": true}))
        })
    }
    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!() })
    }
    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!() })
    }
}

struct RecoveryRuntime {
    store: Arc<SqliteDomainStore>,
    registry: Arc<AgentConversationRuntimeRegistry>,
    commands: Arc<RecoveryCommands>,
    login_probe: StdMutex<Option<provider_lookup::Probe>>,
    stops: AtomicUsize,
    opens: AtomicUsize,
    attaches: AtomicUsize,
    /// Every target start fails with a retryable runtime error.
    fail: bool,
    /// Accounts whose target start is refused, with the refusal.
    refusals: StdMutex<Vec<(String, StructuredProviderRuntimeErrorV1)>>,
    /// Accounts whose switch keeps the source, with the stop's refusal.
    kept: StdMutex<Vec<(String, StructuredProviderRuntimeErrorV1)>>,
    /// Every pick of model and effort the live runtime took from its next
    /// turn, as a Codex Chat takes one (#2718).
    taken: StdMutex<Vec<crate::provider_turn_settings::ProviderTurnSettings>>,
}

impl RecoveryRuntime {
    /// Refuses every target start on `account` with `refusal`, which leaves
    /// no target running.
    fn refuse(&self, account: &str, refusal: StructuredProviderRuntimeErrorV1) {
        self.refusals
            .lock()
            .unwrap()
            .push((account.into(), refusal.without_target()));
    }
}

impl StructuredProviderRuntime for RecoveryRuntime {
    fn cloud_preflight(&self) -> StructuredProviderRuntimeFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn confirm_login<'a>(
        &'a self,
        _: &'a ProviderIdV1,
        login: &'a AgentExecutionProfileV1,
        within: std::time::Duration,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        if let Some(probe) = self.login_probe.lock().unwrap().clone() {
            return Box::pin(async move { probe.confirm(within).await });
        }
        Box::pin(async move { Ok(login.reference_id() != Some("unconfirmed")) })
    }

    fn login_catalog<'a>(
        &'a self,
        _: &'a ProviderIdV1,
        _: &'a AgentExecutionProfileV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<Vec<Value>>> {
        if matches!(
            *self.login_probe.lock().unwrap(),
            Some(provider_lookup::Probe::SignedOut)
        ) {
            return Box::pin(async { Err(crate::codex_structured_connection::signed_out()) });
        }
        Box::pin(async { Ok(None) })
    }

    fn open(
        &self,
        _: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }
    fn attach_existing<'a>(
        &'a self,
        _: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        self.attaches.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(binding.clone()) })
    }
    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            self.opens.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(CountingStructuredRuntime::unavailable().without_target());
            }
            if let AgentExecutionProfileV1::CredentialReference { reference_id, .. } =
                &request.execution_profile
            {
                let refusals = self.refusals.lock().unwrap();
                if let Some((_, refusal)) =
                    refusals.iter().find(|(account, _)| account == reference_id)
                {
                    return Err(refusal.clone());
                }
            }
            let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source } =
                &transition.intent.source_authority
            else {
                unreachable!()
            };
            let binding = self
                .store
                .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                    schema_version: 1,
                    interaction_session_id: source.interaction_session_id.clone(),
                    expected_binding_revision: source.binding_revision,
                    source: source.runtime.clone(),
                    source_execution_profile: source.execution_profile.clone(),
                    target: AgentProviderRuntimeFenceV1 {
                        runtime_generation: "recovery-target".into(),
                        provider_epoch: "recovery-target-epoch".into(),
                    },
                    target_execution_profile: request.execution_profile,
                    provider_conversation_ref: request.provider_conversation_ref,
                    replaced_at_ms: now_ms().unwrap(),
                    target_provider_id: None,
                })
                .await
                .unwrap();
            self.registry
                .register(binding.clone(), self.commands.clone())
                .unwrap();
            Ok(binding)
        })
    }
    fn stop_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let kept = self
            .kept
            .lock()
            .unwrap()
            .iter()
            .find_map(|(account, kept)| {
                (transition.intent.target_execution_profile.reference_id()
                    == Some(account.as_str()))
                .then(|| kept.clone())
            });
        if let Some(kept) = kept {
            return Box::pin(async move { Err(kept) });
        }
        if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
            &transition.intent.source_authority
        {
            self.registry
                .retire(&binding.interaction_session_id, &binding.runtime)
                .unwrap();
        }
        Box::pin(async { Ok(()) })
    }
    fn retire_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }
    fn stop_current<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async { Ok(crate::structured_provider_runtime::StructuredStop::fixture()) })
    }
    fn source_driver<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, SourceDriver> {
        Box::pin(async move {
            Ok(match self.registry.resolve(binding) {
                Ok(_) => SourceDriver::Running,
                Err(_) => SourceDriver::Ended,
            })
        })
    }
    fn takes_turn_settings<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async { Ok(true) })
    }
    fn take_turn_settings<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        settings: &'a crate::provider_turn_settings::ProviderTurnSettings,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        self.taken.lock().unwrap().push(settings.clone());
        Box::pin(async { Ok(true) })
    }
}

async fn recovery_fixture(
    fail: bool,
) -> (TempDir, Arc<ServiceState>, Arc<RecoveryRuntime>, AgentIdV1) {
    recovery_pool_fixture(&["recovery-test"], &[], move |_, _| fail).await
}

/// One structured Codex agent on the default login, stopped at a usage limit,
/// with `accounts` allowed for recovery in that order. `prepare_host` runs
/// after registration and before the failure, with the backend home, and
/// says whether every target start fails with a retryable runtime error.
async fn recovery_pool_fixture(
    accounts: &[&str],
    credential_unavailable: &[&str],
    prepare_host: impl FnOnce(&mut ServiceState, &Path) -> bool,
) -> (TempDir, Arc<ServiceState>, Arc<RecoveryRuntime>, AgentIdV1) {
    recovery_pool_fixture_with(accounts, credential_unavailable, prepare_host, None).await
}

/// With `reset_at_ms`, continuing after a reset is on, switching only when
/// `accounts` names a pool, and the failed turn carries the reset its
/// provider reported, as the Claude bridge records it.
async fn recovery_pool_fixture_with(
    accounts: &[&str],
    credential_unavailable: &[&str],
    prepare_host: impl FnOnce(&mut ServiceState, &Path) -> bool,
    reset_at_ms: Option<i64>,
) -> (TempDir, Arc<ServiceState>, Arc<RecoveryRuntime>, AgentIdV1) {
    recovery_pool_fixture_on(
        "codex",
        None,
        accounts,
        credential_unavailable,
        prepare_host,
        reset_at_ms,
    )
    .await
}

/// `recovery_pool_fixture_with` for an agent of `provider` running `model`.
async fn recovery_pool_fixture_on(
    provider: &str,
    model: Option<&str>,
    accounts: &[&str],
    credential_unavailable: &[&str],
    prepare_host: impl FnOnce(&mut ServiceState, &Path) -> bool,
    reset_at_ms: Option<i64>,
) -> (TempDir, Arc<ServiceState>, Arc<RecoveryRuntime>, AgentIdV1) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.agent_providers = Arc::new(provider_extension::test_structured_agent_provider_registry(
        provider,
    ));
    let agent_id = AgentIdV1::new("account-recovery-agent").unwrap();
    let provider_id = ProviderIdV1::new(provider).unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Account recovery".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_on_model(
        &state,
        agent_id.clone(),
        provider_id.clone(),
        Some("conversation-retained"),
        model,
    )
    .await;
    let accounts_root = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts");
    dure_private_files::create_private_folders(&accounts_root).unwrap();
    let mut pool = Vec::new();
    for reference in accounts {
        let directory_name = format!("{provider}-{reference}");
        let profile_directory = accounts_root.join(&directory_name);
        dure_private_files::create_private_directory(&profile_directory).unwrap();
        let profile = state
            .credential_profiles
            .register(
                provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                    schema_version: 1,
                    provider_id: provider.into(),
                    reference_id: (*reference).into(),
                    profile_directory_name: directory_name,
                },
            )
            .await
            .unwrap();
        pool.push(ProviderRecoveryAccountV1 {
            profile,
            name: format!("Shared account {reference}"),
        });
    }
    // Each login is an individual plan in its own organization, so recovery
    // may move between them; a test about the boundary rewrites them.
    let personal = if provider == "claude" {
        "claude_max"
    } else {
        "plus"
    };
    let home = accounts_root.parent().unwrap();
    if provider != "antigravity" {
        write_provider_login(home, provider, None, "personal-source", personal);
    }
    for reference in accounts {
        if provider == "antigravity" {
            let folder = accounts_root.join(format!("antigravity-{reference}"));
            let [_, login] = dure_app::provider_account_invocation_v1(provider)
                .unwrap()
                .login_directories(&folder);
            dure_private_files::create_private_folders(&login).unwrap();
            fs::create_dir(login.join("cache")).unwrap();
            fs::write(
                login.join("cache/onboarding.json"),
                json!({"onboardingComplete": *reference != "new"}).to_string(),
            )
            .unwrap();
            continue;
        }
        write_provider_login(
            home,
            provider,
            Some(&format!("{provider}-{reference}")),
            &format!("personal-{reference}"),
            personal,
        );
    }
    // A reset fixture fails ten minutes ago, after recovery was turned on.
    let failed_at_ms = now_ms().unwrap() - reset_at_ms.map_or(0, |_| 10 * 60 * 1000);
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                expected_revision: 0,
                idempotency_key: "enable-recovery".into(),
                enabled: reset_at_ms.is_none() || !pool.is_empty(),
                accounts: pool,
                continue_after_reset: reset_at_ms.is_some(),
                groups: if provider == "antigravity" {
                    vec![dure_app::ProviderRecoveryGroupV1 {
                        name: "Personal".into(),
                        accounts: std::iter::once("default")
                            .chain(accounts.iter().copied())
                            .map(String::from)
                            .collect(),
                    }]
                } else {
                    Vec::new()
                },
                go_on_with: None,
                terminals_go_on_with: None,
            },
            failed_at_ms - 1,
        )
        .await
        .unwrap();
    let fail = prepare_host(&mut state, accounts_root.parent().unwrap());
    let runtime = run_chat(&mut state, provider_id, &binding, fail);
    for account in credential_unavailable {
        runtime.refuse(
            account,
            StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                "recovery_test_credential_unavailable",
            ),
        );
    }
    fail_chat(&state, binding, reset_at_ms, failed_at_ms).await;
    (root, Arc::new(state), runtime, agent_id)
}

/// Runs the Chat `binding` on a runtime that records what it is sent.
fn run_chat(
    state: &mut ServiceState,
    provider_id: ProviderIdV1,
    binding: &AgentInteractionBindingV1,
    fail: bool,
) -> Arc<RecoveryRuntime> {
    let service = Arc::new(AgentConversationService::new(Arc::clone(&state.store)));
    let registry = Arc::new(AgentConversationRuntimeRegistry::default());
    let runtime = Arc::new(RecoveryRuntime {
        store: Arc::clone(&state.store),
        registry: Arc::clone(&registry),
        commands: Arc::new(RecoveryCommands::default()),
        login_probe: StdMutex::default(),
        stops: AtomicUsize::new(0),
        opens: AtomicUsize::new(0),
        attaches: AtomicUsize::new(0),
        fail,
        refusals: StdMutex::default(),
        kept: StdMutex::default(),
        taken: StdMutex::default(),
    });
    registry
        .register(binding.clone(), runtime.commands.clone())
        .unwrap();
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(provider_id, runtime.clone()).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    state.agent_conversation_runtimes = Arc::clone(&registry);
    state.agent_conversations = Arc::new(AgentConversationApi::new(service.clone(), registry));
    runtime
}

pub(super) async fn fail_chat(
    state: &ServiceState,
    binding: AgentInteractionBindingV1,
    reset_at_ms: Option<i64>,
    failed_at_ms: i64,
) {
    fail_chat_with_detail(state, binding, reset_at_ms, failed_at_ms, "usage_limit").await;
}

async fn fail_chat_with_detail(
    state: &ServiceState,
    binding: AgentInteractionBindingV1,
    reset_at_ms: Option<i64>,
    failed_at_ms: i64,
    detail: &str,
) {
    let service = AgentConversationService::new(Arc::clone(&state.store));
    let input = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("limited-turn").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("limited-input").unwrap(),
        input: "Create the requested marketing draft".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .store
        .record_agent_turn_intent(&input, None)
        .await
        .unwrap();
    let mut mutations = Vec::new();
    if let Some(resets_at_ms) = reset_at_ms {
        mutations.push(dure_app::AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("limited-reset").unwrap(),
                turn_id: None,
                client_message_id: Some(input.client_message_id.clone()),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "provider.claude".into(),
                    kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                    value: json!({ "resetsAtMs": resets_at_ms }),
                },
                created_at_ms: failed_at_ms,
            },
        });
    }
    mutations.push(dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new("limited-failure").unwrap(),
            turn_id: Some(input.turn_id),
            client_message_id: Some(input.client_message_id),
            provider_message_id: None,
            body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some(detail.into()),
            },
            created_at_ms: failed_at_ms,
        },
    });
    service
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id,
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime,
                sequence: 1,
            },
            source_fingerprint: "quota-fixture".into(),
            recorded_at_ms: now_ms().unwrap(),
            mutations,
        })
        .await
        .unwrap();
}

/// Waits for the recovery worker's first input to be accepted. The worker
/// stops the source, opens the target and sends, which takes well over 3 s on
/// one busy CPU (#3543), so this waits as long as other converging waits do.
async fn wait_for_accepted(
    state: &ServiceState,
    commands: &RecoveryCommands,
) -> Result<(), tokio::time::error::Elapsed> {
    tokio::time::timeout(HANG_DEADLINE, async {
        commands.observed.notified().await;
        let intent = commands.inputs.lock().unwrap()[0].clone();
        loop {
            if matches!(state.store.inspect_agent_input(&intent.interaction_session_id, &intent.client_message_id).await.unwrap(),
                Some(dure_app::AgentInputReceiptV1::Turn { receipt }) if receipt.state == dure_app::AgentTurnEffectStateV1::Accepted) {
                return;
            }
            tokio::task::yield_now().await;
        }
    }).await
}

async fn end_recovery_source(
    state: &ServiceState,
    runtime: &RecoveryRuntime,
    agent_id: &AgentIdV1,
) {
    let binding = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .unwrap()
        .unwrap();
    runtime
        .registry
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    state
        .agent_conversations
        .service()
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id,
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime,
                sequence: 2,
            },
            source_fingerprint: "source-exited".into(),
            recorded_at_ms: now_ms().unwrap(),
            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("source-exited").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                        detail: None,
                    },
                    created_at_ms: now_ms().unwrap(),
                },
            }],
        })
        .await
        .unwrap();
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn an_ended_chat_rebinds_after_a_limit_without_starting_or_resending() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    end_recovery_source(&state, &runtime, &agent_id).await;
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    assert_eq!(
        runtime.opens.load(Ordering::SeqCst),
        0,
        "an ended Run must stay down"
    );
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    let transition = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert!(transition.is_dormant());
    // It ended at its limit and never went to rest (#3928).
    assert!(!transition.is_resting());
    let body = json!({"schemaVersion": 1});
    let resting = crate::agent_runtime_resting::list(&state, &body).await;
    assert_eq!(resting.unwrap()["agents"], json!([]));
    let record = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        transition.intent.target_execution_profile,
        record.target().unwrap().execution_profile()
    );
    assert!(transition.intent.continues_turn_stopped_by.is_none());
    assert_eq!(record.stopped(), Some(&AgentRecoveryStopV1::Superseded));

    // A new backend reads the saved target but neither its startup recovery
    // nor account recovery may launch it. Re-driving the journal stays put.
    let mut reopened = reopen_goal_runtime_fixture(&state, state.store.database_path()).await;
    reopened.structured_runtimes = state.structured_runtimes.clone();
    assert!(
        reopened
            .store
            .agent_runtime_startup_recovery_candidates()
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .is_empty()
    );
    crate::agent_recovery::advance(&reopened, &agent_id)
        .await
        .unwrap();
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&reopened, transition.clone(), None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Deferred
    ));
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);

    // A later explicit start uses that account, without replaying the old
    // failure. The old recovery attempt remains settled after the wake.
    agent_runtime_transition_apply::deferred::wake(
        &reopened,
        "person-starts",
        agent_runtime_transition_apply::deferred::WakeBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            operation_id: transition.intent.operation_id,
            expected_journal_revision: transition.journal_revision,
            expected_provider_conversation_ref: None,
            message: None,
        },
    )
    .await
    .unwrap();
    crate::agent_recovery::advance(&reopened, &agent_id)
        .await
        .unwrap();
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    assert_eq!(
        reopened
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile,
        record.target().unwrap().execution_profile()
    );
    // Recovery chose the account, and the person's start is the cause.
    assert_eq!(last_start(&reopened, &agent_id).await.0, "request");
}

#[tokio::test]
async fn an_unavailable_chat_is_not_assumed_exited_or_started_by_account_recovery() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let binding = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    runtime
        .registry
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap_err(),
        "agent_recovery_host_unavailable"
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_ended_chat_with_recovery_off_keeps_its_account_and_stays_down() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    end_recovery_source(&state, &runtime, &agent_id).await;
    let pinned = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.pin.put",
        "account_recovery.boundary.v1",
        json!({"schemaVersion": 1, "agentId": agent_id, "pinned": true}),
    )
    .await;
    assert_eq!(pinned["result"]["pinned"], true);
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap_err(),
        "agent_recovery_accounts_exhausted"
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn closing_an_ended_chat_discards_its_deferred_recovery_account() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    end_recovery_source(&state, &runtime, &agent_id).await;
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    let transition = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .unwrap();
    crate::agent_runtime_close_apply::apply(
        &state,
        "close-deferred",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    // The close supersedes the deferred choice. The old journal remains
    // as history, but startup and a stale explicit wake cannot apply it.
    assert!(matches!(
        crate::agent_runtime_projection::read_locked(&state, &agent_id)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed { .. }
    ));
    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        agent_runtime_transition_apply::deferred::wake(
            &state,
            "old-start",
            agent_runtime_transition_apply::deferred::WakeBodyV1 {
                schema_version: 1,
                agent_id,
                operation_id: transition.intent.operation_id,
                expected_journal_revision: transition.journal_revision,
                expected_provider_conversation_ref: None,
                message: None,
            }
        )
        .await
        .is_err()
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn queued_work_still_starts_an_ended_chat_on_the_recovered_account() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    end_recovery_source(&state, &runtime, &agent_id).await;
    let source = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let message = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: source.interaction_session_id.clone(),
        runtime: source.runtime,
        turn_id: dure_app::AgentTurnIdV1::new("queued-turn").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("queued-message").unwrap(),
        input: "Continue with the new task".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .agent_conversations
        .queue_input(
            &message,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .unwrap();
    for _ in 0..3 {
        crate::agent_conversation::continuation::advance(&state, &agent_id, None)
            .await
            .unwrap();
    }
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    // The message let it start, and recovery started it, on another account.
    assert_eq!(last_start(&state, &agent_id).await.0, "account_recovery");
    let inputs = runtime.commands.inputs.lock().unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].input, message.input);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn account_recovery_worker_starts_without_any_mounted_client() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let worker = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    let observed = wait_for_accepted(&state, &runtime.commands).await;
    worker.abort();
    let _ = worker.await;
    assert!(
        observed.is_ok(),
        "{observed:?}; recovery: {:?}",
        state
            .store
            .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .map(|record| record.stopped)
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    {
        let inputs = runtime.commands.inputs.lock().unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].input, "Create the requested marketing draft");
        assert_eq!(inputs[0].runtime.runtime_generation, "recovery-target");
    }
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert_eq!(last_start(&state, &agent_id).await.0, "account_recovery");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn reopened_backend_resumes_after_committed_switch_without_launching_again() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let record = switched(&state, &agent_id).await;
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    state.store.close().await;
    let reopened = reopen_goal_runtime_fixture(&state, state.store.database_path()).await;
    let binding = reopened
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let commands = Arc::new(RecoveryCommands::default());
    reopened
        .agent_conversation_runtimes
        .register(binding, commands.clone())
        .unwrap();
    let reopened = Arc::new(reopened);
    let worker = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &reopened,
    )));
    let observed = wait_for_accepted(&reopened, &commands).await;
    worker.abort();
    let _ = worker.await;
    observed.unwrap();
    assert_eq!(commands.inputs.lock().unwrap().len(), 1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    let receipt = reopened
        .store
        .agent_recovery(&record.attempt_id)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    assert_eq!(receipt.continuation.unwrap().intent.input, record.input);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn schedule_prune_leaves_a_turn_held_by_recovery_and_a_chat_moved_to_another_account() {
    use dispatch_stop_tests::schedule_prune::{cleanup, register_chat};
    for by_recovery in [true, false] {
        let (root, state, _, agent) = recovery_fixture(false).await;
        register_chat(&root, &state, &agent).await;
        let reason = if by_recovery {
            state
                .store
                .prepare_agent_recovery(&agent, now_ms().unwrap(), None)
                .await
                .unwrap()
                .unwrap();
            assert!(
                crate::agent_recovery::holds_turn(&state, &agent)
                    .await
                    .unwrap()
            );
            "working"
        } else {
            switch_to_first_account(&state, &agent, "switch").await;
            "history"
        };
        assert_eq!(cleanup(&state).await["reason"], reason);
    }
}

/// The failed turn stays a conversation's last one when its agent moves to
/// another account, where the old account's limit does not hold (#2672). A
/// move recovery makes still ends in the turn sent again; after anyone
/// else's, the agent waits for work.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn an_agent_on_another_account_is_past_the_limit_that_stopped_it() {
    for by_recovery in [true, false] {
        let (_root, state, _, agent_id) = recovery_fixture(false).await;
        let limit = async || {
            limit_stop(&state, &agent_id, None, now_ms().unwrap())
                .await
                .unwrap()
                .unwrap()
        };
        let policy = state
            .store
            .provider_recovery_policy(&ProviderIdV1::new("codex").unwrap())
            .await
            .unwrap()
            .unwrap();
        let key = if by_recovery {
            let attempt = state
                .store
                .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
                .await
                .unwrap()
                .and_then(AgentRecoveryAttemptV1::into_conversation)
                .unwrap();
            assert_eq!(limit().await.recovery, LimitRecovery::Underway);
            attempt.attempt_id
        } else {
            assert_eq!(limit().await.recovery, LimitRecovery::Undecided);
            "a-person-switches".into()
        };
        agent_runtime_transition_apply::apply(
            &state,
            &key,
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                expected_source_revision: Some(1),
                expected_operation_id: None,
                expected_journal_revision: None,
                source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
                only_if_ended: false,
                share_conversations: false,
                target_execution_profile: Some(policy.accounts[0].execution_profile()),
                target_launch_selection: None,
                target_provider_id: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            limit().await,
            LimitStop {
                resets_at_ms: None,
                recovery: if by_recovery {
                    LimitRecovery::Underway
                } else {
                    LimitRecovery::OnAnotherAccount
                },
            }
        );
    }
}

/// A person who moves a Chat agent its limit stopped to another account has
/// it continue there, unasked (#2790): the commit queues one input of Dure's,
/// which starts the turn once the new runtime is idle. A move recovery makes
/// is continued by recovery's own resend alone.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_persons_switch_continues_the_chat_turn_its_limit_stopped() {
    for by_recovery in [false, true] {
        let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
        let key = if by_recovery {
            state
                .store
                .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
                .await
                .unwrap()
                .and_then(AgentRecoveryAttemptV1::into_conversation)
                .unwrap()
                .attempt_id
        } else {
            "a-person-switches".into()
        };
        let receipt = switch_to_first_account(&state, &agent_id, &key).await;
        assert_eq!(
            receipt["continuesTurnStoppedBy"], "usage_limit",
            "{by_recovery}"
        );
        let binding = state
            .store
            .agent_interaction_for_agent(&agent_id)
            .await
            .unwrap()
            .unwrap();
        let queued = state
            .store
            .read_queued_agent_turns(&binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs;
        if by_recovery {
            assert!(queued.is_empty(), "{queued:?}");
            continue;
        }
        assert_eq!(queued.len(), 1, "{queued:?}");
        // A person sees Dure's notice of the move, naming no account, never
        // their own message.
        let moved =
            dure_app::AgentNoticeV1::account_move(dure_app::AgentTurnFailureReasonV1::UsageLimit);
        assert_eq!(queued[0].notice.as_ref(), Some(&moved));
        // The continuation loop's step for the Agent starts it.
        crate::agent_conversation::continuation::advance(&state, &agent_id, None)
            .await
            .unwrap();
        let dure_app::AgentTimelineReadV1::Page { page } = state
            .store
            .read_agent_timeline(&dure_app::AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: dure_app::AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 128,
            })
            .await
            .unwrap()
        else {
            panic!("the conversation reads");
        };
        let taken: Vec<_> = page
            .rows
            .iter()
            .filter(|row| row.item.client_message_id == Some(queued[0].client_message_id.clone()))
            .filter(|row| row.item.body.is_turn_input())
            .map(|row| &row.item.body)
            .collect();
        assert!(
            matches!(
                taken.as_slice(),
                [dure_app::AgentTimelineItemBodyV1::Notice { notice, .. }] if *notice == moved
            ),
            "{taken:?}"
        );
        let inputs = runtime.commands.inputs.lock().unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].runtime.runtime_generation, "recovery-target");
        assert_eq!(
            inputs[0].input,
            format!(
                "Your previous turn stopped at a usage limit. Dure moved this conversation to \
                 another account, as requested; continue where you left off. {}{}",
                crate::agent_recovery::ACCOUNT_MOVE_ENDED,
                agent_runtime_transition_apply::left_work::NOT_KNOWN
            )
        );
    }
}

/// Moves the fixture's Chat agent to the first account recovery may use, as
/// a person's switch under `key`, and returns its receipt.
async fn switch_to_first_account(
    state: &Arc<ServiceState>,
    agent_id: &AgentIdV1,
    key: &str,
) -> serde_json::Value {
    let agent = state.store.agent(agent_id).await.unwrap().unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&agent.provider_id)
        .await
        .unwrap()
        .unwrap();
    let receipt = agent_runtime_transition_apply::apply(
        state,
        key,
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(policy.accounts[0].execution_profile()),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(last_start(state, agent_id).await.0, "request");
    serde_json::to_value(&receipt).unwrap()
}

/// The provider refuses the started turn `sent` at its account's limit, at
/// `refused_at_ms`, reporting the reset it gave.
async fn refuse_at_limit(
    state: &ServiceState,
    sent: &AgentStartTurnIntentV1,
    sequence: i64,
    refused_at_ms: i64,
    resets_at_ms: i64,
) {
    let row = |id: &str, body| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(format!("{id}-{sequence}")).unwrap(),
            turn_id: Some(sent.turn_id.clone()),
            client_message_id: Some(sent.client_message_id.clone()),
            provider_message_id: None,
            body,
            created_at_ms: refused_at_ms,
        },
    };
    state
        .agent_conversations
        .service()
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: sent.interaction_session_id.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: sent.runtime.clone(),
                sequence,
            },
            source_fingerprint: format!("refusal-{sequence}"),
            recorded_at_ms: now_ms().unwrap(),
            mutations: vec![
                row(
                    "reset",
                    dure_app::AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.claude".into(),
                        kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                        value: json!({ "resetsAtMs": resets_at_ms }),
                    },
                ),
                row(
                    "failure",
                    dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                        detail: Some("usage_limit".into()),
                    },
                ),
            ],
        })
        .await
        .unwrap();
}

/// The turn a person's switch continues can meet the new account's limit
/// too. Recovery then makes one attempt for it, which waits for that
/// account's own reset; nothing sends another continuation meanwhile. The
/// old account's stop, which the switch continued, gets no attempt of its
/// own: it would count against the new account. Once due, the attempt
/// resends once and never waits twice
/// (`a_reported_reset_resends_once_on_the_same_account_and_never_waits_twice`).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_continued_turn_the_new_account_refuses_waits_once_for_that_accounts_reset() {
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&["recovery-test"], &[], |_, _| false, Some(reset_at_ms)).await;
    let receipt = switch_to_first_account(&state, &agent_id, "a-person-switches").await;
    assert_eq!(receipt["continuesTurnStoppedBy"], "usage_limit");
    crate::agent_conversation::continuation::advance(&state, &agent_id, None)
        .await
        .unwrap();
    let notice = runtime.commands.inputs.lock().unwrap()[0].clone();
    assert_eq!(notice.runtime.runtime_generation, "recovery-target");
    assert!(
        state
            .store
            .agent_recovery_attempts(&agent_id)
            .await
            .unwrap()
            .is_empty()
    );
    let new_reset_at_ms = reset_at_ms + 2 * 60 * 60 * 1000;
    refuse_at_limit(&state, &notice, 1, now_ms().unwrap(), new_reset_at_ms).await;

    for _ in 0..3 {
        let wakes_at_ms = crate::agent_conversation::continuation::advance(&state, &agent_id, None)
            .await
            .unwrap();
        assert!(wakes_at_ms.is_some());
    }
    let attempts = state
        .store
        .agent_recovery_attempts(&agent_id)
        .await
        .unwrap();
    let [waits] = attempts.as_slice() else {
        panic!("{attempts:?}");
    };
    let waits = waits.clone().into_conversation().unwrap();
    assert_eq!(waits.failure.item_id.as_str(), "failure-1");
    assert_eq!(waits.stopped, None);
    assert_eq!(waits.target, None, "the new account waits for its reset");
    assert_eq!(waits.input, notice.input);
    let resume_at_ms = waits.resume_at_ms.unwrap();
    assert!(
        (new_reset_at_ms + 60_000..=new_reset_at_ms + 180_000).contains(&resume_at_ms),
        "{resume_at_ms} vs {new_reset_at_ms}"
    );
    assert_eq!(runtime.commands.inputs.lock().unwrap().len(), 1);
}

/// A message the person sends to the stopped Chat before its switch lands
/// is what runs on the new account. It continues the agent, so Dure's notice
/// would only start a second turn after it, and is not sent.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_message_the_person_sent_before_the_switch_runs_instead_of_its_notice() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let source = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let message = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: source.interaction_session_id.clone(),
        runtime: source.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("persons-turn").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("persons-message").unwrap(),
        input: "Use the shorter headline".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .agent_conversations
        .queue_input(
            &message,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .unwrap();
    let receipt = switch_to_first_account(&state, &agent_id, "a-person-switches").await;
    assert_eq!(receipt["continuesTurnStoppedBy"], "usage_limit");

    for _ in 0..3 {
        crate::agent_conversation::continuation::advance(&state, &agent_id, None)
            .await
            .unwrap();
    }
    let inputs = runtime.commands.inputs.lock().unwrap().clone();
    let [sent] = inputs.as_slice() else {
        panic!("{inputs:?}");
    };
    assert_eq!(sent.input, message.input);
    assert_eq!(sent.runtime.runtime_generation, "recovery-target");
    assert!(
        !state
            .store
            .has_queued_agent_turns(&source.interaction_session_id)
            .await
            .unwrap()
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn duplicate_recovery_requests_share_the_runtime_and_turn_effects() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let (left, right) = tokio::join!(
        crate::agent_recovery::advance(&state, &agent_id),
        crate::agent_recovery::advance(&state, &agent_id)
    );
    assert!(
        left.is_ok(),
        "{left:?}; recovery: {:?}",
        state
            .store
            .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .map(|record| record.stopped)
    );
    right.unwrap();
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.commands.inputs.lock().unwrap().len(), 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn failed_account_recovery_does_not_launch_or_resend_again() {
    let (_root, state, runtime, agent_id) = recovery_fixture(true).await;
    assert!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .is_err()
    );
    let first = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    assert!(first.stopped.is_some());
    assert!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .is_err()
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    assert_eq!(
        state
            .store
            .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation),
        Some(first)
    );
}

#[tokio::test]
async fn pending_recovery_does_not_reopen_a_conversation_closed_by_a_person() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let record = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    let operation_id = OperationIdV1::new("human-close").unwrap();
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "human-close".into(),
            source: state
                .store
                .agent_runtime_selection(&agent_id)
                .await
                .unwrap()
                .unwrap(),
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: record.source.clone(),
            },
            stopped_transition: None,
            requested_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    runtime
        .registry
        .retire(
            &record.source.interaction_session_id,
            &record.source.runtime,
        )
        .unwrap();
    assert!(
        !crate::agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn pending_recovery_survives_startup_reattachment_of_the_same_source_conversation() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let record = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    let attached = state
        .store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: record.source.interaction_session_id.clone(),
            expected_binding_revision: record.source.binding_revision,
            source: record.source.runtime.clone(),
            source_execution_profile: record.source.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "startup-source".into(),
                provider_epoch: "startup-epoch".into(),
            },
            target_execution_profile: record.source.execution_profile.clone(),
            provider_conversation_ref: record.source.provider_conversation_ref.clone(),
            replaced_at_ms: now_ms().unwrap(),
            target_provider_id: None,
        })
        .await
        .unwrap();
    runtime
        .registry
        .retire(
            &record.source.interaction_session_id,
            &record.source.runtime,
        )
        .unwrap();
    runtime
        .registry
        .register(attached, runtime.commands.clone())
        .unwrap();
    assert!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.commands.inputs.lock().unwrap().len(), 1);
    assert_eq!(
        state
            .store
            .agent_recovery(&record.attempt_id)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .unwrap()
            .attempt_id,
        record.attempt_id
    );
}

#[tokio::test]
async fn recovery_configuration_is_shared_and_replays_without_overwriting_newer_direction() {
    let (_root, state, runtime, _) = recovery_fixture(false).await;
    let get = json!({ "schemaVersion": 1, "providerId": "codex" });
    let read = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.get",
        "account_recovery.v1",
        get.clone(),
    )
    .await;
    let policy = &read["result"]["policy"];
    assert_eq!(policy["revision"], 1);
    assert_eq!(read["result"]["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(
        read["result"]["profiles"][0],
        policy["accounts"][0]["profile"]
    );
    assert!(!read.to_string().contains("profileDirectoryName"));
    let disable = json!({ "schemaVersion": 1, "providerId": "codex", "expectedRevision": 1,
        "idempotencyKey": "disable-recovery", "enabled": false, "accounts": policy["accounts"] });
    let written = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.put",
        "account_recovery.v1",
        disable.clone(),
    )
    .await;
    assert_eq!(written["result"]["policy"]["revision"], 2);
    let newer = json!({ "expectedRevision": 2, "idempotencyKey": "remove-accounts", "accounts": [],
        "schemaVersion": 1, "providerId": "codex", "enabled": false });
    let changed = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.put",
        "account_recovery.v1",
        newer,
    )
    .await;
    assert_eq!(changed["result"]["policy"]["revision"], 3);
    let replay = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.put",
        "account_recovery.v1",
        disable.clone(),
    )
    .await;
    assert_eq!(replay["result"], written["result"]);
    let mut stale = disable;
    stale["idempotencyKey"] = json!("another-client");
    let conflict = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.put",
        "account_recovery.v1",
        stale,
    )
    .await;
    assert_eq!(conflict["error"]["code"], "provider_recovery_conflict");
    let latest = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.get",
        "account_recovery.v1",
        get,
    )
    .await;
    assert_eq!(latest["result"]["policy"], changed["result"]["policy"]);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}

/// The accounts of other providers an agent goes on with are answered beside
/// the policy, in both answers: a released app refuses a policy with a key it
/// doesn't know (#2857).
#[tokio::test]
async fn the_policy_keeps_the_shape_released_apps_read() {
    let (_root, state, _, _) = recovery_fixture(false).await;
    let elsewhere = json!([{ "name": "Work", "profile": { "schemaVersion": 1,
        "providerId": "claude", "referenceId": "work", "credentialGeneration": "generation-1" } }]);
    let put = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.put",
        "account_recovery.v1",
        json!({ "schemaVersion": 1, "providerId": "codex", "expectedRevision": 1,
            "idempotencyKey": "terminals-too", "enabled": false, "accounts": [],
            "goOnWith": elsewhere, "terminalsGoOnWith": elsewhere }),
    )
    .await;
    let get = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.get",
        "account_recovery.v1",
        json!({ "schemaVersion": 1, "providerId": "codex" }),
    )
    .await;
    for answer in [&put["result"], &get["result"]] {
        assert_eq!(answer["goOnWith"], elsewhere, "{answer}");
        assert_eq!(answer["terminalsGoOnWith"], elsewhere);
        assert_eq!(answer["policy"]["revision"], 2);
        for key in ["goOnWith", "terminalsGoOnWith", "terminalsGoOnSinceMs"] {
            assert!(answer["policy"].get(key).is_none(), "{key}");
        }
    }
}

/// An app publishes its whole selection, and `provider_recovery.get` serves
/// each app's selected account to a client that starts a Run without it.
#[tokio::test]
async fn recovery_get_serves_the_account_each_app_last_selected() {
    let (_root, state, _, _) = recovery_fixture(false).await;
    let select = async |body: Value| {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_credential_profile.select",
            "provider_credential_profile.register",
            body,
        )
        .await
    };
    let selected = async || {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_recovery.get",
            "account_recovery.v1",
            json!({ "schemaVersion": 1, "providerId": "codex" }),
        )
        .await["result"]["selectedAccounts"]
            .clone()
    };
    assert_eq!(selected().await, json!([]));

    let published = select(json!({ "schemaVersion": 1, "appChannel": "stable",
        "accounts": { "codex": "acc-work", "claude": "acc-personal" } }))
    .await;
    assert_eq!(published["result"], json!({ "schemaVersion": 1 }));
    let stable = json!([{ "appChannel": "stable", "referenceId": "acc-work" }]);
    assert_eq!(selected().await, stable);

    for invalid in [
        json!({ "schemaVersion": 1, "appChannel": "stable" }),
        json!({ "schemaVersion": 1, "appChannel": "../stable", "accounts": {} }),
        json!({ "schemaVersion": 1, "appChannel": "stable", "accounts": { "codex": "" } }),
    ] {
        assert_eq!(
            select(invalid).await["error"]["code"],
            "provider_credential_profile_request_invalid"
        );
    }
    assert_eq!(selected().await, stable);

    select(json!({ "schemaVersion": 1, "appChannel": "stable", "accounts": {} })).await;
    assert_eq!(selected().await, json!([]));
}

/// A person names a registered login once for every client (#2659):
/// `provider_credential_profile.rename` keeps the name with the login, and
/// `provider_recovery.get` serves it by credential generation. Two logins of
/// one provider never share a name.
#[tokio::test]
async fn a_login_keeps_the_name_a_person_gave_it_for_every_client() {
    let (_root, state, _, _) = recovery_pool_fixture(&["work", "home"], &[], |_, _| false).await;
    let rename = async |reference_id: &str, name: &str| {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_credential_profile.rename",
            "provider_credential_profile.rename.v1",
            json!({ "schemaVersion": 1, "providerId": "codex", "referenceId": reference_id,
                "name": name }),
        )
        .await
    };
    let get = async || {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_recovery.get",
            "account_recovery.v1",
            json!({ "schemaVersion": 1, "providerId": "codex" }),
        )
        .await["result"]
            .clone()
    };
    assert_eq!(get().await["names"], json!([]));

    let renamed = rename("work", "  Office ").await;
    let generation = get().await["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["referenceId"] == "work")
        .unwrap()["credentialGeneration"]
        .clone();
    let office = json!({ "credentialGeneration": generation, "name": "Office" });
    assert_eq!(
        renamed["result"],
        json!({ "schemaVersion": 1, "name": office })
    );
    assert_eq!(get().await["names"], json!([office]));

    for (reference_id, name, code) in [
        ("home", "OFFICE", "provider_credential_profile_name_taken"),
        (
            "unregistered",
            "Other",
            "provider_credential_profile_unregistered",
        ),
        ("home", "   ", "provider_credential_profile_name_invalid"),
        // A name `--account` already takes for something else.
        ("home", "Default", "provider_credential_profile_name_taken"),
        ("home", "work", "provider_credential_profile_name_taken"),
    ] {
        let refused = rename(reference_id, name).await;
        assert_eq!(refused["error"]["code"], code, "{refused}");
    }
    assert_eq!(get().await["names"], json!([office]));

    // The app no longer lists the account: its name selects nothing and is
    // free for another login, which keeps it.
    let clear = async |reference_id: &str| {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_credential_profile.clear_name",
            "provider_credential_profile.clear_name.v1",
            json!({ "schemaVersion": 1, "providerId": "codex", "referenceId": reference_id }),
        )
        .await
    };
    assert_eq!(clear("work").await["result"], json!({ "schemaVersion": 1 }));
    assert_eq!(get().await["names"], json!([]));
    assert_eq!(
        rename("home", "office").await["result"]["name"]["name"],
        "office"
    );
    let refused = clear("unregistered").await;
    assert_eq!(
        refused["error"]["code"], "provider_credential_profile_unregistered",
        "{refused}"
    );
    for body in [
        json!({ "schemaVersion": 2, "providerId": "codex", "referenceId": "home" }),
        json!({ "schemaVersion": 1, "providerId": "codex", "referenceId": "home", "name": "x" }),
    ] {
        let refused = request_over_test_connection(
            Arc::clone(&state),
            "provider_credential_profile.clear_name",
            "provider_credential_profile.clear_name.v1",
            body,
        )
        .await;
        assert_eq!(
            refused["error"]["code"], "provider_credential_profile_request_invalid",
            "{refused}"
        );
    }
    assert_eq!(get().await["names"][0]["name"], "office");
}

/// `provider_credential_profile.forget` forgets one account ID and keeps its
/// folder (#3202). Forgetting it again, or a name that is no ID, forgets
/// nothing and says so, never as an error.
#[tokio::test]
async fn forgetting_an_account_over_the_wire_is_idempotent_and_keeps_its_folder() {
    let (root, state, _, _) = recovery_pool_fixture(&["work", "home"], &[], |_, _| false).await;
    let forget = async |body: Value| {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_credential_profile.forget",
            "provider_credential_profile.forget.v1",
            body,
        )
        .await
    };
    let forgotten = async |reference_id: &str| {
        forget(json!({ "schemaVersion": 1, "providerId": "codex", "referenceId": reference_id }))
            .await
    };
    let registered = async || {
        request_over_test_connection(
            Arc::clone(&state),
            "provider_recovery.get",
            "account_recovery.v1",
            json!({ "schemaVersion": 1, "providerId": "codex" }),
        )
        .await["result"]["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|profile| profile["referenceId"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let answer = |reference_id: &str, registered: bool| {
        json!({ "schemaVersion": 1, "forgotten": {
            "providerId": "codex", "referenceId": reference_id, "registered": registered } })
    };

    assert_eq!(forgotten("work").await["result"], answer("work", true));
    assert_eq!(registered().await, ["home"]);
    assert_eq!(forgotten("work").await["result"], answer("work", false));
    // A folder name selects a login, but it is no account ID.
    assert_eq!(
        forgotten("codex-home").await["result"],
        answer("codex-home", false)
    );
    assert_eq!(registered().await, ["home"]);
    for body in [
        json!({ "schemaVersion": 2, "providerId": "codex", "referenceId": "home" }),
        json!({ "schemaVersion": 1, "providerId": "codex", "accountId": "home" }),
        json!({ "schemaVersion": 1, "providerId": "codex", "referenceId": "home", "x": 1 }),
    ] {
        let refused = forget(body).await;
        assert_eq!(
            refused["error"]["code"], "provider_credential_profile_request_invalid",
            "{refused}"
        );
    }
    assert_eq!(registered().await, ["home"]);
    let folder = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts/codex-work");
    assert!(folder.is_dir(), "{}", root.path().display());
}

/// Recovery never moves an Agent onto an account the person forgot, though
/// the recovery policy still lists it (#3202).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_never_moves_an_agent_onto_a_forgotten_account() {
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture(&["forgotten", "working"], &[], |_, _| false).await;
    let forgotten = state
        .credential_profiles
        .forget(
            provider_credential_profile::ForgetProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "forgotten".into(),
            },
        )
        .await
        .unwrap();
    assert!(forgotten.registered);

    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        advanced,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
        "{record:?}"
    );
    assert_eq!(reference_ids(&record.unusable_targets), ["forgotten"]);
    assert_eq!(
        record.target.as_ref().unwrap().profile.reference_id,
        "working"
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(selected_reference(&state, &agent_id).await, "working");
}

#[tokio::test]
async fn first_setup_in_accounts_is_observed_on_the_server_by_login() {
    for provider in ["antigravity", "codex"] {
        let (_root, state, _, _) = recovery_pool_fixture_on(
            provider,
            None,
            &["new", "done", "unknown"],
            &[],
            |_, home| {
                if provider == "antigravity" {
                    let account = home.join("accounts/antigravity-unknown");
                    let cache = account.join(".gemini/antigravity-cli/cache");
                    fs::write(cache.join("onboarding.json"), "{").unwrap();
                }
                false
            },
            None,
        )
        .await;
        let observe = || {
            request_over_test_connection(
                Arc::clone(&state),
                "provider_recovery.get",
                "account_recovery.login_observation.v1",
                json!({"schemaVersion":1, "providerId":provider, "observeLogins":true}),
            )
        };
        let response = observe().await;
        let result = &response["result"];
        let agy = provider == "antigravity";
        let logins = result["logins"].as_array().unwrap();
        assert_eq!(logins.len(), 3);
        for profile in result["profiles"].as_array().unwrap() {
            let login = logins
                .iter()
                .find(|login| login["credentialGeneration"] == profile["credentialGeneration"])
                .unwrap();
            let expected = match profile["referenceId"].as_str().unwrap() {
                "new" if agy => Some(json!(true)),
                "done" if agy => Some(json!(false)),
                _ => None,
            };
            assert_eq!(login.get("firstSetupOpen"), expected.as_ref(), "{profile}");
        }
        assert_eq!(
            result.get("defaultFirstSetupOpen"),
            agy.then_some(json!(true)).as_ref()
        );
        if agy {
            let cache = state.home.join(".gemini/antigravity-cli/cache");
            fs::create_dir_all(&cache).unwrap();
            fs::write(
                cache.join("onboarding.json"),
                r#"{"onboardingComplete":true}"#,
            )
            .unwrap();
            assert_eq!(observe().await["result"]["defaultFirstSetupOpen"], false);
        }
    }
}

/// `provider_recovery.get` serves what this host observes about each
/// registered login, by the rules recovery acts on, only to a caller that
/// asks behind its capability, and never names the profile directory.
#[tokio::test]
async fn recovery_get_serves_each_login_observation_when_asked() {
    let (_root, state, _, _) = recovery_pool_fixture(&["signed-out", "spare"], &[], |_, home| {
        let now_s = now_ms().unwrap() / 1000;
        fs::remove_file(home.join("accounts/codex-signed-out/auth.json")).unwrap();
        fs::write(
            home.join("codex-usage-snapshots.json"),
            serde_json::to_vec(&json!({"schemaVersion": 1, "snapshots": [
                {"credentialId": "signed-out", "capturedAt": null, "attemptedAt": now_s - 10,
                    "error": "codex_usage_not_signed_in", "rateLimits": []},
                {"credentialId": "spare", "capturedAt": now_s - 60, "attemptedAt": now_s - 60,
                    "error": null, "rateLimits": [{"limitId": "codex", "usedPercent": 12.0,
                    "resetsAt": now_s + 600, "usedPercentWeekly": 30.0,
                    "weeklyResetsAt": now_s + 6000}]},
            ]}))
            .unwrap(),
        )
        .unwrap();
        false
    })
    .await;
    let get = json!({ "schemaVersion": 1, "providerId": "codex" });
    let listed = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.get",
        "account_recovery.v1",
        get.clone(),
    )
    .await;
    assert!(listed["result"].get("logins").is_none(), "{listed}");
    let mut asked = get;
    // A caller about to launch on one account has only its login observed.
    for (account, logins) in [("spare", 1), ("unregistered", 0)] {
        let mut one = asked.clone();
        one["observeLogin"] = json!(account);
        let observed = request_over_test_connection(
            Arc::clone(&state),
            "provider_recovery.get",
            "account_recovery.v1",
            one.clone(),
        )
        .await;
        let result = &observed["result"];
        assert_eq!(result["logins"].as_array().unwrap().len(), logins);
        assert_eq!(result["profiles"].as_array().unwrap().len(), 2);
        for login in result["logins"].as_array().unwrap() {
            assert_eq!(login["usage"]["fiveHour"]["usedPercent"], 12.0);
        }
        one["observeLogins"] = json!(true);
        let both = request_over_test_connection(
            Arc::clone(&state),
            "provider_recovery.get",
            "account_recovery.v1",
            one,
        )
        .await;
        assert_eq!(both["error"]["code"], "provider_recovery_request_invalid");
    }
    asked["observeLogins"] = json!(true);
    let observed = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.get",
        "account_recovery.login_observation.v1",
        asked,
    )
    .await;
    let result = &observed["result"];
    let generation = |reference: &str| {
        result["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["referenceId"] == reference)
            .unwrap()["credentialGeneration"]
            .clone()
    };
    let login = |reference: &str| {
        result["logins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|login| login["credentialGeneration"] == generation(reference))
            .unwrap()
            .clone()
    };
    assert_eq!(result["logins"].as_array().unwrap().len(), 2);
    let signed_out = login("signed-out");
    assert_eq!(signed_out["signedIn"], false);
    assert_eq!(
        signed_out["usage"]["lastCheck"]["error"],
        "codex_usage_not_signed_in"
    );
    let spare = login("spare");
    assert!(spare["signedIn"].is_null());
    assert_eq!(spare["usage"]["fiveHour"]["usedPercent"], 12.0);
    assert_eq!(spare["usage"]["weekly"]["usedPercent"], 30.0);
    assert_eq!(
        spare["usage"]["weekly"]["capturedAtMs"],
        spare["usage"]["capturedAtMs"]
    );
    assert!(!observed.to_string().contains("codex-spare"));
}

/// An Agent's report that a login is signed out stands only until the login
/// is signed in again, which an observation shows before recovery next reads
/// the login's usage: a credential written, or a usage reading, since. The
/// provider confirms the login throughout, so a list may show what it learned
/// a moment ago, but that never hides a new sign-in.
#[tokio::test]
async fn recovery_get_drops_a_signed_out_report_the_login_has_outlived() {
    let (_root, state, _, _) = recovery_pool_fixture(&["work"], &[], |state, home| {
        logins_signed_in(state, home);
        false
    })
    .await;
    let home = state.descriptor.database_path.parent().unwrap();
    let reported_at_s = now_ms().unwrap() / 1000 - 100;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_recovery_usage \
         (provider_id, reference_id, credential_generation, signed_out_at_ms) \
         SELECT provider_id, reference_id, credential_generation, ?1 \
         FROM provider_credential_profiles WHERE reference_id = 'work'",
    )
    .bind(reported_at_s * 1000)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let reported = async |observation: Value| {
        let mut body = json!({ "schemaVersion": 1, "providerId": "codex" });
        body.as_object_mut()
            .unwrap()
            .extend(observation.as_object().unwrap().clone());
        let read = request_over_test_connection(
            Arc::clone(&state),
            "provider_recovery.get",
            "account_recovery.v1",
            body,
        )
        .await;
        read["result"]["signedOut"].as_array().unwrap().len()
    };
    let write_credential = |written: i64| {
        fs::File::options()
            .write(true)
            .open(home.join("accounts/codex-work/auth.json"))
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH
                    + std::time::Duration::from_secs((reported_at_s + written) as u64),
            )
            .unwrap();
    };
    // Seconds after the report that the credential was written and the
    // login's usage was read.
    for (written, read, standing) in [
        (-10, None, 1),
        (-10, Some(-10), 1),
        (10, None, 0),
        (-10, Some(10), 0),
    ] {
        write_credential(written);
        let snapshots: Vec<Value> = read
            .map(|read: i64| {
                json!({"credentialId": "work", "capturedAt": reported_at_s + read,
                    "attemptedAt": reported_at_s + read, "error": null, "rateLimits": []})
            })
            .into_iter()
            .collect();
        fs::write(
            home.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": snapshots}).to_string(),
        )
        .unwrap();
        for observation in [
            json!({"observeLogins": true}),
            json!({"observeLogin": "work"}),
        ] {
            assert_eq!(
                reported(observation.clone()).await,
                standing,
                "{written} {read:?} {observation}"
            );
        }
        // Without an observation the store's own record is all there is.
        assert_eq!(reported(json!({})).await, 1);
    }
    // What a list learned a moment ago is nothing to launch on.
    fs::remove_file(home.join("codex-usage-snapshots.json")).unwrap();
    write_credential(10);
    assert_eq!(reported(json!({"observeLogins": true})).await, 0);
    write_credential(-10);
    assert_eq!(reported(json!({"observeLogins": true})).await, 0);
    assert_eq!(reported(json!({"observeLogin": "work"})).await, 1);
}

/// The account IDs `provider_recovery.get` names as logins an Agent ran on.
async fn agent_ran(state: &Arc<ServiceState>) -> Vec<String> {
    let read = request_over_test_connection(
        Arc::clone(state),
        "provider_recovery.get",
        "account_recovery.v1",
        json!({ "schemaVersion": 1, "providerId": "codex" }),
    )
    .await;
    read["result"]["agentRan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|profile| profile["referenceId"].as_str().unwrap().to_owned())
        .collect()
}

/// `provider_recovery.get` names the logins Dure ran an Agent on, so a
/// client can say which one no Agent ran on yet, and recovery prefers a
/// login an Agent ran on over one with equal headroom that none did: the
/// latter may open on its provider's one-time notices, which wait for a
/// person.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_serves_and_prefers_the_logins_an_agent_ran_on() {
    let (_root, state, _, agent_id) =
        recovery_pool_fixture(&["never-ran", "ran"], &[], |_, _| false).await;
    let provider_id = ProviderIdV1::new("codex").unwrap();
    // The limited Agent runs on the provider's default login.
    assert!(agent_ran(&state).await.is_empty());

    let ran = dure_app::ProviderCredentialProfileStore::provider_credential_profiles(
        state.store.as_ref(),
        &provider_id,
    )
    .await
    .unwrap()
    .into_iter()
    .find(|profile| profile.reference_id == "ran")
    .unwrap();
    let teammate = AgentIdV1::new("account-recovery-teammate").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: teammate.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Teammate".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    dure_app::AgentRuntimeTransitionStore::initialize_agent_runtime_selection(
        state.store.as_ref(),
        &dure_app::AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: teammate,
            provider_id,
            interaction_profile: dure_app::AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: ran.reference_id,
                credential_generation: Some(ran.credential_generation),
            },
            permission_mode: dure_app::ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 3,
        },
    )
    .await
    .unwrap();
    assert_eq!(agent_ran(&state).await, ["ran"]);

    // Neither login has a usage reading; policy order alone would pick
    // "never-ran".
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned)
    );
    assert_eq!(selected_reference(&state, &agent_id).await, "ran");
    assert_eq!(agent_ran(&state).await, ["ran"]);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn independent_clients_observe_the_same_retained_recovery_and_canonical_send_receipt() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let body = json!({ "schemaVersion": 1, "agentId": agent_id });
    let empty = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.read",
        "account_recovery.v1",
        body.clone(),
    )
    .await;
    assert!(empty["result"]["recovery"].is_null());
    assert_eq!(empty["result"]["moves"], json!([]));
    let record = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    let pending = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.read",
        "account_recovery.v1",
        body.clone(),
    )
    .await;
    assert_eq!(
        pending["result"]["recovery"]["attemptId"],
        record.attempt_id
    );
    assert!(pending["result"]["recovery"]["turnState"].is_null());
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    for _ in 0..2 {
        let settled = request_over_test_connection(
            Arc::clone(&state),
            "agent_recovery.read",
            "account_recovery.v1",
            body.clone(),
        )
        .await;
        assert_eq!(
            settled["result"]["recovery"]["attemptId"],
            record.attempt_id
        );
        assert_eq!(settled["result"]["recovery"]["turnState"], "accepted");
        // Every client lists the same move, on the failed item it answered.
        let moves = settled["result"]["moves"].as_array().unwrap();
        assert_eq!(moves.len(), 1, "{settled}");
        assert_eq!(moves[0]["attemptId"], record.attempt_id);
        assert_eq!(moves[0]["failureItemId"], record.failure.item_id.as_str());
    }
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.commands.inputs.lock().unwrap().len(), 1);
}

/// A native terminal Agent has no conversation binding. The continuation
/// loop still runs account recovery for it and is not an error.
#[tokio::test]
async fn continuation_advances_an_agent_without_a_conversation() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("native-terminal-agent").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            display_name: "Native terminal".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    assert_eq!(
        crate::agent_conversation::continuation::advance(&state, &agent_id, None).await,
        Ok(None)
    );
}

/// Answers the provider's login check from a fixed set of signed-out profile
/// directories and delegates everything else to the native preparer.
struct SignedOutProfiles {
    signed_out: Vec<String>,
    delegate: provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer,
}

impl provider_credential_profile::ProviderCredentialProfileLaunchPreparer for SignedOutProfiles {
    fn workspace_trusted(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        workspace: &Path,
    ) -> Result<bool, &'static str> {
        self.delegate
            .workspace_trusted(provider_id, directory, workspace)
    }

    fn check_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<(), provider_credential_profile::ProviderCredentialLaunchFailureV1> {
        self.delegate.check_links(provider_id, directory)
    }

    fn blocked_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Option<dure_provider_profile::BlockedProfileLinks> {
        self.delegate.blocked_links(provider_id, directory)
    }

    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        provider_credential_profile::ProviderCredentialLaunchFailureV1,
    > {
        self.delegate.prepare(provider_id, directory)
    }

    fn observe_login(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        reference_ids: &[String],
        observed_at_ms: i64,
    ) -> crate::provider_login_observation::ProviderLoginObservationV1 {
        self.delegate
            .observe_login(provider_id, directory, reference_ids, observed_at_ms)
    }

    fn stored_login<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::provider_login_observation::StoredLoginV1>
                + Send
                + 'a,
        >,
    > {
        self.delegate.stored_login(provider_id, environment)
    }

    fn login_signed_in<'a>(
        &'a self,
        _: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
        _: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async move {
            Some(!environment.values().values().any(|value| {
                self.signed_out
                    .iter()
                    .any(|directory| value.ends_with(directory.as_str()))
            }))
        })
    }
}

async fn recovery_record(state: &ServiceState, agent_id: &AgentIdV1) -> AgentRecoveryRecordV1 {
    let observation = state
        .store
        .latest_agent_recovery(agent_id)
        .await
        .unwrap()
        .expect("the recovery stays observable");
    state
        .store
        .agent_recovery(&observation.attempt_id)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap()
}

fn reference_ids(profiles: &[dure_app::ProviderCredentialProfileV1]) -> Vec<&str> {
    profiles
        .iter()
        .map(|profile| profile.reference_id.as_str())
        .collect()
}

async fn selected_reference(state: &ServiceState, agent_id: &AgentIdV1) -> String {
    match state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap()
        .execution_profile
    {
        AgentExecutionProfileV1::CredentialReference { reference_id, .. } => reference_id,
        AgentExecutionProfileV1::ProviderDefault => "default".into(),
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_target_that_fails_to_start_moves_the_conversation_to_the_next_account() {
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture(&["broken", "working"], &["broken"], |_, _| false).await;
    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        advanced,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
        "{record:?}"
    );
    // One source stop, then the failed target's journal is replaced in place.
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 2);
    assert_eq!(reference_ids(&record.unusable_targets), ["broken"]);
    assert_eq!(
        record.target.as_ref().unwrap().profile.reference_id,
        "working"
    );
    assert_eq!(record.stopped, None);
    let (first, _) = agent_runtime_transition_identity(&record.attempt_id).unwrap();
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&first)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::Superseded
    );
    assert_eq!(selected_reference(&state, &agent_id).await, "working");
    {
        let inputs = runtime.commands.inputs.lock().unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].input, "Create the requested marketing draft");
        assert_eq!(inputs[0].runtime.runtime_generation, "recovery-target");
    }
    // Replaying the attempt neither launches nor sends again.
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 2);
    assert_eq!(runtime.commands.inputs.lock().unwrap().len(), 1);
}

/// A stop that kept the source, read again before the attempt stopped (a
/// crash between the journal's write and the attempt's stop), records why
/// the source stayed, as its first pass does, and never starts a target
/// (#2662). So does one whose target waited for the next start: the kept
/// source left none to start. One kept for the login it switches to sets
/// that account aside and takes the next, as its first pass does.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_kept_source_read_again_records_why_it_was_kept() {
    const SIGNED_OUT: &str = "codex_app_server_credential_unavailable";
    for (deferred, reason, login, code) in [
        (false, Some("agent_working"), None, "agent_working"),
        (false, None, None, "agent_runtime_source_retained"),
        // A cause for reports only is no failure code, as on the first pass
        // (#4040).
        (
            false,
            Some("host_reports_change"),
            None,
            "agent_runtime_source_retained",
        ),
        (true, Some("agent_working"), None, "agent_working"),
        (
            false,
            Some(SIGNED_OUT),
            Some(dure_app::AgentRuntimeRetainedLoginV1::Target),
            SIGNED_OUT,
        ),
    ] {
        let (_root, state, runtime, agent_id) =
            recovery_pool_fixture(&["work", "next"], &[], |_, _| false).await;
        let record = state
            .store
            .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
            .await
            .unwrap()
            .unwrap();
        // A journal at this attempt's own operation, left kept by its stop.
        // Its target is not the one recovery would choose: the re-read reads
        // only the journal's state, deferral and kept reason.
        let (operation_id, idempotency_key) =
            agent_runtime_transition_identity(&record.runtime_attempt_id()).unwrap();
        let binding = state
            .store
            .agent_interaction_for_agent(&agent_id)
            .await
            .unwrap()
            .unwrap();
        let intent = AgentRuntimeTransitionIntentV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            operation_id: operation_id.clone(),
            idempotency_key,
            source: state
                .store
                .agent_runtime_selection(&agent_id)
                .await
                .unwrap()
                .unwrap(),
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: binding
                .provider_conversation_ref
                .as_deref()
                .map(|id| dure_app::AgentProviderConversationPlanV1::resume(id).unwrap())
                .unwrap_or_default(),
            // A waiting journal keeps the Chat's runtime, as recovery's
            // switch for the next start does.
            target_interaction_profile: if deferred {
                AgentInteractionProfileV1::StructuredProtocol
            } else {
                AgentInteractionProfileV1::NativeCli
            },
            target_execution_profile: binding.execution_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: now_ms().unwrap(),
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        };
        let admitted = if deferred {
            state
                .store
                .admit_deferred_agent_runtime_transition(&intent)
                .await
        } else {
            state.store.admit_agent_runtime_transition(&intent).await
        }
        .unwrap();
        state
            .store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                operation_id,
                expected_journal_revision: admitted.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceRetained {
                    reason: reason.map(str::to_owned),
                    login,
                },
                advanced_at_ms: now_ms().unwrap(),
            })
            .await
            .unwrap();

        let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
        let record = recovery_record(&state, &agent_id).await;
        if login.is_some() {
            assert_eq!(
                advanced,
                Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
                "{record:?}"
            );
            assert_eq!(reference_ids(&record.unusable_targets), ["work"]);
            assert_eq!(selected_reference(&state, &agent_id).await, "next");
            assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
            continue;
        }
        assert_eq!(advanced, Err("agent_recovery_failed"));
        assert_eq!(
            record.stopped,
            Some(AgentRecoveryStopV1::Failed { code: code.into() }),
            "deferred {deferred}, {reason:?}"
        );
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
        assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
        assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    }
}

/// A switch kept because the account recovery chose can't be used where the
/// Chat runs, as Codex's check of that login finds when the stop begins,
/// sets that account aside and takes the next, as a target that failed to
/// start does. Kept for the Chat's own login, it stops recovery with why and
/// sets nothing aside, as before (#2662).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_switch_kept_for_the_chosen_login_takes_the_next_account() {
    for target_login in [true, false] {
        let (_root, state, runtime, agent_id) =
            recovery_pool_fixture(&["signed-out", "working"], &[], |_, _| false).await;
        let kept = StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
            "codex_app_server_credential_unavailable",
        )
        .retaining_source();
        runtime.kept.lock().unwrap().push((
            "signed-out".into(),
            if target_login {
                kept.of_target_login()
            } else {
                kept
            },
        ));

        let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
        let record = recovery_record(&state, &agent_id).await;
        if target_login {
            assert_eq!(
                advanced,
                Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
                "{record:?}"
            );
            assert_eq!(reference_ids(&record.unusable_targets), ["signed-out"]);
            assert_eq!(selected_reference(&state, &agent_id).await, "working");
            assert_eq!(runtime.stops.load(Ordering::SeqCst), 2);
            assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
        } else {
            assert_eq!(advanced, Err("agent_recovery_failed"));
            assert!(record.unusable_targets.is_empty());
            assert_eq!(
                record.stopped,
                Some(AgentRecoveryStopV1::Failed {
                    code: "codex_app_server_credential_unavailable".into()
                })
            );
            assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
            assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
        }
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_tries_each_account_once_when_every_target_fails() {
    let (_root, state, runtime, agent_id) = recovery_pool_fixture(
        &["broken-a", "broken-b"],
        &["broken-a", "broken-b"],
        |_, _| false,
    )
    .await;
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_failed")
    );
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        reference_ids(&record.unusable_targets),
        ["broken-a", "broken-b"]
    );
    assert_eq!(
        record.stopped,
        Some(AgentRecoveryStopV1::Failed {
            code: "agent_runtime_repair_required".into()
        })
    );
    assert!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .is_err()
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 2);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

/// A target that fails on something every account would meet, such as the
/// source conversation's writer claim still being held, says nothing of its
/// account. The native launch path records that as a `launch_failed` target
/// failure, and this runtime refuses the target the same way. The attempt
/// stops with that failure's code, tries no other account and sets none
/// aside, so a later recovery may still use them all.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_launch_failure_every_account_meets_stops_without_setting_accounts_aside() {
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture(&["conflicted", "working"], &[], |_, _| false).await;
    runtime.refuse(
        "conflicted",
        StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
            hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE,
        ),
    );
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_failed")
    );
    let record = recovery_record(&state, &agent_id).await;
    assert!(
        record.unusable_targets.is_empty(),
        "{:?}",
        reference_ids(&record.unusable_targets)
    );
    assert_eq!(
        record.stopped,
        Some(AgentRecoveryStopV1::Failed {
            code: hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE.into()
        })
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    // Replaying the stopped attempt tries nothing more.
    assert!(
        crate::agent_recovery::advance(&state, &agent_id)
            .await
            .is_err()
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_skips_signed_out_full_and_same_logins_the_app_observed() {
    let now = now_ms().unwrap() / 1000;
    let (_root, state, runtime, agent_id) = recovery_pool_fixture(
        &["signed-out", "same-login", "full", "working"],
        &[],
        |_, home| {
            let write = |path: std::path::PathBuf, value: serde_json::Value| {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                crate::fixture_files::write_private(&path, value.to_string());
            };
            let limit = |used: f64| {
                json!([{"limitId": "codex", "usedPercent": used, "resetsAt": now + 600,
                    "usedPercentWeekly": used, "weeklyResetsAt": now + 6000}])
            };
            fs::remove_file(home.join("accounts/codex-signed-out/auth.json")).unwrap();
            // The app's latest Codex usage check for each account.
            write(
                home.join("codex-usage-snapshots.json"),
                json!({"schemaVersion": 1, "snapshots": [
                    {"credentialId": "signed-out", "capturedAt": now - 900, "attemptedAt": now - 10,
                        "error": "codex_usage_not_signed_in", "rateLimits": limit(1.0)},
                    {"credentialId": "full", "capturedAt": now - 10, "attemptedAt": now - 10,
                        "error": null, "rateLimits": limit(100.0)},
                    {"credentialId": "working", "capturedAt": now - 10, "attemptedAt": now - 10,
                        "error": null, "rateLimits": limit(30.0)},
                ]}),
            );
            // The source runs on the default login, which is also registered.
            write_provider_login(home, "codex", None, "chatgpt-shared", "plus");
            write_provider_login(
                home,
                "codex",
                Some("codex-same-login"),
                "chatgpt-shared",
                "plus",
            );
            false
        },
    )
    .await;
    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        advanced,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
        "{record:?}"
    );
    assert_eq!(
        reference_ids(&record.unusable_targets),
        ["signed-out", "same-login"]
    );
    assert_eq!(
        record.target.as_ref().unwrap().profile.reference_id,
        "working"
    );
    // Nothing was launched on an account the app already knew was unusable.
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(selected_reference(&state, &agent_id).await, "working");
    assert_eq!(runtime.commands.inputs.lock().unwrap().len(), 1);
}

/// An account whose own Fable window is used up refuses a Fable agent even
/// while its weekly window over every model has headroom; an agent on
/// another model gets it first, though the other account is fresher: the rest
/// of its week is lost sooner, and work that needs Fable can't use it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_skips_an_account_whose_window_for_the_agents_model_is_full() {
    let now = now_ms().unwrap() / 1000;
    let pool = |state: &mut ServiceState, home: &Path| {
        let window = |kind: &str, model: Option<&str>, used: f64, hours: i64| {
            json!({"id": "window", "kind": kind, "model": model, "usedPercent": used,
                "resetsAt": now + hours * 3600})
        };
        let path = home.join("claude-usage-snapshots.json");
        crate::fixture_files::write_private(
            &path,
            json!({"schemaVersion": 1, "snapshots": [
                {"credentialId": "fable-full", "capturedAt": now - 10, "attemptedAt": now - 10,
                    "error": null, "windows": [
                    window("weekly", None, 57.0, 22),
                    window("modelWeekly", Some("Fable"), 100.0, 22),
                ]},
                {"credentialId": "working", "capturedAt": now - 10, "attemptedAt": now - 10,
                    "error": null, "windows": [
                    window("weekly", None, 5.0, 160),
                    window("modelWeekly", Some("Fable"), 0.0, 160),
                ]},
            ]})
            .to_string(),
        );
        // Every login answers signed in, without running Claude Code.
        state.credential_profiles = Arc::new(
            provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                home.to_path_buf(),
                Arc::clone(&state.store),
                Arc::new(SignedOutProfiles {
                    signed_out: Vec::new(),
                    delegate: provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        home.to_path_buf(),
                        Some(home.to_path_buf()),
                    ),
                }),
            ),
        );
        false
    };
    let (_root, state, runtime, agent_id) = recovery_pool_fixture_on(
        "claude",
        Some("claude-fable-5-2"),
        &["fable-full", "working"],
        &[],
        pool,
        None,
    )
    .await;
    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        advanced,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
        "{record:?}"
    );
    assert_eq!(reference_ids(&record.unusable_targets), ["fable-full"]);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(selected_reference(&state, &agent_id).await, "working");

    let (_root, state, _, agent_id) = recovery_pool_fixture_on(
        "claude",
        Some("sonnet"),
        &["fable-full", "working"],
        &[],
        pool,
        None,
    )
    .await;
    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        advanced,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
        "{record:?}"
    );
    assert!(record.unusable_targets.is_empty());
    assert_eq!(selected_reference(&state, &agent_id).await, "fable-full");
}

/// The chat's own suggestion needs a reading of the window the agent stopped
/// at: an account read for all models only can be full for this one.
#[tokio::test]
async fn a_suggested_account_was_read_for_the_limit_the_agent_stopped_at() {
    let now = now_ms().unwrap() / 1000;
    for (read, expected) in [(false, "working"), (true, "first")] {
        let (_root, state, _, agent_id) = recovery_pool_fixture_on(
            "claude",
            Some("claude-fable-5-2"),
            &["first", "working"],
            &[],
            |state, home| {
                logins_signed_in(state, home);
                let reading = |id: Option<&str>, used: f64, model: Option<f64>, hours: i64| {
                    let window = |kind: &str, model: Option<&str>, used: f64| {
                        json!({"id": "window", "kind": kind, "model": model, "usedPercent": used,
                            "resetsAt": now + hours * 3600})
                    };
                    let mut windows = vec![window("weekly", None, used)];
                    windows.extend(model.map(|used| window("modelWeekly", Some("Fable"), used)));
                    json!({"credentialId": id, "capturedAt": now - 10, "attemptedAt": now - 10,
                        "error": null, "windows": windows})
                };
                let path = home.join("claude-usage-snapshots.json");
                crate::fixture_files::write_private(
                    &path,
                    json!({"schemaVersion": 1, "snapshots": [
                        reading(None, 50.0, Some(100.0), 60),
                        reading(Some("first"), 20.0, read.then_some(20.0), 22),
                        reading(Some("working"), 5.0, Some(0.0), 160),
                    ]})
                    .to_string(),
                );
                for id in ["first", "working"] {
                    let login = home.join(format!("accounts/claude-{id}/.credentials.json"));
                    fs::write(login, b"{}").unwrap();
                }
                false
            },
            None,
        )
        .await;
        let answer = request_over_test_connection(
            Arc::clone(&state),
            "agent_recovery.read",
            "account_recovery.suggestion.v1",
            json!({"schemaVersion": 1, "agentId": agent_id, "suggest": true}),
        )
        .await;
        assert_eq!(
            answer["result"]["suggestion"]["referenceId"], expected,
            "{answer}"
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_skips_a_login_its_provider_reports_signed_out() {
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture(&["expired", "working"], &[], |state, home| {
            state.credential_profiles = Arc::new(
                provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                    home.to_path_buf(),
                    Arc::clone(&state.store),
                    Arc::new(SignedOutProfiles {
                        signed_out: vec!["codex-expired".into()],
                        delegate: provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                            home.to_path_buf(),
                            Some(home.to_path_buf()),
                        ),
                    }),
                ),
            );
            false
        })
        .await;
    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(
        advanced,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
        "{record:?}"
    );
    assert_eq!(reference_ids(&record.unusable_targets), ["expired"]);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    assert_eq!(selected_reference(&state, &agent_id).await, "working");
}

/// Before the reset recovery waits for, Claude runs a turn of its own to
/// read what its background work returned, and the same limit refuses it
/// too (#2790). That newer stop is where the conversation stopped: the same
/// step gives it an attempt of its own, which continues it after its reset.
#[tokio::test]
async fn a_turn_claude_ran_on_its_own_that_the_limit_refused_is_continued_after_its_reset() {
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset_at_ms)).await;
    let hold = crate::agent_recovery::advance(&state, &agent_id).await;
    assert!(
        matches!(
            hold,
            Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(_))
        ),
        "{hold:?}"
    );
    let binding = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let own_turn = |id: &str, body| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(id).unwrap(),
            turn_id: None,
            client_message_id: Some(
                dure_app::AgentClientMessageIdV1::new("provider-turn-result-2").unwrap(),
            ),
            provider_message_id: None,
            body,
            created_at_ms: now_ms().unwrap(),
        },
    };
    let own_reset_at_ms = reset_at_ms + 60 * 60 * 1000;
    state
        .agent_conversations
        .service()
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: 2,
            },
            source_fingerprint: "own-turn-fixture".into(),
            recorded_at_ms: now_ms().unwrap(),
            mutations: vec![
                own_turn(
                    "own-turn-reset",
                    dure_app::AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.claude".into(),
                        kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                        value: json!({ "resetsAtMs": own_reset_at_ms }),
                    },
                ),
                own_turn(
                    "own-turn-failure",
                    dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                        detail: Some("usage_limit".into()),
                    },
                ),
            ],
        })
        .await
        .unwrap();

    let hold = crate::agent_recovery::advance(&state, &agent_id).await;
    let attempts = state
        .store
        .agent_recovery_attempts(&agent_id)
        .await
        .unwrap();
    let [prompts, continues] = attempts.as_slice() else {
        panic!("{attempts:?}");
    };
    assert_eq!(
        prompts.stopped(),
        Some(&dure_app::AgentRecoveryStopV1::Superseded)
    );
    let continues = continues.clone().into_conversation().unwrap();
    assert_eq!(continues.stopped, None);
    assert_eq!(continues.failure.item_id.as_str(), "own-turn-failure");
    assert_eq!(
        continues.input,
        "Your previous turn stopped at a usage limit. Continue where you left off."
    );
    let resume_at_ms = continues.resume_at_ms.unwrap();
    assert!(
        (own_reset_at_ms + 60_000..=own_reset_at_ms + 180_000).contains(&resume_at_ms),
        "{resume_at_ms} vs {own_reset_at_ms}"
    );
    assert_eq!(
        hold,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(
            resume_at_ms
        ))
    );
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

/// What else happens around the turn Claude begins by itself.
#[derive(Clone, Copy, PartialEq)]
enum Meanwhile {
    Nothing,
    /// A person writes into the running turn.
    PersonWrites,
    /// The provider is lost in the middle of the turn, with no end recorded.
    ProviderLost,
    /// The provider exits after the turn ended.
    ProviderExits,
}

/// A Claude Chat stopped at a limit that resets `resets_in_ms` from now, in
/// which Claude then begins a turn by itself, after prompts its own records
/// mark as `origins`. Returns what recovery holds while the turn runs and
/// after it ended, the attempt, and what was sent.
async fn a_turn_claude_began_after_the_limit(
    origins: &[&str],
    resets_in_ms: i64,
    meanwhile: Meanwhile,
) -> (
    [crate::agent_recovery::AgentRecoveryHoldV1; 2],
    AgentRecoveryRecordV1,
    Vec<AgentStartTurnIntentV1>,
) {
    use super::agent_conversation_recovery_tests::iso_ms;

    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.agent_providers = Arc::new(provider_extension::test_structured_agent_provider_registry(
        "claude",
    ));
    let accounts = root.path().join("accounts");
    let account = accounts.join("claude-test");
    dure_private_files::create_private_folders(&account).unwrap();
    let profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "account".into(),
                profile_directory_name: "claude-test".into(),
            },
        )
        .await
        .unwrap();
    let agent_id = AgentIdV1::new("scheduled-chat").unwrap();
    let provider_id = ProviderIdV1::new("claude").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Scheduled chat".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_on_account(
        &state,
        agent_id.clone(),
        provider_id.clone(),
        Some("conversation-scheduled"),
        None,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "account".into(),
            credential_generation: Some(profile.credential_generation),
        },
    )
    .await;
    let now = now_ms().unwrap();
    let failed_at_ms = now - 10 * 60 * 1000;
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id,
                expected_revision: 0,
                idempotency_key: "continue-after-reset".into(),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: true,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            failed_at_ms - 1,
        )
        .await
        .unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&state.store)));
    let registry = Arc::new(AgentConversationRuntimeRegistry::default());
    let commands = Arc::new(RecoveryCommands::default());
    registry
        .register(binding.clone(), commands.clone())
        .unwrap();
    state.agent_conversation_runtimes = Arc::clone(&registry);
    state.agent_conversations = Arc::new(AgentConversationApi::new(service.clone(), registry));
    let intent = |turn: &str, id: &str, input: &str| AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new(id).unwrap(),
        input: input.into(),
        requested_at_ms: now,
    };
    let limited = intent("limited-turn", "limited-input", "Fix the parser");
    state
        .store
        .record_agent_turn_intent(&limited, None)
        .await
        .unwrap();
    refuse_at_limit(&state, &limited, 1, failed_at_ms, now + resets_in_ms).await;
    // Recovery begins its wait while the failed turn is the last one.
    let attempt = state
        .store
        .prepare_agent_recovery(&agent_id, failed_at_ms, None)
        .await
        .unwrap()
        .unwrap();
    assert!(attempt.resume_at_ms().is_some(), "{attempt:?}");

    let project = account.join("projects").join("-work-project");
    fs::create_dir_all(&project).unwrap();
    let prompts: String = origins
        .iter()
        .map(|origin| {
            let prompt = json!({"type": "user",
                "timestamp": iso_ms(u64::try_from(now - 1_000).unwrap()), "turnOrigin": origin,
                "message": {"role": "user", "content": "Check the inbox"}});
            format!("{prompt}\n")
        })
        .collect();
    fs::write(project.join("conversation-scheduled.jsonl"), prompts).unwrap();
    let own_turn = async |sequence: i64, lifecycle: dure_app::AgentTimelineLifecycleStateV1| {
        let item = dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(format!("own-turn-{sequence}")).unwrap(),
            turn_id: Some(dure_app::AgentTurnIdV1::new("provider-turn-1").unwrap()),
            client_message_id: Some(
                dure_app::AgentClientMessageIdV1::new("provider-turn-1").unwrap(),
            ),
            provider_message_id: None,
            body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: lifecycle.clone(),
                detail: None,
            },
            created_at_ms: now,
        };
        service
            .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                event: dure_app::AgentProviderEventIdentityV1 {
                    runtime: binding.runtime.clone(),
                    sequence,
                },
                source_fingerprint: format!("own-turn-{sequence}"),
                recorded_at_ms: now,
                mutations: vec![match lifecycle {
                    dure_app::AgentTimelineLifecycleStateV1::TurnStarted => {
                        dure_app::AgentTimelineMutationV1::StartTurn { item }
                    }
                    _ => dure_app::AgentTimelineMutationV1::Append { item },
                }],
            })
            .await
            .unwrap();
    };
    own_turn(2, dure_app::AgentTimelineLifecycleStateV1::TurnStarted).await;
    if meanwhile == Meanwhile::ProviderLost {
        state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap();
    }
    if meanwhile == Meanwhile::PersonWrites {
        state
            .store
            .record_agent_steer_intent(&intent("provider-turn-1", "steer", "Stop that"), None)
            .await
            .unwrap();
    }
    let running = crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    assert!(commands.inputs.lock().unwrap().is_empty());
    if meanwhile != Meanwhile::ProviderLost {
        own_turn(3, dure_app::AgentTimelineLifecycleStateV1::TurnCompleted).await;
    }
    if meanwhile == Meanwhile::ProviderExits {
        own_turn(4, dure_app::AgentTimelineLifecycleStateV1::SessionExited).await;
    }
    let ended = crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    // Another step never sends it again.
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    let record = state
        .store
        .agent_recovery(attempt.attempt_id())
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    let sent = commands.inputs.lock().unwrap().clone();
    ([running, ended], record, sent)
}

/// A cron job that fires in a Chat between the reset and the continuation runs
/// a turn that neither resumes the interrupted task nor says that a person
/// took over (#2487).
#[tokio::test]
async fn a_turn_a_chat_scheduled_keeps_its_wait_for_the_reset() {
    use crate::agent_recovery::AgentRecoveryHoldV1::{Owned, Released, WaitsUntil};
    const MINUTE_MS: i64 = 60 * 1000;

    let (holds, record, sent) =
        a_turn_claude_began_after_the_limit(&["scheduled"], -5 * MINUTE_MS, Meanwhile::Nothing)
            .await;
    assert_eq!(holds, [Owned, Owned], "{record:?}");
    assert_eq!(record.stopped, None);
    let [sent] = sent.as_slice() else {
        panic!("expected one continuation: {sent:?}");
    };
    assert_eq!(sent.input, "Fix the parser");

    let (holds, record, sent) =
        a_turn_claude_began_after_the_limit(&["scheduled"], 60 * MINUTE_MS, Meanwhile::Nothing)
            .await;
    let resume_at_ms = record.resume_at_ms.unwrap();
    assert_eq!(
        holds,
        [WaitsUntil(resume_at_ms), WaitsUntil(resume_at_ms)],
        "{record:?}"
    );
    assert_eq!((record.stopped, sent.len()), (None, 0));

    for (origins, meanwhile, expected) in [
        // A background task that reported back may have gone on with the task.
        (
            &["task_notification"][..],
            Meanwhile::Nothing,
            [Owned, Released],
        ),
        (
            &["scheduled", "task_notification"][..],
            Meanwhile::Nothing,
            [Owned, Released],
        ),
        // A person who writes into the scheduled turn takes over at once.
        (
            &["scheduled"][..],
            Meanwhile::PersonWrites,
            [Released, Released],
        ),
        // Nothing holds a conversation that has to be relaunched.
        (
            &["scheduled"][..],
            Meanwhile::ProviderLost,
            [Released, Released],
        ),
        (
            &["scheduled"][..],
            Meanwhile::ProviderExits,
            [Owned, Released],
        ),
    ] {
        let (holds, record, sent) =
            a_turn_claude_began_after_the_limit(origins, -5 * MINUTE_MS, meanwhile).await;
        assert_eq!(holds, expected, "{record:?}");
        assert_eq!(
            (record.stopped, sent.len()),
            (Some(AgentRecoveryStopV1::Superseded), 0)
        );
    }
}

#[tokio::test]
async fn a_limited_turn_waits_for_its_reported_reset_without_sending() {
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset_at_ms)).await;
    let hold = crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    let crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(resume_at_ms) = hold else {
        panic!("expected a wait for the reset: {hold:?}");
    };
    assert!(hold.owns(), "the wait keeps a goal from taking the turn");
    assert!(
        (reset_at_ms + 60_000..=reset_at_ms + 180_000).contains(&resume_at_ms),
        "{resume_at_ms} vs {reset_at_ms}"
    );
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    let read = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.read",
        "account_recovery.v1",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await;
    assert_eq!(read["result"]["recovery"]["resumeAtMs"], resume_at_ms);
    assert!(read["result"]["recovery"]["stopped"].is_null());
    let attempt_id = read["result"]["recovery"]["attemptId"].clone();
    let wait = json!({ "agentId": agent_id, "attemptId": attempt_id, "resumeAtMs": resume_at_ms });
    assert_eq!(read["result"]["wait"], wait);
    // Every client lists the same waits without knowing which Agents to ask.
    let waits = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    // A Chat Agent's sign-out is its failed turn, not a terminal to move,
    // and its limit is a wait, not a limit nothing continues.
    assert_eq!(
        waits["result"],
        json!({ "schemaVersion": 1, "waits": [wait], "limitNotices": false, "signedOutSwitches": [], "held": [], "pinned": [], "kept": [], "limitsReached": [], "faults": [], "faultsOver": [], "faultProviders": ["claude", "codex"] })
    );
    // It stays awake for that (#3928), and rests once nothing continues it.
    use crate::agent_runtime_transition_apply::deferred::idle::refuse_what_recovery_continues;
    assert_eq!(
        refuse_what_recovery_continues(&state, &agent_id).await,
        Err("runtime_idle_recovery_continues".to_owned())
    );
    // A stopped wait leaves the list, and its Agent's read omits it.
    state
        .store
        .stop_agent_recovery(
            attempt_id.as_str().unwrap(),
            &AgentRecoveryStopV1::Superseded,
        )
        .await
        .unwrap();
    let waits = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(waits["result"]["waits"], json!([]));
    let read = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.read",
        "account_recovery.v1",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await;
    assert!(read["result"].get("wait").is_none(), "{read}");
    assert_eq!(
        refuse_what_recovery_continues(&state, &agent_id).await,
        Ok(())
    );
    // A process that lost authority does not know what the native scanner
    // moves. It refuses for a retry instead of listing nothing, so a client
    // keeps the lists it last read rather than calling a person.
    let mut replacement = state.descriptor.clone();
    replacement.generation = "local-v1-11111111111111111111111111111111".into();
    write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    assert!(!state.is_mutation_authority());
    let refused = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(refused["error"]["code"], "recovering", "{refused}");
    assert_eq!(
        refused["error"]["details"]["disposition"], "retry_same",
        "{refused}"
    );
}

/// Ends the Chat's provider and checks that a backend start brings it back for
/// its failed turn (#3248): with its exit recorded, nothing would resend it.
async fn assert_backend_start_restores(
    state: &Arc<ServiceState>,
    runtime: &RecoveryRuntime,
    agent_id: &AgentIdV1,
) {
    let binding = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .unwrap()
        .unwrap();
    runtime
        .registry
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();

    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(state)));
    eventually(async || runtime.attaches.load(Ordering::SeqCst) > 0)
        .await
        .expect("the backend start left the waiting Chat ended");
    recovery.abort();
}

#[tokio::test]
async fn a_backend_start_restores_an_ended_chat_whose_turn_waits_for_the_reset() {
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset_at_ms)).await;
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();

    assert_backend_start_restores(&state, &runtime, &agent_id).await;
}

/// The last backend chose the other account and ended before the switch.
#[tokio::test]
async fn a_backend_start_restores_an_ended_chat_whose_turn_moves_to_another_account() {
    let (_root, state, runtime, agent_id) = recovery_fixture(false).await;
    let attempt = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    assert!(attempt.target().is_some());

    assert_backend_start_restores(&state, &runtime, &agent_id).await;
}

#[tokio::test]
async fn the_continuation_worker_resends_once_on_the_same_account_after_the_reset() {
    let reset_at_ms = now_ms().unwrap() - 5 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset_at_ms)).await;
    let source = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let worker = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    let observed = wait_for_accepted(&state, &runtime.commands).await;
    worker.abort();
    let _ = worker.await;
    observed.unwrap();
    let inputs = runtime.commands.inputs.lock().unwrap().clone();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].input, "Create the requested marketing draft");
    assert_eq!(inputs[0].runtime, source.runtime, "no account switch");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
}

/// A follow-up was still on its way to the provider when a limit stopped its
/// turn, so the recovery prepared then holds it as the turn's message. That
/// provider refuses it and the person takes it back from the queue. The
/// failure is the same one: the recovery goes on, and at the reset the agent
/// is given the message that opened the turn (#4399).
#[tokio::test]
async fn a_recovery_goes_on_after_the_follow_up_its_failure_named_was_refused() {
    let now = now_ms().unwrap();
    let reset_at_ms = now - 5 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset_at_ms)).await;
    let source = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let message = |id: &str, input: &str| AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: source.interaction_session_id.clone(),
        runtime: source.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new(format!("{id}-turn")).unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new(id).unwrap(),
        input: input.into(),
        requested_at_ms: now,
    };
    // The person's next turn, and a follow-up that joins it from the queue.
    let opener = message("opener", "Publish the draft");
    state
        .store
        .record_agent_turn_intent(&opener, None)
        .await
        .unwrap();
    let follow_up = message("follow-up", "Also post it to the team");
    state
        .store
        .enqueue_agent_turn(&follow_up, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    state
        .store
        .prepare_queued_agent_steer(&source.interaction_session_id, &source.runtime, now)
        .await
        .unwrap()
        .unwrap();
    refuse_at_limit(&state, &opener, 2, now - 9 * 60 * 1000, reset_at_ms).await;
    let held = state
        .store
        .prepare_agent_recovery(&agent_id, now, None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    assert_eq!(held.input, follow_up.input);

    state
        .store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: follow_up.interaction_session_id.clone(),
            runtime: follow_up.runtime.clone(),
            client_message_id: follow_up.client_message_id.clone(),
            state: dure_app::AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "steer_refused" })),
            updated_at_ms: now,
        })
        .await
        .unwrap();
    state
        .store
        .cancel_queued_agent_turn(
            &dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: follow_up.interaction_session_id.clone(),
                client_message_id: dure_app::AgentClientMessageIdV1::new(
                    dure_app::refused_steer_queue_id(follow_up.client_message_id.as_str()),
                )
                .unwrap(),
                notice_revision: None,
            },
            now,
        )
        .await
        .unwrap();

    crate::agent_conversation::continuation::advance(&state, &agent_id, None)
        .await
        .unwrap();
    let inputs = runtime.commands.inputs.lock().unwrap().clone();
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(inputs[0].input, opener.input);
    assert_eq!(inputs[0].runtime, source.runtime, "no account switch");
}

/// A Chat waiting for its limit's reset that takes a pick of its model and
/// effort from its next turn keeps waiting, and at the reset the runtime
/// that took the pick goes on, with no restart (#2718). The stored attempt still names the
/// selection it failed at: the in-place change leads from it to the pick.
#[tokio::test]
async fn a_pick_taken_in_place_keeps_the_wait_and_the_runtime_that_took_it_goes_on() {
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset_at_ms)).await;
    let source = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let hold = crate::agent_recovery::advance(&state, &agent_id).await;
    let Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(resume_at_ms)) = hold else {
        panic!("expected a wait for the reset: {hold:?}");
    };

    let picked = agent_runtime_transition_apply::apply(
        &state,
        "pick-during-the-wait",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: None,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5.4").unwrap()),
                effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse("high").unwrap()),
                permission_mode: None,
            }),
            target_provider_id: None,
        },
    )
    .await
    .unwrap();
    let picked = serde_json::to_value(picked).unwrap();
    assert_eq!(picked["selectionRevision"], 2, "{picked}");
    {
        let taken = runtime.taken.lock().unwrap();
        assert_eq!(taken.len(), 1, "the runtime took the pick in place");
        assert_eq!(
            taken[0].model.as_ref().map(|model| model.as_str()),
            Some("gpt-5.4")
        );
        assert_eq!(
            taken[0].effort.as_ref().map(|effort| effort.as_str()),
            Some("high")
        );
    }

    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(
            resume_at_ms
        )),
        "the pick leaves the wait alone"
    );
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(record.stopped, None);
    assert_eq!(
        record.source_selection_revision, 1,
        "the stored attempt is not rewritten"
    );
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());

    // The reset comes: the wait's end moves behind the clock, as time would.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE agent_recoveries SET record_json = \
         json_set(record_json, '$.resumeAtMs', ?1) WHERE attempt_id = ?2",
    )
    .bind(now_ms().unwrap() - 1_000)
    .bind(&record.attempt_id)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned)
    );
    let inputs = runtime.commands.inputs.lock().unwrap().clone();
    assert_eq!(inputs.len(), 1, "the agent goes on once");
    assert_eq!(inputs[0].input, "Create the requested marketing draft");
    assert_eq!(
        inputs[0].runtime, source.runtime,
        "on the runtime that took the pick"
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            selection.revision,
            selection.model.as_ref().map(|model| model.as_str()),
            selection.effort.as_ref().map(|effort| effort.as_str()),
        ),
        (2, Some("gpt-5.4"), Some("high"))
    );
}

/// The switch that sets every login aside before any apply waits for the
/// reported reset instead and then resends on the unchanged runtime; a
/// target that failed after its source stopped still stops recovery.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_switch_with_every_login_set_aside_waits_for_the_reset_instead() {
    let signed_out = |state: &mut ServiceState, home: &Path| {
        state.credential_profiles = Arc::new(
            provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                home.to_path_buf(),
                Arc::clone(&state.store),
                Arc::new(SignedOutProfiles {
                    signed_out: vec!["codex-expired".into()],
                    delegate: provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        home.to_path_buf(),
                        Some(home.to_path_buf()),
                    ),
                }),
            ),
        );
        false
    };
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&["expired"], &[], signed_out, Some(reset_at_ms)).await;
    let hold = crate::agent_recovery::advance(&state, &agent_id).await;
    let record = recovery_record(&state, &agent_id).await;
    let Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(resume_at_ms)) = hold else {
        panic!("expected a wait for the reset: {hold:?} {record:?}");
    };
    assert!(
        (reset_at_ms + 60_000..=reset_at_ms + 180_000).contains(&resume_at_ms),
        "{resume_at_ms} vs {reset_at_ms}"
    );
    assert_eq!(reference_ids(&record.unusable_targets), ["expired"]);
    assert_eq!(record.target, None);
    assert_eq!(record.stopped, None);
    assert_eq!(record.resume_at_ms, Some(resume_at_ms));
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    assert_eq!(selected_reference(&state, &agent_id).await, "default");

    // A reset already behind the backend: the same account resends at once.
    let reset_at_ms = now_ms().unwrap() - 5 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&["expired"], &[], signed_out, Some(reset_at_ms)).await;
    let source = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned)
    );
    {
        let inputs = runtime.commands.inputs.lock().unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].input, "Create the requested marketing draft");
        assert_eq!(inputs[0].runtime, source.runtime, "no account switch");
    }
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    // A target that failed to start after the source stopped has applied.
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&["broken"], &["broken"], |_, _| false, Some(reset_at_ms)).await;
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_failed")
    );
    let record = recovery_record(&state, &agent_id).await;
    assert_eq!(record.resume_at_ms, None);
    assert_eq!(
        record.stopped,
        Some(AgentRecoveryStopV1::Failed {
            code: "agent_runtime_repair_required".into()
        })
    );
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

/// Every login answers signed in without running its provider.
fn logins_signed_in(state: &mut ServiceState, home: &Path) {
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            home.to_path_buf(),
            Arc::clone(&state.store),
            Arc::new(SignedOutProfiles {
                signed_out: Vec::new(),
                delegate:
                    provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        home.to_path_buf(),
                        Some(home.to_path_buf()),
                    ),
            }),
        ),
    );
}

/// One move the organization boundary decides for a Claude agent stopped at
/// its limit: the organization and plan the provider records for the
/// agent's login and for the one allowed account, `None` for a login with no
/// record, and whether the policy groups the two.
struct BoundaryCase {
    name: &'static str,
    source: Option<(&'static str, &'static str)>,
    target: Option<(&'static str, &'static str)>,
    grouped: bool,
    moves: bool,
}

const BOUNDARY_CASES: &[BoundaryCase] = &[
    BoundaryCase {
        name: "personal to personal",
        source: Some(("org-personal-a", "claude_max")),
        target: Some(("org-personal-b", "claude_pro")),
        grouped: false,
        moves: true,
    },
    BoundaryCase {
        name: "personal to team",
        source: Some(("org-personal-a", "claude_max")),
        target: Some(("org-team-a", "claude_team")),
        grouped: false,
        moves: false,
    },
    BoundaryCase {
        name: "team A to team B",
        source: Some(("org-team-a", "claude_team")),
        target: Some(("org-team-b", "claude_enterprise")),
        grouped: false,
        moves: false,
    },
    BoundaryCase {
        name: "team A to team A",
        source: Some(("org-team-a", "claude_team")),
        target: Some(("org-team-a", "claude_team")),
        grouped: false,
        moves: true,
    },
    BoundaryCase {
        name: "unknown plan",
        source: Some(("org-console", "api_console")),
        target: Some(("org-personal-b", "claude_pro")),
        grouped: false,
        moves: false,
    },
    BoundaryCase {
        name: "unknown organization",
        source: Some(("org-personal-a", "claude_max")),
        target: None,
        grouped: false,
        moves: false,
    },
    BoundaryCase {
        name: "explicit group across organizations",
        source: Some(("org-team-a", "claude_team")),
        target: Some(("org-team-b", "claude_enterprise")),
        grouped: true,
        moves: true,
    },
];

/// Recovery moves an agent only within its login's organization, between
/// two personal plans, or within a group the policy names. A refused move
/// leaves the agent on its account, says why, and launches nothing.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_moves_an_agent_only_within_its_organizations_boundary() {
    for case in BOUNDARY_CASES {
        let (_root, state, runtime, agent_id) = recovery_pool_fixture_on(
            "claude",
            None,
            &["other"],
            &[],
            |state, home| {
                logins_signed_in(state, home);
                for (directory, login) in [(None, case.source), (Some("claude-other"), case.target)]
                {
                    match login {
                        Some((organization, plan)) => {
                            write_provider_login(home, "claude", directory, organization, plan)
                        }
                        None => {
                            let record = directory
                                .map_or_else(
                                    || home.to_path_buf(),
                                    |name| home.join("accounts").join(name),
                                )
                                .join(".claude.json");
                            fs::remove_file(record).unwrap();
                        }
                    }
                }
                false
            },
            None,
        )
        .await;
        if case.grouped {
            let policy = state
                .store
                .provider_recovery_policy(&ProviderIdV1::new("claude").unwrap())
                .await
                .unwrap()
                .unwrap();
            state
                .store
                .put_provider_recovery_policy(
                    &ProviderRecoveryPolicyPutV1 {
                        schema_version: 1,
                        provider_id: policy.provider_id,
                        expected_revision: policy.revision,
                        idempotency_key: "group-default-and-other".into(),
                        enabled: true,
                        accounts: policy.accounts,
                        continue_after_reset: false,
                        groups: vec![dure_app::ProviderRecoveryGroupV1 {
                            name: "Both companies".into(),
                            accounts: vec!["default".into(), "other".into()],
                        }],
                        go_on_with: None,
                        terminals_go_on_with: None,
                    },
                    policy.updated_at_ms,
                )
                .await
                .unwrap();
        }
        let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
        let record = recovery_record(&state, &agent_id).await;
        let read = request_over_test_connection(
            Arc::clone(&state),
            "agent_recovery.read",
            "account_recovery.v1",
            json!({ "schemaVersion": 1, "agentId": agent_id }),
        )
        .await;
        if case.moves {
            assert_eq!(
                advanced,
                Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
                "{}: {record:?}",
                case.name
            );
            assert!(
                record.other_organization_targets.is_empty(),
                "{}",
                case.name
            );
            assert_eq!(
                selected_reference(&state, &agent_id).await,
                "other",
                "{}",
                case.name
            );
            assert!(
                read["result"].get("held").is_none(),
                "{}: {read}",
                case.name
            );
            // The move names both accounts and the organizations their
            // provider reports, for the Chat item it answered.
            let moves = read["result"]["moves"].as_array().unwrap();
            assert_eq!(moves.len(), 1, "{}: {read}", case.name);
            assert_eq!(
                moves[0]["failureItemId"],
                record.failure.item_id.as_str(),
                "{}",
                case.name
            );
            for (side, name, login) in [
                ("from", "default", case.source),
                ("to", "Shared account other", case.target),
            ] {
                let (organization, plan) = login.unwrap();
                assert_eq!(moves[0][side]["name"], name, "{}: {read}", case.name);
                assert_eq!(
                    moves[0][side]["organization"]["id"], organization,
                    "{}: {read}",
                    case.name
                );
                assert_eq!(
                    moves[0][side]["organization"]["plan"], plan,
                    "{}: {read}",
                    case.name
                );
            }
        } else {
            assert_eq!(
                advanced,
                Err("agent_recovery_accounts_exhausted"),
                "{}: {record:?}",
                case.name
            );
            assert_eq!(
                reference_ids(&record.other_organization_targets),
                ["other"],
                "{}",
                case.name
            );
            assert_eq!(record.target, None, "{}", case.name);
            assert_eq!(
                record.stopped,
                Some(AgentRecoveryStopV1::Exhausted),
                "{}",
                case.name
            );
            assert_eq!(
                read["result"]["held"], "other_organization",
                "{}: {read}",
                case.name
            );
            assert_eq!(read["result"]["moves"], json!([]), "{}", case.name);
            assert_eq!(runtime.opens.load(Ordering::SeqCst), 0, "{}", case.name);
            assert_eq!(
                selected_reference(&state, &agent_id).await,
                "default",
                "{}",
                case.name
            );
            assert!(
                runtime.commands.inputs.lock().unwrap().is_empty(),
                "{}",
                case.name
            );
        }
    }
}

/// Table test over groups × organizations × plan kinds, for BOTH usage limit
/// and signed out (#4643): an account named in any recovery group shares
/// agents only with accounts it stands in a group with, before same-org and
/// two-personal-plans rules. A refused group move reports `held:
/// "outside_group"` and `"{C} isn't in a group with {A}."`.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_group_boundary_table_for_limit_and_signed_out() {
    #[derive(Clone, Copy)]
    enum GroupSetup {
        Ungrouped,
        BothInSameGroup,
        SourceGroupedWithoutTarget,
        TargetGroupedWithoutSource,
        SeparateGroups,
    }

    type OrgPlan = Option<(&'static str, &'static str)>;
    let org_cases: [(&str, OrgPlan, OrgPlan, bool); 5] = [
        (
            "two personal plans",
            Some(("org-personal-a", "claude_max")),
            Some(("org-personal-b", "claude_max")),
            true,
        ),
        (
            "same company org",
            Some(("org-team-a", "claude_team")),
            Some(("org-team-a", "claude_team")),
            true,
        ),
        (
            "two company orgs",
            Some(("org-team-a", "claude_team")),
            Some(("org-team-b", "claude_enterprise")),
            false,
        ),
        (
            "personal to company",
            Some(("org-personal-a", "claude_max")),
            Some(("org-team-a", "claude_team")),
            false,
        ),
        (
            "unknown plan to personal",
            Some(("org-console", "api_console")),
            Some(("org-personal-b", "claude_pro")),
            false,
        ),
    ];

    let group_cases = [
        ("ungrouped", GroupSetup::Ungrouped),
        ("same group", GroupSetup::BothInSameGroup),
        (
            "source grouped without target",
            GroupSetup::SourceGroupedWithoutTarget,
        ),
        (
            "target grouped without source",
            GroupSetup::TargetGroupedWithoutSource,
        ),
        ("separate groups", GroupSetup::SeparateGroups),
    ];

    for failure_detail in ["usage_limit", "authentication_failed"] {
        for (group_name, group_setup) in group_cases {
            for (org_name, source_login, target_login, ungrouped_moves) in org_cases {
                let label = format!("failure={failure_detail} group={group_name} org={org_name}");
                let (_root, state, runtime, agent_id) = recovery_pool_fixture_on(
                    "claude",
                    None,
                    &["other"],
                    &[],
                    |state, home| {
                        logins_signed_in(state, home);
                        for (directory, login) in
                            [(None, source_login), (Some("claude-other"), target_login)]
                        {
                            if let Some((organization, plan)) = login {
                                write_provider_login(home, "claude", directory, organization, plan);
                            }
                        }
                        false
                    },
                    None,
                )
                .await;
                if failure_detail != "usage_limit" {
                    // Replace the default usage_limit failure with a fresh
                    // authentication_failed turn on a new item so signed-out
                    // recovery runs the same table.
                    let binding = state
                        .store
                        .agent_interaction_for_agent(&agent_id)
                        .await
                        .unwrap()
                        .unwrap();
                    let service = AgentConversationService::new(Arc::clone(&state.store));
                    let failed_at = now_ms().unwrap() + 10;
                    let turn_id = dure_app::AgentTurnIdV1::new("signed-out-turn").unwrap();
                    let client_id =
                        dure_app::AgentClientMessageIdV1::new("signed-out-input").unwrap();
                    state
                        .store
                        .record_agent_turn_intent(
                            &AgentStartTurnIntentV1 {
                                schema_version: 1,
                                interaction_session_id: binding.interaction_session_id.clone(),
                                runtime: binding.runtime.clone(),
                                turn_id: turn_id.clone(),
                                client_message_id: client_id.clone(),
                                input: "Continue work".into(),
                                requested_at_ms: failed_at,
                            },
                            None,
                        )
                        .await
                        .unwrap();
                    service
                        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
                            schema_version: 1,
                            interaction_session_id: binding.interaction_session_id,
                            event: dure_app::AgentProviderEventIdentityV1 {
                                runtime: binding.runtime,
                                sequence: 2,
                            },
                            source_fingerprint: "signed-out-fixture".into(),
                            recorded_at_ms: failed_at,
                            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                                item: dure_app::AgentTimelineItemDraftV1 {
                                    item_id: dure_app::AgentTimelineItemIdV1::new(
                                        "signed-out-failure",
                                    )
                                    .unwrap(),
                                    turn_id: Some(turn_id),
                                    client_message_id: Some(client_id),
                                    provider_message_id: None,
                                    body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                                        state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                                        detail: Some(failure_detail.into()),
                                    },
                                    created_at_ms: failed_at,
                                },
                            }],
                        })
                        .await
                        .unwrap();
                }
                let groups = match group_setup {
                    GroupSetup::Ungrouped => Vec::new(),
                    GroupSetup::BothInSameGroup => vec![dure_app::ProviderRecoveryGroupV1 {
                        name: "Shared".into(),
                        accounts: vec!["default".into(), "other".into()],
                    }],
                    GroupSetup::SourceGroupedWithoutTarget => {
                        vec![dure_app::ProviderRecoveryGroupV1 {
                            name: "Org X".into(),
                            accounts: vec!["default".into(), "backup".into()],
                        }]
                    }
                    GroupSetup::TargetGroupedWithoutSource => {
                        vec![dure_app::ProviderRecoveryGroupV1 {
                            name: "Org Y".into(),
                            accounts: vec!["other".into(), "backup".into()],
                        }]
                    }
                    GroupSetup::SeparateGroups => vec![
                        dure_app::ProviderRecoveryGroupV1 {
                            name: "Org X".into(),
                            accounts: vec!["default".into(), "backup-x".into()],
                        },
                        dure_app::ProviderRecoveryGroupV1 {
                            name: "Org Y".into(),
                            accounts: vec!["other".into(), "backup-y".into()],
                        },
                    ],
                };
                if !groups.is_empty() {
                    let policy = state
                        .store
                        .provider_recovery_policy(&ProviderIdV1::new("claude").unwrap())
                        .await
                        .unwrap()
                        .unwrap();
                    state
                        .store
                        .put_provider_recovery_policy(
                            &ProviderRecoveryPolicyPutV1 {
                                schema_version: 1,
                                provider_id: policy.provider_id,
                                expected_revision: policy.revision,
                                idempotency_key: "set-groups".into(),
                                enabled: true,
                                accounts: policy.accounts,
                                continue_after_reset: false,
                                groups,
                                go_on_with: None,
                                terminals_go_on_with: None,
                            },
                            policy.updated_at_ms,
                        )
                        .await
                        .unwrap();
                }

                let expected_moves = match group_setup {
                    GroupSetup::Ungrouped => ungrouped_moves,
                    GroupSetup::BothInSameGroup => true,
                    GroupSetup::SourceGroupedWithoutTarget
                    | GroupSetup::TargetGroupedWithoutSource
                    | GroupSetup::SeparateGroups => false,
                };
                let expected_held = match group_setup {
                    GroupSetup::Ungrouped if !ungrouped_moves => Some("other_organization"),
                    GroupSetup::SourceGroupedWithoutTarget
                    | GroupSetup::TargetGroupedWithoutSource
                    | GroupSetup::SeparateGroups => Some("outside_group"),
                    _ => None,
                };

                let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
                let read = request_over_test_connection(
                    Arc::clone(&state),
                    "agent_recovery.read",
                    "account_recovery.v1",
                    json!({ "schemaVersion": 1, "agentId": agent_id }),
                )
                .await;

                if expected_moves {
                    assert_eq!(
                        advanced,
                        Ok(crate::agent_recovery::AgentRecoveryHoldV1::Owned),
                        "{label}: {read}"
                    );
                    assert_eq!(
                        selected_reference(&state, &agent_id).await,
                        "other",
                        "{label}"
                    );
                    assert!(read["result"].get("held").is_none(), "{label}: {read}");
                } else {
                    assert_eq!(
                        advanced,
                        Err("agent_recovery_accounts_exhausted"),
                        "{label}: {read}"
                    );
                    assert_eq!(
                        selected_reference(&state, &agent_id).await,
                        "default",
                        "{label}"
                    );
                    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0, "{label}");
                    assert_eq!(
                        read["result"]["held"].as_str(),
                        expected_held,
                        "{label}: {read}"
                    );
                    if expected_held == Some("outside_group") {
                        assert_eq!(
                            read["result"]["heldDetail"]["refused"][0]["reason"],
                            "Shared account other isn't in a group with default.",
                            "{label}: {read}"
                        );
                    }
                }
            }
        }
    }
}

/// Reproduces #4643 end to end: A (personal Max) is grouped with B (off the
/// recovery list) and D (signed out), while C (personal Max, unrelated org) is
/// on the recovery list. `provider_recovery.put` warns about B; recovery never
/// moves A to C, reports `held: "outside_group"` with C's one-sentence refusal
/// and what B and D each need; and `agent_spawn_preview::candidate` respects
/// the group boundary in both directions.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_group_stopped_reports_what_each_group_account_needs_and_put_warns() {
    let (_root, state, runtime, agent_id) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-c", "acc-d", "acc-e"],
        &[],
        |state, home| {
            state.credential_profiles = Arc::new(
                provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                    home.to_path_buf(),
                    Arc::clone(&state.store),
                    Arc::new(SignedOutProfiles {
                        signed_out: vec!["claude-acc-d".into()],
                        delegate:
                            provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                                home.to_path_buf(),
                                Some(home.to_path_buf()),
                            ),
                    }),
                ),
            );
            write_provider_login(home, "claude", None, "org-personal-a", "claude_max");
            write_provider_login(
                home,
                "claude",
                Some("claude-acc-c"),
                "org-personal-c",
                "claude_max",
            );
            write_provider_login(
                home,
                "claude",
                Some("claude-acc-d"),
                "org-personal-d",
                "claude_max",
            );
            write_provider_login(
                home,
                "claude",
                Some("claude-acc-e"),
                "org-personal-e",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;
    // Mark acc-e as full via stored usage telemetry (`provider_recovery_usage`);
    // acc-d is marked signed out by `SignedOutProfiles` above.
    let policy = state
        .store
        .provider_recovery_policy(&ProviderIdV1::new("claude").unwrap())
        .await
        .unwrap()
        .unwrap();
    let acc_e = policy
        .accounts
        .iter()
        .find(|a| a.profile.reference_id == "acc-e")
        .unwrap()
        .clone();
    state
        .store
        .observe_provider_recovery_usage(&dure_app::ProviderRecoveryUsageV1 {
            profile: acc_e.profile.clone(),
            used_percent: Some(100.0),
            observed_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    // Save policy via provider_recovery.put with group naming unlisted acc-b
    // alongside default, acc-d and acc-e -> must return a warning naming acc-b.
    let put = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.put",
        "account_recovery.boundary.v1",
        json!({
            "schemaVersion": 1,
            "providerId": "claude",
            "expectedRevision": policy.revision,
            "idempotencyKey": "group-with-unlisted-b",
            "enabled": true,
            "accounts": policy.accounts,
            "groups": [{
                "name": "Org X",
                "accounts": ["default", "acc-b", "acc-d", "acc-e"]
            }]
        }),
    )
    .await;
    assert_eq!(put["kind"], "dure.backend.response", "{put}");
    let warnings = put["result"]["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{put}");
    assert!(
        warnings[0].as_str().unwrap().contains("acc-b")
            && warnings[0].as_str().unwrap().contains("Org X"),
        "{put}"
    );

    // Advance recovery: acc-c is outside the group; acc-d is signed out;
    // acc-e is full; acc-b is off the recovery list -> must stop without
    // moving to acc-c.
    let advanced = crate::agent_recovery::advance(&state, &agent_id).await;
    assert!(advanced.is_err(), "{advanced:?}");
    assert_eq!(selected_reference(&state, &agent_id).await, "default");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);

    let read = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.read",
        "account_recovery.v1",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await;
    assert_eq!(read["result"]["held"], "outside_group", "{read}");
    assert_eq!(
        read["result"]["heldDetail"]["refused"],
        json!([{
            "account": "Shared account acc-c",
            "reason": "Shared account acc-c isn't in a group with default."
        }]),
        "{read}"
    );
    assert_eq!(
        read["result"]["heldDetail"]["groupAccounts"],
        json!([
            { "accountId": "acc-b", "account": "acc-b", "needs": "not_listed" },
            { "accountId": "acc-d", "account": "Shared account acc-d", "needs": "signed_out" },
            { "accountId": "acc-e", "account": "Shared account acc-e", "needs": "full" }
        ]),
        "{read}"
    );

    // Automatic account choice (`agent_spawn_preview::candidate`) obeys the
    // group boundary in both directions: default never gets acc-c.
    let now = now_ms().unwrap();
    let from_default = crate::agent_spawn_preview::candidate(
        &state,
        &ProviderIdV1::new("claude").unwrap(),
        &AgentExecutionProfileV1::ProviderDefault,
        None,
        now,
        crate::agent_spawn_preview::Need::Move {
            agent: &agent_id,
            limit: None,
            offered: None,
            terminal: false,
        },
    )
    .await;
    assert_eq!(from_default, None);
}

/// With two accounts in a recovery group (`default`, `acc-b`) and one outside
/// (`acc-c`, listed first), a failed read of registered accounts during the
/// first recovery pass leaves no stop, no `unusable_targets`, and no started
/// move on the attempt, returns an owed `agent_recovery_store_failed` from
/// `continuation::advance` (for both Chats and terminal agents) while still
/// letting queued human input go first, returns `None` from both
/// `agent_spawn_preview::candidate` paths, and moves to `acc-b` once the
/// accounts can be read again (#4643).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn recovery_group_unreadable_accounts_retries_cleanly_without_poisoning_attempt() {
    let (root, mut state, runtime, agent_id) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-c", "acc-b"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_provider_login(home, "claude", None, "org-personal-a", "claude_max");
            write_provider_login(
                home,
                "claude",
                Some("claude-acc-c"),
                "org-personal-c",
                "claude_max",
            );
            write_provider_login(
                home,
                "claude",
                Some("claude-acc-b"),
                "org-personal-b",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;
    let provider = ProviderIdV1::new("claude").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy.revision,
                idempotency_key: "group-default-and-b".into(),
                enabled: true,
                accounts: policy.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Org X".into(),
                    accounts: vec!["default".into(), "acc-b".into()],
                }],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            policy.updated_at_ms,
        )
        .await
        .unwrap();

    // Point `credential_profiles` at a store whose `provider_credential_profiles`
    // table cannot be read for pass 1, while keeping the real store intact so
    // recovery reaches `observe_pool` / `observe_recovery_pool`.
    let broken_path = root.path().join("broken-profiles.sqlite");
    let broken_store = Arc::new(SqliteDomainStore::open(&broken_path).await.unwrap());
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&broken_path);
    let mut conn = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&options)
        .await
        .unwrap();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("DROP TABLE provider_credential_profiles")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let readable_profiles = Arc::clone(&state.credential_profiles);
    let home_path = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .to_path_buf();
    Arc::get_mut(&mut state)
        .expect("sole fixture state owner")
        .credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            home_path.clone(),
            Arc::clone(&broken_store),
            Arc::new(SignedOutProfiles {
                signed_out: Vec::new(),
                delegate:
                    provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        home_path.clone(),
                        Some(home_path),
                    ),
            }),
        ),
    );

    // `agent_spawn_preview::candidate` (direct `observe_recovery_pool` path)
    // and `observe_pool` both refuse to offer a candidate.
    let now = now_ms().unwrap();
    let policy_now = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        crate::agent_recovery::observe_pool(
            &state,
            &policy_now,
            (&policy_now, &AgentExecutionProfileV1::ProviderDefault),
            None,
            now,
            false,
            &dure_app::EffectiveAccountSetV1::Unrestricted,
        )
        .await
        .unwrap_err(),
        "agent_recovery_store_failed"
    );
    assert_eq!(
        crate::agent_spawn_preview::candidate(
            &state,
            &provider,
            &AgentExecutionProfileV1::ProviderDefault,
            None,
            now,
            crate::agent_spawn_preview::Need::Move {
                agent: &agent_id,
                limit: None,
                offered: None,
                terminal: false,
            },
        )
        .await,
        None
    );
    let limit = crate::provider_login_observation::LaunchLimit {
        window: "5h",
        scope: None,
        identity: None,
        resets_at_ms: now + 60_000,
    };
    assert_eq!(
        crate::agent_spawn_preview::candidate(
            &state,
            &provider,
            &AgentExecutionProfileV1::ProviderDefault,
            None,
            now,
            crate::agent_spawn_preview::Need::Move {
                agent: &agent_id,
                limit: Some((&limit, &[])),
                offered: None,
                terminal: false,
            },
        )
        .await,
        None
    );

    // Pass 1: recovery fails with an owed `agent_recovery_store_failed` so the
    // continuation loop retries it; nothing is stopped or marked unusable, and
    // no target transition starts.
    assert_eq!(
        crate::agent_conversation::continuation::advance(&state, &agent_id, None).await,
        Err(crate::agent_conversation::continuation::Stalled::owed(
            "agent_recovery_store_failed"
        ))
    );
    let first_pass = recovery_record(&state, &agent_id).await;
    assert_eq!(first_pass.stopped, None);
    assert!(first_pass.unusable_targets.is_empty());
    assert!(first_pass.other_organization_targets.is_empty());
    let (op_id, _) = agent_runtime_transition_identity(&first_pass.attempt_id).unwrap();
    assert_eq!(
        state.store.agent_runtime_transition(&op_id).await.unwrap(),
        None
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(selected_reference(&state, &agent_id).await, "default");

    // Pass 2: accounts can be read again -> recovery moves the agent to `acc-b`
    // (the other account of its group, never `acc-c`).
    Arc::get_mut(&mut state)
        .expect("sole fixture state owner")
        .credential_profiles = readable_profiles;
    assert_eq!(
        crate::agent_conversation::continuation::advance(&state, &agent_id, None).await,
        Ok(None)
    );
    assert_eq!(selected_reference(&state, &agent_id).await, "acc-b");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);

    // Terminal agents also receive an owed `agent_recovery_store_failed` when
    // recovery hits a store failure, and queued human input on a Chat still
    // goes before an owed recovery store failure.
    let (_root2, mut chat_state, chat_runtime, chat_agent) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-c", "acc-b"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            false
        },
        None,
    )
    .await;
    let chat_policy = chat_state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    chat_state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: chat_policy.revision,
                idempotency_key: "group-chat-queued".into(),
                enabled: true,
                accounts: chat_policy.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Org X".into(),
                    accounts: vec!["default".into(), "acc-b".into()],
                }],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            chat_policy.updated_at_ms,
        )
        .await
        .unwrap();
    let chat_home = chat_state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .to_path_buf();
    Arc::get_mut(&mut chat_state)
        .expect("sole fixture state owner")
        .credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            chat_home.clone(),
            Arc::clone(&broken_store),
            Arc::new(SignedOutProfiles {
                signed_out: Vec::new(),
                delegate:
                    provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        chat_home.clone(),
                        Some(chat_home),
                    ),
            }),
        ),
    );
    let chat_binding = chat_state
        .store
        .agent_interaction_for_agent(&chat_agent)
        .await
        .unwrap()
        .unwrap();
    chat_state
        .store
        .enqueue_agent_turn(
            &AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: chat_binding.interaction_session_id.clone(),
                runtime: chat_binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("human-turn-1").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("human-msg-1").unwrap(),
                input: "Human message goes first".into(),
                requested_at_ms: now + 1,
            },
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .unwrap();
    assert_eq!(
        crate::agent_conversation::continuation::advance(&chat_state, &chat_agent, None).await,
        Ok(None)
    );
    assert_eq!(
        chat_runtime
            .commands
            .inputs
            .lock()
            .unwrap()
            .last()
            .map(|input| input.input.as_str()),
        Some("Human message goes first")
    );

    // A terminal agent (no interaction binding) gets an owed retry on
    // `agent_recovery_store_failed`.
    let (_term_root, mut term_state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut term_state);
    let term_agent = AgentIdV1::new("terminal-store-fail-agent").unwrap();
    term_state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: term_agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider,
            display_name: "Terminal".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let term_options =
        sqlx::sqlite::SqliteConnectOptions::new().filename(term_state.store.database_path());
    let mut term_conn = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&term_options)
        .await
        .unwrap();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut term_conn)
        .await
        .unwrap();
    sqlx::query("DROP TABLE agent_recoveries")
        .execute(&mut term_conn)
        .await
        .unwrap();
    sqlx::Connection::close(term_conn).await.unwrap();
    assert_eq!(
        crate::agent_conversation::continuation::advance(&term_state, &term_agent, None).await,
        Err(crate::agent_conversation::continuation::Stalled::owed(
            "agent_recovery_store_failed"
        ))
    );
}

/// A pinned agent stays on its account at its limit: it waits for the
/// reported reset when the policy continues after one, and otherwise stops,
/// saying it was kept there. A pin set after the attempt chose a target
/// still keeps it, since the target is checked again before the move.
#[tokio::test]
async fn a_pinned_agent_waits_on_its_own_account_instead_of_moving() {
    let pin = |state: &Arc<ServiceState>, agent_id: &AgentIdV1, pinned: Option<bool>| {
        let operation = if pinned.is_some() {
            "agent_recovery.pin.put"
        } else {
            "agent_recovery.pin.get"
        };
        let mut body = json!({ "schemaVersion": 1, "agentId": agent_id });
        if let Some(pinned) = pinned {
            body["pinned"] = json!(pinned);
        }
        request_over_test_connection(
            Arc::clone(state),
            operation,
            "account_recovery.boundary.v1",
            body,
        )
    };
    let read = |state: &Arc<ServiceState>, agent_id: &AgentIdV1| {
        request_over_test_connection(
            Arc::clone(state),
            "agent_recovery.read",
            "account_recovery.v1",
            json!({ "schemaVersion": 1, "agentId": agent_id }),
        )
    };

    // Pinned before the limit, with continuing after a reset on: it waits.
    let reset_at_ms = now_ms().unwrap() + 60 * 60 * 1000;
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture_with(&["other"], &[], |_, _| false, Some(reset_at_ms)).await;
    let pinned = pin(&state, &agent_id, Some(true)).await;
    assert_eq!(pinned["result"]["pinned"], true, "{pinned}");
    assert!(pinned["result"]["pinnedAtMs"].is_i64(), "{pinned}");
    assert_eq!(pinned["result"]["kept"], "pinned", "{pinned}");
    let hold = crate::agent_recovery::advance(&state, &agent_id).await;
    assert!(
        matches!(
            hold,
            Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(_))
        ),
        "{hold:?}"
    );
    let record = recovery_record(&state, &agent_id).await;
    assert!(record.pinned);
    assert_eq!(record.target, None);
    assert_eq!(read(&state, &agent_id).await["result"]["held"], "pinned");
    // Every client's list of waits says why this one stays.
    let waits = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(
        waits["result"]["held"],
        json!([{ "agentId": agent_id, "held": "pinned" }]),
        "{waits}"
    );
    assert_eq!(waits["result"]["pinned"], json!([agent_id]), "{waits}");
    assert_eq!(waits["result"]["kept"], json!([agent_id]), "{waits}");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(selected_reference(&state, &agent_id).await, "default");

    // Pinned after the attempt chose a target, with no reset to wait for.
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture(&["other"], &[], |_, _| false).await;
    let prepared = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prepared.target().unwrap().profile.reference_id, "other");
    let unchosen = pin(&state, &agent_id, None).await;
    assert_eq!(unchosen["result"]["pinned"], false, "{unchosen}");
    // The provider's own login shares the listed accounts.
    assert!(unchosen["result"].get("kept").is_none(), "{unchosen}");
    pin(&state, &agent_id, Some(true)).await;
    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_accounts_exhausted")
    );
    let record = recovery_record(&state, &agent_id).await;
    assert!(record.pinned);
    assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    assert_eq!(read(&state, &agent_id).await["result"]["held"], "pinned");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(selected_reference(&state, &agent_id).await, "default");

    // Unpinned, the agent's next failure may move again.
    let unpinned = pin(&state, &agent_id, Some(false)).await;
    assert_eq!(unpinned["result"]["pinned"], false, "{unpinned}");
    assert!(unpinned["result"]["pinnedAtMs"].is_null(), "{unpinned}");
    assert!(unpinned["result"].get("kept").is_none(), "{unpinned}");
    // And no list names it any more.
    let waits = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(waits["result"]["pinned"], json!([]), "{waits}");
    assert_eq!(waits["result"]["kept"], json!([]), "{waits}");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn launch_account_uses_the_most_room_within_recovery_and_replays_the_plan() {
    let accounts = [
        "work",
        "busy",
        "home",
        "unknown",
        "company",
        "expired",
        "stale",
        "unconfirmed",
        "blocked",
    ];
    let now = now_ms().unwrap() / 1000;
    let limit = json!({"window":"weekly", "resetsAtMs":(now+6000)*1000});
    let (_root, state, _, _) = recovery_pool_fixture(&accounts, &[], |_, home| {
        write_provider_login(home, "codex", Some("codex-company"), "business", "team");
        // A populated local sessions folder prevents the shared launch link.
        let sessions = home.join("accounts/codex-blocked/sessions");
        fs::create_dir(&sessions).unwrap();
        fs::write(sessions.join("retained"), b"local").unwrap();
        let reading = |id: &str, short: f64, weekly: f64| {
            let at = now - if id == "stale" { 1900 } else { 60 };
            json!({"credentialId":id, "capturedAt":at, "attemptedAt":at, "error":null,
                "rateLimits":[{"limitId":"codex", "usedPercent":short, "resetsAt":now+600,
                    "usedPercentWeekly":weekly, "weeklyResetsAt":now+6000}]})
        };
        fs::write(home.join("codex-usage-snapshots.json"), json!({"schemaVersion":1, "snapshots":[
            reading("work", 5.0, 100.0), reading("busy", 1.0, 80.0), reading("home", 40.0, 30.0),
            reading("unconfirmed", 1.0, 1.0), reading("blocked", 1.0, 1.0), reading("company", 2.0, 2.0), reading("stale", 3.0, 3.0),
            {"credentialId":"expired", "capturedAt":null, "attemptedAt":now-10,
                "error":"codex_usage_not_signed_in", "rateLimits":[]}
        ]}).to_string()).unwrap();
        false
    })
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let policy = state
        .store
        .provider_recovery_policy(&ProviderIdV1::new("codex").unwrap())
        .await
        .unwrap()
        .unwrap();
    // The newer reading from home supersedes a full window on file.
    let home = policy
        .accounts
        .iter()
        .find(|account| account.profile.reference_id == "home")
        .unwrap();
    state
        .store
        .observe_provider_recovery_usage(&dure_app::ProviderRecoveryUsageV1 {
            profile: home.profile.clone(),
            used_percent: Some(100.0),
            observed_at_ms: now_ms().unwrap() - 120_000,
        })
        .await
        .unwrap();
    let login = |id: &str| {
        policy
            .accounts
            .iter()
            .find(|account| account.profile.reference_id == id)
            .unwrap()
            .execution_profile()
    };
    let start = |key: &str, id: &str, choice: &str| {
        let mut wire = orchestration_backend_request(&state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            "agent_spawn.account_choice.v1".into(),
        ];
        wire.body = json!({"schemaVersion":1, "idempotencyKey":key, "note":"Describe the changes",
                "providerId":"codex", "place":{"kind":"project", "projectId":"child-result-project"},
                "worktree":{"kind":"project_root"}, "prepareOnly":true,
                "executionProfile":login(id), "accountChoice":choice});
        wire
    };
    let preview = async |key: &str, id: &str, choice: &str| {
        let result = dispatch(&state, &start(key, id, choice)).await.unwrap();
        (
            result["receipt"]["plan"]["request"]["executionProfile"].clone(),
            result["accountNotice"].clone(),
        )
    };
    assert_eq!(
        preview("fixed", "work", "fixed").await,
        (
            json!(login("work")),
            json!({"reason":"limit", "limit":limit,"alternative":"home"})
        )
    );
    // A retry of a prepared but unstarted Run still warns.
    assert_eq!(
        preview("fixed", "work", "fixed").await,
        (
            json!(login("work")),
            json!({"reason":"limit", "limit":limit})
        )
    );
    assert_eq!(
        preview("room", "busy", "app_selected").await,
        (json!(login("busy")), Value::Null)
    );
    assert_eq!(
        preview("limited", "work", "app_selected").await,
        (
            json!(login("home")),
            json!({"reason":"limit", "limit":limit})
        )
    );
    let restrict = async |key: &str, revision, ids: &[&str]| {
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: policy.provider_id.clone(),
                    expected_revision: revision,
                    idempotency_key: key.into(),
                    enabled: true,
                    accounts: policy
                        .accounts
                        .iter()
                        .filter(|account| ids.contains(&account.profile.reference_id.as_str()))
                        .cloned()
                        .collect(),
                    continue_after_reset: false,
                    groups: vec![],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                now_ms().unwrap(),
            )
            .await
            .unwrap()
    };
    // An eligible alternative must not bypass an existing refusal on work.
    let sessions = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts/codex-work/sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(sessions.join("own"), b"keep").unwrap();
    let blocked = dispatch(&state, &start("blocked", "work", "app_selected"))
        .await
        .unwrap_err();
    assert_eq!(blocked.code, "credential_overlay_wrong_type");
    fs::remove_file(sessions.join("own")).unwrap();
    // Home has more room, but was taken off the list.
    let listed = restrict("reserve-home", policy.revision, &["work", "busy"]).await;
    assert_eq!(
        preview("reserved", "work", "app_selected").await,
        (
            json!(login("busy")),
            json!({"reason":"limit", "limit":limit})
        )
    );
    restrict("leave-work", listed.revision, &["work"]).await;
    assert_eq!(
        preview("no-room", "work", "app_selected").await,
        (
            json!(login("work")),
            json!({"reason":"limit", "limit":limit})
        )
    );
    assert_eq!(
        preview("limited", "work", "app_selected").await,
        (json!(login("home")), json!({"reason":"planned"}))
    );
}

/// Nobody picked the account: the week that would be lost first is used
/// first, though the selected account has room. A picked account stays, and
/// so does the selected one for a client that can't say why it changed.
#[tokio::test]
async fn a_new_agent_nobody_picked_an_account_for_takes_the_week_that_ends_first() {
    let now = now_ms().unwrap() / 1000;
    let accounts = ["work", "home", "unread"];
    let (_root, state, _, _) = recovery_pool_fixture(&accounts, &[], |state, home| {
        logins_signed_in(state, home);
        // The short window is the fuller one, and the line is about the week.
        let reading = |id: &str, weekly: f64, hours: i64| {
            json!({"credentialId":id, "capturedAt":now-60, "attemptedAt":now-60, "error":null,
                "rateLimits":[{"limitId":"codex", "usedPercent":30.0, "resetsAt":now+600,
                    "usedPercentWeekly":weekly, "weeklyResetsAt":now+hours*3600}]})
        };
        fs::write(
            home.join("codex-usage-snapshots.json"),
            json!({"schemaVersion":1, "snapshots":[
                reading("work", 5.0, 160), reading("home", 20.0, 22)
            ]})
            .to_string(),
        )
        .unwrap();
        false
    })
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let provider = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let login = |id: &str| {
        let account = policy
            .accounts
            .iter()
            .find(|account| account.profile.reference_id == id);
        json!(account.unwrap().execution_profile())
    };
    let preview = async |key: &str, id: &str, choice: &str| {
        let version = if choice == "automatic" { "v3" } else { "v1" };
        let mut wire = orchestration_backend_request(&state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            format!("agent_spawn.account_choice.{version}"),
        ];
        wire.body = json!({"schemaVersion":1, "idempotencyKey":key, "note":"Describe the changes",
            "providerId":"codex", "place":{"kind":"project", "projectId":"child-result-project"},
            "worktree":{"kind":"project_root"}, "prepareOnly":true,
            "executionProfile":login(id), "accountChoice":choice});
        let result = dispatch(&state, &wire).await.unwrap();
        (
            result["receipt"]["plan"]["request"]["executionProfile"].clone(),
            result["accountNotice"].clone(),
        )
    };
    for choice in ["fixed", "app_selected"] {
        assert_eq!(
            preview(choice, "work", choice).await,
            (login("work"), Value::Null)
        );
    }
    assert_eq!(
        preview("unpicked", "work", "automatic").await,
        (
            login("home"),
            json!({"reason":"first", "leftPercent":80, "resetsAtMs":(now+22*3600)*1000})
        )
    );
    assert_eq!(
        preview("unpicked", "work", "automatic").await,
        (login("home"), json!({"reason":"planned"}))
    );
    // The selected account can be the first one itself, and one that nobody
    // read lately can't be weighed: both stay.
    for id in ["home", "unread"] {
        assert_eq!(
            preview(&format!("stays-{id}"), id, "automatic").await,
            (login(id), Value::Null)
        );
    }
    // A start from the phone that names no account has none to weigh against
    // the list, and one that names the system login keeps it.
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let system = json!({"kind":"provider_default"});
    let from_phone = async |key: &str, named: Option<&Value>| {
        let mut body = json!({"schemaVersion":1, "idempotencyKey":key, "providerId":"codex",
            "note":"Describe the changes", "worktree":{"kind":"project_root"}, "prepareOnly":true,
            "place":{"kind":"project", "projectId":"child-result-project"}});
        if let Some(named) = named {
            body["executionProfile"] = named.clone();
        }
        let phone = crate::agent_start::Source::Phone;
        let result = crate::agent_start::start(&state, &authority, phone, &body)
            .await
            .unwrap();
        (
            result["receipt"]["plan"]["request"]["executionProfile"].clone(),
            result["accountNotice"]["reason"].clone(),
            result["accountNotice"]["name"].clone(),
        )
    };
    assert_eq!(
        from_phone("phone", None).await,
        (login("home"), json!("first"), json!("home"))
    );
    assert_eq!(
        from_phone("phone", None).await,
        (login("home"), json!("planned"), json!("home"))
    );
    // Signed in to the account that comes first, the system login is it.
    let home = state.descriptor.database_path.parent().unwrap();
    write_provider_login(home, "codex", None, "personal-home", "plus");
    assert_eq!(
        from_phone("phone-own", None).await,
        (system.clone(), Value::Null, Value::Null)
    );
    assert_eq!(
        from_phone("phone-system", Some(&system)).await,
        (system.clone(), Value::Null, Value::Null)
    );
    // An account taken off the list is never used, nor left by itself.
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider,
                expected_revision: policy.revision,
                idempotency_key: "only-work".into(),
                enabled: true,
                accounts: policy.accounts[..1].to_vec(),
                continue_after_reset: false,
                groups: vec![],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    for id in ["work", "home"] {
        assert_eq!(
            preview(&format!("listed-{id}"), id, "automatic").await,
            (login(id), Value::Null)
        );
    }
}

/// An automatic start whose selected account folder holds conflicting own
/// entries skips that folder for an eligible signed-in account instead of
/// failing before selection (#5218). Fixed and exhausted-pool refusals still
/// fail without recording a Run, naming any eligible alternative in `details`.
#[cfg(unix)]
#[tokio::test]
async fn a_new_agent_with_automatic_account_choice_skips_an_occupied_account_folder() {
    use dure_app::AgentSpawnJournalStore as _;
    let now = now_ms().unwrap() / 1000;
    let accounts = ["work", "home", "same", "corp"];
    let (_root, state, _, _) = recovery_pool_fixture(&accounts, &[], |state, home| {
        logins_signed_in(state, home);
        // `same` is a separate clean folder signed in to the same Codex
        // provider account as `work`; `corp` belongs to a company org.
        write_provider_login(home, "codex", Some("codex-same"), "personal-work", "plus");
        write_provider_login(home, "codex", Some("codex-corp"), "company-corp", "team");
        false
    })
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let home_dir = state.descriptor.database_path.parent().unwrap();
    let provider = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let login = |id: &str| {
        policy
            .accounts
            .iter()
            .find(|account| account.profile.reference_id == id)
            .unwrap()
            .execution_profile()
    };
    let set_policy = async |key: &str, revision, ids: &[&str]| {
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: provider.clone(),
                    expected_revision: revision,
                    idempotency_key: key.into(),
                    enabled: true,
                    accounts: policy
                        .accounts
                        .iter()
                        .filter(|account| ids.contains(&account.profile.reference_id.as_str()))
                        .cloned()
                        .collect(),
                    continue_after_reset: false,
                    groups: vec![],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                now_ms().unwrap(),
            )
            .await
            .unwrap()
    };
    let write_usage = |snapshots: Value| {
        fs::write(
            home_dir.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": snapshots}).to_string(),
        )
        .unwrap();
    };
    let reading = |id: &str, five_hour: f64, weekly: f64, hours: i64| {
        json!({
            "credentialId": id, "capturedAt": now - 60, "attemptedAt": now - 60, "error": null,
            "rateLimits": [{
                "limitId": "codex", "usedPercent": five_hour, "resetsAt": now + 600,
                "usedPercentWeekly": weekly, "weeklyResetsAt": now + hours * 3600
            }]
        })
    };
    let start_wire = |key: &str, id: &str, choice: &str| {
        let version = if choice == "automatic" { "v3" } else { "v1" };
        let mut wire = orchestration_backend_request(&state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            format!("agent_spawn.account_choice.{version}"),
        ];
        wire.body = json!({
            "schemaVersion": 1, "idempotencyKey": key, "note": "Describe the changes",
            "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
            "worktree": {"kind": "project_root"}, "prepareOnly": true,
            "executionProfile": login(id), "accountChoice": choice
        });
        wire
    };

    // Populate `work`'s own `plugins` and `sessions` directories, matching the
    // conflict reported when a Codex account folder holds its own shared dirs.
    let work_dir = home_dir.join("accounts/codex-work");
    fs::create_dir_all(work_dir.join("plugins/store")).unwrap();
    fs::create_dir_all(work_dir.join("sessions/own")).unwrap();

    // 1. Automatic selection skips occupied `work` even when `work` has no
    // recent usage reading (the normal case when Codex's usage check fails on
    // a blocked folder), and starts on clean signed-in `home`.
    let listed = set_policy("work-and-home", policy.revision, &["work", "home"]).await;
    write_usage(json!([reading("home", 30.0, 20.0, 22)]));
    let skipped = dispatch(&state, &start_wire("auto-unread-work", "work", "automatic"))
        .await
        .unwrap();
    assert_eq!(
        skipped["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );
    assert_eq!(
        skipped["accountNotice"],
        json!({"reason": "first", "leftPercent": 80, "resetsAtMs": (now + 22 * 3600) * 1000})
    );

    // 2. Even if `work` has a cached reading whose week ends sooner than
    // `home`'s, automatic selection must not stay on occupied `work`.
    write_usage(json!([
        reading("work", 10.0, 5.0, 2),
        reading("home", 30.0, 20.0, 22)
    ]));
    let skipped_sooner = dispatch(&state, &start_wire("auto-sooner-work", "work", "automatic"))
        .await
        .unwrap();
    assert_eq!(
        skipped_sooner["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );

    // 3. Fixed selection keeps `work`, refuses with the occupied-folder check
    // and names both `details.accountId` (`work`) and `details.alternative`
    // (`home`) without recording a Run.
    let fixed_err = dispatch(&state, &start_wire("fixed-blocked", "work", "fixed"))
        .await
        .unwrap_err();
    assert_eq!(fixed_err.code, "credential_overlay_wrong_type");
    assert_eq!(fixed_err.disposition, BackendFailureDispositionV1::Terminal);
    assert!(
        fixed_err.message.contains("plugins and sessions"),
        "{}",
        fixed_err.message
    );
    assert_eq!(
        fixed_err.details,
        Some(json!({"accountId": "work", "alternative": "home"}))
    );
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key("fixed-blocked")
            .await
            .unwrap()
            .is_none()
    );

    // Legacy `agent_spawn.preview` also preserves `details.accountId` and
    // `details.alternative`.
    let mut legacy_wire = orchestration_backend_request(&state, "preview", "", Value::Null);
    legacy_wire.operation = "agent_spawn.preview".into();
    legacy_wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    legacy_wire.body = json!({
        "schemaVersion": 1, "idempotencyKey": "legacy-blocked", "projectId": "child-result-project",
        "providerId": "codex", "agentName": "demo", "worktree": {"kind": "project_root"},
        "executionProfile": login("work")
    });
    let legacy_err = dispatch(&state, &legacy_wire).await.unwrap_err();
    assert_eq!(legacy_err.code, "credential_overlay_wrong_type");
    assert_eq!(
        legacy_err.details,
        Some(json!({"accountId": "work", "alternative": "home"}))
    );

    // 4. Another clean folder signed in to the SAME provider account (`same`)
    // is eligible when `work` is only folder-blocked (not at a usage limit),
    // but NOT when `work` is at its usage limit.
    let listed = set_policy("work-and-same", listed.revision, &["work", "same"]).await;
    write_usage(json!([reading("same", 20.0, 10.0, 12)]));
    let same_account = dispatch(
        &state,
        &start_wire("auto-same-account", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        same_account["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("same"))
    );
    write_usage(json!([
        reading("work", 100.0, 20.0, 12),
        reading("same", 20.0, 10.0, 12)
    ]));
    let same_at_limit = dispatch(
        &state,
        &start_wire("auto-same-at-limit", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(same_at_limit.code, "credential_overlay_wrong_type");
    assert_eq!(same_at_limit.details, Some(json!({"accountId": "work"})));

    // 5. Organization boundary is preserved: automatic selection never crosses
    // from personal `work` to company `corp`, and refusal names no alternative.
    let listed = set_policy("work-and-corp", listed.revision, &["work", "corp"]).await;
    write_usage(json!([reading("corp", 10.0, 10.0, 10)]));
    let cross_org = dispatch(&state, &start_wire("auto-cross-org", "work", "automatic"))
        .await
        .unwrap_err();
    assert_eq!(cross_org.code, "credential_overlay_wrong_type");
    assert_eq!(cross_org.details, Some(json!({"accountId": "work"})));
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key("auto-cross-org")
            .await
            .unwrap()
            .is_none()
    );

    // 6. When no other eligible account is on the recovery list, automatic
    // selection refuses cleanly with no alternative and no recorded Run.
    set_policy("work-only", listed.revision, &["work"]).await;
    let alone = dispatch(&state, &start_wire("auto-alone", "work", "automatic"))
        .await
        .unwrap_err();
    assert_eq!(alone.code, "credential_overlay_wrong_type");
    assert_eq!(alone.details, Some(json!({"accountId": "work"})));
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key("auto-alone")
            .await
            .unwrap()
            .is_none()
    );

    // 7. When a previously planned key chose `home` (B) while the caller's
    // request named `work` (A), and `home`'s folder later becomes occupied
    // before launch, preview replay keeps the plan on `home` and starting or
    // applying the key refuses with `details.accountId == "home"` (the plan's
    // account, never `"work"`) without creating a workspace.
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    let home_dir_profile = home_dir.join("accounts/codex-home");
    fs::create_dir_all(home_dir_profile.join("sessions/own")).unwrap();
    let replayed_preview = dispatch(&state, &start_wire("auto-unread-work", "work", "automatic"))
        .await
        .unwrap();
    assert_eq!(
        replayed_preview["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );
    assert_eq!(
        replayed_preview["accountNotice"],
        json!({"reason": "planned"})
    );
    let mut apply_start = orchestration_backend_request(&state, "start", "", Value::Null);
    apply_start.operation = crate::agent_start::OPERATION.into();
    apply_start.expected.required_capabilities = vec![crate::agent_start::CAPABILITY.into()];
    apply_start.body = json!({
        "schemaVersion": 1, "idempotencyKey": "auto-unread-work", "note": "Describe the changes",
        "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
        "worktree": {"kind": "project_root"}, "prepareOnly": false,
        "executionProfile": login("home")
    });
    let replayed_err = dispatch(&state, &apply_start).await.unwrap_err();
    assert_eq!(replayed_err.code, "credential_overlay_wrong_type");
    assert_eq!(
        replayed_err.disposition,
        BackendFailureDispositionV1::Terminal
    );
    assert!(
        replayed_err.message.contains("sessions"),
        "{}",
        replayed_err.message
    );
    assert_eq!(replayed_err.details, Some(json!({"accountId": "home"})));
    // Starting the same key from a phone request (which names no account) also
    // adopts the planned `home` profile and refuses with `details.accountId == "home"`.
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let phone_body = json!({
        "schemaVersion": 1, "idempotencyKey": "auto-unread-work", "note": "Describe the changes",
        "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
        "worktree": {"kind": "project_root"}, "prepareOnly": false
    });
    let phone_err = crate::agent_start::start(
        &state,
        &authority,
        crate::agent_start::Source::Phone,
        &phone_body,
    )
    .await
    .unwrap_err();
    assert_eq!(phone_err.code, "credential_overlay_wrong_type");
    assert_eq!(phone_err.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(phone_err.details, Some(json!({"accountId": "home"})));
    let planned_workspace_id =
        WorkspaceIdV1::new(skipped["receipt"]["plan"]["workspaceId"].as_str().unwrap()).unwrap();
    assert!(
        state
            .store
            .workspace(&planned_workspace_id)
            .await
            .unwrap()
            .is_none()
    );
}

/// Covers the remaining occupied-folder selection invariants (#5218):
/// wrong-target symlinks, SQLite-recorded exhaustion blocking `allow_own`,
/// signed-out `same` filtering, recovery groups, and single-pass weekly vs
/// 5h-only fallback handling.
#[cfg(unix)]
#[tokio::test]
async fn occupied_folder_selection_respects_store_limits_groups_wrong_target_and_weekly_fallback() {
    let now = now_ms().unwrap() / 1000;
    let accounts = ["work", "same", "short", "home", "corp"];
    let (_root, state, _, _) = recovery_pool_fixture(&accounts, &[], |state, home| {
        logins_signed_in(state, home);
        write_provider_login(home, "codex", Some("codex-same"), "personal-work", "plus");
        write_provider_login(home, "codex", Some("codex-corp"), "company-corp", "team");
        false
    })
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let home_dir = state.descriptor.database_path.parent().unwrap();
    let provider = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let account_of = |id: &str| {
        policy
            .accounts
            .iter()
            .find(|account| account.profile.reference_id == id)
            .unwrap()
            .clone()
    };
    let login = |id: &str| account_of(id).execution_profile();
    let set_policy = async |key: &str,
                            revision,
                            ids: &[&str],
                            groups: Vec<dure_app::ProviderRecoveryGroupV1>| {
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: provider.clone(),
                    expected_revision: revision,
                    idempotency_key: key.into(),
                    enabled: true,
                    accounts: policy
                        .accounts
                        .iter()
                        .filter(|account| ids.contains(&account.profile.reference_id.as_str()))
                        .cloned()
                        .collect(),
                    continue_after_reset: false,
                    groups,
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                now_ms().unwrap(),
            )
            .await
            .unwrap()
    };
    let write_usage = |snapshots: Value| {
        fs::write(
            home_dir.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": snapshots}).to_string(),
        )
        .unwrap();
    };
    let weekly_reading = |id: &str, five_hour: f64, weekly: f64, hours: i64| {
        json!({
            "credentialId": id, "capturedAt": now - 60, "attemptedAt": now - 60, "error": null,
            "rateLimits": [{
                "limitId": "codex", "usedPercent": five_hour, "resetsAt": now + 600,
                "usedPercentWeekly": weekly, "weeklyResetsAt": now + hours * 3600
            }]
        })
    };
    let five_hour_only = |id: &str, five_hour: f64| {
        json!({
            "credentialId": id, "capturedAt": now - 60, "attemptedAt": now - 60, "error": null,
            "rateLimits": [{
                "limitId": "codex", "usedPercent": five_hour, "resetsAt": now + 600
            }]
        })
    };
    let start_wire = |key: &str, id: &str, choice: &str| {
        let version = if choice == "automatic" { "v3" } else { "v1" };
        let mut wire = orchestration_backend_request(&state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            format!("agent_spawn.account_choice.{version}"),
        ];
        wire.body = json!({
            "schemaVersion": 1, "idempotencyKey": key, "note": "Describe the changes",
            "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
            "worktree": {"kind": "project_root"}, "prepareOnly": true,
            "executionProfile": login(id), "accountChoice": choice
        });
        wire
    };

    // 1. `credential_overlay_wrong_target` (foreign symlink) is skipped by
    // automatic selection and carries `details.alternative` on fixed refusal.
    let elsewhere = home_dir.join("elsewhere-sessions");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home_dir.join("accounts/codex-work/sessions")).unwrap();

    let listed = set_policy("wrong-target", policy.revision, &["work", "home"], vec![]).await;
    write_usage(json!([weekly_reading("home", 20.0, 25.0, 18)]));
    let skipped = dispatch(
        &state,
        &start_wire("wrong-target-auto", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        skipped["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );
    let fixed_wrong_target = dispatch(&state, &start_wire("wrong-target-fixed", "work", "fixed"))
        .await
        .unwrap_err();
    assert_eq!(fixed_wrong_target.code, "credential_overlay_wrong_target");
    assert_eq!(
        fixed_wrong_target.details,
        Some(json!({"accountId": "work", "alternative": "home"}))
    );

    // 2. Single-pass `require_week`: skip a 5h-only candidate (`short`) to
    // select a weekly candidate (`home`), and when only `short` is eligible,
    // refuse `work` while surfacing `short` as `details.alternative`.
    let listed = set_policy(
        "short-and-home",
        listed.revision,
        &["work", "short", "home"],
        vec![],
    )
    .await;
    write_usage(json!([
        five_hour_only("short", 5.0),
        weekly_reading("home", 40.0, 30.0, 20)
    ]));
    let picked_weekly = dispatch(
        &state,
        &start_wire("weekly-over-short", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        picked_weekly["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );
    let listed = set_policy("short-only", listed.revision, &["work", "short"], vec![]).await;
    write_usage(json!([five_hour_only("short", 5.0)]));
    let short_fallback = dispatch(&state, &start_wire("short-only-auto", "work", "automatic"))
        .await
        .unwrap_err();
    assert_eq!(short_fallback.code, "credential_overlay_wrong_target");
    assert_eq!(
        short_fallback.details,
        Some(json!({"accountId": "work", "alternative": "short"}))
    );

    // 3. Recovery groups bound automatic skip: grouping `work` with `corp`
    // excludes ungrouped personal `home` and selects `corp`.
    let group = dure_app::ProviderRecoveryGroupV1 {
        name: "Work group".into(),
        accounts: vec!["work".into(), "corp".into()],
    };
    let listed = set_policy(
        "grouped",
        listed.revision,
        &["work", "home", "corp"],
        vec![group],
    )
    .await;
    write_usage(json!([
        weekly_reading("home", 10.0, 10.0, 4),
        weekly_reading("corp", 20.0, 20.0, 16)
    ]));
    let grouped = dispatch(&state, &start_wire("grouped-auto", "work", "automatic"))
        .await
        .unwrap();
    assert_eq!(
        grouped["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("corp"))
    );

    // 4. Signed-out `same` is excluded from `own_usable`.
    set_policy("work-and-same", listed.revision, &["work", "same"], vec![]).await;
    write_usage(json!([
        {"credentialId": "same", "capturedAt": null, "attemptedAt": now - 10,
            "error": "codex_usage_not_signed_in", "rateLimits": []}
    ]));
    let same_signed_out = dispatch(&state, &start_wire("same-signed-out", "work", "automatic"))
        .await
        .unwrap_err();
    assert_eq!(same_signed_out.code, "credential_overlay_wrong_target");
    assert_eq!(same_signed_out.details, Some(json!({"accountId": "work"})));

    // 5. SQLite-recorded exhaustion on `work` (with no JSON snapshot for `work`)
    // disables `allow_own` so neither automatic selection nor fixed refusal
    // routes to `same`, which shares the exhausted provider account.
    write_usage(json!([weekly_reading("same", 10.0, 10.0, 10)]));
    state
        .store
        .observe_provider_recovery_usage(&dure_app::ProviderRecoveryUsageV1 {
            profile: account_of("work").profile,
            used_percent: Some(100.0),
            observed_at_ms: now_ms().unwrap() - 60_000,
        })
        .await
        .unwrap();
    let store_exhausted_auto = dispatch(
        &state,
        &start_wire("store-exhausted-auto", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(store_exhausted_auto.code, "credential_overlay_wrong_target");
    assert_eq!(
        store_exhausted_auto.details,
        Some(json!({"accountId": "work"}))
    );
    let store_exhausted_fixed = dispatch(
        &state,
        &start_wire("store-exhausted-fixed", "work", "fixed"),
    )
    .await
    .unwrap_err();
    assert_eq!(
        store_exhausted_fixed.code,
        "credential_overlay_wrong_target"
    );
    assert_eq!(
        store_exhausted_fixed.details,
        Some(json!({"accountId": "work"}))
    );
}

/// A project's allowed account set (#5136) still bounds occupied-folder
/// skipping and `allow_own`: a clean folder sharing the blocked folder's
/// provider account (`own_usable`) that falls outside the project's set must
/// never be auto-selected or suggested as `details.alternative` (#5218).
#[cfg(unix)]
#[tokio::test]
async fn occupied_folder_never_picks_clean_same_login_folder_outside_project_account_set() {
    use dure_app::{ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1};
    use dure_provider_profile::write_project_accounts;

    let now = now_ms().unwrap() / 1000;
    let (_root, state, _, _) =
        recovery_pool_fixture(&["work", "outsider", "same", "home"], &[], |state, home| {
            logins_signed_in(state, home);
            // `work` and `outsider` share Codex workspace `ws-shared` (so
            // `outsider` enters `pool.own_usable`), while their distinct
            // `chatgpt_user_id` values keep `outsider` outside a project set
            // that allows only `work` (`("ws-shared", "user-1")`).
            recovery_group_identity::write_codex_account(
                home,
                Some("codex-work"),
                "ws-shared",
                Some("user-1"),
                "team",
            );
            recovery_group_identity::write_codex_account(
                home,
                Some("codex-outsider"),
                "ws-shared",
                Some("user-2"),
                "team",
            );
            recovery_group_identity::write_codex_account(
                home,
                Some("codex-same"),
                "ws-shared",
                Some("user-1"),
                "team",
            );
            recovery_group_identity::write_codex_account(
                home,
                Some("codex-home"),
                "ws-home",
                Some("user-home"),
                "plus",
            );
            false
        })
        .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let home_dir = state.descriptor.database_path.parent().unwrap();
    let provider = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let login = |id: &str| {
        policy
            .accounts
            .iter()
            .find(|account| account.profile.reference_id == id)
            .unwrap()
            .execution_profile()
    };
    let set_policy = async |key: &str, revision, ids: &[&str]| {
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: provider.clone(),
                    expected_revision: revision,
                    idempotency_key: key.into(),
                    enabled: true,
                    accounts: policy
                        .accounts
                        .iter()
                        .filter(|account| ids.contains(&account.profile.reference_id.as_str()))
                        .cloned()
                        .collect(),
                    continue_after_reset: false,
                    groups: vec![],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                now_ms().unwrap(),
            )
            .await
            .unwrap()
    };
    let allowed = |account_id: &str, workspace: &str, user: &str| ProjectAllowedAccountV1 {
        provider_id: provider.clone(),
        account_id: account_id.to_owned(),
        provider_identity: Some(serde_json::to_string(&(workspace, user)).unwrap()),
    };
    let write_set = |accounts: Vec<ProjectAllowedAccountV1>| {
        write_project_accounts(
            &state.home,
            &ProjectAllowedAccountsRecordV1 {
                schema_version: 1,
                project_id: ProjectIdV1::new("child-result-project").unwrap(),
                accounts,
                updated_at_ms: now_ms().unwrap(),
            },
        )
        .unwrap();
    };
    let write_usage = |snapshots: Value| {
        fs::write(
            home_dir.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": snapshots}).to_string(),
        )
        .unwrap();
    };
    let weekly_reading = |id: &str, five_hour: f64, weekly: f64, hours: i64| {
        json!({
            "credentialId": id, "capturedAt": now - 60, "attemptedAt": now - 60, "error": null,
            "rateLimits": [{
                "limitId": "codex", "usedPercent": five_hour, "resetsAt": now + 600,
                "usedPercentWeekly": weekly, "weeklyResetsAt": now + hours * 3600
            }]
        })
    };
    let start_wire = |key: &str, id: &str, choice: &str| {
        let version = if choice == "automatic" { "v3" } else { "v1" };
        let mut wire = orchestration_backend_request(&state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            format!("agent_spawn.account_choice.{version}"),
        ];
        wire.body = json!({
            "schemaVersion": 1, "idempotencyKey": key, "note": "Describe the changes",
            "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
            "worktree": {"kind": "project_root"}, "prepareOnly": true,
            "executionProfile": login(id), "accountChoice": choice
        });
        wire
    };

    // Occupy `work`'s folder.
    fs::create_dir_all(home_dir.join("accounts/codex-work/sessions/own")).unwrap();

    // 1. Project allows only `work` (`("ws-shared", "user-1")`). Clean
    // `outsider` shares `ws-shared` (`own_usable`), but belongs to `user-2`
    // (outside the project's set). Neither automatic selection nor fixed
    // refusal may pick or suggest `outsider`.
    let listed = set_policy("work-and-outsider", policy.revision, &["work", "outsider"]).await;
    write_set(vec![allowed("work", "ws-shared", "user-1")]);
    write_usage(json!([weekly_reading("outsider", 10.0, 10.0, 2)]));
    let auto_refused = dispatch(
        &state,
        &start_wire("proj-set-auto-outsider", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(auto_refused.code, "credential_overlay_wrong_type");
    assert_eq!(auto_refused.details, Some(json!({"accountId": "work"})));
    let fixed_refused = dispatch(
        &state,
        &start_wire("proj-set-fixed-outsider", "work", "fixed"),
    )
    .await
    .unwrap_err();
    assert_eq!(fixed_refused.code, "credential_overlay_wrong_type");
    assert_eq!(fixed_refused.details, Some(json!({"accountId": "work"})));

    // 2. Adding `home` to the project's set lets automatic selection skip both
    // occupied `work` and out-of-set `outsider` (even with a sooner reset) and
    // start on allowed `home`.
    let listed = set_policy(
        "work-outsider-home",
        listed.revision,
        &["work", "outsider", "home"],
    )
    .await;
    write_set(vec![
        allowed("work", "ws-shared", "user-1"),
        allowed("home", "ws-home", "user-home"),
    ]);
    write_usage(json!([
        weekly_reading("outsider", 10.0, 10.0, 2),
        weekly_reading("home", 30.0, 20.0, 20)
    ]));
    let picked_home = dispatch(
        &state,
        &start_wire("proj-set-picks-home", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        picked_home["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );

    // 3. When the project's set excludes `work`'s login altogether (allowing
    // only `home`), automatic start requesting occupied `work` ignores clean
    // `same` (same login as `work`, outside the project's set) and starts on
    // allowed `home`.
    set_policy("work-same-home", listed.revision, &["work", "same", "home"]).await;
    write_set(vec![allowed("home", "ws-home", "user-home")]);
    write_usage(json!([
        weekly_reading("same", 5.0, 5.0, 1),
        weekly_reading("home", 30.0, 20.0, 20)
    ]));
    let excluded_same = dispatch(
        &state,
        &start_wire("proj-set-excludes-same", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        excluded_same["receipt"]["plan"]["request"]["executionProfile"],
        json!(login("home"))
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn limit_move_consumes_the_offer_and_only_reoffers_the_busy_agent() {
    let now = now_ms().unwrap() / 1000;
    let (_root, state, runtime, agent) =
        recovery_pool_fixture(&["home", "reserved"], &[], |state, home| {
            logins_signed_in(state, home);
            let usage = |id: Option<&str>, used: f64| {
                json!({
                    "credentialId": id, "capturedAt": now-10, "attemptedAt": now-10, "error": null,
                    "rateLimits": [{"limitId":"codex","usedPercent":used,"resetsAt":now+600}]
                })
            };
            fs::write(
                home.join("codex-usage-snapshots.json"),
                json!({"schemaVersion":1,"snapshots":[
                    usage(None,100.),usage(Some("home"),30.),usage(Some("reserved"),1.)
                ]})
                .to_string(),
            )
            .unwrap();
            false
        })
        .await;
    let provider_id = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                expected_revision: policy.revision,
                idempotency_key: "reserve-one".into(),
                enabled: true,
                accounts: policy.accounts[..1].to_vec(),
                continue_after_reset: false,
                groups: vec![],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let busy = AgentIdV1::new("busy-agent").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: busy.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Busy".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_as(
        &state,
        busy.clone(),
        provider_id,
        Some("other"),
        None,
        AgentExecutionProfileV1::ProviderDefault,
        "busy-conversation",
    )
    .await;
    fail_chat(&state, binding, None, now_ms().unwrap()).await;
    let agents = [agent.clone(), busy.clone()];
    let moves = &state.limit_moves;
    let read = async || {
        let reply = request_over_test_connection(
            Arc::clone(&state),
            "agent_recovery.waits",
            "account_recovery.waits.v1",
            json!({"schemaVersion":1}),
        )
        .await;
        assert_eq!(reply["result"]["schemaVersion"], 1);
        reply["result"]["limitMoves"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    // The person's own move from the chat goes to the same account.
    let suggested = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.read",
        "account_recovery.suggestion.v1",
        json!({"schemaVersion":1, "agentId":agent, "suggest":true}),
    )
    .await;
    assert_eq!(
        suggested["result"]["suggestion"],
        json!(policy.accounts[0].profile)
    );
    moves.observe_failed_chats(&state, &agents).await;
    assert!(read().await.is_empty(), "no automatic start");
    for id in &agents {
        moves.remember(id, &AgentExecutionProfileV1::ProviderDefault);
    }
    moves.observe_failed_chats(&state, &agents).await;
    let offers = read().await;
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0]["limit"]["count"], 2);
    assert_eq!(offers[0]["target"], "Shared account home");
    let body = json!({"schemaVersion":1,"limitMove":offers[0]["id"]});
    // Just under the minute a new offer lasts, so a slow machine still applies
    // this one in time.
    let original_deadline = now_ms().unwrap() + 59_000;
    moves.expire_first_at(original_deadline);
    let _busy = state.agent_operations.acquire(&busy).await;
    let reply = request_over_test_connection(
        Arc::clone(&state),
        "agent_runtime.transition",
        "agent_runtime.transition",
        body.clone(),
    )
    .await;
    let result = &reply["result"];
    assert_eq!(
        (result["moved"].as_i64(), result["skipped"].as_i64()),
        (Some(1), Some(1))
    );
    assert_eq!(result["reason"], "busy");
    assert_eq!(result["schemaVersion"], 1);
    assert!(moves.apply(&state, &body).await.is_err());
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
    let remaining = read().await;
    assert_eq!(remaining[0]["limit"]["count"], 1);
    assert_eq!(remaining[0]["name"], "Busy");
    assert_ne!(remaining[0]["id"], offers[0]["id"]);
    assert_eq!(result["retryOfferId"], remaining[0]["id"]);
    let later = moves.list(&state, original_deadline + 1).await;
    assert_eq!(later[0]["id"], result["retryOfferId"]);
    drop(_busy);
    let mute = |muted| dure_app::AgentMuteV1 {
        agent_id: busy.clone(),
        muted,
    };
    state.agent_mutes.set(mute(true), false).await.unwrap();
    assert!(
        read().await.is_empty(),
        "a mute takes effect before the next watch pass"
    );
    state.agent_mutes.set(mute(false), false).await.unwrap();
    assert_eq!(read().await, remaining);
    state
        .store
        .rename_provider_account(
            &policy.provider_id,
            "home",
            &dure_app::ProviderAccountNameInputV1::new("Studio").unwrap(),
        )
        .await
        .unwrap();
    assert!(read().await.is_empty());
    moves
        .observe_failed_chats(&state, std::slice::from_ref(&busy))
        .await;
    let renamed = read().await;
    assert_eq!(renamed[0]["target"], "Studio");
    assert_ne!(renamed[0]["id"], result["retryOfferId"]);
    assert!(
        moves
            .apply(
                &state,
                &json!({"schemaVersion":1,"limitMove": result["retryOfferId"]})
            )
            .await
            .is_err()
    );
    state
        .store
        .put_agent_recovery_pin(&busy, true, now_ms().unwrap())
        .await
        .unwrap();
    assert!(read().await.is_empty());
    let pinned = moves
        .apply(
            &state,
            &json!({"schemaVersion":1,"limitMove": renamed[0]["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(pinned["moved"], 0);
    assert_eq!(pinned["reason"], "changed");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn launch_account_default_requires_a_known_boundary_and_cloud_destination() {
    let now = now_ms().unwrap() / 1000;
    let (_root, state, _, _) = recovery_pool_fixture(&["home"], &[], |_, home| {
        let reading = |id: Option<&str>, used: f64| {
            json!({
                "credentialId": id, "capturedAt": now-60, "attemptedAt": now-60, "error": null,
                "rateLimits": [{"limitId":"codex", "usedPercent":used, "resetsAt":now+600}]
            })
        };
        fs::write(
            home.join("codex-usage-snapshots.json"),
            json!({
                "schemaVersion":1, "snapshots":[reading(None,100.0),reading(Some("home"),10.0)]
            })
            .to_string(),
        )
        .unwrap();
        false
    })
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let default = json!({"kind":"provider_default"});
    let send = async |key: &str, choice: &str, worktree: Value, login: &Value| {
        let mut wire = orchestration_backend_request(&state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            "agent_spawn.account_choice.v2".into(),
        ];
        if worktree["kind"] == "cloud" {
            wire.expected
                .required_capabilities
                .push("agent_spawn.cloud.v1".into());
        }
        wire.body = json!({"schemaVersion":1, "idempotencyKey":key, "note":"Describe the changes",
            "providerId":"codex", "place":{"kind":"project", "projectId":"child-result-project"},
            "worktree":worktree, "prepareOnly":true, "executionProfile":login, "accountChoice":choice});
        let result = dispatch(&state, &wire).await.unwrap();
        (
            result["receipt"]["plan"]["request"]["executionProfile"].clone(),
            result["accountNotice"].clone(),
        )
    };
    let preview =
        async |key: &str, choice: &str, place: Value| send(key, choice, place, &default).await;
    let local = json!({"kind":"project_root"});
    let (chosen, notice) = preview("automatic", "app_selected", local.clone()).await;
    assert_eq!(chosen["reference_id"], "home");
    assert_eq!(notice["limit"]["window"], "5h");
    let (kept, fixed) = preview("picked", "fixed", local.clone()).await;
    assert_eq!(kept, default);
    assert_eq!(fixed["alternative"], "home");
    // A login with room has no verified environment for this repository.
    for (key, place) in [
        ("no-environment", json!({"kind":"cloud"})),
        (
            "saved",
            json!({"kind":"cloud", "environmentId":"asenvcfg_qa"}),
        ),
    ] {
        assert_eq!(
            preview(key, "app_selected", place).await,
            (default.clone(), notice.clone())
        );
    }
    // Another app selection after a lost answer cannot redirect a cloud retry.
    assert_eq!(
        send(
            "no-environment",
            "app_selected",
            json!({"kind":"cloud"}),
            &chosen
        )
        .await,
        (default.clone(), json!({"reason":"planned"}))
    );
    let home = state.descriptor.database_path.parent().unwrap();
    write_provider_login(home, "codex", None, "personal-source", "unrecognized");
    assert_eq!(
        preview("unknown-plan", "app_selected", local.clone()).await,
        (default.clone(), notice.clone())
    );
    write_provider_login(home, "codex", None, "", "plus");
    assert_eq!(
        preview("unknown-org", "app_selected", local.clone()).await,
        (default.clone(), notice)
    );
    assert_eq!(
        preview("automatic", "app_selected", local).await,
        (chosen, json!({"reason":"planned"}))
    );
}

/// One press moves the whole group to the account it named, though each agent
/// that arrives there leaves less room for the next one. A busy one is offered
/// the same account again.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn one_press_moves_every_agent_of_a_limit_to_the_offered_account() {
    let now = now_ms().unwrap() / 1000;
    for one_busy in [false, true] {
        let (_root, state, runtime, first) =
            recovery_pool_fixture(&["home", "studio"], &[], |state, home| {
                logins_signed_in(state, home);
                let usage = |id: Option<&str>, used: f64| {
                    json!({
                        "credentialId": id, "capturedAt": now-10, "attemptedAt": now-10,
                        "error": null, "rateLimits": [{"limitId":"codex", "usedPercent":used,
                            "resetsAt":now+600, "usedPercentWeekly":used.min(40.0),
                            "weeklyResetsAt":now+22*3600}]
                    })
                };
                fs::write(
                    home.join("codex-usage-snapshots.json"),
                    json!({"schemaVersion":1, "snapshots":[
                        usage(None, 100.0), usage(Some("home"), 30.0), usage(Some("studio"), 32.0)
                    ]})
                    .to_string(),
                )
                .unwrap();
                false
            })
            .await;
        let mut agents = vec![first];
        for id in ["second", "third"] {
            let agent = AgentIdV1::new(id).unwrap();
            let provider_id = ProviderIdV1::new("codex").unwrap();
            state
                .store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent.clone(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: provider_id.clone(),
                    display_name: id.into(),
                    created_at_ms: 2,
                    updated_at_ms: 2,
                })
                .await
                .unwrap();
            let (_, binding) = initialize_structured_source_as(
                &state,
                agent.clone(),
                provider_id,
                Some(id),
                None,
                AgentExecutionProfileV1::ProviderDefault,
                &format!("{id}-conversation"),
            )
            .await;
            runtime
                .registry
                .register(binding.clone(), runtime.commands.clone())
                .unwrap();
            fail_chat(&state, binding, None, now_ms().unwrap()).await;
            agents.push(agent);
        }
        let moves = &state.limit_moves;
        for agent in &agents {
            moves.remember(agent, &AgentExecutionProfileV1::ProviderDefault);
        }
        moves.observe_failed_chats(&state, &agents).await;
        let offers = moves.list(&state, now_ms().unwrap()).await;
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0]["limit"]["count"], 3);
        assert_eq!(offers[0]["target"], "Shared account home");
        let busy = if one_busy {
            Some(state.agent_operations.acquire(&agents[2]).await)
        } else {
            None
        };
        let press = json!({"schemaVersion":1, "limitMove":offers[0]["id"]});
        let result = moves.apply(&state, &press).await.unwrap();
        let moved = if one_busy { 2 } else { 3 };
        assert_eq!(result["moved"], moved, "{result}");
        for agent in &agents[..moved] {
            assert_eq!(selected_reference(&state, agent).await, "home");
        }
        if one_busy {
            drop(busy);
            let again = moves.list(&state, now_ms().unwrap()).await;
            assert_eq!(again[0]["id"], result["retryOfferId"]);
            assert_eq!(again[0]["target"], "Shared account home");
            let press = json!({"schemaVersion":1, "limitMove":again[0]["id"]});
            let result = moves.apply(&state, &press).await.unwrap();
            assert_eq!(result["moved"], 1, "{result}");
            assert_eq!(selected_reference(&state, &agents[2]).await, "home");
        }
    }
}

/// A group that names the default login doesn't say whose login that is. While
/// it has room, a start from the phone leaves it only when its plan is known.
#[tokio::test]
async fn a_phone_start_keeps_a_default_login_whose_plan_is_unknown() {
    let now = now_ms().unwrap() / 1000;
    let (_root, state, _, _) = recovery_pool_fixture(&["home"], &[], |state, home| {
        logins_signed_in(state, home);
        fs::write(
            home.join("codex-usage-snapshots.json"),
            json!({"schemaVersion":1, "snapshots":[{
                "credentialId":"home", "capturedAt":now-60, "attemptedAt":now-60, "error":null,
                "rateLimits":[{"limitId":"codex", "usedPercent":10.0, "resetsAt":now+600,
                    "usedPercentWeekly":20.0, "weeklyResetsAt":now+22*3600}]
            }]})
            .to_string(),
        )
        .unwrap();
        false
    })
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let provider = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider,
                expected_revision: policy.revision,
                idempotency_key: "group-default-and-home".into(),
                enabled: true,
                accounts: policy.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Both".into(),
                    accounts: vec!["default".into(), "home".into()],
                }],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let home = state.descriptor.database_path.parent().unwrap();
    for (plan, kind, reason) in [
        ("unrecognized", "provider_default", Value::Null),
        ("plus", "credential_reference", json!("first")),
    ] {
        write_provider_login(home, "codex", None, "personal-source", plan);
        let body = json!({"schemaVersion":1, "idempotencyKey":plan, "providerId":"codex",
            "note":"Describe the changes", "worktree":{"kind":"project_root"}, "prepareOnly":true,
            "place":{"kind":"project", "projectId":"child-result-project"}});
        let phone = crate::agent_start::Source::Phone;
        let result = crate::agent_start::start(&state, &authority, phone, &body)
            .await
            .unwrap();
        assert_eq!(
            result["receipt"]["plan"]["request"]["executionProfile"]["kind"], kind,
            "{plan}"
        );
        assert_eq!(result["accountNotice"]["reason"], reason, "{plan}");
    }
}

#[tokio::test]
async fn launch_account_cloud_reads_the_candidates_own_trust_without_preparing_it() {
    let now = now_ms().unwrap();
    let (_root, state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["home"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            let snapshot = home.join("claude-usage-snapshots.json");
            crate::fixture_files::write_private(
                &snapshot,
                json!({"schemaVersion":1, "snapshots":[{
                    "credentialId":"home", "capturedAt":now/1000-10, "attemptedAt":now/1000-10,
                    "error":null, "windows":[{"id":"window","kind":"weekly","usedPercent":20.0,
                        "resetsAt":now/1000+600}]
                }]})
                .to_string(),
            );
            false
        },
        None,
    )
    .await;
    let home = state.descriptor.database_path.parent().unwrap();
    let folder = home.join("checkout");
    fs::create_dir(&folder).unwrap();
    let folder = dunce::canonicalize(folder).unwrap();
    let trust = |path: &Path| {
        let mut record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        record["projects"] =
            json!({(crate::fixture_programs::printed(&folder)):{"hasTrustDialogAccepted":true}});
        fs::write(path, record.to_string()).unwrap();
    };
    let request = serde_json::from_value(json!({
        "schemaVersion":1, "idempotencyKey":"cloud", "projectId":"project-a",
        "providerId":"claude", "agentName":"cloud", "worktree":{"kind":"cloud"}
    }))
    .unwrap();
    let account = home.join("accounts/claude-home");
    fs::write(account.join(".credentials.json"), b"{}").unwrap();
    let candidate = account.join(".claude.json");
    let before = fs::read(&candidate).unwrap();
    let alternative =
        || crate::agent_spawn_preview::alternative(&state, &request, None, now, &folder, false);
    trust(&home.join(".claude.json"));
    assert_eq!(alternative().await, None);
    assert_eq!(fs::read(&candidate).unwrap(), before);
    trust(&candidate);
    assert_eq!(alternative().await.unwrap().reference_id(), Some("home"));
}

/// Nobody named the model of a task Dure itself sends to the cloud, so a login
/// with any used-up window is passed over for the next one, not taken or
/// answered with "no room".
#[tokio::test]
async fn a_cloud_choice_passes_over_a_login_with_a_used_up_model() {
    let now = now_ms().unwrap();
    let accounts = ["used", "roomy"];
    let (_root, state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &accounts,
        &[],
        |state, home| {
            logins_signed_in(state, home);
            let window = |id: &str, kind: &str, used: f64, hours: i64| {
                json!({"id":id, "kind":kind, "usedPercent":used, "resetsAt":now/1000+hours*3600,
                    "model":(kind == "modelWeekly").then_some("Opus")})
            };
            let snapshot = |id: &str, windows: Value| {
                json!({"credentialId":id, "capturedAt":now/1000-10, "attemptedAt":now/1000-10,
                    "error":null, "windows":windows})
            };
            let path = home.join("claude-usage-snapshots.json");
            let snapshots = json!([
                snapshot(
                    "used",
                    json!([
                        window("week", "weekly", 20.0, 2),
                        window("opus", "modelWeekly", 100.0, 2),
                    ])
                ),
                snapshot("roomy", json!([window("week", "weekly", 40.0, 100)])),
            ]);
            crate::fixture_files::write_private(
                &path,
                json!({"schemaVersion":1, "snapshots":snapshots}).to_string(),
            );
            for id in accounts {
                let account = home.join(format!("accounts/claude-{id}"));
                fs::write(account.join(".credentials.json"), b"{}").unwrap();
            }
            false
        },
        None,
    )
    .await;
    let home = state.descriptor.database_path.parent().unwrap();
    let folder = home.join("checkout");
    fs::create_dir(&folder).unwrap();
    let folder = dunce::canonicalize(folder).unwrap();
    for id in accounts {
        let path = home.join(format!("accounts/claude-{id}/.claude.json"));
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["projects"] =
            json!({(crate::fixture_programs::printed(&folder)):{"hasTrustDialogAccepted":true}});
        fs::write(path, record.to_string()).unwrap();
    }
    let policy = state
        .store
        .provider_recovery_policy(&ProviderIdV1::new("claude").unwrap())
        .await
        .unwrap()
        .unwrap();
    let request = |login: Option<&ProviderRecoveryAccountV1>| {
        let mut request = json!({
            "schemaVersion":1, "idempotencyKey":"cloud", "projectId":"project-a",
            "providerId":"claude", "agentName":"cloud", "worktree":{"kind":"cloud"}
        });
        if let Some(login) = login {
            request["executionProfile"] = json!(login.execution_profile());
        }
        serde_json::from_value::<dure_app::AgentSpawnPreviewIntentV1>(request).unwrap()
    };
    let own = request(None);
    let usual =
        crate::agent_spawn_preview::alternative(&state, &own, None, now, &folder, false).await;
    assert_eq!(usual.unwrap().reference_id(), Some("used"));
    let chosen =
        crate::agent_spawn_preview::for_cloud(&state, &own, now, &folder, false, 15.0).await;
    assert_eq!(chosen.unwrap().reference_id(), Some("roomy"));
    // The selected login with room stays, though the other's week ends first.
    let selected = request(Some(&policy.accounts[1]));
    let chosen =
        crate::agent_spawn_preview::for_cloud(&state, &selected, now, &folder, true, 15.0).await;
    assert_eq!(chosen, None);
}

/// An environment belongs to its login, so Codex takes another account only
/// where an earlier cloud task of the same project ran with it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn codex_cloud_takes_another_account_only_where_the_project_ran_before() {
    let now = now_ms().unwrap();
    let (_root, state, _, _) = recovery_pool_fixture(&["fresh", "used-before"], &[], |_, home| {
        let snapshot = |id: &str, used: f64, days: i64| {
            json!({"credentialId":id, "capturedAt":now/1000-10, "attemptedAt":now/1000-10,
                "error":null, "rateLimits":[{"limitId":"codex", "usedPercent":used,
                    "resetsAt":now/1000+600, "usedPercentWeekly":used,
                    "weeklyResetsAt":now/1000+days*86_400}]})
        };
        let path = home.join("codex-usage-snapshots.json");
        let snapshots = [snapshot("fresh", 5.0, 1), snapshot("used-before", 40.0, 5)];
        crate::fixture_files::write_private(
            &path,
            json!({"schemaVersion":1, "snapshots":snapshots}).to_string(),
        );
        false
    })
    .await;
    let provider = ProviderIdV1::new("codex").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let used = policy.accounts[1].execution_profile();
    let intent = |key: &str, project: &str| -> dure_app::AgentSpawnPreviewIntentV1 {
        serde_json::from_value(json!({
            "schemaVersion":1, "idempotencyKey":key, "projectId":project, "providerId":"codex",
            "agentName":key, "worktree":{"kind":"cloud"}
        }))
        .unwrap()
    };
    let choose = async |project: &str| {
        let request = intent("choose", project);
        crate::agent_spawn_preview::for_cloud(&state, &request, now, Path::new("/"), false, 15.0)
            .await
    };
    assert_eq!(choose("dure").await, None, "nothing ran there yet");

    let mut run = intent("ran-before", "dure");
    run.execution_profile = used.clone();
    run.prompt_digest = Some(dure_app::AgentSpawnPromptDigestV1::sha256("private prompt"));
    run.worktree = AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: Some("ws~asenvcfg_saved".into()),
    };
    crate::agent_spawn_apply::tests::apply_chat(&state.store, run, now).await;
    assert_eq!(choose("dure").await, Some(used.clone()));
    assert_eq!(choose("another").await, None, "another project's proof");
    let environment =
        crate::agent_start::proven_environment(&state, &provider, &used, "dure").await;
    assert_eq!(environment, Some(Some("ws~asenvcfg_saved".into())));
}

async fn pending_login_switch(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> (
    dure_app::AgentRuntimeTransitionRecordV1,
    Vec<ProviderRecoveryAccountV1>,
) {
    let source = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .unwrap()
        .unwrap();
    let accounts = state
        .store
        .provider_recovery_policy(&source.provider_id)
        .await
        .unwrap()
        .unwrap()
        .accounts;
    let (operation_id, idempotency_key) = agent_runtime_transition_identity("to-home").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key,
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-retained",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: accounts[0].execution_profile(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: now_ms().unwrap(),
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    (admitted, accounts)
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn only_a_persons_switch_replaces_an_admitted_account_and_replays_once() {
    use agent_runtime_transition_apply::{apply, apply_recovery_locked};
    let (_root, mut state, runtime, agent_id) =
        recovery_pool_fixture(&["home", "work"], &[], |_, _| false).await;
    let (admitted, accounts) = pending_login_switch(&state, &agent_id).await;
    let operation_id = admitted.intent.operation_id.clone();
    let switch = |target| {
        serde_json::from_value::<agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1>(
            json!({
                "schemaVersion": 1, "agentId": agent_id, "expectedSourceRevision": 1,
                "targetInteractionProfile": "structured_protocol", "targetExecutionProfile": target,
            }),
        )
        .unwrap()
    };
    // The provider still answers for the source after a backend restart,
    // before the new backend has registered its commands.
    Arc::get_mut(&mut state)
        .unwrap()
        .agent_conversation_runtimes = Arc::default();
    let work = switch(accounts[1].execution_profile());
    assert_eq!(
        apply_recovery_locked(&state, "automatic", work.clone(), false)
            .await
            .unwrap_err()
            .code,
        "agent_runtime_transition_conflict"
    );
    let missing = switch(AgentExecutionProfileV1::CredentialReference {
        reference_id: "missing".into(),
        credential_generation: Some("generation".into()),
    });
    assert_eq!(
        apply(&state, "missing", missing).await.unwrap_err().code,
        "provider_credential_profile_unavailable"
    );
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap(),
        Some(admitted)
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    let receipt = apply(&state, "to-work", work.clone()).await.unwrap();
    state.store.close().await;
    let state = reopen_goal_runtime_fixture(&state, state.store.database_path()).await;
    let retired = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retired.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(retired.journal_revision, 2);
    assert_eq!(
        retired.superseded_by_operation_id,
        Some(agent_runtime_transition_identity("to-work").unwrap().0)
    );
    assert_eq!(
        apply(&state, "to-home", switch(accounts[0].execution_profile()))
            .await
            .unwrap_err()
            .code,
        "agent_runtime_transition_superseded"
    );
    assert_eq!(apply(&state, "to-work", work).await.unwrap(), receipt);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile,
        accounts[1].execution_profile()
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn keeping_the_login_replays_without_stopping_or_launching() {
    use agent_runtime_transition_apply::{AgentRuntimeTransitionApplyBodyV1, apply};
    let (_root, state, runtime, agent_id) =
        recovery_pool_fixture(&["home", "work"], &[], |_, _| false).await;
    let (admitted, _) = pending_login_switch(&state, &agent_id).await;
    let intent = &admitted.intent;
    let stay: AgentRuntimeTransitionApplyBodyV1 = serde_json::from_value(json!({
        "schemaVersion": 1, "agentId": agent_id, "expectedSourceRevision": intent.source.revision,
        "targetInteractionProfile": "structured_protocol", "targetExecutionProfile": intent.source.execution_profile,
        "expectedOperationId": intent.operation_id, "expectedJournalRevision": admitted.journal_revision,
    })).unwrap();
    let mut stale = stay.clone();
    stale.expected_journal_revision = Some(2);
    let mut wrong = stay.clone();
    wrong.expected_operation_id = Some(agent_runtime_transition_identity("different").unwrap().0);
    for request in [stale, wrong] {
        assert_eq!(
            apply(&state, "refused", request).await.unwrap_err().code,
            "agent_runtime_transition_conflict"
        );
    }
    let receipt = apply(&state, "stay", stay.clone()).await.unwrap();
    state.store.close().await;
    let state = reopen_goal_runtime_fixture(&state, state.store.database_path()).await;
    let retained = state
        .store
        .agent_runtime_transition(&intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        retained.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );
    assert_eq!(retained.journal_revision, 2);
    assert_eq!(apply(&state, "stay", stay.clone()).await.unwrap(), receipt);
    let old = AgentRuntimeTransitionApplyBodyV1 {
        target_execution_profile: Some(intent.target_execution_profile.clone()),
        expected_operation_id: None,
        expected_journal_revision: None,
        ..stay.clone()
    };
    assert_eq!(
        apply(&state, "to-home", old).await.unwrap_err().code,
        "agent_runtime_source_retained"
    );
    assert_eq!(
        apply(&state, "late", stay).await.unwrap_err().code,
        "agent_runtime_transition_conflict"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .as_ref(),
        Some(&intent.source)
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}

async fn switched(state: &Arc<ServiceState>, agent_id: &AgentIdV1) -> AgentRecoveryRecordV1 {
    let record = state
        .store
        .prepare_agent_recovery(agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    agent_runtime_transition_apply::apply(
        state,
        &record.attempt_id,
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            expected_source_revision: Some(record.source_selection_revision),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(record.target.as_ref().unwrap().execution_profile()),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap();
    record
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_late_start_after_an_account_move_keeps_the_goal_active() {
    use dure_app::{AgentGoalStatusV1, AgentGoalStore};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let (root, state, runtime, agent_id) = recovery_fixture(false).await;
    let goal = state
        .store
        .put_agent_goal(
            &dure_app::AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "goal".into(),
                objective: "Finish the draft".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            dure_app::AgentGoalWriter::Person,
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let record = switched(&state, &agent_id).await;
    let binding = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    runtime
        .registry
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    let path = crate::fixture_stream::endpoint(root.path(), "late.sock");
    let listener = dure_backend_client::local_stream::LocalListener::bind(&path).unwrap();
    let (release, released) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let mut socket =
            tokio_tungstenite::accept_async(crate::fixture_stream::accepted(&listener).await)
                .await
                .unwrap();
        let request: Value =
            serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(request["method"], "turn/start");
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::time::resume();
        released.await.unwrap();
        socket
            .send(Message::Text(
                json!({"id":request["id"],"result":{"turn":{"id":"running"}}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        socket.next().await
    });
    let (client, incoming) =
        crate::json_rpc_socket_client::JsonRpcSocketClient::connect(&path, Default::default())
            .await
            .unwrap();
    let bridge = Arc::new(
        crate::codex_timeline_bridge::CodexTimelineBridge::new(
            binding.clone(),
            client,
            binding.provider_conversation_ref.clone().unwrap(),
            root.path().into(),
            None,
            crate::provider_turn_settings::ProviderTurnSettings::new(
                ProviderPermissionModeV1::Default,
                None,
                None,
            ),
            Arc::new(AgentConversationService::new(state.store.clone())),
        )
        .await
        .unwrap(),
    );
    let handler = bridge.spawn(crate::json_rpc_socket_client::HandedOverIncoming {
        early: vec![],
        incoming,
    });
    runtime.registry.register(binding, bridge).unwrap();
    let step =
        crate::agent_conversation::continuation::advance(&state, &agent_id, Some(&goal)).await;
    assert!(step.is_ok(), "a failed continuation would end the goal");
    assert_eq!(
        state
            .store
            .agent_goal(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        AgentGoalStatusV1::Active
    );
    let replay = || state.agent_conversations.start_recovery_turn(&record, None);
    assert_eq!(
        replay().await.unwrap().unwrap().state,
        dure_app::AgentTurnEffectStateV1::Uncertain
    );
    release.send(()).unwrap();
    tokio::time::timeout(HANG_DEADLINE, async {
        while replay().await.unwrap().unwrap().state != dure_app::AgentTurnEffectStateV1::Accepted {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!peer.is_finished());
    handler.abort();
    peer.abort();
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn agent_usage_follows_a_committed_login_change_and_keeps_unknown_calls_separate() {
    let (root, state, _, agent) = recovery_pool_fixture(&["work"], &[], |state, home| {
        state.account_usage = crate::account_usage::AccountUsage::new(home, Some(home.to_owned()));
        false
    })
    .await;
    let before = now_ms().unwrap() - 1000;
    crate::agent_recovery::advance(&state, &agent)
        .await
        .unwrap();
    assert_eq!(selected_reference(&state, &agent).await, "work");
    let after = now_ms().unwrap();
    let logs = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join(".codex/sessions");
    fs::create_dir_all(&logs).unwrap();
    for (session, times) in [
        ("conversation-retained", vec![before, after]),
        ("outside", vec![after]),
    ] {
        let meta = json!({"type":"session_meta","payload":{"id":session}});
        let mut log = format!("{meta}\n");
        for (i, time) in times.into_iter().enumerate() {
            let stamp = chrono::DateTime::from_timestamp_millis(time)
                .unwrap()
                .to_rfc3339();
            let line = json!({"timestamp":stamp,"type":"event_msg","payload":{"type":"token_count",
                "info":{"total_token_usage":{"input_tokens":10*(i+1),"cached_input_tokens":4*(i+1),"output_tokens":i+1}}}});
            log.push_str(&format!("{line}\n"));
        }
        fs::write(logs.join(format!("{session}.jsonl")), log).unwrap();
    }
    let usage = |body| {
        request_over_test_connection(
            Arc::clone(&state),
            "account_usage.by_agent",
            "account_usage.by_agent.v1",
            body,
        )
    };
    let answer = usage(json!({"schemaVersion":1,"hours":24})).await;
    assert_eq!(answer["result"]["resumable"], false);
    let rows = answer["result"]["rows"].as_array().expect("usage rows");
    assert_eq!(rows.len(), 3);
    for (account, at) in [("default", before), ("work", after)] {
        let row = rows
            .iter()
            .find(|r| r["agentId"] == agent.as_str() && r["accountId"] == account)
            .unwrap();
        assert_eq!(row["agentName"], "Account recovery");
        assert_eq!(row["calls"], 1);
        assert_eq!(row["input"], 6);
        assert_eq!(row["cached"], 4);
        assert_eq!(row["output"], 1);
        assert_eq!(row["firstAtMs"], at);
        assert_eq!(row["lastAtMs"], at);
        assert_eq!(row["uncertain"], false);
    }
    assert!(
        rows.iter()
            .any(|r| r["agentId"].is_null() && r["accountId"].is_null() && r["uncertain"] == true)
    );
    assert!(!answer.to_string().contains("conversation-retained"));
    assert!(!answer.to_string().contains(root.path().to_str().unwrap()));
    let filtered =
        usage(json!({"schemaVersion":1,"hours":1,"providerId":"codex","accountId":"work"})).await;
    assert_eq!(filtered["result"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["result"]["unknownAccountCalls"], 1);
    let absent = usage(json!({"schemaVersion":1,"hours":1,"accountId":"missing"})).await;
    assert_eq!(absent["error"]["code"], "provider_account_not_found");
    let list = request_over_test_connection(
        Arc::clone(&state),
        "provider_recovery.get",
        "account_recovery.v1",
        json!({"schemaVersion":1,"providerId":"codex","observeLogins":true}),
    )
    .await;
    assert_eq!(
        list["result"]["agents"]["work"],
        json!([{"agentId":agent.as_str(),"name":"Account recovery"}])
    );
    assert_eq!(list["result"]["cloudAgentIds"], json!([]));
}

#[tokio::test]
async fn agent_usage_waits_for_a_concurrent_scan_and_prefers_the_bound_claude_copy() {
    let (_root, state, _, agent) = recovery_pool_fixture_on(
        "claude",
        None,
        &["work"],
        &[],
        |state, home| {
            state.account_usage =
                crate::account_usage::AccountUsage::new(home, Some(home.to_owned()));
            false
        },
        None,
    )
    .await;
    let logs = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join(".claude/projects");
    fs::create_dir_all(&logs).unwrap();
    let at = now_ms().unwrap() - 3000;
    let stamp = chrono::DateTime::from_timestamp_millis(at)
        .unwrap()
        .to_rfc3339();
    let write = |session: &str, name: &str, modified: i64| {
        let record = json!({"type":"assistant","timestamp":stamp,"sessionId":session,
            "message":{"id":"copied","usage":{"input_tokens":21,"output_tokens":8}}});
        let file = fs::File::create(logs.join(name)).unwrap();
        use std::io::Write;
        writeln!(&file, "{record}").unwrap();
        file.set_modified(
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(modified as u64),
        )
        .unwrap();
    };
    write("conversation-retained", "b.jsonl", at + 100);
    write("copy", "a.jsonl", at + 200);
    let read = || {
        request_over_test_connection(
            Arc::clone(&state),
            "account_usage.by_agent",
            "account_usage.by_agent.v1",
            json!({"schemaVersion":1,"hours":1,"providerId":"claude"}),
        )
    };
    let check = |reply: &serde_json::Value| {
        let rows = reply["result"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["agentId"], agent.as_str());
        assert_eq!(rows[0]["calls"], 1);
        assert_eq!(rows[0]["uncertain"], false);
        assert_eq!(reply["result"]["complete"], true);
    };
    // The shared fixture admits just one backend request. Admit both so
    // they compete for the scan cache as they can on a running backend.
    state.request_slots.add_permits(1);
    let (a, b) = tokio::join!(read(), read());
    check(&a);
    check(&b);
    // The bound session must also win when its file's mtime is newer.
    write("conversation-retained", "b.jsonl", at + 300);
    check(&read().await);

    // If another scan outlives this request, its empty reply must tell the
    // CLI that waiting for the cached progress is worthwhile.
    let held = state.account_usage.hold_call_cache().await;
    let busy = read().await;
    assert_eq!(busy["result"]["complete"], false);
    assert_eq!(busy["result"]["resumable"], true);
    assert_eq!(busy["result"]["rows"], json!([]));
    drop(held);
    check(&read().await);
}

#[tokio::test]
async fn first_setup_keeps_chat_when_moving_to_a_terminal() {
    let (_root, state, runtime, agent) = recovery_pool_fixture_on(
        "antigravity",
        None,
        &["new"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            false
        },
        None,
    )
    .await;
    let original = state
        .store
        .agent_interaction_for_agent(&agent)
        .await
        .unwrap();
    let provider = ProviderIdV1::new("antigravity").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let body = crate::agent_recovery::switch_body(
        &agent,
        AgentInteractionProfileV1::NativeCli,
        1,
        policy.accounts[0].execution_profile(),
    );
    let refusal = agent_runtime_transition_apply::apply(&state, "switch", body)
        .await
        .unwrap_err();
    assert_eq!(refusal.code, "antigravity_first_setup_open", "{refusal:?}");
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert!(
        refusal.message.starts_with(
            "Nothing changed. Antigravity's first setup is still open for Shared account new."
        ),
        "{refusal:?}"
    );
    let pool = crate::agent_recovery::observe_pool(
        &state,
        &policy,
        (&policy, &AgentExecutionProfileV1::ProviderDefault),
        None,
        now_ms().unwrap(),
        true,
        &dure_app::EffectiveAccountSetV1::Unrestricted,
    )
    .await
    .unwrap();
    assert_eq!(reference_ids(&pool.set_aside.unusable), ["new"]);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(
        state
            .store
            .agent_interaction_for_agent(&agent)
            .await
            .unwrap(),
        original
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn first_setup_allows_chat_recovery_on_an_unfinished_login() {
    let (_root, state, runtime, agent) = recovery_pool_fixture_on(
        "antigravity",
        None,
        &["new", "ready"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            false
        },
        None,
    )
    .await;
    // agy's quota groups disable spontaneous account moves in the store.
    // A recovery target already chosen for a Chat needs no terminal setup.
    let provider = ProviderIdV1::new("antigravity").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let body = |index: usize| {
        crate::agent_recovery::switch_body(
            &agent,
            AgentInteractionProfileV1::StructuredProtocol,
            1,
            policy.accounts[index].execution_profile(),
        )
    };
    let _guard = state.agent_operations.acquire(&agent).await;
    let pool = crate::agent_recovery::observe_pool(
        &state,
        &policy,
        (&policy, &AgentExecutionProfileV1::ProviderDefault),
        None,
        now_ms().unwrap(),
        false,
        &dure_app::EffectiveAccountSetV1::Unrestricted,
    )
    .await
    .unwrap();
    assert!(!reference_ids(&pool.set_aside.unusable).contains(&"new"));
    agent_runtime_transition_apply::apply_recovery_locked(&state, "limit-one", body(0), false)
        .await
        .unwrap();
    assert_eq!(selected_reference(&state, &agent).await, "new");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn first_setup_on_the_default_login_allows_chat_resume() {
    let (_root, state, runtime, agent) = recovery_pool_fixture_on(
        "antigravity",
        None,
        &["ready"],
        &[],
        |_, home| {
            let cache = home.join(".gemini/antigravity-cli/cache");
            fs::create_dir_all(&cache).unwrap();
            fs::write(
                cache.join("onboarding.json"),
                r#"{"onboardingComplete":false}"#,
            )
            .unwrap();
            false
        },
        None,
    )
    .await;
    let binding = state
        .store
        .agent_interaction_for_agent(&agent)
        .await
        .unwrap()
        .unwrap();
    let mut wire = orchestration_backend_request(&state, "resume", "", Value::Null);
    wire.operation = "agent_conversation.recover".into();
    wire.expected.required_capabilities.clear();
    wire.body = json!({"schemaVersion":1, "expectedBinding":binding});
    dispatch(&state, &wire).await.unwrap();
    assert_eq!(runtime.attaches.load(Ordering::SeqCst), 1);
    assert_eq!(
        state
            .store
            .agent_interaction_for_agent(&agent)
            .await
            .unwrap(),
        Some(binding)
    );
}

#[tokio::test]
async fn first_setup_excludes_even_the_login_with_the_most_room() {
    let now = now_ms().unwrap();
    let (_root, state, _, _) = recovery_pool_fixture_on("antigravity", None, &["new", "ready"], &[], |state, home| {
        logins_signed_in(state, home);
        let reading = |id, used| json!({"credentialId":id, "capturedAt":now/1000, "attemptedAt":now/1000,
            "error":null, "buckets":[{"id":"Gemini Models-5h", "name":"Quota", "group":"Gemini Models",
            "window":"5h", "usedPercent":used, "resetsAt":now/1000+600}]});
        fs::write(home.join("antigravity-usage-snapshots.json"),
            json!({"schemaVersion":1, "snapshots":[reading("new", 1.0), reading("ready", 40.0)]}).to_string()).unwrap();
        false
    }, None).await;
    for (mode, expected) in [(Some("native_cli"), "ready"), (None, "new")] {
        let request = serde_json::from_value(json!({
            "schemaVersion":1, "idempotencyKey":"choice", "projectId":"project-a",
            "providerId":"antigravity", "agentName":"choice", "worktree":{"kind":"project_root"},
            "interactionPreference": mode,
        }))
        .unwrap();
        let best = crate::agent_spawn_preview::alternative(
            &state,
            &request,
            Some("gemini-3-pro"),
            now,
            _root.path(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(best.reference_id(), Some(expected), "{mode:?}");
    }
}

#[tokio::test]
async fn first_setup_allows_chat_to_sleep_and_wake() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, WakeBodyV1, hibernate, wake};
    let (_root, state, runtime, agent) = recovery_pool_fixture_on(
        "antigravity",
        None,
        &["ready"],
        &[],
        |_, home| {
            let cache = home.join(".gemini/antigravity-cli/cache");
            fs::create_dir_all(&cache).unwrap();
            fs::write(
                cache.join("onboarding.json"),
                r#"{"onboardingComplete":false}"#,
            )
            .unwrap();
            false
        },
        None,
    )
    .await;
    let asleep = serde_json::to_value(
        hibernate(
            &state,
            "sleep",
            HibernateBodyV1 {
                schema_version: 1,
                agent_id: agent.clone(),
                expected_source_revision: 1,
                wake_after_stop: false,
                scheduled_work_holds: false,
                stop_background_work: false,
                stop_processes: Vec::new(),
                ended_conversation: None,
                expected_idle: None,
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let operation = OperationIdV1::new(asleep["operationId"].as_str().unwrap()).unwrap();
    let before = state
        .store
        .agent_runtime_transition(&operation)
        .await
        .unwrap()
        .unwrap();
    assert!(before.is_dormant());
    wake(
        &state,
        "wake",
        WakeBodyV1 {
            schema_version: 1,
            agent_id: agent,
            operation_id: operation.clone(),
            expected_journal_revision: before.journal_revision,
            expected_provider_conversation_ref: None,
            message: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn schedule_prune_keeps_a_sleeping_blocked_chat_waiting_for_a_reset() {
    use dispatch_stop_tests::schedule_prune::{cleanup, record_limit, register_chat};
    let reset = now_ms().unwrap() + 60 * 60 * 1000;
    let (root, state, _, agent) =
        recovery_pool_fixture_with(&[], &[], |_, _| false, Some(reset)).await;
    register_chat(&root, &state, &agent).await;
    record_limit(&state).await;
    let hold = crate::agent_recovery::advance(&state, &agent)
        .await
        .unwrap();
    assert!(matches!(
        hold,
        crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(_)
    ));
    put_to_rest(&state, &agent, "sleep").await;
    assert_eq!(cleanup(&state).await["reason"], "working");
}
