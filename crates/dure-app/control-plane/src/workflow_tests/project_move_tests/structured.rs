use super::*;
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::structured_provider_runtime::*;
use dure_app::{AgentRuntimeReplacementAuthorityV1, WorkspaceRecordV1};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

mod at_rest;

pub(super) struct WorkspaceRuntime {
    store: Arc<SqliteDomainStore>,
    opens: Mutex<Vec<WorkspaceRecordV1>>,
    cleanups: Mutex<Vec<WorkspaceRecordV1>>,
    fail_first: bool,
    busy: bool,
    pub(super) stops: AtomicUsize,
    /// Whether the provider's program is gone once the target has started.
    gone_once_started: AtomicBool,
    /// What the fake host reports the live source doing.
    pub(super) activity: Mutex<Option<AgentActivityEvidence>>,
    /// How the stop fails, when not for a busy source.
    stop_error: Mutex<Option<StructuredProviderRuntimeErrorV1>>,
    /// What the fake provider confirms of the source's driver.
    driver: Mutex<SourceDriver>,
    /// Whether the fake provider tells of work it left running after a turn.
    pub(super) tells_of_work_left: AtomicBool,
}

impl WorkspaceRuntime {
    async fn replace(
        &self,
        request: StructuredProviderOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        workspace: WorkspaceRecordV1,
    ) -> Result<AgentInteractionBindingV1, StructuredProviderRuntimeErrorV1> {
        let attempt = {
            let mut opens = self.opens.lock().unwrap();
            opens.push(workspace);
            opens.len()
        };
        let authority = transition
            .replacement_authority
            .as_ref()
            .map(|authority| &authority.0)
            .unwrap_or(&transition.intent.source_authority);
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = authority else {
            panic!()
        };
        let target = self
            .store
            .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                expected_binding_revision: binding.binding_revision,
                source: binding.runtime.clone(),
                source_execution_profile: binding.execution_profile.clone(),
                target: AgentProviderRuntimeFenceV1 {
                    runtime_generation: format!("move-target-{attempt}"),
                    provider_epoch: format!("move-epoch-{attempt}"),
                },
                target_execution_profile: request.execution_profile,
                provider_conversation_ref: request.provider_conversation_ref,
                replaced_at_ms: binding.updated_at_ms + 1,
                target_provider_id: None,
            })
            .await
            .unwrap();
        if self.fail_first && attempt == 1 {
            return Err(StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                "fixture_workspace_target_failed",
            )
            .with_failed_binding(target));
        }
        Ok(target)
    }
}

impl StructuredProviderRuntime for WorkspaceRuntime {
    fn workspace_move_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        let gone =
            self.gone_once_started.load(Ordering::SeqCst) && !self.opens.lock().unwrap().is_empty();
        (!gone)
            .then_some(())
            .ok_or_else(CountingStructuredRuntime::unavailable)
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
        Box::pin(async move { Ok(binding.clone()) })
    }
    fn open_workspace_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        workspace: WorkspaceRecordV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, StructuredProviderWorkspaceOpenReceiptV1> {
        Box::pin(async move {
            let binding = self
                .replace(request, transition, workspace.clone())
                .await
                .map_err(|error| error.at_workspace(&workspace))?;
            Ok(StructuredProviderWorkspaceOpenReceiptV1 { binding, workspace })
        })
    }
    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            let agent = self.store.agent(&request.agent_id).await.unwrap().unwrap();
            let workspace = self
                .store
                .workspace(&agent.workspace_id)
                .await
                .unwrap()
                .unwrap();
            self.replace(request, transition, workspace).await
        })
    }
    fn stop_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let stop_error = self.stop_error.lock().unwrap().clone();
        Box::pin(async move {
            if let Some(error) = stop_error {
                Err(error)
            } else if self.busy {
                Err(StructuredProviderRuntimeErrorV1::new(
                    StructuredProviderRuntimeErrorKindV1::SourceBusy,
                    "fixture_source_busy",
                ))
            } else {
                Ok(())
            }
        })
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
        let driver = *self.driver.lock().unwrap();
        Box::pin(async move { Ok(driver) })
    }
    fn reports_background_work(&self) -> bool {
        self.tells_of_work_left.load(Ordering::SeqCst)
    }
    fn quiesce_workspace_target<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.cleanups
            .lock()
            .unwrap()
            .push(transition.replacement_workspace.clone().unwrap());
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
}

