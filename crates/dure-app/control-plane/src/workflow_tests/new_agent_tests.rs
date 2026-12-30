use super::*;
use crate::agent_start;
use std::sync::Weak;

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[path = "cloud_place_tests.rs"]
#[cfg(unix)]
mod cloud_place_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[path = "cloud_resume_tests.rs"]
#[cfg(unix)]
mod cloud_resume;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[path = "folder_question_tests.rs"]
mod folder_questions;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[path = "team_personal_initial_reply_tests.rs"]
pub(super) mod personal_replies;

pub(crate) struct StartedLauncher(
    pub(crate) FakeLauncher,
    pub(crate) workflow_launch::LaunchPromptObservation,
);

impl StartedLauncher {
    fn ready(launcher: FakeLauncher) -> Self {
        Self(launcher, workflow_launch::LaunchPromptObservation::TakenUp)
    }
}
impl workflow_launch::CredentialAwareWorkflowSessionLauncher for StartedLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        environment: hmux_client::ProviderStateEnvironment,
        predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        workflow_launch::CredentialAwareWorkflowSessionLauncher::launch_with_provider_state(
            &self.0,
            request,
            environment,
            predecessor,
        )
    }

    fn observe_launch_prompt(
        &self,
        _session: WorkflowSessionGenerationV1,
        _watch: workflow_launch::LaunchPromptWatch,
    ) -> workflow_launch::LaunchPromptObservationFuture<'_> {
        let observation = self.1;
        Box::pin(async move { Some(observation) })
    }
}

async fn backend() -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    backend_launching(vec![LaunchOutcome::Succeed]).await
}

pub(crate) async fn backend_launching(
    outcomes: Vec<LaunchOutcome>,
) -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    let (root, mut state, launcher, deliverer) = fixture(outcomes).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher.clone()));
    make_fixture_mutation_authority(&mut state);
    state.phone_hub.host(Weak::new()).await.unwrap();
    (root, state, launcher, deliverer)
}

#[cfg(unix)]
type Conversations =
    crate::agent_conversation::AgentConversationService<dure_app_sqlite::SqliteDomainStore>;

/// Serves Codex Chats with the real runtime manager, whose Codex is `script`.
#[cfg(unix)]
fn install_codex_chat(
    root: &TempDir,
    state: &mut ServiceState,
    script: &str,
) -> Arc<Conversations> {
    let dir = dunce::canonicalize(root.path()).unwrap();
    serve_codex_chat(&dir, None, &dir, state, script)
}

#[cfg(unix)]
fn serve_codex_chat(
    dir: &Path,
    hmux_runtime: Option<&Path>,
    discovery: &Path,
    state: &mut ServiceState,
    script: &str,
) -> Arc<Conversations> {
    use crate::managed_structured_runtime::{
        ManagedProviderExecutable, ManagedProviderKind, ManagedStructuredRuntimeConfiguration,
        ManagedStructuredRuntimeManager,
    };
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    let cli = dir.join("codex");
    crate::fixture_executable::write_fixture_executable(&cli, script);
    let configuration = ManagedStructuredRuntimeConfiguration::new(
        "generation-1",
        ManagedProviderExecutable::new(ManagedProviderKind::Codex, &cli),
        &cli,
        hmux_runtime.unwrap_or(&cli),
        discovery,
        dir,
        dir,
    )
    .unwrap();
    let service = Arc::new(Conversations::new(state.store.clone()));
    state.agent_conversations = Arc::new(crate::agent_conversation_api::AgentConversationApi::new(
        service.clone(),
        state.agent_conversation_runtimes.clone(),
    ));
    let manager = ManagedStructuredRuntimeManager::new(
        configuration,
        state.credential_profiles.clone(),
        service.clone(),
        state.agent_conversation_runtimes.clone(),
        state.store.clone(),
    );
    let mut runtimes =
        crate::structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            dure_app::ProviderIdV1::new("codex").unwrap(),
            Arc::new(manager),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    service
}

fn note(key: &str, place: Value) -> Value {
    json!({"schemaVersion":1, "idempotencyKey":key, "note":"Write release notes",
        "providerId":"codex", "interactionPreference":"native_cli", "place":place,
        "worktree":{"kind":"project_root"}})
}

fn cli_note(key: &str, root: &TempDir) -> Value {
    note(key, json!({"kind":"current_directory","path":root.path()}))
}

fn child_note(key: &str, root: &TempDir) -> Value {
    let mut request = cli_note(key, root);
    request["parentClaim"] = json!({"agentId":"agent-lead"});
    request
}

pub(super) async fn start(
    state: &ServiceState,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "start", "", Value::Null);
    wire.operation = agent_start::OPERATION.into();
    wire.expected.required_capabilities = vec![agent_start::CAPABILITY.into()];
    if body.get("startedByAgent").is_some() {
        wire.expected
            .required_capabilities
            .push("agent_spawn.started_by_agent.v1".into());
    }
    wire.body = body;
    dispatch(state, &wire).await
}

