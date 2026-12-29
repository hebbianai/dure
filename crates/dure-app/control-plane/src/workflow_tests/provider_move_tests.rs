//! An agent goes on with another provider (#2857), as
//! `dure runtime switch AGENT chat|terminal --provider codex --account ACCOUNT`
//! asks. A terminal's whole move runs on a real Host, in
//! `native_account_recovery_tests`.

use super::*;
use crate::provider_credential_profile::{
    NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
    ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
    RegisterProviderCredentialProfileBodyV1,
};
use crate::provider_login_observation::{ProviderLoginObservationV1, StoredLoginV1};
use crate::structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntime,
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
    StructuredProviderRuntimeFuture, StructuredProviderRuntimeRegistry, StructuredStop,
    StructuredStopFuture,
};
use agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1;
use dure_app::{
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentQueuedTurnStore as _,
    AgentRecoveryStopV1, AgentRecoveryStore as _, AgentRuntimeReplacementAuthorityV1,
    AgentRuntimeReplacementV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTimelineMessageRoleV1, AgentTimelineMutationV1,
    ProviderCredentialProfileV1, ProviderOrganizationKindV1, ProviderOrganizationV1,
    ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
};
use std::path::Path;

/// One provider's Chat runtime. Its source stops; its target goes on in the
/// Agent's conversation, as the managed runtime does, and finds it there
/// again when it starts a second time.
struct ChatRuntime {
    provider: &'static str,
    store: Arc<SqliteDomainStore>,
    stops: AtomicUsize,
    opens: StdMutex<Vec<StructuredProviderOpenRequestV1>>,
    /// Fails its next start once the conversation is its own.
    fail_once_published: AtomicBool,
    /// This host has no program of the provider.
    missing: AtomicBool,
}

impl ChatRuntime {
    fn new(provider: &'static str, store: &Arc<SqliteDomainStore>) -> Arc<Self> {
        Arc::new(Self {
            provider,
            store: Arc::clone(store),
            stops: AtomicUsize::new(0),
            opens: StdMutex::new(Vec::new()),
            fail_once_published: AtomicBool::new(false),
            missing: AtomicBool::new(false),
        })
    }

    fn unavailable() -> StructuredProviderRuntimeErrorV1 {
        StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
            "fixture_chat_unavailable",
        )
    }

    async fn go_on(
        &self,
        request: StructuredProviderOpenRequestV1,
    ) -> Result<AgentInteractionBindingV1, StructuredProviderRuntimeErrorV1> {
        self.opens.lock().unwrap().push(request.clone());
        let provider = ProviderIdV1::new(self.provider).unwrap();
        let existing = self
            .store
            .agent_interaction_for_agent(&request.agent_id)
            .await
            .unwrap()
            .unwrap();
        let target = if existing.provider_id == provider
            && existing
                .runtime
                .runtime_generation
                .starts_with(self.provider)
        {
            existing
        } else {
            self.store
                .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                    schema_version: 1,
                    interaction_session_id: existing.interaction_session_id.clone(),
                    expected_binding_revision: existing.binding_revision,
                    source: existing.runtime.clone(),
                    source_execution_profile: existing.execution_profile.clone(),
                    target: AgentProviderRuntimeFenceV1 {
                        runtime_generation: format!("{}-runtime-1", self.provider),
                        provider_epoch: format!("{}-server-1", self.provider),
                    },
                    target_execution_profile: request.execution_profile,
                    provider_conversation_ref: request.provider_conversation_ref,
                    replaced_at_ms: now_ms().unwrap().max(existing.updated_at_ms),
                    target_provider_id: (existing.provider_id != provider).then_some(provider),
                })
                .await
                .map_err(|_| Self::unavailable())?
        };
        if self.fail_once_published.swap(false, Ordering::SeqCst) {
            return Err(Self::unavailable());
        }
        Ok(target)
    }
}

impl StructuredProviderRuntime for ChatRuntime {
    fn starts_moved_conversations(&self) -> bool {
        self.provider == "codex"
    }
    fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        if self.missing.load(Ordering::SeqCst) {
            return Err(Self::unavailable());
        }
        Ok(())
    }
    fn open(
        &self,
        _: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(Self::unavailable()) })
    }
    fn attach_existing<'a>(
        &'a self,
        _: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move { Ok(binding.clone()) })
    }
    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        _: &'a AgentRuntimeTransitionRecordV1,
        _: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(self.go_on(request))
    }
    fn stop_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn retire_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(Self::unavailable()) })
    }
    fn stop_current<'a>(&'a self, _: &'a AgentInteractionBindingV1) -> StructuredStopFuture<'a> {
        Box::pin(async { Ok(StructuredStop::fixture()) })
    }
}

/// What Codex's record says of the agent's folder, and what Claude Code's does.
pub(super) struct Trust {
    pub(super) given: AtomicBool,
    pub(super) of_claude: AtomicBool,
    /// Whether Codex has a record that takes an answer.
    kept: AtomicBool,
}

impl Trust {
    fn given() -> Arc<Self> {
        Arc::new(Self {
            given: AtomicBool::new(true),
            of_claude: AtomicBool::new(true),
            kept: AtomicBool::new(true),
        })
    }
}

/// The organization this host records for each provider's login.
struct Logins {
    claude: Option<ProviderOrganizationV1>,
    codex: Option<ProviderOrganizationV1>,
    trust: Arc<Trust>,
    delegate: NativeProviderCredentialProfileLaunchPreparer,
}

impl ProviderCredentialProfileLaunchPreparer for Logins {
    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    > {
        self.delegate.prepare(provider_id, directory)
    }

    fn observe_login(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        reference_ids: &[String],
        observed_at_ms: i64,
    ) -> ProviderLoginObservationV1 {
        ProviderLoginObservationV1 {
            organization: match provider_id.as_str() {
                "codex" => self.codex.clone(),
                _ => self.claude.clone(),
            },
            ..self
                .delegate
                .observe_login(provider_id, directory, reference_ids, observed_at_ms)
        }
    }

    fn workspace_trusted(
        &self,
        provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _workspace: &Path,
    ) -> Result<bool, &'static str> {
        let trust = match provider_id.as_str() {
            "claude" => &self.trust.of_claude,
            _ => &self.trust.given,
        };
        Ok(trust.load(Ordering::SeqCst))
    }

    fn takes_folder_trust(&self, _provider_id: &ProviderIdV1, _directory: Option<&Path>) -> bool {
        self.trust.kept.load(Ordering::SeqCst)
    }

    fn stored_login<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = StoredLoginV1> + Send + 'a>> {
        self.delegate.stored_login(provider_id, environment)
    }
}