pub(super) async fn fixture(
    provider: &'static str,
    fail_first: bool,
    busy: bool,
) -> (TempDir, TempDir, ServiceState, Arc<WorkspaceRuntime>) {
    let (root, destination, state, runtime, _) =
        fixture_launching(Vec::new(), provider, fail_first, busy).await;
    (root, destination, state, runtime)
}

async fn fixture_launching(
    outcomes: Vec<LaunchOutcome>,
    provider: &'static str,
    fail_first: bool,
    busy: bool,
) -> (
    TempDir,
    TempDir,
    ServiceState,
    Arc<WorkspaceRuntime>,
    FakeLauncher,
) {
    let (root, destination, mut state, launcher) = setup_provider_mode(
        outcomes,
        provider,
        AgentInteractionProfileV1::StructuredProtocol,
    )
    .await;
    let runtime = Arc::new(WorkspaceRuntime {
        store: Arc::clone(&state.store),
        opens: Mutex::new(Vec::new()),
        cleanups: Mutex::new(Vec::new()),
        fail_first,
        busy,
        stops: AtomicUsize::new(0),
        gone_once_started: AtomicBool::new(false),
        activity: Mutex::new(None),
        stop_error: Mutex::new(None),
        driver: Mutex::new(SourceDriver::Unknown),
        tells_of_work_left: AtomicBool::new(false),
    });
    let mut runtimes = StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(ProviderIdV1::new(provider).unwrap(), runtime.clone())
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    (root, destination, state, runtime, launcher)
}

