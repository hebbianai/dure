//! An agent goes on with another provider (#2857), as
//! `dure runtime switch AGENT chat|terminal --provider codex --account ACCOUNT`
//! asks. A terminal's whole move runs on a real Host, in
//! `native_account_recovery_tests`.

use super::*;
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::provider_credential_profile::{
    NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
    ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
    RegisterProviderCredentialProfileBodyV1,
};
use crate::provider_login_observation::{ProviderLoginObservationV1, StoredLoginV1};
use crate::structured_provider_runtime::{
    SourceDriver, StructuredProviderOpenRequestV1, StructuredProviderRuntime,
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
pub(crate) struct ChatRuntime {
    provider: &'static str,
    store: Arc<SqliteDomainStore>,
    pub(crate) stops: AtomicUsize,
    pub(crate) opens: StdMutex<Vec<StructuredProviderOpenRequestV1>>,
    /// Fails its next start once the conversation is its own.
    pub(crate) fail_once_published: AtomicBool,
    /// That failure proves that nothing of the start runs.
    pub(crate) fails_with_proof: AtomicBool,
    /// Stops of what a failed start may have left.
    pub(crate) unrecorded_stops: AtomicUsize,
    /// This host has no program of the provider.
    missing: AtomicBool,
    /// What its program runs now, where a test says.
    pub(crate) activity: StdMutex<Option<AgentActivityEvidence>>,
}

impl ChatRuntime {
    fn new(provider: &'static str, store: &Arc<SqliteDomainStore>) -> Arc<Self> {
        Arc::new(Self {
            provider,
            store: Arc::clone(store),
            stops: AtomicUsize::new(0),
            opens: StdMutex::new(Vec::new()),
            fail_once_published: AtomicBool::new(false),
            fails_with_proof: AtomicBool::new(false),
            unrecorded_stops: AtomicUsize::new(0),
            missing: AtomicBool::new(false),
            activity: StdMutex::new(None),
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
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<AgentInteractionBindingV1, StructuredProviderRuntimeErrorV1> {
        // Each start is a runtime of its own.
        let start = {
            let mut opens = self.opens.lock().unwrap();
            opens.push(request.clone());
            opens.len()
        };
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
            // A real runtime takes over the Chat its transition names alone.
            let named = match &transition.replacement_authority {
                Some(AgentRuntimeReplacementAuthorityV1(authority)) => authority,
                None => &transition.intent.source_authority,
            };
            if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = named
                && *binding != existing
            {
                return Err(StructuredProviderRuntimeErrorV1::new(
                    StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                    "fixture_chat_conflict",
                ));
            }
            self.store
                .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                    schema_version: 1,
                    interaction_session_id: existing.interaction_session_id.clone(),
                    expected_binding_revision: existing.binding_revision,
                    source: existing.runtime.clone(),
                    source_execution_profile: existing.execution_profile.clone(),
                    target: AgentProviderRuntimeFenceV1 {
                        runtime_generation: format!("{}-runtime-{start}", self.provider),
                        provider_epoch: format!("{}-server-{start}", self.provider),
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
            return Err(if self.fails_with_proof.load(Ordering::SeqCst) {
                StructuredProviderRuntimeErrorV1::new(
                    StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                    "fixture_chat_start_failed",
                )
                .with_failed_binding(target)
            } else {
                Self::unavailable()
            });
        }
        Ok(target)
    }
}

impl StructuredProviderRuntime for ChatRuntime {
    fn starts_moved_conversations(&self) -> bool {
        true
    }
    fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        if self.missing.load(Ordering::SeqCst) {
            return Err(Self::unavailable());
        }
        Ok(())
    }
    fn source_activity<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentActivityEvidence>> {
        let activity = *self.activity.lock().unwrap();
        Box::pin(async move { Ok(activity) })
    }
    fn source_driver<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, SourceDriver> {
        let runs = self.activity.lock().unwrap().is_some();
        Box::pin(async move {
            Ok(if runs {
                SourceDriver::Running
            } else {
                SourceDriver::Unknown
            })
        })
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
        transition: &'a AgentRuntimeTransitionRecordV1,
        _: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(self.go_on(request, transition))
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
    fn stop_unrecorded<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.unrecorded_stops.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            // It finds the program by the Chat the agent has now.
            let agent = &binding.agent_id;
            let current = self.store.agent_interaction_for_agent(agent).await;
            match current.unwrap() {
                Some(current) if current.provider_id.as_str() == self.provider => Ok(()),
                _ => Err(Self::unavailable()),
            }
        })
    }
}

/// What Codex's record says of the agent's folder, and what Claude Code's does.
pub(crate) struct Trust {
    pub(crate) given: AtomicBool,
    pub(crate) of_claude: AtomicBool,
    /// Whether Codex has a record that takes an answer.
    pub(crate) kept: AtomicBool,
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

pub(crate) fn personal(id: &str) -> Option<ProviderOrganizationV1> {
    organization(id, ProviderOrganizationKindV1::Personal)
}

pub(crate) fn company(id: &str) -> Option<ProviderOrganizationV1> {
    organization(id, ProviderOrganizationKindV1::Company)
}

/// Has `state` read both providers' logins as one person's own, from the
/// account folders under `root`.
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

pub(crate) struct Fixture {
    pub(crate) root: TempDir,
    _destination: TempDir,
    pub(crate) state: ServiceState,
    pub(crate) claude: Arc<ChatRuntime>,
    pub(crate) codex: Arc<ChatRuntime>,
    pub(crate) codex_login: AgentExecutionProfileV1,
    pub(crate) trust: Arc<Trust>,
}

/// A Chat agent on Claude, a Codex login beside it, and what the host
/// records of each login's organization.
pub(crate) async fn fixture(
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

pub(crate) fn agent() -> AgentIdV1 {
    AgentIdV1::new("coordinator-1").unwrap()
}

pub(crate) fn go_on_with_codex(
    login: &AgentExecutionProfileV1,
) -> AgentRuntimeTransitionApplyBodyV1 {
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

pub(crate) async fn selected_provider(state: &ServiceState) -> String {
    let selection = state.store.agent_runtime_selection(&agent()).await.unwrap();
    selection.unwrap().provider_id.as_str().to_owned()
}

/// What the person asked, in the Claude conversation.
pub(crate) async fn the_person_asked(state: &ServiceState, text: &str) {
    let asked = AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown: text.into(),
    };
    record_in_claude(state, 1, "person-asked", asked).await;
}

/// The next record of the Claude conversation.
pub(crate) async fn record_in_claude(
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

/// The agent stays the same agent: the same conversation, now on Codex in a
/// conversation of its own, on the login named, in the mode it had, and
/// told first what the person asked and what was done.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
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
pub(crate) async fn stopped_at_a_limit_with_codex_allowed(
    fixture: &Fixture,
    resets_at_ms: Option<i64>,
    groups: Vec<dure_app::ProviderRecoveryGroupV1>,
) {
    let codex = profile_of("codex", &fixture.codex_login);
    stopped_at_a_limit_allowing(&fixture.state, "claude", codex, resets_at_ms, groups).await;
}

fn profile_of(provider: &str, login: &AgentExecutionProfileV1) -> ProviderCredentialProfileV1 {
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = login.clone()
    else {
        unreachable!("a registered login")
    };
    ProviderCredentialProfileV1 {
        schema_version: 1,
        provider_id: ProviderIdV1::new(provider).unwrap(),
        reference_id,
        credential_generation: credential_generation.unwrap(),
    }
}

/// The person let the Chats of `source` go on with `login` at a limit, and the
/// agent's turn there stopped at one.
async fn stopped_at_a_limit_allowing(
    state: &ServiceState,
    source: &str,
    login: ProviderCredentialProfileV1,
    resets_at_ms: Option<i64>,
    groups: Vec<dure_app::ProviderRecoveryGroupV1>,
) {
    let failed_at_ms = now_ms().unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new(source).unwrap(),
                expected_revision: 0,
                idempotency_key: format!("{source}-goes-on"),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: resets_at_ms.is_some(),
                groups,
                go_on_with: Some(vec![ProviderRecoveryAccountV1 {
                    profile: login,
                    name: "Elsewhere".into(),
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
    // Its provider took the handover of the move that brought it here.
    state
        .store
        .take_resting_handover(
            &binding.interaction_session_id,
            &binding.runtime,
            failed_at_ms,
        )
        .await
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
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

pub(crate) async fn sql(state: &ServiceState, statement: &'static str) {
    crate::service_fixture::sql(&state.store, statement).await;
}

/// Another provider that can't take the agent takes nothing from it: it
/// still waits for its own reset.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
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

/// A Codex Chat at its limit goes on with the Claude Code login its person
/// allowed, in the mode it has. Where Claude Code's last reading, however old,
/// says its limit is used up too, the agent stays for its own reset: nothing
/// sends it to and fro between two providers at their limits.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn at_a_limit_a_codex_chat_goes_on_with_claude_only_where_it_has_room() {
    // The last two are readings of an earlier login under the same name: once
    // the person allowed the one it has now, once the earlier one while Claude
    // Code's own list has the one it has now.
    for (last_read, earlier, allowed_earlier) in [
        (None, false, false),
        (Some(40.0), false, false),
        (Some(100.0), false, false),
        (Some(100.0), true, false),
        (Some(100.0), true, true),
    ] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        let state = &fixture.state;
        let selection = state.store.agent_runtime_selection(&agent()).await;
        let claude_login = selection.unwrap().unwrap().execution_profile;
        let to_codex = go_on_with_codex(&fixture.codex_login);
        agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex)
            .await
            .unwrap();
        let mut claude = profile_of("claude", &claude_login);
        if last_read.is_some() {
            let mut read = claude.clone();
            if earlier {
                read.credential_generation = "generation-earlier".into();
            }
            let allowed = if allowed_earlier { &read } else { &claude }.clone();
            state
                .store
                .observe_provider_recovery_usage(&dure_app::ProviderRecoveryUsageV1 {
                    profile: read,
                    used_percent: last_read,
                    observed_at_ms: now_ms().unwrap() - 6 * 3_600_000,
                })
                .await
                .unwrap();
            let now = std::mem::replace(&mut claude, allowed);
            if allowed_earlier {
                let own = ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: now.provider_id.clone(),
                    expected_revision: 0,
                    idempotency_key: "claude-own".into(),
                    enabled: true,
                    accounts: vec![ProviderRecoveryAccountV1 {
                        profile: now,
                        name: "Now".into(),
                    }],
                    continue_after_reset: false,
                    groups: Vec::new(),
                    go_on_with: None,
                    terminals_go_on_with: None,
                };
                state
                    .store
                    .put_provider_recovery_policy(&own, 10)
                    .await
                    .unwrap();
            }
        }
        let resets_at_ms = now_ms().unwrap() + 3_600_000;
        stopped_at_a_limit_allowing(state, "codex", claude, Some(resets_at_ms), Vec::new()).await;
        let state = Arc::new(fixture.state);
        let held = crate::agent_recovery::advance(&state, &agent()).await;
        let attempts = state.store.agent_recovery_attempts(&agent()).await.unwrap();
        let opens = fixture.claude.opens.lock().unwrap().clone();
        if last_read == Some(100.0) && !earlier {
            assert!(
                matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= resets_at_ms),
                "{held:?} {attempts:?}"
            );
            assert_eq!(selected_provider(&state).await, "codex");
            assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 0);
            assert!(opens.is_empty());
            continue;
        }
        assert_eq!(
            held,
            Ok(crate::agent_recovery::AgentRecoveryHoldV1::Released),
            "{last_read:?}: {attempts:?}"
        );
        assert_eq!(selected_provider(&state).await, "claude", "{last_read:?}");
        let mover = agent();
        let by_itself = state.store.agent_changed_provider_by_itself(&mover, None);
        assert!(by_itself.await.unwrap());
        assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 1);
        assert_eq!(opens.len(), 1);
        assert_eq!(opens[0].permission_mode, ProviderPermissionModeV1::Default);
        let session = state.store.agent_interaction_for_agent(&agent()).await;
        let session = session.unwrap().unwrap().interaction_session_id;
        let given = state.store.read_queued_agent_turns(&session, 0).await;
        let given = given.unwrap().inputs;
        assert_eq!(given.len(), 1, "{given:?}");
        assert!(
            given[0].preview.contains(
                "its Codex accounts reached their limits, so Dure moved it to Claude Code"
            ),
            "{given:?}"
        );
    }
}

/// A press never moves an agent onto a limit: the login is read again, and
/// while it is still used up nothing is stopped. With room, or where it can't be
/// read, it moves.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_press_moves_no_agent_to_a_login_still_at_its_limit() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    let now_s = now_ms().unwrap() / 1000;
    let codex_reads = |used: f64, read_s: i64, error: Value| {
        let read = json!({ "schemaVersion": 1, "snapshots": [{
            "credentialId": "codex-work", "capturedAt": read_s, "attemptedAt": now_s,
            "error": error, "rateLimits": [{ "limitId": "codex", "usedPercent": used,
                "resetsAt": now_s + 3_600, "usedPercentWeekly": 40.0,
                "weeklyResetsAt": now_s + 72 * 3_600 }] }] });
        let snapshots = fixture.root.path().join("codex-usage-snapshots.json");
        std::fs::write(snapshots, read.to_string()).unwrap();
    };
    codex_reads(100.0, now_s, Value::Null);
    let press = || go_on_with_codex(&fixture.codex_login);
    let refused = agent_runtime_transition_apply::apply(state, "press", press())
        .await
        .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_wake_at_limit", "{refused:?}");
    assert_eq!(selected_provider(state).await, "claude");
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);

    // A limit that couldn't be read again for long may be over.
    codex_reads(100.0, now_s - 18 * 60, "offline".into());
    agent_runtime_transition_apply::apply(state, "press", press())
        .await
        .unwrap();
    assert_eq!(selected_provider(state).await, "codex");
}