fn organization(id: &str, kind: ProviderOrganizationKindV1) -> Option<ProviderOrganizationV1> {
    Some(ProviderOrganizationV1 {
        id: id.into(),
        name: None,
        plan: None,
        kind: Some(kind),
    })
}

fn personal(id: &str) -> Option<ProviderOrganizationV1> {
    organization(id, ProviderOrganizationKindV1::Personal)
}

fn company(id: &str) -> Option<ProviderOrganizationV1> {
    organization(id, ProviderOrganizationKindV1::Company)
}

/// Has `state` read both providers' logins as one person's own, from the
/// account folders under `root`.
#[cfg(unix)]
pub(super) fn use_personal_logins(state: &mut ServiceState, root: &Path) -> Arc<Trust> {
    let trust = Trust::given();
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(Logins {
            claude: personal("user-claude"),
            codex: personal("user-codex"),
            trust: Arc::clone(&trust),
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.to_path_buf(),
                Some(root.to_path_buf()),
            ),
        }),
    ));
    trust
}

struct Fixture {
    root: TempDir,
    _destination: TempDir,
    state: ServiceState,
    claude: Arc<ChatRuntime>,
    codex: Arc<ChatRuntime>,
    codex_login: AgentExecutionProfileV1,
    trust: Arc<Trust>,
}

/// A Chat agent on Claude, a Codex login beside it, and what the host
/// records of each login's organization.
async fn fixture(
    claude: Option<ProviderOrganizationV1>,
    codex: Option<ProviderOrganizationV1>,
) -> Fixture {
    fixture_in(AgentInteractionProfileV1::StructuredProtocol, claude, codex).await
}

/// The same with the agent in this kind of view.
async fn fixture_in(
    view: AgentInteractionProfileV1,
    claude: Option<ProviderOrganizationV1>,
    codex: Option<ProviderOrganizationV1>,
) -> Fixture {
    let (root, destination, mut state, _) =
        super::project_move_tests::setup_provider_mode(Vec::new(), "claude", view).await;
    state.agent_providers = Arc::new(
        provider_extension::test_local_agent_provider_registry_with_chat(&["claude", "codex"]),
    );
    let folder = root.path().join("accounts/codex-work");
    dure_private_files::create_private_directory(&folder).unwrap();
    let registered = state
        .credential_profiles
        .register(RegisterProviderCredentialProfileBodyV1 {
            schema_version: 1,
            provider_id: "codex".into(),
            reference_id: "codex-work".into(),
            profile_directory_name: "codex-work".into(),
        })
        .await
        .unwrap();
    let trust = Trust::given();
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(Logins {
            claude,
            codex,
            trust: Arc::clone(&trust),
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
        }),
    ));
    let (claude, codex) = install_chat_runtimes(&mut state);
    Fixture {
        root,
        _destination: destination,
        state,
        claude,
        codex,
        codex_login: AgentExecutionProfileV1::CredentialReference {
            reference_id: registered.reference_id,
            credential_generation: Some(registered.credential_generation),
        },
        trust,
    }
}

fn install_chat_runtimes(state: &mut ServiceState) -> (Arc<ChatRuntime>, Arc<ChatRuntime>) {
    let claude = ChatRuntime::new("claude", &state.store);
    let codex = ChatRuntime::new("codex", &state.store);
    let mut runtimes = StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(ProviderIdV1::new("claude").unwrap(), claude.clone())
        .unwrap();
    runtimes
        .register(ProviderIdV1::new("codex").unwrap(), codex.clone())
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    (claude, codex)
}

fn agent() -> AgentIdV1 {
    AgentIdV1::new("coordinator-1").unwrap()
}

fn go_on_with_codex(login: &AgentExecutionProfileV1) -> AgentRuntimeTransitionApplyBodyV1 {
    AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(login.clone()),
        target_launch_selection: None,
        target_provider_id: Some(ProviderIdV1::new("codex").unwrap()),
    }
}

async fn selected_provider(state: &ServiceState) -> String {
    let selection = state.store.agent_runtime_selection(&agent()).await.unwrap();
    selection.unwrap().provider_id.as_str().to_owned()
}

/// What the person asked, in the Claude conversation.
async fn the_person_asked(state: &ServiceState, text: &str) {
    let asked = AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown: text.into(),
    };
    record_in_claude(state, 1, "person-asked", asked).await;
}

/// The next record of the Claude conversation.
async fn record_in_claude(
    state: &ServiceState,
    sequence: i64,
    id: &str,
    body: AgentTimelineItemBodyV1,
) {
    let binding = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence,
            },
            source_fingerprint: id.into(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body,
                    created_at_ms: 2,
                },
            }],
            recorded_at_ms: 2,
        })
        .await
        .unwrap();
}

