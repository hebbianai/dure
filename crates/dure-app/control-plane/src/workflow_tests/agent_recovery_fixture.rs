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

pub(crate) struct RecoveryRuntime {
    store: Arc<SqliteDomainStore>,
    registry: Arc<AgentConversationRuntimeRegistry>,
    commands: Arc<RecoveryCommands>,
    login_probe: StdMutex<Option<Probe>>,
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
        if matches!(*self.login_probe.lock().unwrap(), Some(Probe::SignedOut)) {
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
pub(crate) async fn recovery_pool_fixture(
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

/// Every login answers signed in without running its provider.
pub(crate) fn logins_signed_in(state: &mut ServiceState, home: &Path) {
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

#[derive(Clone)]
enum Probe {
    SignedOut,
    #[cfg(unix)]
    Slow(std::path::PathBuf),
}

impl Probe {
    async fn confirm(
        &self,
        within: std::time::Duration,
    ) -> Result<bool, StructuredProviderRuntimeErrorV1> {
        match (self, within) {
            (Self::SignedOut, _) => Err(crate::codex_structured_connection::signed_out()),
            #[cfg(unix)]
            (Self::Slow(executable), within) => {
                let home = executable.parent().unwrap();
                let environment = ProviderStateEnvironment::new(std::collections::BTreeMap::from(
                    [("CODEX_HOME".into(), home.to_string_lossy().into_owned())],
                ))
                .unwrap();
                crate::codex_structured_connection::confirm_target_login(
                    executable,
                    &environment,
                    Some(home),
                    within,
                )
                .await
            }
        }
    }
}

pub(crate) fn write_codex_account(
    home: &Path,
    directory: Option<&str>,
    workspace_id: &str,
    user_id: Option<&str>,
    plan: &str,
) {
    use base64::Engine as _;
    let dir = match directory {
        Some(directory) => {
            let accounts_dir = home.join("accounts");
            fs::create_dir_all(&accounts_dir).unwrap();
            let dir = accounts_dir.join(directory);
            if !dir.exists() {
                dure_private_files::create_private_directory(&dir).unwrap();
            }
            dir
        }
        None => {
            let dir = home.join(".codex");
            fs::create_dir_all(&dir).unwrap();
            dir
        }
    };
    let mut auth_claims = serde_json::Map::new();
    auth_claims.insert("chatgpt_plan_type".into(), json!(plan));
    if let Some(user_id) = user_id {
        auth_claims.insert("chatgpt_user_id".into(), json!(user_id));
    }
    let claims = json!({ "https://api.openai.com/auth": auth_claims });
    let token = format!(
        "header.{}.signature",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    fs::write(
        dir.join("auth.json"),
        json!({ "tokens": { "account_id": workspace_id, "id_token": token } }).to_string(),
    )
    .unwrap();
}