/// Both providers at their limits: the agent waits for the first reset. Where
/// that is the other provider's, it goes there once a new reading shows room.
/// Still full, or not read in time, it goes on at its own reset, which such a
/// wait doesn't use up.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn an_agent_at_both_limits_goes_on_where_the_first_one_resets() {
    use crate::agent_recovery::AgentRecoveryHoldV1::{Released, WaitsUntil};
    const HOUR_MS: i64 = 3_600_000;
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        HasRoom,
        StillFull,
        Unread,
    }
    for then in [Then::HasRoom, Then::StillFull, Then::Unread] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        let home = fixture.root.path().to_path_buf();
        let account = fixture.codex_login.reference_id().unwrap().to_owned();
        let codex_reads = |used: f64, resets_at_ms: i64, read_at_ms: i64| {
            let snapshot = json!({"schemaVersion": 1, "snapshots": [{
                "credentialId": account, "capturedAt": read_at_ms / 1000,
                "attemptedAt": read_at_ms / 1000, "error": null, "rateLimits": [{
                    "limitId": "codex", "usedPercent": used, "resetsAt": resets_at_ms / 1000,
                    "usedPercentWeekly": 40.0,
                    "weeklyResetsAt": (read_at_ms + 72 * HOUR_MS) / 1000}]}]});
            std::fs::write(
                home.join("codex-usage-snapshots.json"),
                snapshot.to_string(),
            )
            .unwrap();
        };
        let now = now_ms().unwrap();
        codex_reads(100.0, now + HOUR_MS, now - 10_000);
        let own_ms = now + 3 * HOUR_MS;
        stopped_at_a_limit_with_codex_allowed(&fixture, Some(own_ms), Vec::new()).await;
        let state = Arc::new(fixture.state);
        let held = crate::agent_recovery::advance(&state, &agent()).await;
        assert!(
            matches!(held, Ok(WaitsUntil(at)) if (now + HOUR_MS..now + 2 * HOUR_MS).contains(&at)),
            "{held:?}"
        );
        let Ok(WaitsUntil(first_ms)) = held else {
            unreachable!()
        };
        let waits = async || {
            super::request_over_test_connection(
                Arc::clone(&state),
                "agent_recovery.waits",
                "account_recovery.waits.resume_on.v1",
                json!({ "schemaVersion": 1, "resumeOn": true }),
            )
            .await["result"]
                .clone()
        };
        let listed = waits().await;
        assert_eq!(listed["waits"][0]["resumeAtMs"], first_ms, "{listed}");
        assert_eq!(listed["resumeOn"][0]["providerId"], "codex", "{listed}");
        assert_eq!(
            listed["waits"][0].as_object().unwrap().len(),
            3,
            "older clients read a wait's keys exactly: {listed}"
        );
        let unasked = super::request_over_test_connection(
            Arc::clone(&state),
            "agent_recovery.waits",
            "account_recovery.waits.v1",
            json!({ "schemaVersion": 1 }),
        )
        .await;
        assert_eq!(unasked["result"]["waits"], listed["waits"]);
        assert!(unasked["result"].get("resumeOn").is_none(), "{unasked}");

        // Its reset comes.
        let since_ms = match then {
            Then::Unread => 18 * 60_000,
            _ => 1_000,
        };
        state.other_resets.came_at(&agent(), now - since_ms);
        match then {
            Then::HasRoom => codex_reads(5.0, now + 5 * HOUR_MS, now - 500),
            Then::StillFull => codex_reads(100.0, now + 2 * HOUR_MS, now - 500),
            Then::Unread => codex_reads(100.0, now - 20 * 60_000, now - 30 * 60_000),
        }
        let held = crate::agent_recovery::advance(&state, &agent()).await;
        let attempts = state.store.agent_recovery_attempts(&agent()).await.unwrap();
        if then == Then::HasRoom {
            assert_eq!(held, Ok(Released), "{attempts:?}");
            assert_eq!(selected_provider(&state).await, "codex");
            assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
            assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
            continue;
        }
        assert!(
            matches!(held, Ok(WaitsUntil(at)) if at >= own_ms),
            "{then:?}: {held:?} {attempts:?}"
        );
        assert!(attempts[0].resume_at_ms().is_some_and(|at| at >= own_ms));
        assert!(waits().await.get("resumeOn").is_none(), "{then:?}");
        assert_eq!(selected_provider(&state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
    }
}