/// The backend can't tell the person's own command from an agent's: the
/// caller an agent names is a claim, and every process runs as the same
/// user. So every move to another provider keeps the organization rule an
/// automatic move keeps: a company login's work never goes to a personal
/// login or to another company's, nor where the organization is unknown.
/// Two personal logins share. A refused move stops nothing.
#[tokio::test]
async fn a_move_to_another_providers_login_keeps_the_organization_rule() {
    for (claude, codex) in [
        (company("org-acme"), personal("user-codex")),
        (company("org-acme"), company("org-other")),
        (company("org-acme"), None),
        (personal("user-claude"), company("org-acme")),
    ] {
        let case = format!("{claude:?} to {codex:?}");
        let fixture = fixture(claude, codex).await;
        let error = agent_runtime_transition_apply::apply(
            &fixture.state,
            "move-refused",
            go_on_with_codex(&fixture.codex_login),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.code, "agent_runtime_transition_request_invalid",
            "{case}"
        );
        assert!(
            error
                .message
                .starts_with("Work moves to another provider only between personal logins"),
            "{case}: {}",
            error.message
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0, "{case}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty(), "{case}");
        assert_eq!(selected_provider(&fixture.state).await, "claude", "{case}");
    }
}

/// A recovery group is a boundary for cross-provider moves too: when either
/// the source login or the target login is named in a recovery group of its
/// own provider, the move is refused with `"{C} isn't in a group with {A}."`
/// even when both accounts are personal plans (#4643).
#[tokio::test]
async fn a_move_to_another_providers_login_respects_recovery_groups() {
    use dure_app::{
        ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
    };

    for (case, group_source) in [("source grouped", true), ("target grouped", false)] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let source_ref = state
            .store
            .agent_runtime_selection(&agent())
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id()
            .unwrap_or("default")
            .to_owned();
        if group_source {
            state
                .store
                .put_provider_recovery_policy(
                    &ProviderRecoveryPolicyPutV1 {
                        schema_version: 1,
                        provider_id: ProviderIdV1::new("claude").unwrap(),
                        expected_revision: 0,
                        idempotency_key: "group-claude-source".into(),
                        enabled: true,
                        accounts: Vec::new(),
                        continue_after_reset: false,
                        groups: vec![ProviderRecoveryGroupV1 {
                            name: "Client X".into(),
                            accounts: vec![source_ref.clone(), "claude-backup".into()],
                        }],
                        go_on_with: None,
                        terminals_go_on_with: None,
                    },
                    10,
                )
                .await
                .unwrap();
        } else {
            let codex_ref = fixture
                .codex_login
                .reference_id()
                .expect("codex reference")
                .to_owned();
            state
                .store
                .put_provider_recovery_policy(
                    &ProviderRecoveryPolicyPutV1 {
                        schema_version: 1,
                        provider_id: ProviderIdV1::new("codex").unwrap(),
                        expected_revision: 0,
                        idempotency_key: "group-codex-target".into(),
                        enabled: true,
                        accounts: Vec::new(),
                        continue_after_reset: false,
                        groups: vec![ProviderRecoveryGroupV1 {
                            name: "Codex isolated".into(),
                            accounts: vec![codex_ref, "codex-backup".into()],
                        }],
                        go_on_with: None,
                        terminals_go_on_with: None,
                    },
                    10,
                )
                .await
                .unwrap();
        }
        let error = agent_runtime_transition_apply::apply(
            state,
            "move-refused-group",
            go_on_with_codex(&fixture.codex_login),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.code, "agent_runtime_transition_request_invalid",
            "{case}"
        );
        let target_name = fixture.codex_login.reference_id().unwrap();
        assert_eq!(
            error.message,
            format!("{target_name} isn't in a group with {source_ref}."),
            "{case}"
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0, "{case}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty(), "{case}");
        assert_eq!(selected_provider(state).await, "claude", "{case}");
    }
}

/// A cross-provider move from a login signed in to the same provider account
/// as a grouped account (including `default`) is refused as `OutsideGroup`,
/// while a login whose provider account cannot be known does not count as
/// inside the group (#4643).
#[tokio::test]
async fn a_move_to_another_provider_matches_group_by_provider_account_and_skips_unknown() {
    use dure_app::{ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore};

    for (case, default_account_uuid, expect_refused) in [
        (
            "same provider account as grouped account",
            Some("acct-shared-a"),
            true,
        ),
        (
            "unknown provider account does not count as in group",
            None,
            false,
        ),
    ] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let claude_provider = ProviderIdV1::new("claude").unwrap();
        // Register a grouped Claude profile folder signed in to `acct-shared-a`.
        let grouped_dir = fixture.root.path().join("accounts/claude-grouped");
        dure_private_files::create_private_directory(&grouped_dir).unwrap();
        fs::write(
            grouped_dir.join(".claude.json"),
            json!({ "oauthAccount": {
                "accountUuid": "acct-shared-a",
                "organizationUuid": "user-claude",
                "organizationType": "claude_max",
            }})
            .to_string(),
        )
        .unwrap();
        state
            .credential_profiles
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "claude-grouped".into(),
                profile_directory_name: "claude-grouped".into(),
            })
            .await
            .unwrap();
        let mut default_oauth = serde_json::Map::new();
        if let Some(uuid) = default_account_uuid {
            default_oauth.insert("accountUuid".into(), json!(uuid));
        }
        default_oauth.insert("organizationUuid".into(), json!("user-claude"));
        default_oauth.insert("organizationType".into(), json!("claude_max"));
        fs::write(
            fixture.root.path().join(".claude.json"),
            json!({ "oauthAccount": default_oauth }).to_string(),
        )
        .unwrap();
        // Move the Claude agent onto Claude's `default` login before grouping.
        agent_runtime_transition_apply::apply(
            state,
            "move-to-claude-default",
            AgentRuntimeTransitionApplyBodyV1 {
                target_provider_id: None,
                ..go_on_with_codex(&AgentExecutionProfileV1::ProviderDefault)
            },
        )
        .await
        .unwrap();
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: claude_provider,
                    expected_revision: 0,
                    idempotency_key: "group-claude-provider-account".into(),
                    enabled: true,
                    accounts: Vec::new(),
                    continue_after_reset: false,
                    groups: vec![ProviderRecoveryGroupV1 {
                        name: "Client X".into(),
                        accounts: vec!["claude-grouped".into(), "claude-backup".into()],
                    }],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                10,
            )
            .await
            .unwrap();

        let mut move_body = go_on_with_codex(&fixture.codex_login);
        move_body.expected_source_revision = Some(2);
        let result =
            agent_runtime_transition_apply::apply(state, "move-provider-account-group", move_body)
                .await;
        if expect_refused {
            let error = result.unwrap_err();
            let target_name = fixture.codex_login.reference_id().unwrap();
            assert_eq!(
                error.code, "agent_runtime_transition_request_invalid",
                "{case}"
            );
            assert_eq!(
                error.message,
                format!("{target_name} isn't in a group with default."),
                "{case}"
            );
            assert_eq!(selected_provider(state).await, "claude", "{case}");
        } else {
            result.expect(case);
            assert_eq!(selected_provider(state).await, "codex", "{case}");
        }
    }
}