async fn messages(state: &ServiceState, conversation: Value) -> Vec<Value> {
    let result = crate::phone_hub::personal_ops::dispatch(state, "team.personal_query", &json!({
        "schemaVersion":1, "query":{"read":"timeline", "conversation":conversation, "range":"latest", "limit":50}
    })).await.unwrap();
    result["answer"]["with"]["messages"]
        .as_array()
        .unwrap()
        .clone()
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_registered_project_uses_run_and_keeps_the_persons_first_note_once() {
    let (_root, state, _, _) = backend().await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let request = note(
        "start-project",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    let sent = start(&state, request.clone()).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(
        sent["receipt"]["plan"]["request"]["agentName"],
        "write-release-notes"
    );
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["receipt"], sent["receipt"]);
    assert_eq!(again["conversation"], sent["conversation"]);
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["body"], "Write release notes");
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert_eq!(kept[0]["author"], json!(opened.person));
    let row = &super::kept_notice_tests::recent(&state).await["items"][0];
    assert_eq!(row["messagesReceived"], true, "{row}");
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agent_nobody_named_is_called_by_its_task() {
    let launches = vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed];
    let (root, state, _, _) = backend_launching(launches).await;
    let given = async |sent: &Value| {
        let agent = sent["receipt"]["plan"]["agentId"].as_str().unwrap();
        let agent = dure_app::AgentIdV1::new(agent).unwrap();
        let asked = std::slice::from_ref(&agent);
        let named = state.store.given_agent_names(asked).await;
        (agent, named.unwrap().remove(0).1)
    };
    let request = note("untitled", json!({"kind":"no_project"}));
    let sent = start(&state, request.clone()).await.unwrap();
    let (agent, title) = given(&sent).await;
    assert_eq!(title.as_deref(), Some("Write release notes"));

    // Whoever names it later is heard, and a retry of the start undoes nothing.
    let renamed = dure_app::AgentNameInputV1::new("Notes").unwrap();
    let person = dure_app::AgentNamedByV1::Person;
    let store = &state.store;
    store
        .rename_agent(&agent, Some(&renamed), person, false)
        .await
        .unwrap();
    let again = start(&state, request).await.unwrap();
    assert_eq!(given(&again).await.1.as_deref(), Some("Notes"));

    // The draft said so.
    let mut draft = orchestration_backend_request(&state, "suggest", "", Value::Null);
    draft.operation = agent_start::SUGGEST_NAME.into();
    draft.expected.required_capabilities = vec![agent_start::CAPABILITY.into()];
    draft.body = json!({"schemaVersion":1, "note":"Check the login page"});
    let suggested = dispatch(&state, &draft).await.unwrap();
    assert_eq!(suggested["name"], "Check the login page");

    // The handle an agent gave another is its name already.
    let mut named = child_note("titled", &root);
    named["name"] = json!("release-notes");
    let sent = start(&state, named).await.unwrap();
    assert_eq!(given(&sent).await.1, None);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_name_in_plain_words_is_kept_and_makes_the_handle() {
    let (_root, state, _, _) = backend().await;
    let mut blank = note("blank", json!({"kind":"no_project"}));
    blank["name"] = json!("  ");
    assert_eq!(
        start(&state, blank).await.unwrap_err().code,
        "agent_spawn_request_invalid"
    );

    // Who starts it named it: a person, also in a Dure terminal pane, whose
    // Session no Agent is bound to, or the agent it reports to.
    let pane = json!({"session":{"sessionId":"pane-session", "workspaceId":"pane-workspace"}});
    let lead = json!({"agentId":"agent-lead"});
    for (words, handle, claim, by_person) in [
        ("Phone messages", "phone-messages", None, true),
        ("전화 메시지", "agent", Some(pane), true),
        ("phone-messages", "phone-messages", None, true),
        ("Phone messages", "phone-messages", Some(lead), false),
    ] {
        let (root, state, _, _) = backend().await;
        let mut request = cli_note("words", &root);
        request["name"] = json!(words);
        if let Some(claim) = claim {
            request["parentClaim"] = claim;
        }
        let sent = start(&state, request.clone()).await.unwrap();
        let plan = &sent["receipt"]["plan"];
        assert_eq!(plan["request"]["agentName"], handle);
        assert_eq!(sent["conversation"].is_object(), by_person, "{words}");
        if by_person {
            let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0]["body"], "Write release notes");
        }
        let agent = dure_app::AgentIdV1::new(plan["agentId"].as_str().unwrap()).unwrap();
        let named = state
            .store
            .given_agent_names(std::slice::from_ref(&agent))
            .await;
        assert_eq!(named.unwrap()[0].1.as_deref(), Some(words));

        let again = start(&state, request).await.unwrap();
        assert_eq!(again["receipt"], sent["receipt"]);
        assert_eq!(again["conversation"], sent["conversation"]);

        let other = dure_app::AgentNameInputV1::new("Other").unwrap();
        let by_agent = dure_app::AgentNamedByV1::Agent;
        let renamed = state
            .store
            .rename_agent(&agent, Some(&other), by_agent, false)
            .await;
        let kept = renamed.unwrap() == dure_app::AgentRenameV1::NamedByPerson;
        assert_eq!(kept, by_person, "{words}");
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_nested_plain_folder_is_registered_exactly_when_sent() {
    let (root, state, _, _) = backend().await;
    let selected = root.path().join("chosen/nested");
    fs::create_dir_all(&selected).unwrap();
    register_project(
        &state.projects_catalog_path,
        "outer".into(),
        "Outer".into(),
        dunce::canonicalize(root.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let request = note("start-folder", json!({"kind":"folder","path":selected}));
    let sent = start(&state, request).await.unwrap();
    assert_eq!(
        sent["place"]["path"],
        json!(dunce::canonicalize(&selected).unwrap())
    );
    assert_ne!(sent["place"]["projectId"], "outer");
    assert!(!selected.join(".git").exists());
    assert_eq!(
        projects_catalog(&state).await.unwrap().projections().len(),
        2
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn no_project_owns_a_folder_without_registering_a_project_or_repository() {
    let (_root, state, _, _) = backend().await;
    let sent = start(&state, note("start-alone", json!({"kind":"no_project"})))
        .await
        .unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(sent["place"]["kind"], "no_project");
    let agent = sent["receipt"]["plan"]["agentId"].as_str().unwrap();
    let directory = state
        .agent_directory_root
        .join(format!("write-release-notes-{}", &agent[6..14]));
    assert!(directory.is_dir());
    let directory = dunce::canonicalize(directory).unwrap();
    assert_eq!(sent["place"]["path"], json!(directory));
    assert!(!directory.join(".git").exists());
    assert!(
        projects_catalog(&state)
            .await
            .unwrap()
            .projections()
            .is_empty()
    );
    assert!(sent.get("presentationProject").is_none());
    let raw = sent["receipt"].clone();
    let read: dure_app::AgentSpawnJournalReceiptV1 = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap(),
        raw,
        "the existing receipt reader accepts the unchanged plan shape"
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn names_are_reserved_by_the_backend_before_an_agent_launches() {
    let (_root, state, _, _) = backend().await;
    let mut first = note("first-name", json!({"kind":"no_project"}));
    first["prepareOnly"] = json!(true);
    let mut second = first.clone();
    second["idempotencyKey"] = json!("second-name");
    let (first, second) = tokio::join!(start(&state, first), start(&state, second));
    let names = [first.unwrap(), second.unwrap()].map(|result| {
        result["receipt"]["plan"]["request"]["agentName"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    assert_eq!(
        names.into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from(["write-release-notes".into(), "write-release-notes-2".into()])
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_peer_without_the_start_capability_refuses_before_any_effect() {
    let (_root, state, _, _) = backend().await;
    let mut wire = orchestration_backend_request(&state, "old-peer", "", Value::Null);
    wire.operation = agent_start::OPERATION.into();
    wire.expected.required_capabilities.clear();
    wire.body = note("old-peer", json!({"kind":"no_project"}));
    let refused = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(refused.code, "backend_capability_required");
    assert!(refused.message.contains("Update the backend"));
    assert!(!state.agent_directory_root.exists());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn restart_after_preparation_reuses_the_plan_and_keeps_one_message() {
    let (root, mut state, launcher, _) = backend().await;
    let request = note("restart-first-note", json!({"kind":"no_project"}));
    let mut prepare = request.clone();
    prepare["prepareOnly"] = json!(true);
    let planned = start(&state, prepare).await.unwrap();
    assert!(launcher.requests().is_empty());
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty(),
        "the personal route cannot double-deliver the launch note"
    );
    drop(opened);
    state.phone_hub.shutdown().await;
    state.descriptor.generation = "restarted-generation".into();
    let (mut reopened, launcher) =
        reopen_fixture_service_state(&state, &root.path().join("domain.sqlite")).await;
    reopened.credential_aware_workflow_launcher =
        Arc::new(StartedLauncher::ready(launcher.clone()));
    make_fixture_mutation_authority(&mut reopened);
    launcher
        .outcomes
        .lock()
        .unwrap()
        .push_back(LaunchOutcome::Succeed);
    reopened.phone_hub.host(Weak::new()).await.unwrap();
    let sent = start(&reopened, request.clone()).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert!(planned["conversation"].is_null());
    let again = start(&reopened, request).await.unwrap();
    assert_eq!(again["receipt"], sent["receipt"]);
    assert_eq!(
        launcher.requests().len(),
        1,
        "one runtime launch after recovery"
    );
    assert_eq!(
        messages(&reopened, sent["conversation"]["conversation"].clone())
            .await
            .len(),
        1
    );
    let status = show_agent_spawn(
        &reopened,
        serde_json::from_value(json!({
            "schemaVersion":1,"idempotencyKey":"restart-first-note","includeStart":true
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(status["conversation"], sent["conversation"]);
    assert_eq!(status["place"], sent["place"]);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn opening_the_manager_feed_finds_a_child_started_while_work_was_closed() {
    let (root, state, _, _) = backend_launching(vec![LaunchOutcome::Succeed; 2]).await;
    let person = start(&state, note("own", json!({"kind":"no_project"})))
        .await
        .unwrap();
    assert_eq!(person["conversation"]["seq"], 1);
    let child = start(&state, child_note("away", &root)).await.unwrap();
    assert_eq!(child.get("conversation"), Some(&Value::Null));
    assert_manager_snapshot(state, child["receipt"]["plan"]["agentId"].clone()).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn opening_the_manager_feed_names_a_resting_child_until_stopped_or_removed() {
    let (root, state, _, _) = backend().await;
    let child = start(&state, child_note("asleep", &root)).await.unwrap();
    assert_eq!(child.get("conversation"), Some(&Value::Null));
    let agent = recorded(&state, "asleep").await.plan.agent_id;
    let rest = put_to_rest(&state, &agent, "child-rest").await;
    assert!(rest.is_resting());
    let (reopened, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    assert_manager_snapshot(reopened, json!(agent)).await;

    let body = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent,
    };
    agent_runtime_close_apply::apply(&state, "stop-kept", body.clone())
        .await
        .unwrap();
    assert!(state.store.current_run_children().await.unwrap().is_empty());
    crate::agent_runtime_remove_apply::apply(&state, "remove-kept", body)
        .await
        .unwrap();
    assert!(state.store.current_run_children().await.unwrap().is_empty());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn opening_the_manager_feed_finds_a_terminal_behind_a_provider_dialog() {
    use super::child_result_delivery_tests::{apply_registered_child, register_child_project};
    use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;

    let (_root, mut state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Fail(WORKFLOW_PROMPT_HELD_FOR_START, true)],
    )
    .await;
    let _project = register_child_project(&state).await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        crate::fixture_programs::shell().to_str().unwrap(),
        false,
    ));
    let run = apply_registered_child(
        &state,
        json!({"parentAgent": {"agentId": "agent-lead"}, "providerId": "claude"}),
        Some("Write release notes"),
    )
    .await;
    assert_eq!(
        run.state,
        dure_app::AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    assert_manager_snapshot(state, json!(run.plan.agent_id)).await;
}

async fn assert_manager_snapshot(state: ServiceState, child_id: Value) {
    use tokio::io::{AsyncBufReadExt as _, BufReader};

    let mut wire = orchestration_backend_request(&state, "manager-feed", "", Value::Null);
    wire.operation = crate::agent_manager::SUBSCRIBE_OPERATION.into();
    wire.expected.required_capabilities = vec![
        "agent_manager.v1".into(),
        PERSISTENT_CONNECTION_CAPABILITY.into(),
    ];
    wire.body = json!({"schemaVersion":1});
    wire.connection = Some(BackendConnection {
        mode: PERSISTENT_CONNECTION_MODE.into(),
    });
    let (client, server) = crate::fixture_stream::pair().await;
    let task = tokio::spawn(crate::agent_manager::handle_subscription(
        Arc::new(state),
        BufReader::new(server),
        wire,
    ));
    let mut lines = BufReader::new(client).lines();
    let frame = async |lines: &mut tokio::io::Lines<
        BufReader<dure_backend_client::local_stream::LocalStream>,
    >|
           -> Value {
        let line = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    };
    assert_eq!(frame(&mut lines).await["result"]["schemaVersion"], 1);
    let event = frame(&mut lines).await;
    assert_eq!(event["event"]["agentIds"], json!([child_id]));
    drop(lines);
    task.await.unwrap().unwrap();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn apply_cannot_skip_a_persons_note_after_a_reports_to_preview() {
    let (_root, state, launcher, _) = backend().await;
    let repo = super::child_result_delivery_tests::register_child_project(&state).await;
    let mut body = note("interrupted", json!({"kind":"folder","path":repo.path()}));
    body["parentClaim"] = json!({"agentId":"agent-lead"});
    body["prepareOnly"] = json!(true);
    let result = start(&state, body.clone()).await.unwrap();
    assert!(result["conversation"].is_null());
    let mut wire = orchestration_backend_request(&state, "apply", "", Value::Null);
    wire.operation = "agent_spawn.apply".into();
    wire.expected.required_capabilities = vec!["agent_spawn.apply".into()];
    wire.body = json!({
        "schemaVersion":1,
        "operationId":result["receipt"]["operationId"],
        "planToken":result["receipt"]["plan"]["planToken"],
        "expectedLastSequence":result["receipt"]["lastSequence"],
        "prompt":"Write release notes",
    });
    let error = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(error.code, "agent_spawn_request_invalid");
    assert!(launcher.requests().is_empty());

    body["prepareOnly"] = json!(false);
    let sent = start(&state, body).await.unwrap();
    assert_eq!(sent["conversation"]["seq"], 1);
    assert_eq!(launcher.requests().len(), 1);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn preparation_and_provider_refusal_leave_no_folder_registration_or_note() {
    let (root, state, launcher, _) = backend().await;
    let chosen = root.path().join("selected");
    fs::create_dir(&chosen).unwrap();
    for (index, place) in [
        json!({"kind":"no_project"}),
        json!({"kind":"folder","path":chosen}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = note(&format!("prepare-{index}"), place);
        request["prepareOnly"] = json!(true);
        let planned = start(&state, request.clone()).await.unwrap();
        assert!(planned["conversation"].is_null());
        let receipt: dure_app::AgentSpawnJournalReceiptV1 =
            serde_json::from_value(planned["receipt"].clone()).unwrap();
        let bypass = apply_agent_spawn(
            &state,
            &BackendRequestAuthority {
                backend_id: state.descriptor.backend_id.clone(),
                generation: state.descriptor.generation.clone(),
            },
            agent_spawn_apply::AgentSpawnApplyBody {
                schema_version: 1,
                operation_id: receipt.operation_id,
                plan_token: receipt.plan.plan_token,
                expected_last_sequence: receipt.last_sequence,
                prompt: Some("Write release notes".into()),
            },
        )
        .await
        .unwrap_err();
        assert!(bypass.message.contains("agent_spawn.start"));
        assert!(
            projects_catalog(&state)
                .await
                .unwrap()
                .projections()
                .is_empty()
        );
        assert!(!state.agent_directory_root.exists());
        request["idempotencyKey"] = json!(format!("refused-{index}"));
        request.as_object_mut().unwrap().remove("providerId");
        assert!(
            start(&state, request)
                .await
                .unwrap_err()
                .message
                .contains("Choose a provider")
        );
        assert!(
            projects_catalog(&state)
                .await
                .unwrap()
                .projections()
                .is_empty()
        );
        assert!(!state.agent_directory_root.exists());
    }
    assert!(launcher.requests().is_empty());
    let status = crate::phone_hub::personal_ops::dispatch(
        &state,
        "team.status",
        &json!({"schemaVersion":1}),
    )
    .await
    .unwrap();
    assert!(
        status["personal"].get("organizationId").is_none(),
        "preparing must not found Work: {status}"
    );
}

/// A login Codex says is signed out refuses a Chat while nothing is recorded,
/// so trying again leaves no second Run or conversation (#3532).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn a_signed_out_chat_login_leaves_no_run_folder_or_conversation() {
    use dure_app::AgentSpawnJournalStore;

    let (root, mut state, launcher, _) = backend().await;
    state.agent_providers =
        Arc::new(crate::provider_extension::test_codex_structured_agent_provider_registry());
    let signed_in = dunce::canonicalize(root.path()).unwrap().join("signed-in");
    install_codex_chat(
        &root,
        &mut state,
        &format!(
            r#"#!/bin/sh
if [ "$1" = --version ]; then echo 'codex-cli 0.179.0'; exit; fi
[ "$1" = app-server ] || exit 64
read -r _initialize
echo '{{"id":1,"result":{{"codexHome":"/codex"}}}}'
read -r _initialized
read -r _account
if [ -e '{}' ]; then
  echo '{{"id":2,"result":{{"account":{{"type":"chatgpt"}},"requiresOpenaiAuth":true}}}}'
else
  echo '{{"id":2,"result":{{"account":null,"requiresOpenaiAuth":true}}}}'
fi
"#,
            signed_in.display()
        ),
    );
    let mut request = note("signed-out", json!({"kind":"no_project"}));
    request
        .as_object_mut()
        .unwrap()
        .remove("interactionPreference");

    for _ in 0..2 {
        let refused = start(&state, request.clone()).await.unwrap_err();
        assert_eq!(refused.code, "codex_app_server_credential_unavailable");
        assert!(refused.message.contains("nothing was started"));
        assert_eq!(
            refused.disposition,
            BackendFailureDispositionV1::Terminal,
            "the app lets the person choose another account"
        );
    }
    let receipt = |key: &'static str| {
        let store = state.store.clone();
        async move {
            store
                .agent_spawn_receipt_by_idempotency_key(key)
                .await
                .unwrap()
        }
    };
    assert!(receipt("signed-out").await.is_none());
    assert!(!state.agent_directory_root.exists());
    let status = crate::phone_hub::personal_ops::dispatch(
        &state,
        "team.status",
        &json!({"schemaVersion":1}),
    )
    .await
    .unwrap();
    assert!(
        status["personal"].get("organizationId").is_none(),
        "a refused start must not found Work: {status}"
    );

    // A terminal shows Codex's own sign-in, so it isn't refused.
    let mut terminal = note("signed-out-terminal", json!({"kind":"no_project"}));
    terminal["prepareOnly"] = json!(true);
    start(&state, terminal).await.unwrap();

    // Signed in, the same request goes on.
    fs::write(signed_in, b"").unwrap();
    request["prepareOnly"] = json!(true);
    let planned = start(&state, request).await.unwrap();
    assert_eq!(
        planned["receipt"]["plan"]["launch"]["interactionProfile"],
        "structured_protocol"
    );
    assert!(receipt("signed-out").await.is_some());
    assert!(launcher.requests().is_empty());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_unregistered_current_directory_is_used_exactly_and_home_uses_no_project() {
    let (root, state, _, _) = backend().await;
    let selected = root.path().join("current");
    fs::create_dir(&selected).unwrap();
    let sent = start(
        &state,
        note(
            "cwd-folder",
            json!({"kind":"current_directory","path":selected}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(sent["place"]["kind"], "project");
    assert_eq!(
        sent["place"]["path"],
        json!(dunce::canonicalize(&selected).unwrap())
    );
    let mut home = note(
        "cwd-home",
        json!({"kind":"current_directory","path":root.path()}),
    );
    home["prepareOnly"] = json!(true);
    let planned = start(&state, home).await.unwrap();
    assert_eq!(planned["place"]["kind"], "no_project");
    assert!(!state.agent_directory_root.exists());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn a_linked_home_uses_no_project_without_creating_the_folder_during_preparation() {
    let (root, mut state, launcher, _) = backend().await;
    let aliases = tempfile::tempdir().unwrap();
    let home = aliases.path().join("home");
    std::os::unix::fs::symlink(root.path(), &home).unwrap();
    state.agent_directory_root = home.join("Dure/Agents");
    let expected_root = dunce::canonicalize(root.path())
        .unwrap()
        .join("Dure/Agents");
    let request = note(
        "linked-home",
        json!({"kind":"current_directory","path":home}),
    );
    let mut prepare = request.clone();
    prepare["prepareOnly"] = json!(true);
    let planned = start(&state, prepare).await.unwrap();
    assert_eq!(planned["place"]["kind"], "no_project", "{planned}");
    assert!(!expected_root.exists());
    assert!(launcher.requests().is_empty());

    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(sent["place"], planned["place"]);
    let folder = PathBuf::from(sent["place"]["path"].as_str().unwrap());
    assert_eq!(folder.parent(), Some(expected_root.as_path()));
    assert!(folder.is_dir());
    assert!(
        projects_catalog(&state)
            .await
            .unwrap()
            .projections()
            .is_empty()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn a_current_directory_under_a_linked_agents_folder_stays_no_project() {
    let (_root, state, launcher, _) = backend().await;
    let target = tempfile::tempdir().unwrap();
    fs::create_dir_all(state.agent_directory_root.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target.path(), &state.agent_directory_root).unwrap();
    fs::create_dir(target.path().join("previous-agent")).unwrap();
    let request = note(
        "linked-agents",
        json!({"kind":"current_directory","path":state.agent_directory_root.join("previous-agent")}),
    );
    let mut prepare = request.clone();
    prepare["prepareOnly"] = json!(true);
    let planned = start(&state, prepare).await.unwrap();
    assert_eq!(planned["place"]["kind"], "no_project", "{planned}");
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 1);
    assert!(launcher.requests().is_empty());

    let sent = start(&state, request).await.unwrap();
    // Dure gives no trust through a link, so Codex asks about the new folder.
    let launched = &sent["receipt"]["completed"][1]["evidence"];
    assert_eq!(
        launched["startup_gate"]["kind"], "workspace_trust",
        "{sent}"
    );
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(sent["place"], planned["place"]);
    let folder = PathBuf::from(sent["place"]["path"].as_str().unwrap());
    assert_eq!(
        folder.parent(),
        Some(dunce::canonicalize(target.path()).unwrap().as_path())
    );
    assert!(folder.is_dir());
    assert!(
        projects_catalog(&state)
            .await
            .unwrap()
            .projections()
            .is_empty()
    );
}

fn client_note(key: &str, place: Value) -> Value {
    let mut request = note(key, place);
    request["parentClient"] = json!({
        "clientId":super::client_outbox_tests::COMPUTER,"agentId":"agent-on-the-computer"
    });
    request
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agent_origin_requires_its_capability_and_only_accepts_true() {
    assert!(control_plane_capabilities().contains(&"agent_spawn.started_by_agent.v1".to_string()));
    let (root, state, launcher, _) = backend().await;
    let mut body = cli_note("origin", &root);
    body["startedByAgent"] = json!(true);
    assert!(!agent_start::supported(
        &body,
        &[agent_start::CAPABILITY.into()]
    ));
    for invalid in [json!(false), Value::Null, json!("agent")] {
        body["startedByAgent"] = invalid;
        assert_eq!(
            start(&state, body.clone()).await.unwrap_err().code,
            "agent_spawn_request_invalid"
        );
    }
    assert!(launcher.requests().is_empty());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_retry_keeps_the_remote_caller_when_its_lookup_fails_but_rejects_another() {
    let (root, state, launcher, _) = backend().await;
    let personal = cli_note("retry", &root);
    let remote = client_note("retry", personal["place"].clone());
    let mut prepare = remote.clone();
    prepare["prepareOnly"] = json!(true);
    start(&state, prepare).await.unwrap();
    let original = recorded(&state, "retry").await.plan;
    for (field, value) in [
        ("agentId", "another-agent"),
        ("clientId", "computer-fedcba9876543210"),
    ] {
        let mut changed = remote.clone();
        changed["parentClient"][field] = json!(value);
        assert_eq!(
            start(&state, changed).await.unwrap_err().code,
            "agent_spawn_idempotency_conflict"
        );
    }
    assert!(launcher.requests().is_empty());
    let sent = start(&state, personal).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded");
    assert_eq!(sent["conversation"], Value::Null);
    assert_eq!(recorded(&state, "retry").await.plan, original);
    start(&state, remote).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_retry_cannot_add_a_remote_caller_when_its_lookup_recovers() {
    let (root, state, launcher, _) = backend().await;
    let mut first = cli_note("retry", &root);
    first["startedByAgent"] = json!(true);
    let remote = client_note("retry", first["place"].clone());
    start(&state, first).await.unwrap();
    let original = recorded(&state, "retry").await.plan;
    assert!(original.request.parent_client.is_none());
    let replay = start(&state, remote).await.unwrap();
    assert_eq!(replay["conversation"], Value::Null);
    assert_eq!(recorded(&state, "retry").await.plan, original);
    assert_eq!(launcher.requests().len(), 1);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_parent_client_owns_the_order_and_name_even_in_a_desktop_place() {
    let folder = tempfile::tempdir().unwrap();
    for place in [
        json!({"kind":"no_project"}),
        json!({"kind":"folder","path":folder.path()}),
    ] {
        let (_root, state, _, _) = backend().await;
        trust_in_codex(&state.home, folder.path());
        let mut request = client_note("remote", place);
        request["name"] = json!("Release notes");
        let sent = start(&state, request).await.unwrap();
        assert_eq!(sent["receipt"]["state"], "succeeded");
        let run = recorded(&state, "remote").await;
        assert!(run.plan.request.parent_client.is_some());
        assert_eq!(
            state.store.current_run_children().await.unwrap().as_slice(),
            std::slice::from_ref(&run.plan.agent_id)
        );
        assert!(run.plan.request.parent_agent.is_none());
        assert_eq!(sent.get("conversation"), Some(&Value::Null));
        assert!(!agent_start::note_exists(&state, &run).await.unwrap());
        let other = dure_app::AgentNameInputV1::new("Other").unwrap();
        let renamed = state
            .store
            .rename_agent(
                &run.plan.agent_id,
                Some(&other),
                dure_app::AgentNamedByV1::Agent,
                false,
            )
            .await
            .unwrap();
        assert_eq!(renamed, dure_app::AgentRenameV1::Renamed { changed: true });
    }
}

/// What another agent orders, or a script says of its own start, starts with
/// nobody there to answer (#4452). A person's New is attended, also when it
/// reports to another agent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_what_another_agent_or_a_script_orders_starts_unattended() {
    let reports_to = |mut request: Value| {
        request["parentClaim"] = json!({"agentId":"agent-lead"});
        request
    };
    let no_project = json!({"kind":"no_project"});
    for (key, unattended) in [
        ("by-hand", false),
        // "Reports to", in the app and on the phone.
        ("0d9f6a52-7c1b-4a3e-9d58-2f60c4b1e7a3", false),
        ("press-0d9f6a52-7c1b-4a3e-9d58-2f60c4b1e7a3", false),
        ("child", true),
        ("remote", true),
        // An agent's `dure run` outside a project, with its own key or not.
        ("run-0123456789ab", true),
        ("nightly-check", true),
        ("script", true),
    ] {
        let (root, state, launcher, _) = backend().await;
        let request = match key {
            "by-hand" => note(key, no_project.clone()),
            "child" => child_note(key, &root),
            "remote" => client_note(key, no_project.clone()),
            "script" => {
                let mut request = cli_note(key, &root);
                request["unattended"] = json!(true);
                request
            }
            _ => reports_to(note(key, no_project.clone())),
        };
        let sent = start(&state, request).await.unwrap();
        assert_eq!(sent["receipt"]["state"], "succeeded", "{key}: {sent}");
        let launches = launcher.requests();
        assert_eq!(launches.len(), 1, "{key}");
        assert_eq!(launches[0].unattended, unattended, "{key}");
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_client_child_receives_the_original_file_without_a_work_note() {
    let (root, state, launcher, _) = backend().await;
    let file = root.path().join("notes.txt");
    fs::write(&file, b"release context\n").unwrap();
    let repo = super::child_result_delivery_tests::register_child_project(&state).await;
    let mut request = client_note(
        "client-file",
        json!({"kind":"registered_path","path":repo.path()}),
    );
    request["attachments"] = json!([file]);
    let sent = start(&state, request.clone()).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded");
    let run = recorded(&state, "client-file").await;
    assert!(run.plan.request.parent_client.is_some());
    assert!(run.plan.request.parent_agent.is_none());
    let prompt = launcher.requests()[0].initial_prompt.clone().unwrap();
    assert!(prompt.contains(file.to_str().unwrap()));
    assert_eq!(fs::read(file).unwrap(), b"release context\n");
    assert_eq!(sent.get("conversation"), Some(&Value::Null));
    let again = start(&state, request).await.unwrap();
    assert_eq!(again, sent);
    assert_eq!(launcher.requests().len(), 1);
    let status = show_agent_spawn(
        &state,
        serde_json::from_value(json!({
            "schemaVersion":1,"idempotencyKey":"client-file","includeStart":true
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(status.get("conversation"), Some(&Value::Null));
    assert!(
        crate::phone_hub::personal_ops::existing(&state)
            .await
            .unwrap()
            .is_none()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn work_keeps_the_original_note_and_uses_the_existing_file_uploader_once() {
    let (root, state, launcher, _) = backend().await;
    let file = root.path().join("notes.txt");
    fs::write(&file, b"release context\n").unwrap();
    let mut request = note("with-file", json!({"kind":"no_project"}));
    request["note"] = json!("  Write release notes  ");
    request["attachments"] = json!([file]);
    let sent = start(&state, request.clone()).await.unwrap();
    let again = start(&state, request.clone()).await.unwrap();
    assert_eq!(again["conversation"], sent["conversation"]);
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["body"], "  Write release notes  ");
    assert_eq!(kept[0]["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(launcher.requests().len(), 1);
    assert!(
        launcher.requests()[0]
            .initial_prompt
            .as_ref()
            .unwrap()
            .contains(file.to_str().unwrap())
    );
    // The same key with other words is another start: refused, nothing launched.
    request["note"] = json!("Write other notes");
    assert_eq!(
        start(&state, request).await.unwrap_err().code,
        "agent_spawn_idempotency_conflict"
    );
    assert_eq!(launcher.requests().len(), 1);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn restart_after_launch_before_note_delivery_resumes_one_message_without_another_launch() {
    let (root, mut state, launcher, deliverer) = backend().await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    *deliverer.outcomes.lock().unwrap() =
        VecDeque::from([DeliveryOutcome::Fail("fixture_note_not_written", false)]);
    let mut request = note("restart-after-launch", json!({"kind":"no_project"}));
    request["providerId"] = json!("claude");
    let waiting = start(&state, request.clone()).await.unwrap();
    assert_eq!(waiting["receipt"]["state"], "retry_required", "{waiting}");
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(deliverer.requests().len(), 1);
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    drop(opened);
    state.phone_hub.shutdown().await;
    state.descriptor.generation = "restarted-generation".into();

    let (mut reopened, next_launcher, next_deliverer, _) =
        reopen_fixture_service_state_with_prompt_observation(
            &state,
            &root.path().join("domain.sqlite"),
        )
        .await;
    make_fixture_mutation_authority(&mut reopened);
    reopened.credential_aware_workflow_launcher =
        Arc::new(StartedLauncher::ready(next_launcher.clone()));
    reopened.phone_hub.host(Weak::new()).await.unwrap();
    let sent = start(&reopened, request.clone()).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(sent["conversation"], waiting["conversation"]);
    assert!(next_launcher.requests().is_empty());
    assert_eq!(next_deliverer.requests().len(), 1);
    let again = start(&reopened, request).await.unwrap();
    assert_eq!(again["receipt"], sent["receipt"]);
    assert_eq!(next_deliverer.requests().len(), 1);
    assert_eq!(
        messages(&reopened, sent["conversation"]["conversation"].clone())
            .await
            .len(),
        1
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn released_plan_reader_accepts_legacy_and_new_without_new_persisted_fields() {
    let (_root, state, _, _) = backend().await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let legacy = preview_agent_spawn(
        &state,
        &authority,
        &json!({
            "schemaVersion":1,"idempotencyKey":"legacy-shape","projectId":"child-result-project",
            "providerId":"codex","agentName":"legacy-name","worktree":{"kind":"project_root"}
        }),
    )
    .await
    .unwrap();
    let mut request = note(
        "new-shape",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    request["prepareOnly"] = json!(true);
    request.as_object_mut().unwrap().remove("worktree");
    let new = start(&state, request).await.unwrap();
    assert_eq!(
        new["receipt"]["plan"]["request"]["worktree"]["kind"],
        "dedicated"
    );
    for result in [legacy, new] {
        let raw = result["receipt"].clone();
        let read: dure_app::AgentSpawnJournalReceiptV1 =
            serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), raw);
        for field in ["note", "attachments", "place", "prepareOnly"] {
            assert!(
                raw["plan"]["request"].get(field).is_none(),
                "{field} is not added to a persisted plan"
            );
        }
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn new_and_run_cannot_launch_remote_cloud_with_only_the_shipped_writers() {
    use dure_app::AgentSpawnJournalStore;
    let (_root, state, launcher, deliverer) = backend().await;
    let repository = super::child_result_delivery_tests::register_child_project(&state).await;
    assert!(
        state
            .credential_profiles
            .first_setup_open(
                &ProviderIdV1::new("antigravity").unwrap(),
                &AgentExecutionProfileV1::ProviderDefault,
            )
            .await
    );
    let place = json!({"kind":"cloud","environmentId":"project_a"});
    let mut wire = orchestration_backend_request(&state, "remote-cloud", "", Value::Null);
    for (operation, key, body) in [
        (
            agent_start::OPERATION,
            "remote-new",
            json!({
                "schemaVersion":1,"idempotencyKey":"remote-new","note":"Check this",
                "place":{"kind":"project","projectId":"child-result-project"},
                "providerId":"antigravity","worktree":place
            }),
        ),
        (
            "agent_spawn.preview",
            "remote-run",
            json!({
                "schemaVersion":1,"idempotencyKey":"remote-run","agentName":"remote-run",
                "projectId":"child-result-project","providerId":"antigravity","worktree":place,
                "promptDigest":dure_app::AgentSpawnPromptDigestV1::sha256("Check this")
            }),
        ),
    ] {
        wire.operation = operation.into();
        wire.expected.required_capabilities = vec!["agent_spawn.cloud.v1".into()];
        wire.body = body;
        assert_eq!(
            dispatch(&state, &wire).await.unwrap_err().code,
            "cloud_runtime_unsupported"
        );
        assert!(
            state
                .store
                .agent_spawn_receipt_by_idempotency_key(key)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(launcher.requests().is_empty() && deliverer.requests().is_empty());
    assert!(!repository.path().join(".worktrees").exists());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn new_cloud_reaches_work_without_a_local_agent_or_worktree() {
    let (root, mut state, launcher, deliverer) = backend().await;
    let repo = super::child_result_delivery_tests::register_child_project(&state).await;
    let service = install_codex_chat(
        &root,
        &mut state,
        r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo 'codex-cli 0.179.0'; exit; fi
test "$*" = "exec --cloud --json -"
cat >/dev/null
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
echo '{"type":"item.completed","item":{"type":"agent_message","phase":"final_answer","text":"Cloud reply"}}'
echo '{"type":"turn.completed"}'
"#,
    );
    let mut wire = orchestration_backend_request(&state, "start-cloud", "", Value::Null);
    wire.operation = agent_start::OPERATION.into();
    wire.expected.required_capabilities = vec!["agent_spawn.cloud.v1".into()];
    wire.body = json!({"schemaVersion":1,"idempotencyKey":"cloud-new","note":"Hello",
        "providerId":"codex","place":{"kind":"project","projectId":"child-result-project"},
        "worktree":{"kind":"cloud"}});
    let sent = dispatch(&state, &wire).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert!(launcher.requests().is_empty() && deliverer.requests().is_empty());
    assert!(!repo.path().join(".worktrees").exists());
    let id =
        dure_app::AgentIdV1::new(sent["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap();
    let binding = service.binding_for_agent(&id).await.unwrap().unwrap();
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept[0]["body"], "Hello");
    assert!(kept[0].get("notDelivered").is_none(), "{kept:?}");
    wire.operation = crate::agent_conversation_api::READ_OPERATION.into();
    wire.expected.required_capabilities =
        vec![crate::agent_conversation_api::READ_V9_CAPABILITY.into()];
    wire.body = json!({"schemaVersion":1,"interactionSessionId":binding.interaction_session_id,
        "direction":"tail","cursor":null,"limit":64});
    let result = dispatch(&state, &wire).await.unwrap();
    assert_eq!(result["place"], json!({"kind":"cloud"}));
    let _: dure_app::AgentTimelineReadV1 = serde_json::from_value(result["read"].clone()).unwrap();
    assert_eq!(
        binding.provider_conversation_ref.as_deref(),
        Some("889433a9-049b-4b5a-af2f-8a8be49e0a34")
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn codex_cloud_reports_a_lost_client_once_and_resumes_only_on_send_after_restart() {
    lost_codex_cloud_client(NextTurn::Explicit).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn codex_cloud_tells_the_lead_even_when_queued_input_started_the_next_turn() {
    lost_codex_cloud_client(NextTurn::Running).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn codex_cloud_tells_the_lead_even_when_the_queued_turn_already_finished() {
    lost_codex_cloud_client(NextTurn::Finished).await;
}

#[cfg(unix)]
enum NextTurn {
    Explicit,
    Running,
    Finished,
}

#[cfg(unix)]
async fn lost_codex_cloud_client(next: NextTurn) {
    use super::child_result_delivery_tests::*;
    use crate::agent_conversation_outcome::observe_agent;
    use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
    use crate::timeline_bridge_test_support::newest_page;
    use dure_app::{AgentSpawnParentV1, AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1};

    let queue = !matches!(next, NextTurn::Explicit);
    let (root, mut state, _, prompts) = backend().await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repo = register_child_project(&state).await;
    let script = r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo codex-cli 0.179.0; exit; fi
echo "$*" >> "$0.args"
cat >> "$0.input"
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
if [ "$4" = resume ]; then
  while [ -d "${0%/*}" ] && [ ! -f "$0.finish" ]; do sleep 0.05; done
  echo '{"type":"turn.completed"}'
else
  while [ -d "${0%/*}" ] && [ ! -f "$0.release" ]; do sleep 0.05; done
  echo '{"type":"error","message":"Unauthorized private@example.org sk-secret"}'
fi
"#;
    let service = install_codex_chat(&root, &mut state, script);
    let parent = AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    };
    let child = apply_registered_child(
        &state,
        json!({"parent":parent,"worktree":{"kind":"cloud"},"interactionPreference":null}),
        Some("First"),
    )
    .await;
    let agent = &child.plan.agent_id;
    let binding = service.binding_for_agent(agent).await.unwrap().unwrap();
    fs::write(root.path().join("codex.release"), "").unwrap();
    eventually(async || newest_page(&service, &binding).await.active_turn.is_none())
        .await
        .unwrap();
    // While Dure asks for the lost answer nobody hears that the agent is gone.
    for asked in [false, true] {
        let page = newest_page(&service, &binding).await;
        assert_eq!(page.queued_inputs.inputs.len(), usize::from(asked));
        assert_eq!(
            observe_agent(&state, agent).await.unwrap()["activity"],
            "working"
        );
        let settled = child_result_delivery::settlement(&state, agent).await;
        assert_eq!(settled.reading["state"], "working");
        if !asked {
            let asked = crate::agent_conversation::continuation::cut_turn::ask_for_lost_answer(
                &state, &binding, 0,
            )
            .await;
            assert!(asked.is_ok());
        }
    }
    // Once somebody withdraws the question, the loss is news.
    let question = newest_page(&service, &binding).await.queued_inputs.inputs[0]
        .client_message_id
        .clone();
    state
        .agent_conversations
        .dispatch(
            "agent_conversation.cancel_queued_turn",
            &json!({"schemaVersion":1,"interactionSessionId":binding.interaction_session_id,
                "clientMessageId":question}),
        )
        .await
        .unwrap()
        .unwrap();
    if queue {
        let intent = dure_app::AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: dure_app::AgentTurnIdV1::new("waiting").unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new("waiting").unwrap(),
            input: "Queued".into(),
            requested_at_ms: now_ms().unwrap(),
        };
        service
            .enqueue_turn(&intent, None, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .unwrap();
    }
    let page = newest_page(&service, &binding).await;
    assert_eq!(
        observe_agent(&state, agent).await.unwrap(),
        json!({"state":"stopped"})
    );
    let settled = child_result_delivery::settlement(&state, agent).await;
    assert_eq!(settled.reading["state"], "exited");
    assert!(settled.outcome_id.is_some());
    let exit = page
        .rows
        .iter()
        .find(|row| {
            matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionExited,
                    ..
                }
            )
        })
        .unwrap();
    let marker = format!(
        "exited:{}:{}",
        binding.interaction_session_id, exit.item.item_id
    );
    let activity = crate::agent_conversation_activity::observe(
        &state.store,
        &state.agent_conversation_runtimes,
        agent,
    )
    .await
    .unwrap()
    .unwrap();
    if queue {
        let started = state
            .agent_conversations
            .start_queued_turn(&binding)
            .await
            .unwrap()
            .expect("the queue drains without a withdrawal");
        assert_eq!(started.intent.client_message_id.as_str(), "waiting");
        let running = newest_page(&service, &binding).await;
        assert!(running.queued_inputs.inputs.is_empty());
        assert_eq!(
            running.active_turn.unwrap().client_message_id.as_str(),
            "waiting"
        );
        assert_eq!(
            observe_agent(&state, agent).await.unwrap()["activity"],
            "working"
        );
        assert_eq!(
            child_result_delivery::settlement(&state, agent)
                .await
                .reading["state"],
            "working"
        );
        if matches!(next, NextTurn::Finished) {
            fs::write(root.path().join("codex.finish"), "").unwrap();
            eventually(async || newest_page(&service, &binding).await.active_turn.is_none())
                .await
                .unwrap();
        }
    }
    let phone =
        dure_phone_hub::row_state::chat_reading(&serde_json::from_value(json!(activity)).unwrap());
    assert_eq!(dure_phone_hub::attention::due(&phone, None).0, None);
    assert_eq!(activity.activity, if queue { "working" } else { "waiting" });
    assert_eq!(activity.attention, "none");
    assert_eq!(activity.attention_id, None);
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Session(parent.clone()),
        &marker,
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    for pass in [&mut ChildResultDeliveries::new(&state), &mut deliveries] {
        child_result_delivery::tick(&state, pass).await.unwrap();
    }
    assert_eq!(prompts.requests().len(), 1);
    let message = parent_message(&state, &context, &id).await;
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.contains("cloud_sign_in") && body.contains("may still be working"),
        "{body}"
    );
    assert!(body.contains("Check the thread in Codex before asking again."));
    assert!(!body.contains("Withdraw"));
    assert!(!body.contains("stopped") && !body.contains("private") && !body.contains("sk-secret"));

    fs::write(root.path().join("codex.finish"), "").unwrap();
    if queue {
        eventually(async || newest_page(&service, &binding).await.active_turn.is_none())
            .await
            .unwrap();
        assert_eq!(
            child_result_delivery::settlement(&state, agent)
                .await
                .reading["state"],
            "turn_completed"
        );
        assert!(observe_agent(&state, agent).await.unwrap()["turnCompletedSequence"].is_string());
        assert_eq!(
            crate::managed_structured_runtime::cloud::without_push_request(
                &fs::read_to_string(root.path().join("codex.input")).unwrap()
            ),
            "FirstQueued"
        );
    }
    let page = newest_page(&service, &binding).await;
    let tail = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tail.final_cursor, page.final_cursor);
    let before_restart = child_result_delivery::settlement(&state, agent).await;
    if queue {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        let completed = crate::agent_conversation_outcome::ConversationOutcome::from_page(&page)
            .turn_completed
            .unwrap();
        let result_id = child_result_delivery::interaction_id(
            &child.operation_id,
            &ChildParent::Session(parent),
            &format!(
                "turn_completed:{}:{}",
                binding.interaction_session_id, completed.item_id
            ),
        );
        let result = parent_message(&state, &context, &result_id).await;
        assert!(
            !result["common"]["descriptionMarkdown"]
                .as_str()
                .unwrap()
                .contains("lost contact")
        );
    } else {
        assert_eq!(before_restart.outcome_id, settled.outcome_id);
    }
    let mut reopened =
        reopen_goal_runtime_fixture(&state, &root.path().join("domain.sqlite")).await;
    let service = install_codex_chat(&root, &mut reopened, script);
    let selection = reopened
        .store
        .agent_runtime_selection(agent)
        .await
        .unwrap()
        .unwrap();
    reopened
        .structured_runtimes
        .resolve(&binding.provider_id)
        .unwrap()
        .attach_existing(&selection, &binding)
        .await
        .unwrap();
    assert_eq!(newest_page(&service, &binding).await.rows, page.rows);
    assert_eq!(
        child_result_delivery::settlement(&reopened, agent)
            .await
            .outcome_id,
        before_restart.outcome_id
    );
    let mut send = orchestration_backend_request(&reopened, "follow-up", "", Value::Null);
    send.operation = "agent_conversation.deliver_input".into();
    send.expected.required_capabilities = vec!["agent_conversation.deliver_input.v1".into()];
    send.body = json!({"schemaVersion":1,"interactionSessionId":binding.interaction_session_id,
        "turnId":"follow-up","clientMessageId":"again","input":"Again","requestedAtMs":now_ms().unwrap()});
    assert_eq!(
        dispatch(&reopened, &send).await.unwrap()["delivery"],
        "started"
    );
    eventually(async || newest_page(&service, &binding).await.active_turn.is_none())
        .await
        .unwrap();
    let observed = observe_agent(&reopened, agent).await.unwrap();
    assert!(observed["turnCompletedSequence"].is_string(), "{observed}");
    let resume = "exec --cloud --json resume 889433a9-049b-4b5a-af2f-8a8be49e0a34 -\n";
    assert_eq!(
        fs::read_to_string(root.path().join("codex.args")).unwrap(),
        format!(
            "exec --cloud --json -\n{}",
            resume.repeat(if queue { 2 } else { 1 })
        )
    );
    assert_eq!(
        crate::managed_structured_runtime::cloud::without_push_request(
            &fs::read_to_string(root.path().join("codex.input")).unwrap()
        ),
        if queue {
            "FirstQueuedAgain"
        } else {
            "FirstAgain"
        }
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn codex_cloud_recovers_one_lost_turn_on_restart() {
    recover_codex_cloud_turn(true).await;
}

/// The launch is refused without the folder, but its lost turn must not
/// read as working until someone resumes the agent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn codex_cloud_ends_a_lost_turn_even_when_its_folder_is_gone() {
    recover_codex_cloud_turn(false).await;
}

#[cfg(unix)]
async fn recover_codex_cloud_turn(folder: bool) {
    use super::child_result_delivery_tests::*;
    use crate::timeline_bridge_test_support::newest_page;
    use dure_app::{AgentTimelineItemBodyV1::Lifecycle, AgentTimelineLifecycleStateV1::*};

    let (root, mut state, _, _) = backend().await;
    let repo = register_child_project(&state).await;
    let script = r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo codex-cli 0.179.0; exit; fi
echo "$*" >> "$0.args"
cat >/dev/null
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
while [ -d "${0%/*}" ] && [ ! -f "$0.release" ]; do sleep 0.05; done
echo '{"type":"item.completed","item":{"type":"agent_message","text":"Late answer"}}'
echo '{"type":"turn.completed"}'
"#;
    let service = install_codex_chat(&root, &mut state, script);
    let child = apply_registered_child(
        &state,
        json!({"worktree":{"kind":"cloud"},"interactionPreference":null}),
        Some("First"),
    )
    .await;
    let agent = &child.plan.agent_id;
    let binding = service.binding_for_agent(agent).await.unwrap().unwrap();
    let selection = state
        .store
        .agent_runtime_selection(agent)
        .await
        .unwrap()
        .unwrap();
    let attach = async |state: &ServiceState| {
        state
            .structured_runtimes
            .resolve(&binding.provider_id)
            .unwrap()
            .attach_existing(&selection, &binding)
            .await
            .is_ok()
    };
    // A repeated attach in the original backend still has a live client.
    assert!(attach(&state).await);
    let turn = newest_page(&service, &binding).await.active_turn.unwrap();
    let mut next = reopen_goal_runtime_fixture(&state, &root.path().join("domain.sqlite")).await;
    // The old client's journal keeps the old service alive until it has
    // processed all output, including its final attempt to end the turn.
    let old_service = Arc::downgrade(&service);
    drop(service);
    drop(state);
    let service = install_codex_chat(&root, &mut next, script);
    let next = Arc::new(next);
    if folder {
        let recovery = tokio::spawn(crate::agent_runtime_recovery::run(next.clone()));
        eventually(async || next.agent_conversation_runtimes.resolve(&binding).is_ok())
            .await
            .unwrap();
        recovery.abort();
    } else {
        fs::remove_dir_all(repo.path()).unwrap();
    }
    assert_eq!(attach(&next).await, folder);
    let page = newest_page(&service, &binding).await;
    assert!(old_service.upgrade().is_some());
    fs::write(root.path().join("codex.release"), "").unwrap();
    eventually(async || old_service.upgrade().is_none())
        .await
        .unwrap();
    assert_eq!(newest_page(&service, &binding).await, page);
    assert!(page.active_turn.is_none() && page.latest_failure.is_none());
    let states: Vec<_> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            Lifecycle { state, .. } if row.item.turn_id.as_ref() == Some(&turn.turn_id) => {
                Some(state)
            }
            _ => None,
        })
        .collect();
    assert_eq!(states, [&TurnStarted, &SessionExited, &SessionReady]);
    let settled = crate::child_result_delivery::settlement(&next, agent).await;
    // Dure asks for the answer, unless no client can run to ask.
    let state = if folder { "working" } else { "exited" };
    assert_eq!(settled.reading["state"], state);
    assert_eq!(settled.outcome_id.is_none(), folder);
    assert_eq!(
        fs::read_to_string(root.path().join("codex.args")).unwrap(),
        "exec --cloud --json -\n"
    );
}

async fn discard(state: &ServiceState, operation: &Value) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "discard", "", Value::Null);
    wire.operation = agent_spawn_discard::OPERATION.into();
    wire.expected.required_capabilities = vec!["agent_spawn.discard.v1".into()];
    wire.body = json!({"schemaVersion":1, "operationId":operation});
    dispatch(state, &wire).await
}

fn project_note(key: &str) -> Value {
    let mut request = note(
        key,
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    request.as_object_mut().unwrap().remove("worktree");
    request
}

/// The three places New offers in a repository (#4174), as it asks for them.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn new_starts_in_the_checkout_the_worktree_or_from_the_commit_it_names() {
    let (_root, state, launcher, _) = backend_launching(vec![
        LaunchOutcome::Succeed,
        LaunchOutcome::Succeed,
        LaunchOutcome::Succeed,
    ])
    .await;
    let repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let root = dunce::canonicalize(repository.path()).unwrap();
    let git = |folder: &Path, arguments: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["-c", "user.name=QA", "-c", "user.email=qa@example.invalid"])
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let linked = root.join("linked");
    git(
        &root,
        &["worktree", "add", "-b", "release", linked.to_str().unwrap()],
    );
    git(&linked, &["commit", "--allow-empty", "-m", "release"]);
    let release = git(&linked, &["rev-parse", "HEAD"]);
    assert_ne!(release, git(&root, &["rev-parse", "HEAD"]));

    for (key, worktree) in [
        ("own", json!({"kind":"project_root"})),
        (
            "existing",
            json!({"kind":"existing_checkout_path","path":linked}),
        ),
        (
            "based",
            json!({"kind":"dedicated","branch":"agent/notes-0123abcd","base_commit_sha":release}),
        ),
    ] {
        let mut request = note(key, json!({"kind":"folder","path":root}));
        request["worktree"] = worktree;
        let started = start(&state, request).await.unwrap();
        assert_eq!(started["receipt"]["state"], "succeeded", "{key}: {started}");
    }
    let folders: Vec<_> = launcher
        .requests()
        .into_iter()
        .map(|request| std::path::PathBuf::from(request.working_directory))
        .collect();
    assert_eq!(folders[..2], [root.clone(), linked.clone()]);
    assert!(folders[2] != root && folders[2] != linked);
    assert_eq!(git(&folders[2], &["rev-parse", "HEAD"]), release);
    assert_eq!(
        git(&folders[2], &["branch", "--show-current"]),
        "agent/notes-0123abcd"
    );
}

async fn recorded(state: &ServiceState, key: &str) -> dure_app::AgentSpawnJournalReceiptV1 {
    use dure_app::AgentSpawnJournalStore as _;
    state
        .store
        .agent_spawn_receipt_by_idempotency_key(key)
        .await
        .unwrap()
        .unwrap()
}

async fn is_here(state: &ServiceState, run: &dure_app::AgentSpawnJournalReceiptV1) -> bool {
    let agent = dure_team::id::AgentRef::new(run.plan.agent_id.as_str()).unwrap();
    crate::phone_hub::personal_ops::here(state, &agent)
        .await
        .unwrap()
}

pub(super) async fn phone_recent(
    phone: &crate::phone_hub::test_support::Phone,
    limit: usize,
) -> Vec<Value> {
    phone_recent_page(phone, limit).await["items"]
        .as_array()
        .unwrap()
        .clone()
}

async fn phone_recent_page(phone: &crate::phone_hub::test_support::Phone, limit: usize) -> Value {
    use dure_hub_protocol::personal::PersonalOutcome;
    let query = json!({"read":"recent","kinds":["dm"],"limit":limit});
    let PersonalOutcome::Result(read) =
        super::team_personal_phone_tests::personal_request(phone, query).await
    else {
        panic!("expected the person's recent conversations")
    };
    read["answer"]["with"].clone()
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_match_the_desktop_cutoff_and_folder_wait() {
    let (_root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Fail("launch_failed")]).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher));
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    start(&state, note("timing", json!({"kind":"no_project"})))
        .await
        .unwrap();
    let item = async || phone_recent(&phone, 50).await.remove(0);
    assert!(item().await["failedStart"].is_object());
    on_store(&state, "UPDATE agent_spawn_receipts SET receipt_json=json_set(receipt_json,'$.recovery.error_code','agent_spawn_waiting_for_folder_trust')").await;
    assert!(item().await.get("failedStart").is_none());
    on_store(&state, "UPDATE agent_spawn_receipts SET state='applying',receipt_json=json_set(receipt_json,'$.state','applying','$.recovery',json_object('kind','continue','stage','runtime_launch'))").await;
    assert!(item().await.get("failedStart").is_none());
    let mut watch = state.phone_hub.personal_progress.changes();
    on_store(&state, "UPDATE agent_spawn_receipts SET created_at_ms=1,updated_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)-599000,
        receipt_json=json_set(receipt_json,'$.updatedAtMs',CAST(unixepoch('subsec')*1000 AS INTEGER)-599000)").await;
    assert!(item().await.get("failedStart").is_none());
    tokio::time::timeout(std::time::Duration::from_secs(4), watch.changed())
        .await
        .expect("the cutoff wakes the existing watch")
        .unwrap();
    assert_eq!(item().await["failedStart"]["stage"], "interrupted");
    on_store(&state, "UPDATE agent_spawn_receipts SET created_at_ms=1,updated_at_ms=1,receipt_json=json_set(receipt_json,'$.updatedAtMs',1)").await;
    assert_eq!(
        item().await["failedStart"],
        json!({"stage":"interrupted","startFailedAtMs":1})
    );
    on_store(&state, "UPDATE agent_spawn_receipts SET state='inspect_before_retry',receipt_json=json_set(receipt_json,'$.state','inspect_before_retry','$.recovery.kind','inspect_before_retry')").await;
    assert_eq!(item().await["failedStart"]["stage"], "interrupted");
    on_store(&state, "UPDATE agent_spawn_receipts SET receipt_json=json_set(receipt_json,'$.completed',json_array(json_object('stage','structured_launch')))").await;
    assert!(item().await.get("failedStart").is_none());
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_without_a_direct_message_never_appear() {
    use super::child_result_delivery_tests::{apply_registered_child, register_child_project};
    let (root, state, _, _) = fixture(vec![
        LaunchOutcome::Reject("hmux_managed_runtime_failed"),
        LaunchOutcome::Fail("launch_failed"),
        LaunchOutcome::Fail("launch_failed"),
    ])
    .await;
    super::schedule_runtime_tests::prepare_schedule(&root, &state).await;
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(
        occurrences[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Failed
    );
    let _repo = register_child_project(&state).await;
    for fields in [
        json!({"idempotencyKey":"dure-run","agentName":"standalone"}),
        json!({"parentAgent":{"agentId":"agent-lead"}}),
    ] {
        let run = apply_registered_child(&state, fields, None).await;
        assert_eq!(run.state, dure_app::AgentSpawnJournalStateV1::RetryRequired);
    }
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    assert!(
        json!(phone.catalog().await)["agent_spawn"]
            .get("failed_starts")
            .is_none()
    );
    crate::phone_hub::personal_ops::opened_at_home(&state).await;
    assert!(phone_recent(&phone, 50).await.is_empty());
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_with_fifty_conversations_in_five_thousand_runs() {
    let (_root, mut state, launcher, _) = fixture(
        (0..50)
            .map(|_| LaunchOutcome::Fail("launch_failed"))
            .collect(),
    )
    .await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher));
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    for i in 0..50 {
        let failed = start(
            &state,
            note(&format!("load-{i}"), json!({"kind":"no_project"})),
        )
        .await
        .unwrap();
        assert_eq!(failed["receipt"]["state"], "retry_required");
    }
    // Unrelated Runs need only the planned event and current projection for this read.
    on_store(&state, "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 4950)
        INSERT INTO agent_spawn_receipts(operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
        SELECT 'extra-' || n,'extra-' || n,plan_token,'succeeded',last_sequence,
          json_set(receipt_json,'$.plan.agentId','agent-extra-' || n,'$.state','succeeded','$.operationId','extra-' || n,
              '$.recovery',json_object('kind','none')),created_at_ms,updated_at_ms
        FROM numbers CROSS JOIN (SELECT * FROM agent_spawn_receipts LIMIT 1)").await;
    on_store(&state, "INSERT INTO agent_spawn_events(event_id,operation_id,sequence,plan_token,idempotency_key,agent_id,body_json,recorded_at_ms)
        SELECT r.operation_id,r.operation_id,1,r.plan_token,r.idempotency_key,r.planned_agent_id,e.body_json,e.recorded_at_ms
        FROM agent_spawn_receipts r CROSS JOIN (SELECT body_json, recorded_at_ms FROM agent_spawn_events WHERE sequence=1 LIMIT 1) e
        WHERE r.operation_id LIKE 'extra-%'").await;
    let mut timings = Vec::new();
    for _ in 0..11 {
        let began = std::time::Instant::now();
        let page = phone_recent(&phone, 50).await;
        timings.push(began.elapsed());
        assert_eq!(page.len(), 50);
        assert!(page.iter().all(|item| item["failedStart"].is_object()));
    }
    timings.sort();
    println!(
        "5000 runs, 50 failed, 50 conversations, median {:?}, max {:?}",
        timings[5], timings[10]
    );
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_refill_the_page_and_isolate_broken_records() {
    let (_root, mut state, launcher, _) = fixture(
        (0..66)
            .map(|_| LaunchOutcome::Fail("launch_failed"))
            .collect(),
    )
    .await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher));
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let mut newest = Value::Null;
    for i in 0..66 {
        newest = start(
            &state,
            note(&format!("many-{i}"), json!({"kind":"no_project"})),
        )
        .await
        .unwrap();
        assert_eq!(newest["receipt"]["state"], "retry_required");
    }
    discard(&state, &newest["receipt"]["operationId"])
        .await
        .unwrap();
    assert_eq!(phone_recent(&phone, 1).await.len(), 1);
    for key in ["many-63", "many-62"] {
        let run = recorded(&state, key).await;
        discard(&state, &json!(run.operation_id)).await.unwrap();
    }
    assert_eq!(phone_recent(&phone, 3).await.len(), 3);
    // Many discarded starts in a row don't make one request read without end.
    for i in (54..62).chain([64]) {
        let run = recorded(&state, &format!("many-{i}")).await;
        discard(&state, &json!(run.operation_id)).await.unwrap();
    }
    let short = phone_recent_page(&phone, 1).await;
    assert_eq!(short["items"], json!([]));
    assert!(short["next"].is_object(), "{short}");
    assert_eq!(phone_recent(&phone, 4).await.len(), 4);
    on_store(&state, "UPDATE agent_spawn_receipts SET receipt_json = '{}' WHERE operation_id = (SELECT operation_id FROM agent_spawn_receipts WHERE state='retry_required' ORDER BY updated_at_ms DESC LIMIT 1)").await;
    let page = phone_recent(&phone, 50).await;
    assert_eq!(page.len(), 50);
    assert_eq!(
        page.iter()
            .filter(|item| item["failedStart"].is_object())
            .count(),
        49
    );
    assert_eq!(
        page.iter()
            .filter(|item| item.get("failedStart") == Some(&Value::Null))
            .count(),
        1
    );
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_wake_the_personal_watch_on_failure_and_discard() {
    let (_root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Fail("launch_failed")]).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher));
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let mut watch = state.phone_hub.personal_progress.changes();
    let failed = start(&state, note("notify", json!({"kind":"no_project"})))
        .await
        .unwrap();
    assert!(watch.has_changed().unwrap());
    watch.borrow_and_update();
    assert!(phone_recent(&phone, 50).await[0]["failedStart"].is_object());
    discard(&state, &failed["receipt"]["operationId"])
        .await
        .unwrap();
    assert!(watch.has_changed().unwrap());
    assert!(phone_recent(&phone, 50).await.is_empty());
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_follow_the_run_with_and_without_a_screen() {
    use dure_hub_protocol::agent_remove::HubAgentRemoveResult;
    use dure_hub_protocol::hello::HubRequest;

    let (_root, mut state, launcher, _) = fixture(vec![
        LaunchOutcome::Fail("agent_runtime_workspace_unavailable"),
        LaunchOutcome::Fail("launch_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher));
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let listed = async || phone_recent(&phone, 50).await;
    let remove = async |run: &dure_app::AgentSpawnJournalReceiptV1| {
        phone
            .ask::<HubAgentRemoveResult>(HubRequest::RemoveAgentV1 {
                agent_id: run.plan.agent_id.to_string(),
                action_id: format!("start:{}:press", run.updated_at_ms),
            })
            .await
    };
    let failed = start(&state, project_note("failed")).await.unwrap();
    assert_eq!(failed["receipt"]["state"], "retry_required");
    let run = recorded(&state, "failed").await;
    let item = &listed().await[0];
    let party = &item["with"][0];
    assert_eq!(party["agentId"], json!(run.plan.agent_id));
    assert_eq!(party["name"], "Write release notes");
    assert_eq!(party["provider"], "codex");
    assert_eq!(party["project"], "Child result fixture");
    let expected = json!({"startFailedAtMs":run.updated_at_ms,
        "stage":"runtime_launch","reason":"agent_runtime_workspace_unavailable"});
    assert_eq!(listed().await[0]["failedStart"], expected);
    #[cfg(unix)]
    {
        use crate::phone_hub::test_support::attach_as;
        let screen = attach_as(
            &state.phone_hub,
            "stable",
            Arc::new(super::notice_tests::QuietScreen),
        )
        .await
        .unwrap();
        assert_eq!(listed().await[0]["failedStart"], expected);
        drop(screen);
    }
    for _ in 0..2 {
        assert!(remove(&run).await.removed);
    }
    assert_eq!(
        recorded(&state, "failed").await.terminal_code.as_deref(),
        Some(agent_spawn_discard::DISCARDED)
    );
    assert!(listed().await.is_empty());
    let failed = start(&state, project_note("retry")).await.unwrap();
    let run = recorded(&state, "retry").await;
    assert_eq!(
        listed().await[0]["with"][0]["agentId"],
        json!(run.plan.agent_id)
    );
    let (again, _) = again_from_work(&state, &failed).await;
    assert_eq!(again["receipt"]["state"], "succeeded");
    let stale = remove(&run).await;
    assert!(
        !stale.removed,
        "a stale confirmation must not stop a running agent"
    );
    assert_eq!(
        stale.code,
        Some(dure_hub_protocol::agent_remove::AgentRemoveRefusal::SourceRetained)
    );
    assert!(listed().await[0].get("failedStart").is_none());
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn phone_failed_starts_include_chat_before_its_runtime_is_recorded() {
    let (root, mut state, _, _) = fixture(vec![]).await;
    state.agent_providers =
        Arc::new(crate::provider_extension::test_codex_structured_agent_provider_registry());
    install_codex_chat(&root, &mut state, "#!/bin/sh\nexit 1\n");
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let mut request = note("chat", json!({"kind":"no_project"}));
    request
        .as_object_mut()
        .unwrap()
        .remove("interactionPreference");
    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "retry_required");
    let listed = json!(phone.catalog().await);
    let row = &phone_recent(&phone, 50).await[0];
    assert_eq!(row["failedStart"]["stage"], "structured_launch");
    assert_eq!(
        row["with"][0]["agentId"],
        sent["receipt"]["plan"]["agentId"]
    );
    assert!(listed["chat_sessions"].is_null());
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_failed_starts_removed_on_desktop_leave_no_conversation_row() {
    let (_root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Fail("launch_failed")]).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher));
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let failed = start(&state, note("removed", json!({"kind":"no_project"})))
        .await
        .unwrap();
    assert_eq!(phone_recent(&phone, 50).await.len(), 1);
    assert!(phone_recent(&phone, 50).await[0]["failedStart"].is_object());
    discard(&state, &failed["receipt"]["operationId"])
        .await
        .unwrap();
    assert!(phone_recent(&phone, 50).await.is_empty());
    assert!(json!(phone.catalog().await)["agent_spawn"]["failed_starts"].is_null());
    state.phone_hub.shutdown().await;
}

/// A failed start could not be removed: nothing but its own retry took it (#3532).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_start_that_never_ran_is_discarded_once_and_keeps_its_note_and_worktree() {
    let (_root, state, launcher, _) =
        backend_launching(vec![LaunchOutcome::Fail("launch_failed")]).await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let sent = start(&state, project_note("failed")).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "retry_required", "{sent}");
    let run = recorded(&state, "failed").await;
    let before = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert!(before[0].get("notDelivered").is_none(), "{before:?}");
    assert!(is_here(&state, &run).await);
    let worktree = run
        .checkout_registration
        .as_ref()
        .unwrap()
        .instance
        .canonical_path
        .clone();

    let operation = json!(run.operation_id);
    let ended = discard(&state, &operation).await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert_eq!(ended["receipt"]["terminalCode"], "agent_spawn_discarded");
    assert_eq!(discard(&state, &operation).await.unwrap(), ended);
    assert!(!is_here(&state, &run).await);
    assert!(Path::new(&worktree).join(".git").exists());

    let taken = state.store.occupied_agent_names().await.unwrap();
    assert!(!taken.contains(&run.plan.request.agent_name), "{taken:?}");

    // The same request reads the ended Run and starts nothing.
    let again = start(&state, project_note("failed")).await.unwrap();
    assert_eq!(again["receipt"], ended["receipt"]);
    assert_eq!(launcher.requests().len(), 1);
    let conversation = sent["conversation"]["conversation"].clone();
    assert_eq!(again["conversation"]["conversation"], conversation);
    let kept = messages(&state, conversation).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["body"], "Write release notes");
    assert_eq!(kept, before);
}

/// Work's list tries a failed start again with only what the backend keeps:
/// the Run's record and the first message as its conversation holds it
/// (#3532).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_failed_start_goes_on_with_the_message_its_conversation_kept() {
    let (_root, state, launcher, _) = backend_launching(vec![
        LaunchOutcome::Fail("launch_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let mut request = note("again-from-work", json!({"kind":"no_project"}));
    request["note"] = json!("  Write release notes\n\n\tfor 한국어 readers  \n");
    let failed = start(&state, request).await.unwrap();
    assert_eq!(failed["receipt"]["state"], "retry_required", "{failed}");
    let (again, conversation) = again_from_work(&state, &failed).await;
    assert_eq!(again["receipt"]["state"], "succeeded", "{again}");
    assert_eq!(launcher.requests().len(), 2);
    assert_eq!(messages(&state, conversation).await.len(), 1);
}

/// Tries a failed start again as its row in Work does. The answer, and the
/// conversation it went on in.
async fn again_from_work(state: &ServiceState, failed: &Value) -> (Value, Value) {
    let status = show_agent_spawn(
        state,
        serde_json::from_value(json!({
            "schemaVersion":1,"operationId":failed["receipt"]["operationId"],"includeStart":true
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let kept = &status["conversation"];
    let read = crate::phone_hub::personal_ops::dispatch(
        state,
        "team.personal_query",
        &json!({"schemaVersion":1, "query":{
            "read":"timeline", "conversation":kept["conversation"],
            "range":{"after":kept["seq"].as_u64().unwrap() - 1}, "limit":1
        }}),
    )
    .await
    .unwrap();
    let message = &read["answer"]["with"]["messages"][0];
    assert_eq!(message["seq"], kept["seq"], "{read}");
    let mut wire = orchestration_backend_request(state, "again", "", Value::Null);
    wire.operation = "agent_spawn.apply".into();
    wire.expected.required_capabilities = vec!["agent_spawn.apply".into()];
    wire.body = json!({
        "schemaVersion":1,
        "operationId":status["receipt"]["operationId"],
        "planToken":status["receipt"]["plan"]["planToken"],
        "expectedLastSequence":status["receipt"]["lastSequence"],
        "prompt":message["body"],
    });
    let again = dispatch(state, &wire).await.unwrap();
    (again, kept["conversation"].clone())
}

/// Runs `statement` on the backend's store, beside it.
async fn on_store(state: &ServiceState, statement: &'static str) {
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::query(statement).execute(&pool).await.unwrap();
    pool.close().await;
}

/// The Agents a start keeps a name for.
async fn kept_names(state: &ServiceState) -> Vec<String> {
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    let kept = sqlx::query_scalar("SELECT agent_id FROM agent_start_names ORDER BY agent_id")
        .fetch_all(&pool)
        .await
        .unwrap();
    pool.close().await;
    kept
}

const NO_REGISTRATION: &str = "CREATE TRIGGER no_registration BEFORE INSERT ON agents \
    BEGIN SELECT RAISE(ABORT, 'fixture registration failure'); END";

/// Only the start's own request says the name, and a retry from Work goes on
/// without it (#3745).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_start_that_failed_before_its_agent_was_registered_keeps_its_name() {
    for (typed, called, by_person) in [
        (Some("전화 메시지"), "전화 메시지", true),
        (Some("phone-messages"), "phone-messages", true),
        (None, "Write release notes", false),
    ] {
        let (_root, state, _, _) = backend().await;
        let mut request = note("unregistered", json!({"kind":"no_project"}));
        if let Some(typed) = typed {
            request["name"] = json!(typed);
        }
        on_store(&state, NO_REGISTRATION).await;
        let failed = start(&state, request).await.unwrap();
        assert_eq!(failed["receipt"]["state"], "retry_required", "{failed}");
        let run = recorded(&state, "unregistered").await;
        let agent = &run.plan.agent_id;
        assert!(state.store.agent(agent).await.unwrap().is_none());
        assert_eq!(kept_names(&state).await, [agent.as_str()]);

        on_store(&state, "DROP TRIGGER no_registration").await;
        let (again, _) = again_from_work(&state, &failed).await;
        assert_eq!(again["receipt"]["state"], "succeeded", "{again}");
        let asked = std::slice::from_ref(agent);
        let named = state.store.given_agent_names(asked).await.unwrap();
        assert_eq!(named[0].1.as_deref(), Some(called));
        assert!(kept_names(&state).await.is_empty());

        let other = dure_app::AgentNameInputV1::new("Other").unwrap();
        let by_agent = dure_app::AgentNamedByV1::Agent;
        let renamed = state
            .store
            .rename_agent(agent, Some(&other), by_agent, false);
        let kept = renamed.await.unwrap() == dure_app::AgentRenameV1::NamedByPerson;
        assert_eq!(kept, by_person, "{called}");
    }
}

/// The Agent a new one reports to counts as the one who named it. A person who
/// did says so before the launch, and it stays theirs whatever comes of it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_person_names_a_planned_agent_that_reports_to_another() {
    use dure_app::AgentNamedByV1::{Agent, Person};
    use dure_app::AgentRenameV1::{Named, NamedByPerson, Renamed};
    let (_root, state, _, _) = backend().await;
    let mut request = note("reports", json!({"kind":"no_project"}));
    request["name"] = json!("Phone messages");
    request["parentClaim"] = json!({"agentId":"agent-lead"});
    let mut plan = request.clone();
    plan["prepareOnly"] = json!(true);
    start(&state, plan).await.unwrap();
    let run = recorded(&state, "reports").await;
    let agent = &run.plan.agent_id;
    let name = async |words: &str, by, initial| {
        let words = dure_app::AgentNameInputV1::new(words).unwrap();
        let store = &state.store;
        store.rename_agent(agent, Some(&words), by, initial).await
    };
    for (words, by, initial, answer) in [
        ("Phone messages", Person, true, Renamed { changed: true }),
        ("Other", Person, true, Named),
        ("Other", Agent, false, NamedByPerson),
        ("Phone messages", Person, false, Renamed { changed: false }),
    ] {
        assert_eq!(name(words, by, initial).await.unwrap(), answer, "{words}");
    }

    on_store(&state, NO_REGISTRATION).await;
    let failed = start(&state, request).await.unwrap();
    assert_eq!(failed["receipt"]["state"], "retry_required", "{failed}");
    on_store(&state, "DROP TRIGGER no_registration").await;
    let (again, _) = again_from_work(&state, &failed).await;
    assert_eq!(again["receipt"]["state"], "succeeded", "{again}");
    let asked = std::slice::from_ref(agent);
    let named = state.store.given_agent_names(asked).await.unwrap();
    assert_eq!(named[0].1.as_deref(), Some("Phone messages"));
    assert_eq!(name("Other", Agent, false).await.unwrap(), NamedByPerson);

    // Nothing will register the Agent of a start that ended.
    let mut ended = note("ended", json!({"kind":"no_project"}));
    ended["prepareOnly"] = json!(true);
    start(&state, ended).await.unwrap();
    let run = recorded(&state, "ended").await;
    discard(&state, &json!(run.operation_id)).await.unwrap();
    let words = dure_app::AgentNameInputV1::new("Late").unwrap();
    let late = state
        .store
        .rename_agent(&run.plan.agent_id, Some(&words), Person, false)
        .await;
    assert!(
        matches!(late, Err(dure_app::DomainStoreErrorV1::NotFound { .. })),
        "{late:?}"
    );
    assert!(kept_names(&state).await.is_empty());
}

/// A start that ends without registering its Agent leaves no name behind.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_abandoned_start_leaves_no_name() {
    let (_root, state, _, _) = backend().await;
    on_store(&state, NO_REGISTRATION).await;
    for key in ["discarded", "waiting"] {
        let mut request = note(key, json!({"kind":"no_project"}));
        request["name"] = json!("Phone messages");
        let failed = start(&state, request).await.unwrap();
        assert_eq!(failed["receipt"]["state"], "retry_required", "{failed}");
    }
    assert_eq!(kept_names(&state).await.len(), 2);
    let discarded = recorded(&state, "discarded").await;
    let waiting = recorded(&state, "waiting").await.plan.agent_id;
    discard(&state, &json!(discarded.operation_id))
        .await
        .unwrap();
    assert_eq!(kept_names(&state).await, [waiting.as_str()]);

    // A name whose Run is gone goes as the backend starts; one whose Run can
    // still be tried again stays.
    on_store(
        &state,
        "INSERT INTO agent_start_names (agent_id, name, named_by) \
        VALUES ('agent-gone', 'Gone', 'person')",
    )
    .await;
    crate::store_upkeep::StoreUpkeep::default()
        .pass(&state)
        .await;
    assert_eq!(kept_names(&state).await, [waiting.as_str()]);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_failed_child_can_be_discarded_without_a_work_note() {
    let (_root, state, launcher, _) =
        backend_launching(vec![LaunchOutcome::Fail("launch_failed")]).await;
    let _repo = super::child_result_delivery_tests::register_child_project(&state).await;
    let mut request = note(
        "discard-child",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    request["parentClaim"] = json!({"agentId":"agent-lead"});
    let failed = start(&state, request.clone()).await.unwrap();
    assert_eq!(failed["receipt"]["state"], "retry_required");
    let operation = &failed["receipt"]["operationId"];
    let child = recorded(&state, "discard-child").await.plan.agent_id;
    assert_eq!(state.store.current_run_children().await.unwrap(), [child]);
    let ended = discard(&state, operation).await.unwrap();
    assert!(state.store.current_run_children().await.unwrap().is_empty());
    assert_eq!(ended["receipt"]["state"], "failed");
    assert_eq!(discard(&state, operation).await.unwrap(), ended);
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["receipt"], ended["receipt"]);
    assert_eq!(again.get("conversation"), Some(&Value::Null));
    assert_eq!(launcher.requests().len(), 1);
    assert!(
        crate::phone_hub::personal_ops::existing(&state)
            .await
            .unwrap()
            .is_none()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_run_left_at_its_plan_is_discarded() {
    let (_root, state, launcher, _) = backend().await;
    let mut request = note("planned", json!({"kind":"no_project"}));
    request["prepareOnly"] = json!(true);
    start(&state, request).await.unwrap();
    let run = recorded(&state, "planned").await;
    assert_eq!(run.state, dure_app::AgentSpawnJournalStateV1::Applying);
    let ended = discard(&state, &json!(run.operation_id)).await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert!(launcher.requests().is_empty());
}

/// A backend that ends inside a stage leaves a Run no retry goes on with by
/// itself. An interrupted discard leaves the same.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_run_cut_off_inside_a_stage_is_discarded() {
    let (_root, state, launcher, _) = backend().await;
    let mut request = note("cut-off", json!({"kind":"no_project"}));
    request["prepareOnly"] = json!(true);
    start(&state, request).await.unwrap();
    let run = recorded(&state, "cut-off").await;
    let dure_app::AgentSpawnRecoveryDirectiveV1::Continue {
        stage,
        next_attempt,
    } = run.recovery
    else {
        panic!("a planned Run goes on with its first stage")
    };
    let cut = agent_spawn_apply::prepare_stage(&state.store, &run, stage, next_attempt)
        .await
        .unwrap();
    assert_eq!(
        cut.state,
        dure_app::AgentSpawnJournalStateV1::InspectBeforeRetry
    );
    let ended = discard(&state, &json!(run.operation_id)).await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert!(launcher.requests().is_empty());
}

/// A discard can come between a start's plan and its note.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_start_whose_run_was_discarded_after_its_plan_keeps_no_note() {
    let (_root, state, launcher, _) = backend().await;
    let request = note("overtaken", json!({"kind":"no_project"}));
    let mut plan = request.clone();
    plan["prepareOnly"] = json!(true);
    start(&state, plan).await.unwrap();
    let run = recorded(&state, "overtaken").await;
    let guard = state.agent_operations.acquire(&run.plan.agent_id).await;
    let (sent, ()) = tokio::join!(start(&state, request), async {
        // Long enough for the start to reach the lock. Ending the Run sooner
        // is the same answer by an easier way.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        agent_spawn_discard::end(&state.store, run.clone(), agent_spawn_discard::DISCARDED)
            .await
            .unwrap();
        drop(guard);
    });
    let sent = sent.unwrap();
    assert_eq!(sent["receipt"]["state"], "failed", "{sent}");
    assert_eq!(sent["conversation"], Value::Null);
    assert!(launcher.requests().is_empty());
}

/// Only the provider's Chat runtime can say that a failed Chat left nothing
/// running.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn a_failed_chat_is_discarded_once_its_runtime_says_nothing_runs() {
    use dure_app::AgentTimelineStore as _;

    let (root, mut state, launcher, _) = backend().await;
    state.agent_providers =
        Arc::new(crate::provider_extension::test_codex_structured_agent_provider_registry());
    install_codex_chat(&root, &mut state, "#!/bin/sh\nexit 1\n");
    let mut request = note("chat", json!({"kind":"no_project"}));
    request
        .as_object_mut()
        .unwrap()
        .remove("interactionPreference");
    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "retry_required", "{sent}");
    let run = recorded(&state, "chat").await;
    let bound = state
        .store
        .agent_interaction_for_agent(&run.plan.agent_id)
        .await
        .unwrap();
    assert!(bound.is_some(), "{sent}");

    let runtimes = std::mem::take(&mut state.structured_runtimes);
    let refused = discard(&state, &json!(run.operation_id)).await.unwrap_err();
    assert_eq!(refused.code, "agent_spawn_discard_runtime_unreadable");
    assert_eq!(recorded(&state, "chat").await, run);

    state.structured_runtimes = runtimes;
    let ended = discard(&state, &json!(run.operation_id)).await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert!(launcher.requests().is_empty());
}

/// Whichever of a start and a discard comes first, the other is refused.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_discard_and_a_late_start_never_both_happen() {
    let (_root, state, launcher, _) = backend_launching(vec![
        LaunchOutcome::Fail("launch_failed"),
        LaunchOutcome::Succeed,
        LaunchOutcome::Fail("launch_failed"),
    ])
    .await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;

    // The start goes on after the discard read its Run.
    start(&state, project_note("start-first")).await.unwrap();
    let read = recorded(&state, "start-first").await;
    let sent = start(&state, project_note("start-first")).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    let late = agent_spawn_discard::end(&state.store, read.clone(), agent_spawn_discard::DISCARDED)
        .await
        .unwrap_err();
    assert_eq!(late.code, "agent_spawn_revision_conflict");
    let refused = discard(&state, &json!(read.operation_id))
        .await
        .unwrap_err();
    assert_eq!(refused.code, agent_spawn_discard::HAS_RUNTIME);
    assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
    let after = recorded(&state, "start-first").await;
    assert_eq!(after.state, dure_app::AgentSpawnJournalStateV1::Succeeded);
    assert!(is_here(&state, &after).await);

    // The discard ends the Run a start had read.
    start(&state, project_note("discard-first")).await.unwrap();
    let read = recorded(&state, "discard-first").await;
    discard(&state, &json!(read.operation_id)).await.unwrap();
    let late = apply_agent_spawn(
        &state,
        &BackendRequestAuthority {
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
        },
        agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: 1,
            operation_id: read.operation_id,
            plan_token: read.plan.plan_token,
            expected_last_sequence: read.last_sequence,
            prompt: Some("Write release notes".into()),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(late.code, "agent_spawn_revision_conflict");
    assert_eq!(launcher.requests().len(), 3);
}

/// A launch can fail after its provider started. Ending that Run would leave
/// the provider running with nothing that names it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_run_whose_provider_started_unrecorded_is_not_discarded() {
    use hmux_client::recovery_journal::managed_create_ledger::{self, ManagedCreateLedgerState};

    let (_root, state, _, _) = backend_launching(vec![LaunchOutcome::Fail("binding_failed")]).await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    start(&state, project_note("unrecorded")).await.unwrap();
    let run = recorded(&state, "unrecorded").await;
    let dure_app::AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &run.plan.launch else {
        panic!("the note asks for a terminal")
    };
    let workspace_id = run.plan.workspace_id.as_str();
    let key = agent_spawn_apply::launch_key(&run.operation_id);
    let discovery = &state.hmux_identity.discovery_root;
    let ManagedCreateLedgerState::Prepared(mut launch) =
        managed_create_ledger::reserve(discovery, workspace_id, session_id, &key, &"a".repeat(64))
            .unwrap()
    else {
        panic!("the launch must begin prepared")
    };
    launch.checkpoint_pre_spawn_absence().unwrap();
    launch
        .mark_spawn_reserved(hmux_client::ProcessDescriptor {
            process_id: 999_981,
            start_marker: "999981-1".into(),
        })
        .unwrap();
    launch.release_with_barrier_proof().unwrap();
    let created = hmux_client::ManagedCreateReceipt::new(
        key.as_str(),
        session_id.as_str(),
        workspace_id,
        "codex",
        hmux_client::PermissionMode::Default,
        discovery,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new("runner", "instance", 5, "host", "terminal")
            .unwrap(),
    )
    .unwrap();
    launch
        .complete(serde_json::to_string(&created).unwrap())
        .unwrap();

    let refused = discard(&state, &json!(run.operation_id)).await.unwrap_err();
    assert_eq!(
        refused.code,
        agent_spawn_discard::HAS_RUNTIME,
        "{refused:?}"
    );
    assert_eq!(recorded(&state, "unrecorded").await, run);

    // A retry that ended before its launch leaves the same provider running.
    let dure_app::AgentSpawnRecoveryDirectiveV1::RetryRequired {
        stage,
        failed_attempt,
        ..
    } = run.recovery
    else {
        panic!("the launch failed")
    };
    let retried = agent_spawn_apply::append(
        &state.store,
        &run,
        dure_app::AgentSpawnJournalEventBodyV1::RetryAuthorized {
            stage,
            failed_attempt,
        },
    )
    .await
    .unwrap();
    assert_eq!(retried.state, dure_app::AgentSpawnJournalStateV1::Applying);
    let refused = discard(&state, &json!(run.operation_id)).await.unwrap_err();
    assert_eq!(refused.code, agent_spawn_discard::HAS_RUNTIME);
    assert_eq!(recorded(&state, "unrecorded").await, retried);
}

/// A launch that Hmux really began leaves its record unfinished, and a retry
/// leaves another for its successor. Both are settled by a discard (#3532).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-failed-start"]
async fn a_start_whose_host_failed_twice_is_discarded_with_real_hmux() {
    let (root, mut state, _, _) = backend().await;
    let provider = dunce::canonicalize(root.path()).unwrap().join("codex");
    // It passes every check before the launch, and nothing can run it.
    let broken = "#!/nonexistent/interpreter\n";
    crate::fixture_executable::write_fixture_executable(&provider, broken);
    state.agent_providers = Arc::new(crate::provider_extension::test_agent_provider_registry(
        provider.to_str().unwrap(),
    ));
    let hmux = real_hmux::RealHmux::install(root, &mut state);
    let recorded_launches = || fs::read_dir(&hmux.discovery).unwrap().count();

    let terminal = note("terminal", json!({"kind":"no_project"}));
    for _ in 0..2 {
        let sent = start(&state, terminal.clone()).await.unwrap();
        assert_eq!(sent["receipt"]["state"], "retry_required", "{sent}");
        assert_eq!(
            sent["receipt"]["recovery"]["stage"], "runtime_launch",
            "{sent}"
        );
    }
    assert!(recorded_launches() > 0, "the launch must reach Hmux");
    let run = recorded(&state, "terminal").await;
    let ended = discard(&state, &json!(run.operation_id)).await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert!(!is_here(&state, &run).await);

    state.agent_providers =
        Arc::new(crate::provider_extension::test_codex_structured_agent_provider_registry());
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let chats = dunce::canonicalize(&hmux.root).unwrap().join("chats");
    fs::create_dir(&chats).unwrap();
    serve_codex_chat(&chats, Some(&runtime), &hmux.discovery, &mut state, broken);
    let mut chat = note("chat", json!({"kind":"no_project"}));
    chat.as_object_mut()
        .unwrap()
        .remove("interactionPreference");
    for _ in 0..2 {
        let sent = start(&state, chat.clone()).await.unwrap();
        assert_eq!(sent["receipt"]["state"], "retry_required", "{sent}");
        assert_eq!(
            sent["receipt"]["recovery"]["stage"], "structured_launch",
            "{sent}"
        );
    }
    let run = recorded(&state, "chat").await;
    let ended = discard(&state, &json!(run.operation_id)).await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert!(!is_here(&state, &run).await);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn shutdown_refuses_new_before_launch() {
    let (_root, state, launcher, _) = backend().await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let mut request = note(
        "shutdown",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    request["providerId"] = json!("codebuff");
    let failure = start(&state, request).await.unwrap_err();
    assert_eq!(failure.code, "agent_spawn_provider_unavailable");
    assert_eq!(
        failure.message,
        "Codebuff shut down on December 1, 2026. Choose another agent."
    );
    assert_eq!(
        failure.details.unwrap()["reasonCode"],
        "provider_service_ended"
    );
    assert!(launcher.requests().is_empty());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn shutdown_replays_a_successful_start_and_still_checks_the_request() {
    let (_root, state, launcher, _) = backend().await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let mut request = note(
        "replay-after-shutdown",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    let original = start(&state, request.clone()).await.unwrap();
    assert_eq!(original["receipt"]["state"], "succeeded");
    crate::agent_spawn_preview::CLOSED_PROVIDER
        .scope("codex", async {
            let again = start(&state, request.clone()).await.unwrap();
            assert_eq!(again["receipt"], original["receipt"]);
            assert_eq!(again["conversation"], original["conversation"]);
            request["note"] = json!("different prompt");
            assert_eq!(
                start(&state, request).await.unwrap_err().code,
                "agent_spawn_idempotency_conflict"
            );
        })
        .await;
    assert_eq!(launcher.requests().len(), 1);
}