/// The wait for the other provider is for one login: another login's later
/// limit doesn't end it while that one isn't read again. And an agent is said
/// to go there only while it may: not once the permission is taken back or its
/// person keeps it on its account.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_wait_for_the_other_provider_is_for_one_login_and_only_while_allowed() {
    use crate::agent_recovery::AgentRecoveryHoldV1::{Released, WaitsUntil};
    const HOUR_MS: i64 = 3_600_000;
    for stays in [false, true] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        let folder = fixture.root.path().join("accounts/codex-second");
        dure_private_files::create_private_directory(&folder).unwrap();
        let second = fixture
            .state
            .credential_profiles
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "codex-second".into(),
                profile_directory_name: "codex-second".into(),
            })
            .await
            .unwrap();
        let second = ProviderCredentialProfileV1 {
            reference_id: second.reference_id,
            credential_generation: second.credential_generation,
            ..profile_of("codex", &fixture.codex_login)
        };
        let home = fixture.root.path().to_path_buf();
        let now = now_ms().unwrap();
        let first_reads = |used: f64, resets_at_ms: i64, read_at_ms: i64| {
            let read = |login: &str, used: f64, resets_at_ms: i64, read_at_ms: i64| {
                json!({ "credentialId": login, "capturedAt": read_at_ms / 1000,
                    "attemptedAt": read_at_ms / 1000, "error": null, "rateLimits": [{
                        "limitId": "codex", "usedPercent": used,
                        "resetsAt": resets_at_ms / 1000, "usedPercentWeekly": 40.0,
                        "weeklyResetsAt": (read_at_ms + 72 * HOUR_MS) / 1000 }] })
            };
            let snapshot = json!({ "schemaVersion": 1, "snapshots": [
                read("codex-work", used, resets_at_ms, read_at_ms),
                read("codex-second", 100.0, now + 2 * HOUR_MS, now - 10_000),
            ] });
            std::fs::write(
                home.join("codex-usage-snapshots.json"),
                snapshot.to_string(),
            )
            .unwrap();
        };
        first_reads(100.0, now + HOUR_MS, now - 10_000);
        let own_ms = now + 3 * HOUR_MS;
        stopped_at_a_limit_with_codex_allowed(&fixture, Some(own_ms), Vec::new()).await;
        let both = json!([
            { "name": "First", "profile": profile_of("codex", &fixture.codex_login) },
            { "name": "Second", "profile": second },
        ]);
        let state = Arc::new(fixture.state);
        let ask = async |operation: &str, capability: &str, body: Value| {
            let answer = super::request_over_test_connection(
                Arc::clone(&state),
                operation,
                capability,
                body,
            )
            .await;
            assert!(answer["result"].is_object(), "{answer}");
            answer["result"].clone()
        };
        let allow = async |logins: &Value| {
            let claude = ProviderIdV1::new("claude").unwrap();
            let policy = state.store.provider_recovery_policy(&claude).await;
            let revision = policy.unwrap().unwrap().revision;
            ask(
                "provider_recovery.put",
                "account_recovery.go_on_with.v1",
                json!({ "schemaVersion": 1, "providerId": "claude", "accounts": [],
                    "expectedRevision": revision, "idempotencyKey": format!("allow-{revision}"),
                    "enabled": false, "continueAfterReset": true, "groups": [],
                    "goOnWith": logins }),
            )
            .await;
        };
        let goes_on_with = async || {
            ask(
                "agent_recovery.waits",
                "account_recovery.waits.resume_on.v1",
                json!({ "schemaVersion": 1, "resumeOn": true }),
            )
            .await["resumeOn"][0]["providerId"]
                .clone()
        };
        let waits_until = async |from: i64, to: i64| {
            let held = crate::agent_recovery::advance(&state, &agent()).await;
            assert!(
                matches!(held, Ok(WaitsUntil(at)) if (from..to).contains(&at)),
                "{held:?}"
            );
        };
        allow(&both).await;
        waits_until(now + HOUR_MS, now + 2 * HOUR_MS).await;
        assert_eq!(goes_on_with().await, "codex");

        if stays {
            ask(
                "agent_recovery.pin.put",
                "account_recovery.boundary.v1",
                json!({ "schemaVersion": 1, "agentId": agent(), "pinned": true }),
            )
            .await;
            assert_eq!(goes_on_with().await, Value::Null);
            waits_until(own_ms, i64::MAX).await;
            assert_eq!(goes_on_with().await, Value::Null);
            continue;
        }
        allow(&json!([])).await;
        assert_eq!(goes_on_with().await, Value::Null);
        waits_until(own_ms, i64::MAX).await;
        assert_eq!(goes_on_with().await, Value::Null);
        allow(&json!([both[1]])).await;
        waits_until(now + 2 * HOUR_MS, own_ms).await;
        // An earlier way that opens is the one it takes.
        allow(&both).await;
        waits_until(now + HOUR_MS, now + 2 * HOUR_MS).await;
        // A group keeps other providers' agents out while it stands.
        for (revision, groups) in [
            (
                0,
                json!([{ "name": "Own", "accounts": ["codex-work", "codex-second"] }]),
            ),
            (1, json!([])),
        ] {
            let grouped = groups != json!([]);
            ask(
                "provider_recovery.put",
                "account_recovery.boundary.v1",
                json!({ "schemaVersion": 1, "providerId": "codex", "accounts": [],
                    "expectedRevision": revision, "idempotencyKey": format!("group-{grouped}"),
                    "enabled": false, "groups": groups }),
            )
            .await;
            if grouped {
                waits_until(own_ms, i64::MAX).await;
            } else {
                waits_until(now + HOUR_MS, now + 2 * HOUR_MS).await;
            }
        }

        // The first login's reset comes, and its new reading a little later.
        first_reads(100.0, now - 1_000, now - 10_000);
        state.other_resets.came_at(&agent(), now - 1_000);
        waits_until(now, now + 10 * 60_000).await;
        // A setting changed meanwhile, which allows the same, ends no wait.
        allow(&both).await;
        waits_until(now, now + 10 * 60_000).await;
        first_reads(5.0, now + 5 * HOUR_MS, now);
        state.other_resets.came_at(&agent(), now - 1_000);
        let held = crate::agent_recovery::advance(&state, &agent()).await;
        assert_eq!(held, Ok(Released));
        assert_eq!(selected_provider(&state).await, "codex");
        let opens = fixture.codex.opens.lock().unwrap().clone();
        assert_eq!(opens[0].execution_profile, fixture.codex_login);
    }
}