/// If the recovery policy or registered accounts cannot be read, a move to
/// another provider must refuse with a retryable error rather than assuming
/// no groups exist and letting two personal logins cross a group boundary
/// (#4643).
#[tokio::test]
async fn a_move_to_another_provider_refuses_when_policy_or_accounts_cannot_be_read() {
    for (case, drop_sql) in [
        ("unreadable policy", "DROP TABLE provider_recovery_policies"),
        (
            "unreadable accounts",
            "DROP TABLE provider_credential_profiles",
        ),
    ] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let options =
            sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
        let mut conn = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&options)
            .await
            .unwrap();
        // Disable foreign-key checks so dropping provider_credential_profiles
        // succeeds even when child tables reference it.
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query(drop_sql).execute(&mut conn).await.unwrap();
        sqlx::Connection::close(conn).await.unwrap();

        let error = agent_runtime_transition_apply::apply(
            state,
            "move-refused-unreadable",
            go_on_with_codex(&fixture.codex_login),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.disposition,
            BackendFailureDispositionV1::RetrySame,
            "{case}"
        );
        assert!(
            error.message.contains("Nothing was stopped or changed."),
            "{case}: unexpected message: {}",
            error.message
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0, "{case}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty(), "{case}");
        assert_eq!(selected_provider(state).await, "claude", "{case}");
    }
}

/// The agent stays the same agent: the same conversation, now on Codex in a
/// conversation of its own, on the login named, in the mode it had, and
/// told first what the person asked and what was done.
#[tokio::test]
async fn a_chat_agent_goes_on_with_codex_and_is_handed_its_work() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV with semicolons and a decimal comma.").await;
    state.store.keep_agent_awake(&agent(), true).await.unwrap();
    let before = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();

    let receipt = agent_runtime_transition_apply::apply(
        state,
        "move-to-codex",
        go_on_with_codex(&fixture.codex_login),
    )
    .await
    .unwrap();

    assert_eq!(
        serde_json::to_value(&receipt).unwrap()["providerId"],
        "codex"
    );
    assert_eq!(selected_provider(state).await, "codex");
    let record = state.store.agent(&agent()).await.unwrap().unwrap();
    assert_eq!(record.provider_id.as_str(), "codex");
    // Kept awake is the Agent's, not its provider's (#3928).
    assert!(state.store.agent_kept_awake(&agent()).await.unwrap());
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
    let opens = fixture.codex.opens.lock().unwrap().clone();
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].provider_conversation_ref, None);
    assert_eq!(opens[0].execution_profile, fixture.codex_login);
    assert_eq!(opens[0].permission_mode, ProviderPermissionModeV1::Default);
    let after = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.interaction_session_id, before.interaction_session_id);
    assert_eq!(after.timeline_epoch, before.timeline_epoch);
    assert_eq!(after.provider_id.as_str(), "codex");

    let queued = state
        .store
        .read_queued_agent_turns(&after.interaction_session_id, 0)
        .await
        .unwrap();
    let waiting = queued.inputs.first().expect("the handover waits");
    // The person sees one line naming the provider, never the handover as
    // their own message.
    assert_eq!(
        waiting.notice,
        Some(dure_app::AgentNoticeV1::provider_move(
            dure_app::ProviderIdV1::new("claude").unwrap(),
            dure_app::ProviderIdV1::new("codex").unwrap(),
            None,
        ))
    );
    let handover = &waiting.preview;
    assert!(
        handover.starts_with(
            "You are this agent, going on with its work. Until now it ran on Claude Code; \
             the person moved it to Codex."
        ),
        "{handover}"
    );
    assert!(
        handover.contains("Export as CSV with semicolons and a decimal comma."),
        "{handover}"
    );
    // Its end, past what a preview shows, says what may still run (#4681).
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(fixture.root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let whole: String = sqlx::query_scalar(
        "SELECT json_extract(record_json, '$.intent.input') FROM agent_queued_turns",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(
        whole.ends_with(agent_runtime_transition_apply::left_work::NOT_KNOWN),
        "{whole}"
    );

    // The same request again is answered as the move was, and moves nothing.
    let again = agent_runtime_transition_apply::apply(
        state,
        "move-to-codex",
        go_on_with_codex(&fixture.codex_login),
    )
    .await
    .unwrap();
    assert_eq!(again, receipt);
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
    // A press made again where Dure couldn't tell whether the move went ahead
    // is a new request, built on what the Agent runs on now: it finds the
    // Agent already there and moves nothing either (#2662).
    let moved = state
        .store
        .agent_runtime_selection(&agent())
        .await
        .unwrap()
        .unwrap();
    let pressed_again = agent_runtime_transition_apply::apply(
        state,
        "move-to-codex-pressed-again",
        AgentRuntimeTransitionApplyBodyV1 {
            expected_source_revision: Some(moved.revision),
            ..go_on_with_codex(&fixture.codex_login)
        },
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&pressed_again).unwrap()["providerId"],
        "codex"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent())
            .await
            .unwrap()
            .unwrap()
            .revision,
        moved.revision
    );
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
    assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 0);
    // A later change of the Agent finds its runtime's lineage across the move.
    assert!(
        state
            .store
            .agent_runtime_checkout(&agent())
            .await
            .unwrap()
            .is_none()
    );
    let selection = state
        .store
        .agent_runtime_selection(&agent())
        .await
        .unwrap()
        .unwrap();
    crate::agent_runtime_checkout::resolve(
        state,
        &selection,
        &dure_app::AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: after },
    )
    .await
    .unwrap();
}