/// A Chat whose transcript Claude has deleted moves to a Terminal session,
/// which starts empty and says so (#4047).
#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_chat_that_goes_to_terminal_without_its_transcript_is_told_so() {
    let (root, _destination, mut state, _runtime, launcher) =
        fixture_launching(vec![LaunchOutcome::Succeed], "claude", false, false).await;
    make_fixture_mutation_authority(&mut state);
    // The Terminal program it goes to.
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    fs::remove_file(root.path().join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    )))
    .unwrap();
    let (operation, _) = dure_app::agent_runtime_transition_identity("chat-gone").unwrap();
    source_busy::write_restart_inspection(&mut state, "claude", json!({}), false, Some(&operation));
    let mut switch = chat_account_switch();
    switch.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    switch.target_execution_profile = None;
    agent_runtime_transition_apply::apply(&state, "chat-gone", switch)
        .await
        .unwrap();
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    let arguments = &launches[0].provider_arguments;
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["--session-id", CONVERSATION]),
        "{arguments:?}"
    );
    let told = deliverer.requests();
    assert_eq!(told.len(), 1);
    assert!(
        told[0].handoff.contains("the earlier conversation is gone"),
        "{}",
        told[0].handoff
    );
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn structured_move_preserves_conversation_account_and_interaction_after_reopen() {
    for provider in ["codex", "claude"] {
        let (_root, _destination, mut state, runtime) = fixture(provider, false, false).await;
        let plan = preview(&state, "structured-success").await.unwrap()["plan"].clone();
        assert_eq!(plan["targetInteractionProfile"], "structured_protocol");
        let response = apply(&state, plan.clone()).await.unwrap();
        assert_eq!(
            response["workspace"],
            plan["workspaceMove"]["targetWorkspace"]
        );
        let binding = &response["receipt"]["authority"]["binding"];
        assert_eq!(binding["interactionSessionId"], "move-interaction");
        assert_eq!(binding["providerConversationRef"], CONVERSATION);
        assert_eq!(binding["executionProfile"], plan["targetExecutionProfile"]);
        assert_eq!(
            response["receipt"]["transitionLineage"]["operationId"],
            plan["operationId"]
        );
        state.store = Arc::new(
            SqliteDomainStore::open(state.store.database_path())
                .await
                .unwrap(),
        );
        assert_eq!(apply(&state, plan.clone()).await.unwrap(), response);
        assert_eq!(runtime.opens.lock().unwrap().len(), 1);
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
        let projection = serde_json::to_value(
            crate::agent_runtime_projection_context::read_agent(
                &state,
                &AgentIdV1::new("coordinator-1").unwrap(),
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            projection["workspaceMove"]["sourceStructuredBinding"],
            plan["sourceAuthority"]["binding"]
        );
        assert!(projection["workspaceMove"].get("sourceAuthority").is_none());
    }
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_started_move_is_kept_when_its_provider_program_is_gone_a_moment_later() {
    let (_root, _destination, state, runtime) = fixture("codex", false, false).await;
    runtime.gone_once_started.store(true, Ordering::SeqCst);
    let plan = preview(&state, "structured-program-gone").await.unwrap()["plan"].clone();

    let response = apply(&state, plan.clone()).await.unwrap();

    assert_eq!(
        response["workspace"],
        plan["workspaceMove"]["targetWorkspace"]
    );
    assert!(runtime.cleanups.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_move_refused_for_its_own_login_stops_nothing_and_answers_the_registry_code() {
    use crate::provider_credential_profile::ProviderCredentialProfileErrorV1;
    for (folder_gone, refusal) in [
        (true, ProviderCredentialProfileErrorV1::Unavailable),
        (false, ProviderCredentialProfileErrorV1::StaleGeneration),
    ] {
        let (root, _destination, state, runtime) = fixture("codex", false, false).await;
        let account = root.path().join("accounts/codex-move");
        if folder_gone {
            fs::rename(&account, root.path().join("codex-move-moved")).unwrap();
        } else {
            // The account was registered again since the agent started.
            let marker = account.join(".dure-profile-generation-v1");
            crate::private_record::write_bytes(
                &marker,
                format!("credential-v2-{}\n", "2".repeat(64)).as_bytes(),
            )
            .unwrap();
        }

        let error = preview(&state, "structured-own-login").await.unwrap_err();

        // The clients word this code as the agent's own login through
        // OWN_LOGIN_REFUSALS, which `login_failure_codes_are_the_clients_list`
        // holds to the same registry codes (#2662).
        assert_eq!(error.code, refusal.code(), "folder gone: {folder_gone}");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
        assert!(runtime.opens.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_move_whose_source_changed_since_its_preview_is_stale_and_stops_nothing() {
    let (_root, _destination, state, runtime) = fixture("codex", false, false).await;
    let plan = preview(&state, "structured-changed-source").await.unwrap()["plan"].clone();
    // The Chat's account is switched between the move's preview and its
    // apply, a moment later, as a person would.
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    agent_runtime_transition_apply::apply(&state, "switch-after-preview", chat_account_switch())
        .await
        .unwrap();
    let (stops, opens) = (
        runtime.stops.load(Ordering::SeqCst),
        runtime.opens.lock().unwrap().len(),
    );

    let error = apply(&state, plan.clone()).await.unwrap_err();

    // The clients start over on this code: the plan no longer describes the
    // source, and no retry of it can apply (#2662).
    assert_eq!(error.code, "agent_project_move_preview_stale", "{error:?}");
    assert_eq!(runtime.stops.load(Ordering::SeqCst), stops);
    assert_eq!(runtime.opens.lock().unwrap().len(), opens);
    let intent: dure_app::AgentRuntimeTransitionIntentV1 = serde_json::from_value(plan).unwrap();
    assert!(
        state
            .store
            .agent_runtime_transition(&intent.operation_id)
            .await
            .unwrap()
            .is_none(),
        "nothing was journaled"
    );
}

/// A move whose login its launch would refuse moves nothing until the login
/// works, and then the same plan applies (#2662). Here the login file was
/// replaced by a link: the plan's check only resolves the login, and account
/// preparation refuses a link. A new move is refused before anything is
/// journaled; prepared only after admission, it stayed admitted, the agent
/// read as moving, and recovery finished it by itself once the login worked.
/// A move already admitted, by an older backend or an earlier apply, still
/// prepares the login when it is driven, and waits for it without a stop.
#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_move_whose_login_its_launch_refuses_moves_nothing_until_it_works() {
    for ((provider, login_file), admitted) in [
        ("codex", "auth.json"),
        (
            "claude",
            dure_provider_profile::claude_login::CLAUDE_CREDENTIAL_FILE,
        ),
    ]
    .into_iter()
    .flat_map(|login| [(login, false), (login, true)])
    {
        let (root, _destination, state, runtime) = fixture(provider, false, false).await;
        let plan = preview(&state, "structured-unprepared-login")
            .await
            .unwrap()["plan"]
            .clone();
        let login = root
            .path()
            .join(format!("accounts/{provider}-move/{login_file}"));
        let elsewhere = root.path().join("login-elsewhere.json");
        crate::fixture_files::write_private(&elsewhere, "{}");
        crate::fixture_files::link_file(&elsewhere, &login).unwrap();
        let intent: dure_app::AgentRuntimeTransitionIntentV1 =
            serde_json::from_value(plan.clone()).unwrap();
        if admitted {
            state
                .store
                .admit_agent_runtime_transition(&intent)
                .await
                .unwrap();
        }

        let error = apply(&state, plan.clone()).await.unwrap_err();

        // The clients word this registry code as the agent's own login
        // (OWN_LOGIN_REFUSALS), and the same plan may be applied again.
        assert_eq!(
            error.code, "provider_credential_profile_unavailable",
            "{provider}: {error:?}"
        );
        // Beside it, the check the clients word: the sign-in is a link.
        if !admitted {
            assert_eq!(
                error.details,
                Some(serde_json::json!({ "reasonCheck": "credential_file_untrusted" })),
                "{provider}: {error:?}"
            );
        }
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0, "{provider}");
        assert!(runtime.opens.lock().unwrap().is_empty(), "{provider}");
        let journaled = state
            .store
            .agent_runtime_transition(&intent.operation_id)
            .await
            .unwrap()
            .map(|transition| transition.state);
        if admitted {
            assert_eq!(
                journaled,
                Some(AgentRuntimeTransitionStateV1::Admitted),
                "{provider}: the admitted move waits for the login"
            );
        } else {
            assert_eq!(journaled, None, "{provider}: nothing was journaled");
            preview(&state, "structured-unprepared-login-again")
                .await
                .unwrap();
        }

        // The real file is put back, as a person would.
        fs::rename(&elsewhere, &login).unwrap();
        let moved = apply(&state, plan.clone()).await.unwrap();
        assert_eq!(
            moved["workspace"], plan["workspaceMove"]["targetWorkspace"],
            "{provider}"
        );
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1, "{provider}");
        assert_eq!(runtime.opens.lock().unwrap().len(), 1, "{provider}");
    }
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn structured_move_source_repair_keeps_failed_destination_and_exact_lineage() {
    for provider in ["codex", "claude"] {
        let (_root, _destination, mut state, runtime) = fixture(provider, true, false).await;
        let plan = preview(&state, "structured-failed").await.unwrap()["plan"].clone();
        assert!(apply(&state, plan.clone()).await.is_err());
        let operation: OperationIdV1 = serde_json::from_value(plan["operationId"].clone()).unwrap();
        let failed = state
            .store
            .agent_runtime_transition(&operation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed.state, AgentRuntimeTransitionStateV1::RepairRequired);
        assert_eq!(
            serde_json::to_value(failed.replacement_workspace).unwrap(),
            plan["workspaceMove"]["targetWorkspace"]
        );
        state.store = Arc::new(
            SqliteDomainStore::open(state.store.database_path())
                .await
                .unwrap(),
        );
        let body = serde_json::from_value(
            json!({"schemaVersion": 1, "agentId": "coordinator-1", "expectedSourceRevision": 1,
            "expectedOperationId": operation, "targetInteractionProfile": "structured_protocol"}),
        )
        .unwrap();
        let repaired =
            agent_runtime_transition_apply::apply(&state, "restore-structured-source", body)
                .await
                .unwrap();
        let response = serde_json::to_value(repaired).unwrap();
        assert_eq!(
            response["authority"]["binding"]["interactionSessionId"],
            "move-interaction"
        );
        assert_eq!(
            response["authority"]["binding"]["providerConversationRef"],
            CONVERSATION
        );
        assert_eq!(
            response["transitionLineage"]["predecessorOperationId"],
            plan["operationId"]
        );
        let opens = runtime.opens.lock().unwrap();
        assert_eq!(opens.len(), 2);
        assert_eq!(
            serde_json::to_value(&opens[1]).unwrap(),
            plan["workspaceMove"]["sourceWorkspace"]
        );
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    }
}

fn chat_account_switch() -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        target_launch_selection: None,
        target_provider_id: None,
    }
}

/// A background shell Claude records as running in the fixture conversation.
fn record_running_background_shell(root: &Path) {
    let conversation = root.join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    ));
    let records = [
        json!({"type": "assistant", "timestamp": "2026-11-02T06:13:20.000Z", "message": {
            "id": "message-background-1", "role": "assistant", "content": [{
                "type": "tool_use", "id": "tool-background-1", "name": "Bash",
                "input": {"command": "sleep 600", "description": "Run the release checks",
                    "run_in_background": true}}]}}),
        json!({"type": "user", "timestamp": "2026-11-02T06:13:21.000Z", "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "tool-background-1", "content": "ok"}]},
            "toolUseResult": {"backgroundTaskId": "shell-background-1", "stdout": "", "stderr": "",
                "interrupted": false}}),
    ];
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(conversation)
        .unwrap();
    for record in records {
        writeln!(file, "{record}").unwrap();
    }
}

#[tokio::test]
async fn chat_account_switch_waits_for_background_work_the_host_reports() {
    let (root, _destination, state, runtime) = fixture("claude", false, false).await;
    record_running_background_shell(root.path());
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence {
        background_work: Some(true),
        ..Default::default()
    });

    let error = agent_runtime_transition_apply::apply(
        &state,
        "chat-background-switch-1",
        chat_account_switch(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
    let details = error.details.as_ref().unwrap();
    assert_eq!(details["reasonCode"], "agent_background_work");
    assert_eq!(
        details["backgroundWork"]["items"][0]["label"],
        "Run the release checks"
    );
    assert_eq!(error.disposition, BackendFailureDispositionV1::RetrySame);
    assert_eq!(
        runtime.stops.load(Ordering::SeqCst),
        0,
        "nothing was stopped"
    );
    assert!(runtime.opens.lock().unwrap().is_empty());
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    let selection = state
        .store
        .agent_runtime_selection(&agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 1, "a refusal never changes the account");

    // The work ended; the same switch is now admitted and applied.
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    agent_runtime_transition_apply::apply(
        &state,
        "chat-background-switch-2",
        chat_account_switch(),
    )
    .await
    .unwrap();
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.opens.lock().unwrap().len(), 1);
    let selection = state
        .store
        .agent_runtime_selection(&agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selection.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
}

#[tokio::test]
async fn chat_account_switch_names_a_running_turn_and_a_pending_approval() {
    for (activity, expected) in [
        (
            AgentActivityEvidence {
                working: true,
                ..Default::default()
            },
            "agent_working",
        ),
        (
            AgentActivityEvidence {
                working: true,
                attention_required: true,
                background_work: Some(false),
                input_pending: false,
            },
            "agent_attention_required",
        ),
    ] {
        let (_root, _destination, state, runtime) = fixture("claude", false, false).await;
        *runtime.activity.lock().unwrap() = Some(activity);
        let error = agent_runtime_transition_apply::apply(
            &state,
            "chat-busy-switch",
            chat_account_switch(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
        assert_eq!(error.details.as_ref().unwrap()["reasonCode"], expected);
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    }
}

/// A Chat source whose host can't say what it does is admitted, and its
/// idle-only stop finds it busy: the refusal says why, so a client can wait
/// for the turn rather than report a switch that may have happened (#2662).
#[tokio::test]
async fn a_chat_switch_whose_stop_finds_the_source_busy_says_why() {
    let (_root, _destination, state, runtime) = fixture("codex", false, true).await;

    let error = agent_runtime_transition_apply::apply(
        &state,
        "chat-busy-stop-switch",
        chat_account_switch(),
    )
    .await
    .unwrap_err();

    assert_eq!(error.code, "agent_runtime_source_retained", "{error:?}");
    // The host can't say what the source does, so neither can the refusal.
    assert_eq!(
        error.details.as_ref().unwrap()["reasonCode"],
        "agent_state_unavailable"
    );
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    // A retry after a lost answer reads the journal: the same answer, with
    // the same reason, and nothing stopped again (#2662).
    let replayed = agent_runtime_transition_apply::apply(
        &state,
        "chat-busy-stop-switch",
        chat_account_switch(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            replayed.code.as_str(),
            replayed.message.as_str(),
            replayed.details.as_ref(),
            replayed.disposition,
        ),
        (
            error.code.as_str(),
            error.message.as_str(),
            error.details.as_ref(),
            error.disposition,
        )
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    assert!(runtime.opens.lock().unwrap().is_empty());
    let selection = state
        .store
        .agent_runtime_selection(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 1, "the account is unchanged");
}

/// A Chat switch kept because the login it goes to failed its check says
/// so beside Codex's code, which the Chat's own login fails with too, and a
/// retry after a lost answer reads the same from the journal (#2662). The
/// same code for the Chat's own login names no other one.
#[tokio::test]
async fn a_chat_switch_kept_for_the_login_it_goes_to_names_that_login() {
    for (key, target, login) in [
        ("chat-target-signed-out", true, Some("target")),
        ("chat-own-signed-out", false, None),
    ] {
        let (_root, _destination, state, runtime) = fixture("codex", false, false).await;
        let signed_out = crate::codex_structured_connection::signed_out().retaining_source();
        *runtime.stop_error.lock().unwrap() = Some(if target {
            signed_out.of_target_login()
        } else {
            signed_out
        });

        let error = agent_runtime_transition_apply::apply(&state, key, chat_account_switch())
            .await
            .unwrap_err();

        assert_eq!(error.code, "agent_runtime_source_retained", "{error:?}");
        let details = error.details.as_ref().unwrap();
        assert_eq!(
            details["reasonCode"], "codex_app_server_credential_unavailable",
            "{key}"
        );
        assert_eq!(
            details.get("reasonLogin").and_then(|login| login.as_str()),
            login,
            "{key}"
        );
        let replayed = agent_runtime_transition_apply::apply(&state, key, chat_account_switch())
            .await
            .unwrap_err();
        assert_eq!(
            (
                replayed.code.as_str(),
                replayed.message.as_str(),
                replayed.details.as_ref(),
                replayed.disposition,
            ),
            (
                error.code.as_str(),
                error.message.as_str(),
                error.details.as_ref(),
                error.disposition,
            ),
            "{key}"
        );
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1, "{key}");
        assert!(runtime.opens.lock().unwrap().is_empty(), "{key}");
    }
}

#[tokio::test]
async fn structured_move_busy_source_never_launches_destination() {
    let (_root, _destination, state, runtime) = fixture("codex", false, true).await;
    let plan = preview(&state, "structured-busy").await.unwrap()["plan"].clone();
    assert!(apply(&state, plan).await.is_err());
    assert!(runtime.opens.lock().unwrap().is_empty());
    assert!(runtime.cleanups.lock().unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_failed_destination_opens_once_and_a_rejected_commit_quiesces_it() {
    // What a failed destination leaves is continued by a switch that names
    // it (structured_move_source_repair_keeps_failed_destination_and_exact_lineage).
    // The same plan again opens nothing.
    for provider in ["codex", "claude"] {
        let (_root, _destination, state, runtime) = fixture(provider, true, false).await;
        let plan = preview(&state, "structured-retry").await.unwrap()["plan"].clone();
        assert!(apply(&state, plan.clone()).await.is_err());
        assert!(apply(&state, plan).await.is_err());
        assert_eq!(runtime.opens.lock().unwrap().len(), 1, "{provider}");
    }

    let (_root, _destination, state, runtime) = fixture("codex", false, false).await;
    let plan = preview(&state, "structured-rejected").await.unwrap()["plan"].clone();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER fail_move_commit BEFORE UPDATE ON agent_runtime_transitions WHEN NEW.state = 'committed' BEGIN SELECT RAISE(ABORT, 'fixture commit failure'); END").execute(&pool).await.unwrap();
    assert!(apply(&state, plan.clone()).await.is_err());
    fs::remove_file(&state.projects_catalog_path).unwrap();
    assert!(apply(&state, plan.clone()).await.is_err());
    let cleanups = runtime.cleanups.lock().unwrap();
    assert_eq!(cleanups.len(), 1);
    assert_eq!(
        serde_json::to_value(&cleanups[0]).unwrap(),
        plan["workspaceMove"]["targetWorkspace"]
    );
    assert_eq!(runtime.opens.lock().unwrap().len(), 1);
}

#[cfg(not(windows))]
mod manual_move_hold_tests {
    use super::*;
    use crate::project_accounts::ProjectAccountsManualMoveOverrideV1::LocalPermit;
    use base64::Engine as _;
    use dure_app::{
        AgentRecoveryStore as _, ProviderCredentialProfileStore as _, ProviderRecoveryStore as _,
    };
    use dure_provider_profile::{
        MANUAL_MOVE_PERMIT_TTL_MS as TTL, write_manual_move_permit as wr_perm,
        write_project_accounts as wr_pa,
    };

    fn auth(dir: &Path, user: &str) {
        let c = json!({"https://api.openai.com/auth":{"chatgpt_plan_type":"team","chatgpt_user_id":user}});
        let t = format!(
            "h.{}.s",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(c.to_string())
        );
        crate::private_record::write_bytes(
            &dir.join("auth.json"),
            json!({"tokens":{"account_id":"org-1","id_token":t}})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    }

    async fn setup_set(
        extra: Option<&str>,
    ) -> (
        TempDir,
        TempDir,
        ServiceState,
        Arc<WorkspaceRuntime>,
        AgentExecutionProfileV1,
        Option<AgentExecutionProfileV1>,
        String,
    ) {
        let (r, d, mut st, rt) = fixture("codex", false, false).await;
        make_fixture_mutation_authority(&mut st);
        auth(&st.home.join("accounts/codex-move"), "u-work");
        let cx = ProviderIdV1::new("codex").unwrap();
        let wk = st
            .store
            .provider_credential_profiles(&cx)
            .await
            .unwrap()
            .into_iter()
            .find(|p| p.reference_id == "move-account")
            .unwrap();
        let ex = if let Some(id) = extra {
            let nm = format!("codex-{id}");
            let dir = st.home.join("accounts").join(&nm);
            fs::create_dir_all(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            auth(&dir, id);
            let p = st
                .credential_profiles
                .register(serde_json::from_value(json!({"schemaVersion":1,"providerId":"codex","referenceId":id,"profileDirectoryName":nm})).unwrap())
                .await
                .unwrap();
            let pol = serde_json::from_value(json!({"schemaVersion":1,"providerId":"codex","expectedRevision":0,"idempotencyKey":"r","enabled":true,"accounts":[{"profile":wk,"name":"W"},{"profile":p,"name":id}],"continueAfterReset":true})).unwrap();
            st.store
                .put_provider_recovery_policy(&pol, now_ms().unwrap() - 10_000)
                .await
                .unwrap();
            Some(p.execution_profile())
        } else {
            None
        };
        let aid = AgentIdV1::new("coordinator-1").unwrap();
        let ws = st.store.agent(&aid).await.unwrap().unwrap().workspace_id;
        let src = st.store.workspace(&ws).await.unwrap().unwrap().project_id;
        (r, d, st, rt, wk.execution_profile(), ex, src.to_string())
    }

    fn allow(h: &Path, p: &str, a: &str) {
        let rec = serde_json::from_value(json!({"schemaVersion":1,"projectId":p,"accounts":[{"providerId":"codex","accountId":a}],"updatedAtMs":now_ms().unwrap()})).unwrap();
        wr_pa(h, &rec).unwrap();
    }

    fn perm(h: &Path, tok: &str, target: Value) {
        let now = now_ms().unwrap();
        let p = serde_json::from_value(json!({"schemaVersion":1,"agentId":"coordinator-1","target":target,"issuedAtMs":now,"expiresAtMs":now + TTL})).unwrap();
        wr_perm(h, tok, &p).unwrap();
    }

    async fn assert_held(
        st: &ServiceState,
        rt: &WorkspaceRuntime,
        aid: &AgentIdV1,
        want: &AgentExecutionProfileV1,
    ) {
        let b = st
            .store
            .agent_interaction_for_agent(aid)
            .await
            .unwrap()
            .unwrap();
        super::super::super::agent_recovery_tests::fail_chat(st, b, None, now_ms().unwrap() + 10)
            .await;
        assert_eq!(
            crate::agent_recovery::advance(st, aid).await,
            Err("agent_recovery_accounts_exhausted")
        );
        assert_eq!(rt.opens.lock().unwrap().len(), 1);
        assert_eq!(
            st.store
                .agent_runtime_selection(aid)
                .await
                .unwrap()
                .unwrap()
                .execution_profile,
            *want
        );
    }

    async fn move_with(st: &ServiceState, tok: &str, key: &str) {
        let ov = json!({"kind":"local_permit","token":tok});
        let plan = project_move::preview(st, serde_json::from_value(json!({"schemaVersion":1,"agentId":"coordinator-1","projectId":"destination","idempotencyKey":key,"projectAccountsOverride":ov})).unwrap()).await.unwrap()["plan"].clone();
        project_move::apply(st, serde_json::from_value(json!({"schemaVersion":1,"plan":plan,"confirmRestart":true,"projectAccountsOverride":ov})).unwrap()).await.unwrap();
    }

    #[tokio::test]
    async fn confirmed_manual_moves_complete_and_hold_on_usage_limit() {
        let aid = AgentIdV1::new("coordinator-1").unwrap();
        let dst = json!({"kind":"project","projectId":"destination"});
        let pinned = |p: Option<dure_app::AgentRecoveryPinV1>| p.is_some_and(|x| x.pinned);
        // 1. Confirmed account switch outside set -> pinned -> usage limit holds.
        let (_r1, _d1, st, rt, _w, out, src) = setup_set(Some("outside")).await;
        let out = out.unwrap();
        allow(&st.home, &src, "move-account");
        perm(
            &st.home,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            json!({"kind":"account","providerId":"codex","accountId":"outside"}),
        );
        let body = serde_json::from_value(json!({"schemaVersion":1,"agentId":"coordinator-1","expectedSourceRevision":1,"targetInteractionProfile":"structured_protocol","targetExecutionProfile":out,"sourceStopPolicy":"preserve"})).unwrap();
        agent_runtime_transition_apply::apply_with_override(
            &st,
            "sw-hold",
            body,
            Some(LocalPermit {
                token: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            }),
        )
        .await
        .unwrap();
        assert!(pinned(st.store.agent_recovery_pin(&aid).await.unwrap()));
        assert_held(&st, &rt, &aid, &out).await;
        // 2. Disjoint project move -> account_not_allowed before widens -> completes, pins, holds.
        let (_r2, _d2, st, rt, wk, _t, src) = setup_set(Some("target-only")).await;
        allow(&st.home, &src, "move-account");
        allow(&st.home, "destination", "target-only");
        assert_eq!(
            preview(&st, "pm-refuse").await.unwrap_err().code,
            dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
        );
        perm(&st.home, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", dst.clone());
        move_with(&st, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "pm-ok").await;
        assert!(pinned(st.store.agent_recovery_pin(&aid).await.unwrap()));
        assert_held(&st, &rt, &aid, &wk).await;
        // 3. Widening project move where current account is allowed -> completes without pin.
        let (_r3, _d3, st, _rt, _w, _n, src) = setup_set(None).await;
        allow(&st.home, &src, "move-account");
        assert_eq!(
            preview(&st, "w-refuse").await.unwrap_err().code,
            dure_app::PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
        );
        perm(&st.home, "cccccccccccccccccccccccccccccccc", dst);
        move_with(&st, "cccccccccccccccccccccccccccccccc", "w-ok").await;
        assert!(!pinned(st.store.agent_recovery_pin(&aid).await.unwrap()));
    }
}