/// An agent that an earlier version left waiting for its reset, with a Claude
/// Code login already allowed, keeps its wait: what was set aside stays so.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_codex_chat_that_already_waits_for_its_reset_keeps_its_wait() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    let state = &fixture.state;
    let selection = state.store.agent_runtime_selection(&agent()).await;
    let claude_login = selection.unwrap().unwrap().execution_profile;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex)
        .await
        .unwrap();
    let claude = profile_of("claude", &claude_login);
    let resets_at_ms = now_ms().unwrap() + 3_600_000;
    stopped_at_a_limit_allowing(
        state,
        "codex",
        claude.clone(),
        Some(resets_at_ms),
        Vec::new(),
    )
    .await;
    let prepared = state
        .store
        .prepare_agent_recovery(&agent(), now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .reselect_agent_recovery_target(
            prepared.attempt_id(),
            &dure_app::AgentRecoverySetAsideV1 {
                unusable: vec![claude],
                ..Default::default()
            },
            &[],
            None,
            now_ms().unwrap(),
            None,
        )
        .await
        .unwrap();
    let state = Arc::new(fixture.state);
    let held = crate::agent_recovery::advance(&state, &agent()).await;
    assert!(
        matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= resets_at_ms),
        "{held:?}"
    );
    assert_eq!(selected_provider(&state).await, "codex");
    assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 0);
}