/// A terminal keeps its person's unsent text, also at its limit, where a
/// change of account goes over it; and it never goes on in a Chat.
#[tokio::test]
async fn a_terminal_with_unsent_text_or_asked_into_a_chat_is_left_as_it_was() {
    let terminal = AgentInteractionProfileV1::NativeCli;
    let mut fixture = fixture_in(terminal, personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    let at_limit = serde_json::json!({
        "attention": "error", "attention_id": "attention-4", "turn_failure": "usage_limit"
    });
    super::project_move_tests::write_restart_inspection_for(
        &mut fixture.state,
        "claude",
        at_limit,
        true,
        None,
        "conversation-1",
    );
    let ask = |view| AgentRuntimeTransitionApplyBodyV1 {
        target_interaction_profile: view,
        ..go_on_with_codex(&fixture.codex_login)
    };
    let unsent = agent_runtime_transition_apply::apply(&fixture.state, "unsent", ask(terminal))
        .await
        .unwrap_err();
    assert_eq!(unsent.code, "agent_runtime_source_busy");
    assert_eq!(
        unsent.details.as_ref().unwrap()["reasonCode"],
        "controller_input_pending"
    );
    assert!(
        unsent
            .message
            .contains("Send or clear it, then go on with Codex."),
        "{}",
        unsent.message
    );
    // So it is while its conversation can't be read.
    super::project_move_tests::write_restart_inspection_for(
        &mut fixture.state,
        "claude",
        serde_json::json!({ "attention": "error", "attention_id": "attention-4",
            "turn_failure": "usage_limit" }),
        false,
        None,
        "conversation-1",
    );
    let unread = agent_runtime_transition_apply::apply(&fixture.state, "unread", ask(terminal))
        .await
        .unwrap_err();
    assert_eq!(
        unread.code,
        "agent_runtime_provider_conversation_unavailable"
    );
    let into_chat = agent_runtime_transition_apply::apply(
        &fixture.state,
        "into-chat",
        ask(AgentInteractionProfileV1::StructuredProtocol),
    )
    .await
    .unwrap_err();
    assert_eq!(into_chat.code, "agent_runtime_transition_request_invalid");
    assert_eq!(selected_provider(&fixture.state).await, "claude");
    assert!(
        fixture
            .state
            .store
            .active_agent_runtime_transition(&agent())
            .await
            .unwrap()
            .is_none()
    );
}

/// Between terminals an agent goes on between Claude Code and Codex alone, and
/// any other move is refused before its terminal is looked at.
#[tokio::test]
async fn a_terminal_goes_on_with_no_other_provider() {
    let terminal = AgentInteractionProfileV1::NativeCli;
    for (source, target) in [("codex", "gemini"), ("claude", "gemini")] {
        let (_root, _destination, mut state, launcher) =
            super::project_move_tests::setup_provider_mode(Vec::new(), source, terminal).await;
        make_fixture_mutation_authority(&mut state);
        let refused = agent_runtime_transition_apply::apply(
            &state,
            "other-direction",
            AgentRuntimeTransitionApplyBodyV1 {
                target_interaction_profile: terminal,
                target_provider_id: Some(ProviderIdV1::new(target).unwrap()),
                ..go_on_with_codex(&AgentExecutionProfileV1::ProviderDefault)
            },
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "agent_runtime_native_profile_unavailable");
        assert!(
            refused
                .message
                .contains("only between Claude Code and Codex")
        );
        assert_eq!(selected_provider(&state).await, source);
        assert!(launcher.requests().is_empty());
        assert!(
            state
                .store
                .active_agent_runtime_transition(&agent())
                .await
                .unwrap()
                .is_none()
        );
    }
}

/// The source's provider stops the source and the target's starts the
/// target: a backend that ends after the source stopped and Codex took the
/// conversation, but before the move committed, finishes it on Codex when
/// it starts again, and never stops the source a second time.
#[tokio::test]
async fn a_move_cut_by_a_backend_restart_finishes_on_the_target_provider() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    fixture
        .codex
        .fail_once_published
        .store(true, Ordering::SeqCst);
    agent_runtime_transition_apply::apply(
        &fixture.state,
        "move-cut",
        go_on_with_codex(&fixture.codex_login),
    )
    .await
    .unwrap_err();
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
    assert_eq!(selected_provider(&fixture.state).await, "claude");
    let published = fixture
        .state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(published.provider_id.as_str(), "codex");

    let database_path = fixture.root.path().join("domain.sqlite");
    let (mut reopened, _) = reopen_fixture_service_state(&fixture.state, &database_path).await;
    reopened.agent_providers = Arc::clone(&fixture.state.agent_providers);
    let (claude, codex) = install_chat_runtimes(&mut reopened);
    make_fixture_mutation_authority(&mut reopened);
    let reopened = Arc::new(reopened);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&reopened)));
    let started = std::time::Instant::now();
    while selected_provider(&reopened).await != "codex" {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the move was not finished"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    recovery.abort();
    assert_eq!(claude.stops.load(Ordering::SeqCst), 0);
    assert_eq!(codex.opens.lock().unwrap().len(), 1);
    let record = reopened.store.agent(&agent()).await.unwrap().unwrap();
    assert_eq!(record.provider_id.as_str(), "codex");
    assert_eq!(
        reopened
            .store
            .agent_interaction_for_agent(&agent())
            .await
            .unwrap(),
        Some(published)
    );
}

/// The person let Claude's Chats go on with the Codex login at a limit, and
/// the agent's turn stopped at one.
async fn stopped_at_a_limit_with_codex_allowed(
    fixture: &Fixture,
    resets_at_ms: Option<i64>,
    groups: Vec<dure_app::ProviderRecoveryGroupV1>,
) {
    let state = &fixture.state;
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = fixture.codex_login.clone()
    else {
        unreachable!("a registered login")
    };
    let failed_at_ms = now_ms().unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                expected_revision: 0,
                idempotency_key: "go-on-with-codex".into(),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: resets_at_ms.is_some(),
                groups,
                go_on_with: Some(vec![ProviderRecoveryAccountV1 {
                    profile: ProviderCredentialProfileV1 {
                        schema_version: 1,
                        provider_id: ProviderIdV1::new("codex").unwrap(),
                        reference_id,
                        credential_generation: credential_generation.unwrap(),
                    },
                    name: "Codex".into(),
                }]),
                terminals_go_on_with: None,
            },
            failed_at_ms - 1,
        )
        .await
        .unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    // Its provider still runs: recovery moves no Chat it can't see.
    state
        .agent_conversation_runtimes
        .register(
            binding.clone(),
            Arc::new(super::agent_recovery_tests::RecoveryCommands::default()),
        )
        .unwrap();
    super::agent_recovery_tests::fail_chat(state, binding, resets_at_ms, failed_at_ms).await;
}

