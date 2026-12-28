//! A Chat agent goes on with another provider (#2857), as
//! `dure runtime switch AGENT chat --provider codex --account ACCOUNT` asks.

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
    AgentRuntimeReplacementAuthorityV1, AgentRuntimeReplacementV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineMessageRoleV1,
    AgentTimelineMutationV1, ProviderOrganizationKindV1, ProviderOrganizationV1,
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
}

impl ChatRuntime {
    fn new(provider: &'static str, store: &Arc<SqliteDomainStore>) -> Arc<Self> {
        Arc::new(Self {
            provider,
            store: Arc::clone(store),
            stops: AtomicUsize::new(0),
            opens: StdMutex::new(Vec::new()),
            fail_once_published: AtomicBool::new(false),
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

/// The organization this host records for each provider's login.
struct Logins {
    claude: Option<ProviderOrganizationV1>,
    codex: Option<ProviderOrganizationV1>,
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

struct Fixture {
    root: TempDir,
    _destination: TempDir,
    state: ServiceState,
    claude: Arc<ChatRuntime>,
    codex: Arc<ChatRuntime>,
    codex_login: AgentExecutionProfileV1,
}

/// A Chat agent on Claude, a Codex login beside it, and what the host
/// records of each login's organization.
async fn fixture(
    claude: Option<ProviderOrganizationV1>,
    codex: Option<ProviderOrganizationV1>,
) -> Fixture {
    let (root, destination, mut state, _) = super::project_move_tests::setup_provider_mode(
        Vec::new(),
        "claude",
        AgentInteractionProfileV1::StructuredProtocol,
    )
    .await;
    state.agent_providers = Arc::new(
        provider_extension::test_local_agent_provider_registry_with_chat(&["claude", "codex"]),
    );
    let folder = root.path().join("accounts/codex-work");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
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
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(Logins {
            claude,
            codex,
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
                sequence: 1,
            },
            source_fingerprint: "person-asked".into(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("claude-item-person").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        markdown: text.into(),
                    },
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
        fs::create_dir_all(&grouped_dir).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&grouped_dir, fs::Permissions::from_mode(0o700)).unwrap();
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