/// Chats and terminals go both ways by themselves, and no other provider's
/// agent goes anywhere.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn recovery_moves_agents_between_claude_and_codex_alone() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let selection = fixture.state.store.agent_runtime_selection(&agent()).await;
    let mut selection = selection.unwrap().unwrap();
    let claude_login = selection.execution_profile.clone();
    let takes = |selection: &AgentRuntimeSelectionV1, provider: &str, login| {
        let provider = ProviderIdV1::new(provider).unwrap();
        agent_runtime_transition_apply::takes_agent(&fixture.state, selection, &provider, login)
    };
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    for view in [NativeCli, StructuredProtocol] {
        selection.interaction_profile = view;
        selection.provider_id = ProviderIdV1::new("claude").unwrap();
        selection.execution_profile = claude_login.clone();
        assert!(takes(&selection, "codex", &fixture.codex_login));
        selection.provider_id = ProviderIdV1::new("codex").unwrap();
        selection.execution_profile = fixture.codex_login.clone();
        assert!(takes(&selection, "claude", &claude_login));
        selection.provider_id = ProviderIdV1::new("gemini").unwrap();
        assert!(!takes(&selection, "claude", &claude_login));
    }
}

pub(crate) async fn folder_questions(state: &ServiceState) -> Vec<Value> {
    let all = json!({ "schemaVersion": 1 });
    let listed = crate::folder_questions::list(state, &all).await;
    listed.unwrap()["questions"].as_array().unwrap().clone()
}

pub(crate) async fn try_answer(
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

pub(crate) async fn answer(state: &ServiceState, question: &Value, outcome: &str) -> Value {
    try_answer(state, question, outcome).await.unwrap()["receipt"]["status"].clone()
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
mod project_accounts_tests {
    use super::*;

    #[tokio::test]
    async fn keep_excludes_the_only_other_provider_login() {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        stopped_at_a_limit_with_codex_allowed(&fixture, None, Vec::new()).await;
        crate::project_accounts::keep_for(
            &fixture.state.home,
            "codex",
            fixture.codex_login.reference_id().unwrap(),
            "notes",
        );
        let state = Arc::new(fixture.state);
        crate::agent_recovery::advance(&state, &agent())
            .await
            .unwrap();
        assert_eq!(selected_provider(&state).await, "claude");
    }
}