/// A full limit never makes an agent wait where its person let it go on
/// elsewhere (#2857): it moves once, is handed its work once, and the person
/// sees the same one line as after their own move. The failed input isn't
/// sent again, since the handover goes on with it, also when the backend
/// ended before the handover was given.
#[tokio::test]
async fn at_a_limit_a_chat_goes_on_with_the_provider_its_person_allowed() {
    for cut in [false, true] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        stopped_at_a_limit_with_codex_allowed(&fixture, None, Vec::new()).await;
        let state = Arc::new(fixture.state);
        // Whoever is told of the stop meanwhile hears that recovery may act.
        let stop = crate::limit_stop::limit_stop(&state, &agent(), None, now_ms().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stop.recovery, crate::limit_stop::LimitRecovery::Undecided);
        if cut {
            // The backend ends between the committed move and its handover:
            // nothing is queued, and the attempt never settles.
            sql(
                &state,
                "CREATE TRIGGER cut BEFORE INSERT ON agent_queued_turns \
                 BEGIN SELECT RAISE(ABORT, 'cut'); END",
            )
            .await;
        }
        let advanced = crate::agent_recovery::advance(&state, &agent()).await;
        let attempts = state.store.agent_recovery_attempts(&agent()).await.unwrap();
        assert_eq!(
            advanced,
            Ok(crate::agent_recovery::AgentRecoveryHoldV1::Released),
            "{cut}: {attempts:?}"
        );
        assert_eq!(selected_provider(&state).await, "codex", "{cut}");
        assert_eq!(attempts.len(), 1, "{cut}");
        assert_eq!(
            attempts[0].stopped(),
            Some(&AgentRecoveryStopV1::Superseded),
            "{cut}"
        );
        let binding = state
            .store
            .agent_interaction_for_agent(&agent())
            .await
            .unwrap()
            .unwrap();
        let handovers = async || {
            state
                .store
                .read_queued_agent_turns(&binding.interaction_session_id, 0)
                .await
                .unwrap()
                .inputs
        };
        if cut {
            assert!(handovers().await.is_empty());
            sql(&state, "DROP TRIGGER cut").await;
            sql(
                &state,
                "UPDATE agent_recoveries SET record_json = json_remove(record_json, '$.stopped')",
            )
            .await;
        }
        // The next backend finishes what is left, and once is enough.
        for _ in 0..2 {
            crate::agent_recovery::advance(&state, &agent())
                .await
                .unwrap();
        }
        let given = handovers().await;
        assert_eq!(given.len(), 1, "{cut}");
        assert_eq!(
            given[0].notice,
            Some(dure_app::AgentNoticeV1::provider_move(
                ProviderIdV1::new("claude").unwrap(),
                ProviderIdV1::new("codex").unwrap(),
                Some(dure_app::AgentTurnFailureReasonV1::UsageLimit),
            )),
            "{cut}"
        );
        let handover = &given[0].preview;
        assert!(
            handover.contains(
                "its Claude Code accounts reached their limits, so Dure moved it to Codex"
            ),
            "{cut}: {handover}"
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1, "{cut}");
        assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1, "{cut}");
        let moves = crate::agent_recovery::agent_recovery_moves(&state, &agent())
            .await
            .unwrap();
        assert_eq!(moves.len(), 1, "{cut}");
    }
}

async fn sql(state: &ServiceState, statement: &'static str) {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(statement).execute(&pool).await.unwrap();
    pool.close().await;
}

/// Another provider that can't take the agent takes nothing from it: it
/// still waits for its own reset.
#[tokio::test]
async fn a_provider_that_cant_start_leaves_the_wait_for_the_reset() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    fixture.codex.missing.store(true, Ordering::SeqCst);
    let resets_at_ms = now_ms().unwrap() + 3_600_000;
    stopped_at_a_limit_with_codex_allowed(&fixture, Some(resets_at_ms), Vec::new()).await;
    let state = Arc::new(fixture.state);
    let held = crate::agent_recovery::advance(&state, &agent()).await;
    let attempts = state.store.agent_recovery_attempts(&agent()).await.unwrap();
    assert!(
        matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= resets_at_ms),
        "{held:?} {attempts:?}"
    );
    assert_eq!(attempts[0].stopped(), None);
    assert_eq!(selected_provider(&state).await, "claude");
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
}

/// Taking the permission back before the move takes the move back, not the
/// wait for the reset the agent would have had without it.
#[tokio::test]
async fn a_permission_taken_back_leaves_the_wait_for_the_reset() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    let resets_at_ms = now_ms().unwrap() + 3_600_000;
    stopped_at_a_limit_with_codex_allowed(&fixture, Some(resets_at_ms), Vec::new()).await;
    let state = Arc::new(fixture.state);
    let prepared = state
        .store
        .prepare_agent_recovery(&agent(), now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    assert!(prepared.other_provider().is_some());
    let claude = ProviderIdV1::new("claude").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&claude)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: claude,
                expected_revision: policy.revision,
                idempotency_key: "no-longer-codex".into(),
                enabled: policy.enabled,
                accounts: policy.accounts,
                continue_after_reset: policy.continue_after_reset,
                groups: policy.groups,
                go_on_with: Some(Vec::new()),
                terminals_go_on_with: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let held = crate::agent_recovery::advance(&state, &agent()).await;
    assert!(
        matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= resets_at_ms),
        "{held:?}"
    );
    assert_eq!(selected_provider(&state).await, "claude");
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
}

/// An account in a recovery group shares agents within that group only, so on
/// either side it keeps the agent from another provider: it waits for its own
/// reset, and no switch is tried (#4643).
#[tokio::test]
async fn at_a_limit_an_account_in_a_group_goes_to_no_other_provider() {
    let group = |account: &str| {
        vec![dure_app::ProviderRecoveryGroupV1 {
            name: "Client X".into(),
            accounts: vec![account.into(), "backup".into()],
        }]
    };
    for source_grouped in [true, false] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        let selection = fixture
            .state
            .store
            .agent_runtime_selection(&agent())
            .await
            .unwrap()
            .unwrap();
        let claude = selection
            .execution_profile
            .reference_id()
            .unwrap_or("default");
        if !source_grouped {
            fixture
                .state
                .store
                .put_provider_recovery_policy(
                    &ProviderRecoveryPolicyPutV1 {
                        schema_version: 1,
                        provider_id: ProviderIdV1::new("codex").unwrap(),
                        expected_revision: 0,
                        idempotency_key: "codex-group".into(),
                        enabled: false,
                        accounts: Vec::new(),
                        continue_after_reset: false,
                        groups: group(fixture.codex_login.reference_id().unwrap()),
                        go_on_with: None,
                        terminals_go_on_with: None,
                    },
                    10,
                )
                .await
                .unwrap();
        }
        let resets_at_ms = now_ms().unwrap() + 3_600_000;
        let groups = if source_grouped {
            group(claude)
        } else {
            Vec::new()
        };
        stopped_at_a_limit_with_codex_allowed(&fixture, Some(resets_at_ms), groups).await;
        let state = Arc::new(fixture.state);
        let held = crate::agent_recovery::advance(&state, &agent()).await;
        let attempts = state.store.agent_recovery_attempts(&agent()).await.unwrap();
        assert!(
            matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= resets_at_ms),
            "{source_grouped}: {held:?} {attempts:?}"
        );
        // The look set it aside; no switch was asked for and refused.
        assert_eq!(attempts[0].target(), None, "{source_grouped}");
        let operation_id = attempts[0].runtime_operation_id().unwrap();
        assert!(
            state
                .store
                .agent_runtime_transition(&operation_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(selected_provider(&state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
    }
}

/// What a person allowed is a provider, not a company's work: the move
/// Dure makes keeps the organization rule, and a refused one stops nothing.
#[tokio::test]
async fn at_a_limit_a_company_agent_stays_where_another_login_is_not_the_companys() {
    for codex in [personal("user-codex"), company("org-other"), None] {
        let mut fixture = fixture(company("org-acme"), codex).await;
        make_fixture_mutation_authority(&mut fixture.state);
        stopped_at_a_limit_with_codex_allowed(&fixture, None, Vec::new()).await;
        let state = Arc::new(fixture.state);
        assert_eq!(
            crate::agent_recovery::advance(&state, &agent()).await,
            Err("agent_recovery_accounts_exhausted")
        );
        assert_eq!(selected_provider(&state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
        assert!(fixture.codex.opens.lock().unwrap().is_empty());
    }
}

/// No Chat that takes a moved agent has Plan, and only the person picks a
/// wider mode.
#[tokio::test]
async fn an_agent_in_plan_is_not_moved_by_itself() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let mut selection = fixture
        .state
        .store
        .agent_runtime_selection(&agent())
        .await
        .unwrap()
        .unwrap();
    let codex = ProviderIdV1::new("codex").unwrap();
    let takes = |selection: &AgentRuntimeSelectionV1| {
        agent_runtime_transition_apply::takes_agent(
            &fixture.state,
            selection,
            &codex,
            &fixture.codex_login,
        )
    };
    assert!(takes(&selection));
    selection.permission_mode = ProviderPermissionModeV1::Plan;
    assert!(!takes(&selection));
}

/// A person may move a terminal back to Claude Code. Recovery doesn't, so that no
/// agent goes to and fro between two providers at their limits.
#[tokio::test]
async fn recovery_moves_no_agent_back_to_claude() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let selection = fixture.state.store.agent_runtime_selection(&agent()).await;
    let mut selection = selection.unwrap().unwrap();
    selection.interaction_profile = AgentInteractionProfileV1::NativeCli;
    let claude_login = selection.execution_profile.clone();
    let takes = |selection: &AgentRuntimeSelectionV1, provider: &str, login| {
        let provider = ProviderIdV1::new(provider).unwrap();
        agent_runtime_transition_apply::takes_agent(&fixture.state, selection, &provider, login)
    };
    assert!(takes(&selection, "codex", &fixture.codex_login));
    selection.provider_id = ProviderIdV1::new("codex").unwrap();
    selection.execution_profile = fixture.codex_login.clone();
    assert!(!takes(&selection, "claude", &claude_login));
}

pub(super) async fn folder_questions(state: &ServiceState) -> Vec<Value> {
    let all = json!({ "schemaVersion": 1 });
    let listed = crate::folder_questions::list(state, &all).await;
    listed.unwrap()["questions"].as_array().unwrap().clone()
}

pub(super) async fn try_answer(
    state: &ServiceState,
    question: &Value,
    outcome: &str,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "folder-answer", "", Value::Null);
    wire.operation = crate::folder_questions::SETTLE.into();
    wire.body = json!({ "schemaVersion": 1, "operationId": question["operationId"],
        "outcome": outcome });
    dispatch(state, &wire).await
}

pub(super) async fn answer(state: &ServiceState, question: &Value, outcome: &str) -> Value {
    try_answer(state, question, outcome).await.unwrap()["receipt"]["status"].clone()
}

/// Trust in the folder given to Claude is none for Codex: the move asks what a
/// new Codex agent there would ask, before it stops anything, and goes on by
/// itself with the answer.
#[tokio::test]
async fn a_move_asks_whether_the_other_provider_may_trust_the_folder() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    let state = &fixture.state;
    let unmoved = async || {
        assert_eq!(selected_provider(state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
        assert!(fixture.codex.opens.lock().unwrap().is_empty());
    };
    let ask = async |key: &str| {
        let body = go_on_with_codex(&fixture.codex_login);
        agent_runtime_transition_apply::apply(state, key, body).await
    };
    fixture.trust.given.store(false, Ordering::SeqCst);

    // Where no answer can be written there is nothing to ask.
    fixture.trust.kept.store(false, Ordering::SeqCst);
    let refused = ask("move-unread").await.unwrap_err();
    assert_eq!(
        refused.code, "agent_runtime_transition_request_invalid",
        "{refused:?}"
    );
    assert!(folder_questions(state).await.is_empty());
    unmoved().await;
    fixture.trust.kept.store(true, Ordering::SeqCst);

    for declined in [true, false] {
        let refused = ask("move-to-codex").await.unwrap_err();
        assert_eq!(refused.code, crate::folder_questions::WAITING);
        // Asked again, it is the same question.
        ask("move-again").await.unwrap_err();
        unmoved().await;
        let asked = folder_questions(state).await;
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0]["providerId"], "codex");
        assert_eq!(asked[0]["account"], "codex-work");
        assert_eq!(asked[0]["agentId"], "coordinator-1");
        assert_eq!(asked[0]["moves"], true);
        assert!(Path::new(asked[0]["folder"].as_str().unwrap()).is_dir());
        // A backend that starts anew still asks it.
        crate::folder_questions::forget_ended(state).await.unwrap();
        assert_eq!(folder_questions(state).await, asked);
        // It stays awake meanwhile, where Trust moves it from.
        let rest = agent_runtime_transition_apply::deferred::idle::lock_restable_source;
        let held = rest(state, &agent()).await.map(|_| ());
        assert_eq!(held, Err("runtime_idle_waits_for_answer".to_owned()));
        if declined {
            assert_eq!(answer(state, &asked[0], "end").await, "ended");
            unmoved().await;
        } else {
            // Going on reads the record, whoever says that it is trusted.
            assert_eq!(answer(state, &asked[0], "go_on").await, "starting");
            unmoved().await;
            assert_eq!(folder_questions(state).await.len(), 1);
            fixture.trust.given.store(true, Ordering::SeqCst);
            assert_eq!(answer(state, &asked[0], "go_on").await, "completed");
            assert_eq!(selected_provider(state).await, "codex");
            assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
        }
        assert!(folder_questions(state).await.is_empty());
    }
}

/// A move that recovery makes asks the same, once, and the agent waits for its
/// own reset meanwhile. The question goes with the stop it was asked for.
#[tokio::test]
async fn at_a_limit_an_untrusted_folder_is_asked_about_and_the_agent_waits() {
    let reset = now_ms().unwrap() + 3_600_000;
    for (answered, resets_at_ms) in [
        (true, Some(reset)),
        (false, Some(reset)),
        // Without a reset to wait for, the question is all that is left.
        (true, None),
    ] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        fixture.trust.given.store(false, Ordering::SeqCst);
        stopped_at_a_limit_with_codex_allowed(&fixture, resets_at_ms, Vec::new()).await;
        let state = Arc::new(fixture.state);
        for _ in 0..3 {
            let held = crate::agent_recovery::advance(&state, &agent()).await;
            let waits = matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= reset);
            assert_eq!(waits, resets_at_ms.is_some(), "{held:?}");
            assert_eq!(folder_questions(&state).await.len(), 1, "{held:?}");
        }
        assert_eq!(selected_provider(&state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
        let asked = folder_questions(&state).await;
        // An answer that changed nothing leaves it recovery's question.
        assert_eq!(answer(&state, &asked[0], "go_on").await, "starting");
        assert_eq!(folder_questions(&state).await, asked);
        fixture.trust.given.store(true, Ordering::SeqCst);
        if answered {
            assert_eq!(answer(&state, &asked[0], "go_on").await, "completed");
            assert_eq!(selected_provider(&state).await, "codex");
            let _ = crate::agent_recovery::advance(&state, &agent()).await;
            assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
        } else {
            // The attempt is over: an answer given now moves nothing.
            sql(
                &state,
                "UPDATE agent_recoveries SET attempt_id = 'later', \
                 record_json = json_set(record_json, '$.attemptId', 'later')",
            )
            .await;
            let late = try_answer(&state, &asked[0], "go_on").await;
            assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
            assert_eq!(selected_provider(&state).await, "claude");
        }
        assert!(folder_questions(&state).await.is_empty());
    }
}

/// Trust given after the person ended the agent doesn't start it again, whoever
/// asked for the move.
#[tokio::test]
async fn an_agent_ended_meanwhile_takes_its_question_with_it() {
    let left = crate::agent_conversation_outcome::LEFT_ENDED;
    for (by_itself, exits) in [
        (false, None),
        (true, None),
        (false, Some("claude_exited")),
        (false, Some(left)),
    ] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        fixture.trust.given.store(false, Ordering::SeqCst);
        if by_itself {
            let reset = now_ms().unwrap() + 3_600_000;
            stopped_at_a_limit_with_codex_allowed(&fixture, Some(reset), Vec::new()).await;
        }
        let state = Arc::new(fixture.state);
        if by_itself {
            let _ = crate::agent_recovery::advance(&state, &agent()).await;
        } else {
            let ask = go_on_with_codex(&fixture.codex_login);
            agent_runtime_transition_apply::apply(&state, "move-to-codex", ask)
                .await
                .unwrap_err();
        }
        let asked = folder_questions(&state).await;
        assert_eq!(asked.len(), 1, "{by_itself}");
        if let Some(why) = exits {
            let exited = AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(json!({ "reason": why }).to_string()),
            };
            record_in_claude(&state, 1, "exited", exited).await;
            // It rests, as it did before that backend stopped.
            if why == left {
                assert_eq!(folder_questions(&state).await, asked);
                continue;
            }
        } else {
            let stop = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: agent(),
            };
            agent_runtime_close_apply::apply(&state, "end", stop)
                .await
                .unwrap();
        }
        fixture.trust.given.store(true, Ordering::SeqCst);
        let late = try_answer(&state, &asked[0], "go_on").await;
        assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
        assert!(folder_questions(&state).await.is_empty(), "{by_itself}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty());
    }
}

/// The question about an account that is gone goes with it, and no longer keeps
/// the agent from resting.
#[tokio::test]
async fn a_forgotten_account_takes_its_question_with_it() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    fixture.trust.given.store(false, Ordering::SeqCst);
    let state = &fixture.state;
    let ask = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", ask)
        .await
        .unwrap_err();
    assert_eq!(folder_questions(state).await.len(), 1);
    let rests = || async {
        let rest = agent_runtime_transition_apply::deferred::idle::lock_restable_source;
        rest(state, &agent()).await.map(|_| ())
    };
    let waits = Err("runtime_idle_waits_for_answer".to_owned());
    assert_eq!(rests().await, waits);
    let codex = ProviderIdV1::new("codex").unwrap();
    let folder =
        dure_app::ProviderCredentialProfileDirectoryNameV1::new(&codex, "codex-work").unwrap();
    let forgotten =
        dure_app::ProviderCredentialProfileStore::unregister_provider_credential_profile_directory(
            state.store.as_ref(),
            &codex,
            &folder,
        )
        .await;
    assert_eq!(forgotten.unwrap(), 1);
    assert_ne!(rests().await, waits);
    assert!(folder_questions(state).await.is_empty());
    assert_eq!(selected_provider(state).await, "claude");
}

/// An agent that was ended when its person asked can be asked about, until it
/// is removed.
#[tokio::test]
async fn a_removed_agent_takes_its_question_with_it() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    fixture.trust.given.store(false, Ordering::SeqCst);
    let state = &fixture.state;
    let stop = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent(),
    };
    agent_runtime_close_apply::apply(state, "end", stop.clone())
        .await
        .unwrap();
    let ask = go_on_with_codex(&fixture.codex_login);
    let refused = agent_runtime_transition_apply::apply(state, "move-to-codex", ask).await;
    assert_eq!(refused.unwrap_err().code, crate::folder_questions::WAITING);
    let asked = folder_questions(state).await;
    assert_eq!(asked.len(), 1);
    crate::agent_runtime_remove_apply::apply(state, "remove", stop)
        .await
        .unwrap();
    assert!(folder_questions(state).await.is_empty());
    let late = try_answer(state, &asked[0], "go_on").await;
    assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
}
