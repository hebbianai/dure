#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::*;
use crate::folder_questions::{DECLINED, FolderHold, LIST, SETTLE, WAITING};
#[cfg(unix)]
use crate::owner_write_access::account_fixture::Accounts;
use crate::provider_credential_profile::{
    NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
    ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
};

/// A provider record that trusts every folder or none.
struct Trust {
    given: Arc<AtomicBool>,
    /// Whether the provider has a record that takes an answer.
    kept: Arc<AtomicBool>,
    delegate: NativeProviderCredentialProfileLaunchPreparer,
}

impl ProviderCredentialProfileLaunchPreparer for Trust {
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

    fn takes_folder_trust(&self, _provider_id: &ProviderIdV1, _directory: Option<&Path>) -> bool {
        self.kept.load(Ordering::SeqCst)
    }

    fn workspace_trusted(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _workspace: &Path,
    ) -> Result<bool, &'static str> {
        Ok(self.given.load(Ordering::SeqCst))
    }
}

struct Untrusting {
    _root: TempDir,
    state: ServiceState,
    launcher: FakeLauncher,
    given: Arc<AtomicBool>,
    kept: Arc<AtomicBool>,
    folder: String,
}

/// A backend whose Claude trusts nothing yet, and the folder to start in.
async fn untrusting() -> Untrusting {
    let (root, state, launcher, _) = backend().await;
    without_trust(root, state, launcher)
}

async fn unhosted() -> Untrusting {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher::ready(launcher.clone()));
    without_trust(root, state, launcher)
}

fn without_trust(root: TempDir, mut state: ServiceState, launcher: FakeLauncher) -> Untrusting {
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    let given = Arc::new(AtomicBool::new(false));
    let kept = Arc::new(AtomicBool::new(true));
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(Trust {
            given: Arc::clone(&given),
            kept: Arc::clone(&kept),
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
        }),
    ));
    let folder = root.path().join("elsewhere/a folder");
    fs::create_dir_all(&folder).unwrap();
    let folder = dunce::canonicalize(&folder)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    Untrusting {
        _root: root,
        state,
        launcher,
        given,
        kept,
        folder,
    }
}

fn claude(key: &str, folder: &str) -> Value {
    let mut request = note(key, json!({"kind":"folder","path":folder}));
    request["providerId"] = json!("claude");
    request
}

async fn call(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "folder-question", "", Value::Null);
    wire.operation = operation.into();
    wire.body = body;
    dispatch(state, &wire).await
}

async fn questions(state: &ServiceState) -> Vec<Value> {
    let listed = call(state, LIST, json!({"schemaVersion":1})).await.unwrap();
    listed["questions"].as_array().unwrap().clone()
}

async fn settle(
    state: &ServiceState,
    question: &Value,
    outcome: &str,
) -> Result<Value, BackendDispatchError> {
    let body = json!({"schemaVersion":1, "operationId":question["operationId"], "outcome":outcome});
    call(state, SETTLE, body).await
}

#[tokio::test]
async fn a_start_waits_only_while_an_app_can_ask() {
    let on = untrusting().await;
    // Reading the questions, as an Agent can, is no app that asks them; nor is
    // one that has quit.
    assert!(questions(&on.state).await.is_empty());
    drop(on.state.folder_questions.changes().feed());
    start(&on.state, claude("nobody-to-ask", &on.folder))
        .await
        .unwrap();
    assert_eq!(on.launcher.requests().len(), 1);
    assert!(questions(&on.state).await.is_empty());
}

/// Trust could never be written there, so the provider asks as before.
#[tokio::test]
async fn a_start_does_not_wait_for_an_answer_its_provider_cannot_keep() {
    let on = untrusting().await;
    let _app = on.state.folder_questions.changes().feed();
    on.kept.store(false, Ordering::SeqCst);
    start(&on.state, claude("first-use", &on.folder))
        .await
        .unwrap();
    assert_eq!(on.launcher.requests().len(), 1);
    assert!(questions(&on.state).await.is_empty());
}

/// `run`, cut off inside the launch that followed an answer.
async fn cut_off(state: &ServiceState, key: &str) -> dure_app::AgentSpawnJournalReceiptV1 {
    let run = recorded(state, key).await;
    let dure_app::AgentSpawnRecoveryDirectiveV1::RetryRequired {
        stage,
        failed_attempt,
        ..
    } = run.recovery
    else {
        panic!("{key} waits")
    };
    let again = dure_app::AgentSpawnJournalEventBodyV1::RetryAuthorized {
        stage,
        failed_attempt,
    };
    let run = agent_spawn_apply::append(&state.store, &run, again)
        .await
        .unwrap();
    agent_spawn_apply::prepare_stage(&state.store, &run, stage, failed_attempt + 1)
        .await
        .unwrap()
}

/// Its provider may stand at its own dialog already: another start would be
/// held for a question that nothing here could end.
#[tokio::test]
async fn a_start_whose_provider_may_run_already_is_not_held() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    start(state, claude("found", &on.folder)).await.unwrap();
    let run = cut_off(state, "found").await;
    let held = state.folder_questions.hold(state, &run).await;
    assert_eq!(held, Ok(FolderHold::Anywhere));
    state
        .store
        .release_agent_start(&run.operation_id)
        .await
        .unwrap();
    let dure_app::AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &run.plan.launch else {
        panic!("the start asks for a terminal")
    };
    let _launch = hmux_client::recovery_journal::managed_create_ledger::reserve(
        &state.hmux_identity.discovery_root,
        run.plan.workspace_id.as_str(),
        session_id,
        &agent_spawn_apply::launch_key(&run.operation_id),
        &"a".repeat(64),
    )
    .unwrap();
    let held = state.folder_questions.hold(state, &run).await;
    assert_eq!(held, Ok(FolderHold::AnywhereBut(on.folder.into())));
}

/// A Claude conversation that goes on in a subfolder (#2062) is asked about
/// that folder, and one whose provider may run there already is not held.
#[tokio::test]
async fn a_conversation_from_a_subfolder_is_asked_about_that_folder() {
    let mut on = untrusting().await;
    let project =
        super::conversation_resume_tests::ClaudeProject::new(on._root.path(), &mut on.state).await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let started = project.root.join("packages").join("app");
    project.started_in(&started);
    let planned = call(state, "agent_spawn.preview", project.request("subfolder")).await;
    let plan = planned.unwrap()["receipt"]["plan"].clone();
    let apply = |run: &dure_app::AgentSpawnJournalReceiptV1| {
        json!({"schemaVersion":1, "operationId":plan["operationId"], "planToken":plan["planToken"],
            "expectedLastSequence":run.last_sequence, "prompt":null})
    };
    let run = recorded(state, "subfolder").await;
    let waiting = call(state, "agent_spawn.apply", apply(&run)).await.unwrap();
    let recovery = &waiting["receipt"]["recovery"];
    assert_eq!(recovery["error_code"], WAITING, "{waiting}");
    assert_eq!(questions(state).await[0]["folder"], json!(started));

    let run = cut_off(state, "subfolder").await;
    let release = state.store.release_agent_start(&run.operation_id).await;
    release.unwrap();
    let dure_app::AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &run.plan.launch else {
        panic!("the start asks for a terminal")
    };
    drop(
        hmux_client::recovery_journal::managed_create_ledger::reserve(
            &state.hmux_identity.discovery_root,
            run.plan.workspace_id.as_str(),
            session_id,
            &agent_spawn_apply::launch_key(&run.operation_id),
            &"a".repeat(64),
        ),
    );
    call(state, "agent_spawn.apply", apply(&run)).await.unwrap();
    assert!(questions(state).await.is_empty());
    assert_eq!(on.launcher.requests().len(), 1);
}

/// The prompt of a start that ended while no backend ran, or whose record is
/// gone, is forgotten when the backend starts. One that waits keeps its own.
#[tokio::test]
async fn a_backend_that_starts_forgets_the_prompts_of_ended_starts() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    start(state, claude("waits", &on.folder)).await.unwrap();
    start(state, claude("ended", &on.folder)).await.unwrap();
    let asked = questions(state).await;
    let mut rows = state.store.held_agent_starts().await.unwrap();
    settle(state, &asked[1], "end").await.unwrap();
    let waits = rows[0].clone();
    rows[0].operation_id = OperationIdV1::new("spawn-whose-record-is-gone").unwrap();
    for row in &rows {
        state.store.hold_agent_start(row).await.unwrap();
    }
    assert_eq!(state.store.held_agent_starts().await.unwrap().len(), 3);
    crate::folder_questions::forget_ended(state).await.unwrap();
    assert_eq!(state.store.held_agent_starts().await.unwrap(), [waits]);
}

/// The backend stopped, or the launch broke off, after the person's answer.
#[tokio::test]
async fn a_start_that_broke_off_keeps_its_question_until_it_is_over() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    start(state, claude("goes-on", &on.folder)).await.unwrap();
    start(state, claude("ends", &on.folder)).await.unwrap();
    let asked = questions(state).await;
    let run = cut_off(state, "goes-on").await;
    cut_off(state, "ends").await;
    {
        let _going_on = state.agent_operations.acquire(&run.plan.agent_id).await;
        assert_eq!(questions(state).await, asked[1..], "one goes on right now");
    }
    assert_eq!(questions(state).await, asked);

    on.given.store(true, Ordering::SeqCst);
    let started = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(started["receipt"]["state"], "succeeded", "{started}");
    assert_eq!(on.launcher.requests().len(), 1);
    let ended = settle(state, &asked[1], "end").await.unwrap();
    assert_eq!(ended["receipt"]["terminalCode"], DECLINED, "{ended}");
    assert!(questions(state).await.is_empty());
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_child_waits_for_folder_trust_and_resumes_without_a_work_note() {
    let on = untrusting().await;
    let state = &on.state;
    let mut changes = state.folder_questions.changes().feed();
    let mut request = claude("child-folder", &on.folder);
    request["place"]["kind"] = json!("current_directory");
    request["parentClaim"] = json!({"agentId":"agent-lead"});
    let waiting = start(state, request).await.unwrap();
    assert_eq!(waiting["receipt"]["recovery"]["error_code"], WAITING);
    assert!(changes.queued().is_some());
    let asked = questions(state).await;
    assert_eq!(asked[0]["agentId"], waiting["receipt"]["plan"]["agentId"]);
    assert_eq!(
        json!(state.store.current_run_children().await.unwrap()),
        json!([asked[0]["agentId"]])
    );
    on.given.store(true, Ordering::SeqCst);
    let started = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(started["receipt"]["state"], "succeeded");
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
    assert_eq!(waiting.get("conversation"), Some(&Value::Null));
    assert!(
        crate::phone_hub::personal_ops::existing(state)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_start_in_an_untrusted_folder_waits_until_the_folder_is_trusted() {
    let Untrusting {
        _root,
        mut state,
        launcher,
        given,
        folder,
        ..
    } = untrusting().await;
    let mut changes = state.folder_questions.changes().feed();
    let request = claude("wait-for-trust", &folder);
    let waiting = start(&state, request.clone()).await.unwrap();
    assert!(changes.queued().is_some(), "the app hears of the question");
    let recovery = &waiting["receipt"]["recovery"];
    assert_eq!(waiting["receipt"]["state"], "retry_required", "{waiting}");
    assert_eq!(recovery["error_code"], WAITING, "{waiting}");
    assert!(
        recovery["error_detail"]
            .as_str()
            .unwrap()
            .ends_with(&folder)
    );

    let asked = questions(&state).await;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["folder"], json!(folder));
    assert_eq!(asked[0]["providerId"], "claude");
    assert_eq!(asked[0]["account"], Value::Null, "the person's own login");
    assert_eq!(asked[0]["agentName"], "write-release-notes");
    assert_eq!(asked[0]["agentId"], waiting["receipt"]["plan"]["agentId"]);
    assert!(!json!(asked).to_string().contains("Write release notes"));

    // Neither asking to go on nor the same start again answers the question,
    // also after this backend started anew and before an app asked it.
    state.folder_questions = Default::default();
    let record = _root.path().join(".claude.json");
    fs::write(&record, r#"{"keepMe":1}"#).unwrap();
    let same = settle(&state, &asked[0], "go_on").await.unwrap();
    assert_eq!(same["receipt"]["recovery"]["error_code"], WAITING);
    let untouched = fs::read_to_string(&record).unwrap();
    assert_eq!(untouched, r#"{"keepMe":1}"#, "going on grants nothing");
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["receipt"]["recovery"]["error_code"], WAITING);
    assert!(launcher.requests().is_empty());
    assert_eq!(questions(&state).await, asked);

    given.store(true, Ordering::SeqCst);
    let mut changes = state.folder_questions.changes().feed();
    let started = settle(&state, &asked[0], "go_on").await.unwrap();
    assert_eq!(started["receipt"]["state"], "succeeded", "{started}");
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(launcher.requests()[0].working_directory, folder);
    assert!(changes.queued().is_some(), "the app hears it is answered");
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
    let gone = settle(&state, &asked[0], "go_on").await.unwrap_err();
    assert_eq!(gone.code, "agent_spawn_operation_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_folder_decline_is_a_failure_only_after_the_answer() {
    let Untrusting {
        _root,
        state,
        folder,
        ..
    } = unhosted().await;
    let (state, phone) = super::super::phone_hub_chat_tests::hosted(state).await;
    let _app = state.folder_questions.changes().feed();
    start(&state, claude("folder", &folder)).await.unwrap();
    let question = questions(&state).await.remove(0);
    assert!(
        phone_recent(&phone, 50).await[0]
            .get("failedStart")
            .is_none()
    );
    let ended = settle(&state, &question, "end").await.unwrap();
    assert_eq!(ended["receipt"]["terminalCode"], DECLINED);
    let item = &phone_recent(&phone, 50).await[0];
    assert_eq!(item["with"][0]["here"], false);
    assert_eq!(
        item["failedStart"],
        json!({
            "stage": "folder_not_trusted", "startFailedAtMs": ended["receipt"]["updatedAtMs"],
        })
    );
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_folder_removal_requires_the_declined_run_at_that_time_and_never_appends() {
    use dure_hub_protocol::agent_remove::HubAgentRemoveResult;
    use dure_hub_protocol::hello::HubRequest;
    let Untrusting {
        _root,
        state,
        folder,
        ..
    } = unhosted().await;
    let (state, phone) = super::super::phone_hub_chat_tests::hosted(state).await;
    let _app = state.folder_questions.changes().feed();
    for (key, code) in [("other", "another_terminal_code"), ("folder", DECLINED)] {
        start(&state, claude(key, &folder)).await.unwrap();
        let run = recorded(&state, key).await;
        let remove = async |at: i64| {
            phone
                .ask::<HubAgentRemoveResult>(HubRequest::RemoveAgentV1 {
                    agent_id: run.plan.agent_id.to_string(),
                    action_id: format!("start:{at}:press"),
                })
                .await
        };
        assert!(!remove(run.updated_at_ms).await.removed);
        {
            let _guard = state.agent_operations.acquire(&run.plan.agent_id).await;
            crate::agent_spawn_discard::discard_locked(&state, run.clone(), code)
                .await
                .unwrap();
        }
        let ended = recorded(&state, key).await;
        assert_eq!(ended.terminal_code.as_deref(), Some(code));
        assert!(!remove(ended.updated_at_ms + 1).await.removed);
        for _ in 0..2 {
            assert_eq!(remove(ended.updated_at_ms).await.removed, code == DECLINED);
            assert_eq!(recorded(&state, key).await, ended);
        }
    }
    let rows = phone_recent(&phone, 50).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["failedStart"]["stage"], "folder_not_trusted");
    assert!(rows[1].get("failedStart").is_none());
    state.phone_hub.shutdown().await;
}

#[tokio::test]
async fn dont_trust_ends_only_that_start() {
    let Untrusting {
        _root,
        state,
        launcher,
        folder,
        ..
    } = untrusting().await;
    let _app = state.folder_questions.changes().feed();
    start(&state, claude("first", &folder)).await.unwrap();
    start(&state, claude("second", &folder)).await.unwrap();
    let asked = questions(&state).await;
    assert_eq!(asked.len(), 2);
    let ended = settle(&state, &asked[0], "end").await.unwrap();
    assert_eq!(ended["receipt"]["state"], "failed", "{ended}");
    assert_eq!(ended["receipt"]["terminalCode"], DECLINED);
    assert_eq!(questions(&state).await, asked[1..]);
    // Its prompt is gone with it.
    assert_eq!(state.store.held_agent_starts().await.unwrap().len(), 1);
    // The same folder asked for again is asked about again.
    start(&state, claude("third", &folder)).await.unwrap();
    assert_eq!(questions(&state).await.len(), 2);
    assert!(launcher.requests().is_empty());

    // Removing an agent that waits takes its question and its prompt along.
    let removed = json!({"schemaVersion":1, "operationId":asked[1]["operationId"]});
    call(&state, agent_spawn_discard::OPERATION, removed)
        .await
        .unwrap();
    let left = questions(&state).await;
    assert_eq!(left.len(), 1);
    assert_ne!(left[0]["operationId"], asked[1]["operationId"]);
    assert_eq!(state.store.held_agent_starts().await.unwrap().len(), 1);
}

/// Claude's Chat runtime, whose provider ends as soon as it starts.
struct EndingChat {
    store: Arc<SqliteDomainStore>,
    /// The account its conversation is recorded with, when not the asked one.
    account: Option<AgentExecutionProfileV1>,
}

fn chat_ended() -> structured_provider_runtime::StructuredProviderRuntimeErrorV1 {
    structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
        "chat_fixture_ended",
    )
}

impl structured_provider_runtime::StructuredProviderRuntime for EndingChat {
    fn open(
        &self,
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async move {
            let id = request.agent_id.as_str();
            let binding = AgentInteractionBindingV1 {
                schema_version: 1,
                interaction_session_id: AgentInteractionSessionIdV1::new(format!("chat-{id}"))
                    .unwrap(),
                timeline_epoch: AgentTimelineEpochV1::new(format!("timeline-{id}")).unwrap(),
                agent_id: request.agent_id.clone(),
                provider_id: ProviderIdV1::new("claude").unwrap(),
                execution_profile: self.account.clone().unwrap_or(request.execution_profile),
                provider_conversation_ref: None,
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "chat-runtime".into(),
                    provider_epoch: "chat-provider".into(),
                },
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 30,
                updated_at_ms: 30,
            };
            self.store.create_agent_interaction(&binding).await.unwrap();
            Err(chat_ended())
        })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(chat_ended()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(chat_ended()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { Err(chat_ended()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async { Ok(structured_provider_runtime::StructuredStop::fixture()) })
    }
}

/// A backend that starts Claude as a Chat, and whose Claude trusts nothing yet.
async fn untrusting_chat(account: Option<AgentExecutionProfileV1>) -> Untrusting {
    let mut on = untrusting().await;
    on.state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        on._root.path().join("codex-fixture").to_str().unwrap(),
        true,
    ));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    let runtime = Arc::new(EndingChat {
        store: Arc::clone(&on.state.store),
        account,
    });
    runtimes
        .register(ProviderIdV1::new("claude").unwrap(), runtime)
        .unwrap();
    on.state.structured_runtimes = Arc::new(runtimes);
    on
}

fn chat(key: &str, place: Value) -> Value {
    let mut request = note(key, place);
    request["providerId"] = json!("claude");
    request
        .as_object_mut()
        .unwrap()
        .remove("interactionPreference");
    request
}

/// A provider that runs a Chat may ask nobody about the folder.
#[tokio::test]
async fn a_chat_in_an_untrusted_folder_waits_for_the_same_question() {
    use dure_app::AgentTimelineStore as _;

    let on = untrusting_chat(None).await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let place = json!({"kind":"folder","path":on.folder});
    let waiting = start(state, chat("goes-on", place.clone())).await.unwrap();
    let recovery = &waiting["receipt"]["recovery"];
    assert_eq!(recovery["error_code"], WAITING, "{waiting}");
    assert_eq!(recovery["stage"], "structured_launch", "{waiting}");
    start(state, chat("ends", place)).await.unwrap();
    let asked = questions(state).await;
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0]["folder"], json!(on.folder));
    assert_eq!(asked[0]["providerId"], "claude");

    // Going on answers nothing, also after the launch was cut off before its
    // provider ran.
    let run = cut_off(state, "goes-on").await;
    let agent = &run.plan.agent_id;
    let held = state.folder_questions.hold(state, &run).await;
    assert_eq!(held, Ok(FolderHold::Anywhere));
    let same = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(same["receipt"]["recovery"]["error_code"], WAITING, "{same}");
    let bound = state.store.agent_interaction_for_agent(agent).await;
    assert!(bound.unwrap().is_none(), "no Chat runs before the answer");

    let ended = settle(state, &asked[1], "end").await.unwrap();
    assert_eq!(ended["receipt"]["terminalCode"], DECLINED, "{ended}");
    on.given.store(true, Ordering::SeqCst);
    let launched = settle(state, &asked[0], "go_on").await.unwrap();
    assert_ne!(launched["receipt"]["recovery"]["error_code"], WAITING);
    let bound = state.store.agent_interaction_for_agent(agent).await;
    assert!(bound.unwrap().is_some(), "{launched}");
    assert!(questions(state).await.is_empty());

    // Its provider may run now, so it is not held there again: neither as it
    // failed nor cut off.
    on.given.store(false, Ordering::SeqCst);
    let not_there = Ok(FolderHold::AnywhereBut(on.folder.clone().into()));
    let failed = recorded(state, "goes-on").await;
    let held = state.folder_questions.hold(state, &failed).await;
    assert_eq!(held, not_there);
    let run = cut_off(state, "goes-on").await;
    let held = state.folder_questions.hold(state, &run).await;
    assert_eq!(held, not_there);
}

/// An earlier try speaks for its own folder and account only.
#[tokio::test]
async fn a_retry_waits_unless_its_try_had_the_same_folder_and_account() {
    let on = untrusting_chat(None).await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let request = chat("again", json!({"kind":"folder","path":on.folder}));
    on.given.store(true, Ordering::SeqCst);
    start(state, request.clone()).await.unwrap();
    on.given.store(false, Ordering::SeqCst);
    let again = start(state, request.clone()).await.unwrap();
    let error = &again["receipt"]["recovery"]["error_code"];
    assert_eq!(error, "chat_fixture_ended", "{again}");
    assert!(questions(state).await.is_empty());

    let run = recorded(state, "again").await;
    let tried = state.store.workspace(&run.plan.workspace_id).await;
    let mut tried = tried.unwrap().unwrap();
    let elsewhere = on._root.path().join("elsewhere");
    tried.root_path = elsewhere.to_str().unwrap().into();
    state.store.upsert_workspace(&tried).await.unwrap();
    let moved = start(state, request).await.unwrap();
    let error = &moved["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{moved}");
    assert_eq!(questions(state).await.len(), 1);
    // It is asked about as itself, wherever the try was recorded.
    let folders = &state.folder_questions.folders;
    let asked = folders.of(&state.home, &recorded(state, "again").await.operation_id);
    let accounts = crate::owner_write_access::SystemAccounts;
    assert!(
        asked
            .unwrap()
            .still_stands("claude", &state.home, &accounts)
    );
    // Waiting there says nothing of where the try ran, also once cut off.
    let run = cut_off(state, "again").await;
    let held = state.folder_questions.hold(state, &run).await;
    assert_eq!(held, Ok(FolderHold::AnywhereBut(elsewhere)));

    let account = AgentExecutionProfileV1::CredentialReference {
        reference_id: "another-account".into(),
        credential_generation: None,
    };
    let on = untrusting_chat(Some(account)).await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    on.given.store(true, Ordering::SeqCst);
    let place = json!({"kind":"folder","path":on.folder});
    start(state, chat("switched", place)).await.unwrap();
    let run = recorded(state, "switched").await;
    let held = state.folder_questions.hold(state, &run).await;
    assert_eq!(held, Ok(FolderHold::Anywhere));
}

/// The same backend with Claude's own record in the person's home, which trusts
/// nothing yet.
fn with_claudes_record(on: &mut Untrusting) {
    let home = dunce::canonicalize(on._root.path()).unwrap();
    fs::write(home.join(".claude.json"), r#"{"projects":{}}"#).unwrap();
    on.state.credential_profiles =
        Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
            home.clone(),
            Arc::clone(&on.state.store),
            Arc::new(NativeProviderCredentialProfileLaunchPreparer::new(
                home.clone(),
                Some(home),
            )),
        ));
}

/// The folders Claude's record trusts.
fn trusted(on: &Untrusting) -> Vec<String> {
    let record = fs::read(on._root.path().join(".claude.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    let projects = record["projects"].as_object().unwrap();
    projects
        .iter()
        .filter(|(_, project)| project["hasTrustDialogAccepted"] == true)
        .map(|(folder, _)| {
            if cfg!(windows) {
                // Claude names folders with `/` there.
                assert!(!folder.contains('\\'), "{folder}");
                folder.replace('/', "\\")
            } else {
                folder.clone()
            }
        })
        .collect()
}

/// A worktree is new with every start, so the person is asked about its
/// repository, whose trust covers this worktree and the next ones.
#[tokio::test]
async fn a_worktree_start_asks_once_about_its_repository() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    commit_repository(Path::new(&on.folder));
    *on.launcher.outcomes.lock().unwrap() = vec![LaunchOutcome::Succeed; 3].into();
    on.state.workflow_prompt_deliverer =
        Arc::new(FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed; 3]));
    on.state.workflow_prompt_activity_observer = Arc::new(FakePromptActivityObserver::new(vec![
        ActivityOutcome::Observed("8");
        3
    ]));
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let worktree = |key: &str| {
        let mut request = claude(key, &on.folder);
        request.as_object_mut().unwrap().remove("worktree");
        request
    };
    let first = start(state, worktree("first")).await.unwrap();
    let error = &first["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{first}");
    start(state, worktree("second")).await.unwrap();
    let asked = questions(state).await;
    let folders: Vec<_> = asked.iter().map(|question| &question["folder"]).collect();
    assert_eq!(folders, [&json!(on.folder), &json!(on.folder)]);
    // Looking again before the answer still waits.
    settle(state, &asked[0], "go_on").await.unwrap();
    assert!(on.launcher.requests().is_empty());

    let trusted_folder = crate::fixture_programs::printed(Path::new(&on.folder));
    let record = json!({"projects":{(trusted_folder):{"hasTrustDialogAccepted":true}}});
    fs::write(on._root.path().join(".claude.json"), record.to_string()).unwrap();
    for question in &asked {
        let launched = settle(state, question, "go_on").await.unwrap();
        assert_eq!(launched["receipt"]["state"], "succeeded", "{launched}");
    }
    // The next one is not asked about.
    let next = start(state, worktree("third")).await.unwrap();
    assert_eq!(next["receipt"]["state"], "succeeded", "{next}");
    assert!(questions(state).await.is_empty());
    let launched = on.launcher.requests();
    assert_eq!(launched.len(), 3);
    assert_ne!(launched[0].working_directory, launched[1].working_directory);
    assert_ne!(launched[0].working_directory, on.folder);
    assert_eq!(trusted(&on), [on.folder.as_str()]);
}

/// Where trust in the repository doesn't reach the worktree, the person is
/// asked about the worktree itself.
#[tokio::test]
async fn a_worktree_its_repository_does_not_cover_is_asked_about_itself() {
    let on = untrusting().await;
    commit_repository(Path::new(&on.folder));
    let mut state = on.state;
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        on._root.path().to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(TrustsOnly(PathBuf::from(&on.folder))),
    ));
    let _app = state.folder_questions.changes().feed();
    let mut request = claude("uncovered", &on.folder);
    request.as_object_mut().unwrap().remove("worktree");
    start(&state, request).await.unwrap();
    let asked = questions(&state).await;
    let folder = asked[0]["folder"].as_str().unwrap();
    assert_ne!(folder, on.folder);
    assert!(Path::new(folder).join(".git").is_file());
}

/// A repository others could change is never named: the person's own private
/// group is not others.
#[cfg(unix)]
#[tokio::test]
async fn a_worktree_start_names_a_repository_only_its_owner_can_write() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    let repository = Path::new(&on.folder);
    commit_repository(repository);
    let worktree = repository.join("task");
    let added = std::process::Command::new("git")
        .args(["worktree", "add", "--quiet", "--detach"])
        .arg(&worktree)
        .current_dir(repository)
        .status();
    assert!(added.unwrap().success());
    let folder = fs::metadata(repository).unwrap();
    let private = Accounts::private_group(folder.uid(), folder.gid());
    let shared = Accounts::shared_group(folder.uid(), folder.gid());
    let claude = ProviderIdV1::new("claude").unwrap();
    for (mode, accounts, named) in [
        (0o755, &shared, true),
        (0o775, &private, true),
        (0o775, &shared, false),
        (0o757, &private, false),
        (0o1777, &private, false),
    ] {
        fs::set_permissions(repository, fs::Permissions::from_mode(mode)).unwrap();
        let asked = on
            .state
            .credential_profiles
            .repository_to_trust(&claude, repository, &worktree, accounts);
        assert_eq!(asked.is_some(), named, "{mode:o}");
    }
}

/// Trust in the home folder would cover almost everything.
#[tokio::test]
async fn a_worktree_of_a_repository_that_is_the_home_folder_is_asked_about_itself() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    commit_repository(on._root.path());
    let home = dunce::canonicalize(on._root.path()).unwrap();
    let _app = on.state.folder_questions.changes().feed();
    let mut request = claude("dotfiles", home.to_str().unwrap());
    request.as_object_mut().unwrap().remove("worktree");
    start(&on.state, request).await.unwrap();
    let asked = questions(&on.state).await;
    let folder = Path::new(asked[0]["folder"].as_str().unwrap());
    assert!(folder.join(".git").is_file(), "{folder:?}");
}

/// Antigravity asks in each worktree: the answer about the repository reaches
/// this one before the start looks again.
#[tokio::test]
async fn an_antigravity_worktree_starts_once_its_repository_is_trusted() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    on.state.agent_providers = Arc::new(provider_extension::test_launcher_provider_registry(
        "antigravity",
        on._root.path().join("codex-fixture").to_str().unwrap(),
    ));
    commit_repository(Path::new(&on.folder));
    let settings = on
        ._root
        .path()
        .join(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let cache = settings.parent().unwrap().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        cache.join("onboarding.json"),
        r#"{"onboardingComplete":true}"#,
    )
    .unwrap();
    fs::write(&settings, r#"{"trustedWorkspaces":[]}"#).unwrap();
    let _app = on.state.folder_questions.changes().feed();
    let mut request = claude("agy-worktree", &on.folder);
    request["providerId"] = json!("antigravity");
    request.as_object_mut().unwrap().remove("worktree");
    start(&on.state, request).await.unwrap();
    let asked = questions(&on.state).await;
    assert_eq!(asked[0]["folder"], on.folder);

    let trusted = json!({"trustedWorkspaces":[on.folder]});
    fs::write(&settings, trusted.to_string()).unwrap();
    let launched = settle(&on.state, &asked[0], "go_on").await.unwrap();
    assert_eq!(launched["receipt"]["state"], "succeeded", "{launched}");
    assert_eq!(on.launcher.requests().len(), 1);
}

/// A schedule that starts Claude every minute, and its first run.
async fn scheduled(on: &Untrusting) -> dure_app::ScheduleOccurrenceRecordV2 {
    scheduled_as(on, AgentExecutionProfileV1::ProviderDefault).await
}

async fn scheduled_as(
    on: &Untrusting,
    account: AgentExecutionProfileV1,
) -> dure_app::ScheduleOccurrenceRecordV2 {
    schedule_runtime_tests::prepare_project(&on._root, &on.state).await;
    let request = serde_json::from_value(json!({
        "schemaVersion": 1, "scheduleId": "every-minute", "expectedRevision": 0,
        "idempotencyKey": "schedule-create", "name": "Every minute", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": {"projectId": "project-1", "providerId": "claude", "prompt": "Run the task",
            "executionProfile": account},
    }));
    let store = &on.state.store;
    store.put_schedule(&request.unwrap(), 60_000).await.unwrap();
    ran(&on.state, 120_000).await.remove(0)
}

/// Every run of the schedules after a tick, the newest first.
async fn ran(state: &ServiceState, at_ms: i64) -> Vec<dure_app::ScheduleOccurrenceRecordV2> {
    schedule_runtime::tick(state, at_ms).await.unwrap();
    state.store.schedule_occurrences(None, 10).await.unwrap()
}

#[tokio::test]
async fn trusting_a_folder_after_an_automatic_pause_starts_only_the_waiting_run() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    let asked = questions(state).await;
    ran(state, 180_000).await;
    ran(state, 240_000).await;
    // Skips use the launcher clock. Put them on the fixture clock.
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE schedule_occurrences SET updated_at_ms = created_at_ms")
        .execute(&db)
        .await
        .unwrap();
    let due = 240_000 + 600_000;
    ran(state, due).await;
    let schedule = || async {
        state
            .store
            .schedule(&run.schedule_id)
            .await
            .unwrap()
            .unwrap()
    };
    let paused = schedule().await;
    assert!(!paused.enabled);
    assert!(paused.auto_pause.is_some());
    on.given.store(true, Ordering::SeqCst);
    settle(state, &asked[0], "go_on").await.unwrap();
    ran(state, due + 60_000).await;
    assert_eq!(on.launcher.requests().len(), 1);
    assert_eq!(schedule().await, paused);
}

async fn check_scheduled_folder_hold(after_ms: i64) {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    ran(state, run.created_at_ms + after_ms).await;
    let form = schedule_runtime::ScheduleForm::of(&["schedule.progress_v1".into()]);
    let body = json!({"schemaVersion":1,"idempotencyKey":run.idempotency_key});
    let shown = schedule_runtime::invoke(state, form, "schedule.inspect", &body)
        .await
        .unwrap();
    assert_eq!(shown["occurrence"]["launchState"], "pending");
    assert_eq!(shown["occurrence"]["blockedReason"], "folder_trust");
    assert!(on.launcher.requests().is_empty());
}

#[tokio::test]
async fn a_scheduled_run_waiting_ten_minutes_names_folder_trust() {
    check_scheduled_folder_hold(600_000).await;
}

#[tokio::test]
async fn a_scheduled_run_waiting_over_a_day_still_names_folder_trust() {
    check_scheduled_folder_hold(2 * 86_400_000).await;
}

/// The answer may come long after the minute it was due.
#[tokio::test]
async fn a_scheduled_run_waits_for_the_answer_and_starts_with_it() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    let pending = dure_app::ScheduleLaunchStateV1::Pending;
    assert_eq!(run.launch_state, pending, "{run:?}");
    assert!(on.launcher.requests().is_empty());
    let asked = questions(state).await;
    assert_eq!(asked.len(), 1);
    let body = json!({"schemaVersion":1, "maxItems":10, "includeRuntime":true});
    let form = schedule_runtime::ScheduleForm::default();
    let shown = schedule_runtime::invoke(state, form, "schedule.occurrences", &body).await;
    let shown = shown.unwrap();
    let runtime = &shown["occurrences"][0]["runtime"];
    assert_eq!(runtime["errorCode"], WAITING);
    assert_eq!(runtime["folder"], asked[0]["folder"]);
    let schedule = json!({"scheduleId": "every-minute", "name": "Every minute"});
    assert_eq!(asked[0]["schedule"], schedule);
    // A run that comes due or is asked for meanwhile would only ask the same.
    let body = json!({"schemaVersion": 1, "scheduleId": "every-minute", "expectedRevision": 1,
        "idempotencyKey": "by-hand"});
    let by_hand = schedule_runtime::invoke(state, form, "schedule.run_once", &body).await;
    let by_hand = by_hand.unwrap();
    assert_eq!(
        by_hand["occurrence"]["errorCode"],
        schedule_runtime::SKIPPED
    );
    let later = ran(state, 180_000).await;
    assert_eq!(later.len(), 3);
    assert_eq!(later[2].launch_state, pending);
    for skipped in &later[..2] {
        let why = skipped.error_code.as_deref();
        assert_eq!(why, Some(schedule_runtime::SKIPPED), "{skipped:?}");
        assert_eq!(skipped.operation_id, None);
    }
    assert_eq!(questions(state).await.len(), 1);

    on.given.store(true, Ordering::SeqCst);
    settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(on.launcher.requests().len(), 1);
    // None of the skipped runs starts afterwards.
    let started = ran(state, 180_000).await;
    assert_eq!(started.len(), 3);
    assert_eq!(
        started[2].launch_state,
        dure_app::ScheduleLaunchStateV1::Started,
        "{started:?}"
    );
    assert_eq!(on.launcher.requests().len(), 1);
}

#[tokio::test]
async fn a_scheduled_run_ends_when_the_person_does_not_trust_its_folder() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    settle(state, &questions(state).await[0], "end")
        .await
        .unwrap();
    // Both are recorded with the answer: no tick is needed for them.
    let store = &state.store;
    let paused = store.schedule(&run.schedule_id).await.unwrap().unwrap();
    assert!(!paused.enabled);
    assert_eq!((paused.revision, &*paused.name), (2, "Every minute"));
    let ended = store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(ended[0].error_code.as_deref(), Some(DECLINED), "{ended:?}");
    // By which the apps tell why it is paused.
    assert!(ended[0].updated_at_ms >= paused.updated_at_ms);
    let ended = ran(state, 180_000).await;
    assert_eq!(ended.len(), 1, "a paused schedule starts nothing");
    assert!(questions(state).await.is_empty());

    // Enabling it asks again.
    let resumed = serde_json::from_value(json!({
        "schemaVersion": 1, "scheduleId": "every-minute", "expectedRevision": 2,
        "idempotencyKey": "schedule-resume", "name": paused.name, "enabled": true,
        "expression": paused.expression, "timezone": paused.timezone,
        "runTemplate": paused.target.run_template(),
    }));
    store
        .put_schedule(&resumed.unwrap(), 190_000)
        .await
        .unwrap();
    assert_eq!(ran(state, 240_000).await.len(), 2);
    assert_eq!(questions(state).await.len(), 1);
    assert!(on.launcher.requests().is_empty());
}

/// Ending a start whose account is gone says nothing about its folder.
#[cfg(unix)]
#[tokio::test]
async fn ending_a_run_whose_account_is_gone_leaves_its_schedule_on() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let accounts = on._root.path().join("accounts");
    let login = accounts.join("claude-work");
    fs::create_dir_all(&login).unwrap();
    for folder in [&accounts, &login] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let register = serde_json::from_value(json!({
        "schemaVersion": 1, "providerId": "claude", "referenceId": "acc-work",
        "profileDirectoryName": "claude-work",
    }));
    let account = state.credential_profiles.register(register.unwrap()).await;
    let account = AgentExecutionProfileV1::CredentialReference {
        reference_id: "acc-work".into(),
        credential_generation: Some(account.unwrap().credential_generation),
    };
    let run = scheduled_as(&on, account).await;
    fs::remove_dir_all(&login).unwrap();
    let asked = questions(state).await;
    assert_eq!(asked[0]["accountGone"], true);
    settle(state, &asked[0], "end").await.unwrap();
    let schedule = state.store.schedule(&run.schedule_id).await;
    assert!(schedule.unwrap().unwrap().enabled);
    let ended = state.store.schedule_occurrences(None, 10).await.unwrap();
    let why = ended[0].error_code.as_deref();
    assert_eq!(why, Some(agent_spawn_discard::DISCARDED), "{ended:?}");
}

/// A schedule moved elsewhere has nothing to do with an older question.
#[tokio::test]
async fn an_older_question_neither_skips_nor_pauses_an_edited_schedule() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    let store = &state.store;
    let schedule = store.schedule(&run.schedule_id).await.unwrap().unwrap();
    let mut template = json!(schedule.target.run_template());
    template["worktree"] = json!({"kind": "project_root"});
    let moved = serde_json::from_value(json!({
        "schemaVersion": 1, "scheduleId": "every-minute", "expectedRevision": 1,
        "idempotencyKey": "schedule-move", "name": schedule.name, "enabled": true,
        "expression": schedule.expression, "timezone": schedule.timezone,
        "runTemplate": template,
    }));
    store.put_schedule(&moved.unwrap(), 130_000).await.unwrap();
    let asked = questions(state).await;
    assert_eq!(asked[0]["schedule"], Value::Null);
    let runs = ran(state, 180_000).await;
    assert_ne!(
        runs[0].error_code.as_deref(),
        Some(schedule_runtime::SKIPPED)
    );
    settle(state, &asked[0], "end").await.unwrap();
    let schedule = store.schedule(&run.schedule_id).await.unwrap().unwrap();
    assert!(schedule.enabled);
}

/// The record of a start says how it stands, also where a new one couldn't be
/// made any more.
#[tokio::test]
async fn a_scheduled_run_whose_project_is_gone_can_still_be_ended() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    scheduled(&on).await;
    fs::remove_file(&state.projects_catalog_path).unwrap();
    let waits = ran(state, 180_000).await;
    assert_eq!(
        waits[1].launch_state,
        dure_app::ScheduleLaunchStateV1::Pending,
        "{waits:?}"
    );
    settle(state, &questions(state).await[0], "end")
        .await
        .unwrap();
    let ended = ran(state, 120_000).await;
    assert_eq!(ended[1].error_code.as_deref(), Some(DECLINED), "{ended:?}");
}

/// A Chat that runs is not refused for its folder once no app is there.
#[tokio::test]
async fn a_scheduled_chat_that_started_is_not_refused_afterwards() {
    let on = untrusting_chat(None).await;
    let state = &on.state;
    let app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    let asked = questions(state).await;
    on.given.store(true, Ordering::SeqCst);
    settle(state, &asked[0], "go_on").await.unwrap();
    let start = cut_off(state, &run.idempotency_key).await;
    let dure_app::AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { attempt, .. } =
        start.recovery
    else {
        panic!("the launch is under way: {start:?}")
    };
    let chat = state
        .store
        .agent_interaction_for_agent(&start.plan.agent_id);
    let started = dure_app::AgentSpawnJournalEventBodyV1::StageCommitted {
        attempt,
        evidence: dure_app::AgentSpawnStageEvidenceV1::StructuredLaunch {
            binding: chat.await.unwrap().unwrap(),
        },
    };
    agent_spawn_apply::append(&state.store, &start, started)
        .await
        .unwrap();
    on.given.store(false, Ordering::SeqCst);
    drop(app);
    let after = ran(state, 120_000).await;
    assert_ne!(
        after[0].error_code.as_deref(),
        Some("schedule_claude_project_trust_required")
    );
}

/// A run is left alone while the answer moves it on, and one whose going on
/// broke off goes on with the next tick.
#[tokio::test]
async fn a_scheduled_run_goes_on_where_an_answer_broke_off() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let run = scheduled(&on).await;
    on.given.store(true, Ordering::SeqCst);
    let start = cut_off(state, &run.idempotency_key).await;
    let answering = state.agent_operations.acquire(&start.plan.agent_id).await;
    let pending = dure_app::ScheduleLaunchStateV1::Pending;
    assert_eq!(ran(state, 120_000).await[0].launch_state, pending);
    drop(answering);
    // Its account can take no answer now: the question is still the person's.
    on.kept.store(false, Ordering::SeqCst);
    on.given.store(false, Ordering::SeqCst);
    assert_eq!(ran(state, 120_000).await[0].launch_state, pending);
    assert!(on.launcher.requests().is_empty());
    on.kept.store(true, Ordering::SeqCst);
    on.given.store(true, Ordering::SeqCst);
    let went_on = ran(state, 120_000).await;
    assert_eq!(
        went_on[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Started,
        "{went_on:?}"
    );
    assert_eq!(on.launcher.requests().len(), 1);
    assert!(questions(state).await.is_empty());
}

/// A provider record that trusts one folder and nothing in or beside it.
struct TrustsOnly(PathBuf);

impl ProviderCredentialProfileLaunchPreparer for TrustsOnly {
    fn prepare(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    > {
        unreachable!("the person's own login prepares no account")
    }

    fn platform_home(&self) -> Option<&Path> {
        self.0.parent()?.parent()
    }

    fn takes_folder_trust(&self, _provider_id: &ProviderIdV1, _directory: Option<&Path>) -> bool {
        true
    }

    fn workspace_trusted(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        workspace: &Path,
    ) -> Result<bool, &'static str> {
        Ok(workspace == self.0)
    }
}

fn commit_repository(folder: &Path) {
    let git = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        assert!(
            git.args(args)
                .current_dir(folder)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    #[rustfmt::skip]
    git(&[
        "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null",
        "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "commit", "--quiet", "--allow-empty", "-m", "Initial",
    ]);
    #[cfg(unix)]
    {
        let mode = fs::metadata(folder).unwrap().permissions().mode() & !0o022;
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    }
}

fn terminal(key: &str) -> Value {
    let mut request = note(key, json!({"kind":"no_project"}));
    request["providerId"] = json!("claude");
    request
}

/// Where a start without a project will run, before anything is made there.
async fn planned_folder(state: &ServiceState, request: &Value) -> PathBuf {
    let mut prepare = request.clone();
    prepare["prepareOnly"] = json!(true);
    let planned = start(state, prepare).await.unwrap();
    planned["place"]["path"].as_str().unwrap().into()
}

/// Codex keeps its answers in its own settings; one there that isn't trust is the
/// person's choice, and nobody is asked again.
#[tokio::test]
async fn a_codex_start_waits_on_its_own_settings() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    on.state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "codex",
        on._root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    let config = on._root.path().join(".codex/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "# mine\n").unwrap();
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let codex = |key: &str| note(key, json!({"kind":"folder","path":on.folder}));
    let waiting = start(state, codex("waits")).await.unwrap();
    let error = &waiting["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{waiting}");
    let asked = questions(state).await;
    assert_eq!(asked[0]["providerId"], "codex");
    assert_eq!(asked[0]["folder"], json!(on.folder));

    let choice = |level: &str| {
        let entry = format!(
            "[projects.{}]\ntrust_level = \"{level}\"\n",
            json!(on.folder)
        );
        fs::write(&config, entry).unwrap();
    };
    choice("trusted");
    let launched = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(launched["receipt"]["state"], "succeeded", "{launched}");
    choice("untrusted");
    *on.launcher.outcomes.lock().unwrap() = [LaunchOutcome::Succeed].into();
    start(state, codex("chosen")).await.unwrap();
    assert!(questions(state).await.is_empty());
    assert_eq!(on.launcher.requests().len(), 2);
}

/// Nobody is asked about a folder Dure just made: only that one is trusted, and
/// before its agent launches.
#[cfg(unix)]
#[tokio::test]
async fn an_agents_own_new_folder_is_trusted_before_it_launches() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let mut on = untrusting_chat(None).await;
    with_claudes_record(&mut on);
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let started = start(state, chat("chat", json!({"kind":"no_project"})))
        .await
        .unwrap();
    let error = &started["receipt"]["recovery"]["error_code"];
    assert_eq!(error, "chat_fixture_ended", "{started}");
    let folder = started["place"]["path"].as_str().unwrap().to_string();
    assert_eq!(trusted(&on), [folder.as_str()]);
    let mode = fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);

    let started = start(state, terminal("terminal")).await.unwrap();
    assert_eq!(started["receipt"]["state"], "succeeded", "{started}");
    assert_eq!(on.launcher.requests().len(), 1);
    let mut both = vec![folder, started["place"]["path"].as_str().unwrap().into()];
    both.sort();
    assert_eq!(trusted(&on), both);
    assert!(questions(state).await.is_empty());
}

/// A folder that was there already, also an empty one, is asked about.
#[tokio::test]
async fn an_agents_own_folder_that_was_there_already_waits() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let request = terminal("there");
    let folder = planned_folder(state, &request).await;
    fs::create_dir_all(&folder).unwrap();
    let waiting = start(state, request).await.unwrap();
    let error = &waiting["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{waiting}");
    assert_eq!(questions(state).await[0]["folder"], json!(folder));
    assert!(trusted(&on).is_empty());
}

/// So is one Dure makes where a link leads somewhere else.
#[cfg(unix)]
#[tokio::test]
async fn a_new_folder_below_a_linked_agents_folder_waits() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    fs::create_dir_all(state.agent_directory_root.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&on.folder, &state.agent_directory_root).unwrap();
    let waiting = start(state, terminal("linked")).await.unwrap();
    let error = &waiting["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{waiting}");
    assert!(trusted(&on).is_empty());
}

/// An earlier version left its folders open to the user's group, by their umask.
#[cfg(unix)]
#[tokio::test]
async fn a_new_folder_is_trusted_once_only_the_user_can_replace_it() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let agents = &state.agent_directory_root;
    fs::create_dir_all(agents).unwrap();
    let both = [agents.as_path(), agents.parent().unwrap()];
    for folder in both {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o775)).unwrap();
    }
    start(state, terminal("closed")).await.unwrap();
    assert_eq!(on.launcher.requests().len(), 1);
    assert_eq!(trusted(&on).len(), 1);
    for folder in both {
        let mode = fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    // With something of the person's beside it, the one above stays as it is.
    let above = both[1];
    fs::write(above.join("theirs"), "").unwrap();
    fs::set_permissions(above, fs::Permissions::from_mode(0o775)).unwrap();
    let waiting = start(state, terminal("shared")).await.unwrap();
    let error = &waiting["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{waiting}");
    let mode = fs::metadata(above).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o775);
}

/// Another folder in its place is not trusted, also when the entry for the
/// first can't be taken out now.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_in_place_of_a_made_one_is_not_trusted() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    let home = dunce::canonicalize(on._root.path()).unwrap();
    let state = &on.state;
    let started = start(state, terminal("replaced")).await.unwrap();
    let folder = PathBuf::from(started["place"]["path"].as_str().unwrap());
    let claude = ProviderIdV1::new("claude").unwrap();
    let profile = AgentExecutionProfileV1::ProviderDefault;
    let reads = || {
        let profiles = &state.credential_profiles;
        profiles.workspace_trusted(&claude, &profile, &folder)
    };
    assert_eq!(reads().await, Ok(true));
    fs::rename(&folder, home.join("moved")).unwrap();
    fs::create_dir(&folder).unwrap();
    let record = home.join(".claude.json");
    let written = fs::read(&record).unwrap();
    fs::write(&record, "{").unwrap();
    assert_eq!(reads().await, Ok(false));
    fs::write(&record, written).unwrap();
    assert_eq!(reads().await, Ok(false));
    assert!(trusted(&on).is_empty());
}

/// Trust for that folder goes with its agent, and a later start there asks.
#[tokio::test]
async fn discarding_a_start_takes_back_the_trust_for_its_folder() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    *on.launcher.outcomes.lock().unwrap() = [LaunchOutcome::Fail("launch_failed")].into();
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let failed = start(state, terminal("ends")).await.unwrap();
    assert_eq!(trusted(&on).len(), 1, "{failed}");
    let run = recorded(state, "ends").await;
    discard(state, &json!(run.operation_id)).await.unwrap();
    assert!(trusted(&on).is_empty());
    let folder = failed["place"]["path"].as_str().unwrap();
    assert!(Path::new(folder).is_dir());
    let hold = start(state, claude("later", folder)).await.unwrap();
    assert_eq!(hold["receipt"]["recovery"]["error_code"], WAITING, "{hold}");
    assert!(trusted(&on).is_empty());
}

#[tokio::test]
async fn removing_an_agent_takes_back_the_trust_for_its_folder() {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    let state = &on.state;
    let (agent, _provider) = super::super::child_result_delivery_tests::chat_agent(
        state,
        "removed-agent",
        "Removed agent",
        "removed-conversation",
        "removed-interaction",
    )
    .await;
    let folder = dunce::canonicalize(on._root.path()).unwrap().join("made");
    dure_private_files::create_private_directory(&folder).unwrap();
    state
        .credential_profiles
        .trust_made_folder(
            &agent.binding.agent_id,
            &ProviderIdV1::new("claude").unwrap(),
            &AgentExecutionProfileV1::ProviderDefault,
            &folder,
        )
        .await;
    assert_eq!(trusted(&on), [folder.to_str().unwrap()]);
    agent.stop(state).await;
    assert_eq!(trusted(&on).len(), 1, "a stopped agent can go on there");
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.binding.agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(state, "remove", body)
        .await
        .unwrap();
    assert!(trusted(&on).is_empty());
}

/// A link in that folder's place starts the Chat in a folder Dure didn't make.
#[cfg(unix)]
#[tokio::test]
async fn a_chat_with_no_project_waits_in_any_other_folder() {
    let on = untrusting_chat(None).await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let request = chat("linked", json!({"kind":"no_project"}));
    let own = planned_folder(state, &request).await;
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&on.folder, &own).unwrap();
    let started = start(state, request).await.unwrap();
    let error = &started["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{started}");
    assert_eq!(questions(state).await[0]["folder"], json!(on.folder));
}

/// So does one whose earlier try ran in its own folder, now a link.
#[cfg(unix)]
#[tokio::test]
async fn a_retry_waits_where_a_link_took_the_place_of_its_folder() {
    let mut on = untrusting_chat(None).await;
    with_claudes_record(&mut on);
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let request = chat("swapped", json!({"kind":"no_project"}));
    let started = start(state, request.clone()).await.unwrap();
    let error = &started["receipt"]["recovery"]["error_code"];
    assert_eq!(error, "chat_fixture_ended", "{started}");
    let own = PathBuf::from(started["place"]["path"].as_str().unwrap());
    fs::remove_dir(&own).unwrap();
    std::os::unix::fs::symlink(&on.folder, &own).unwrap();
    let again = start(state, request).await.unwrap();
    let error = &again["receipt"]["recovery"]["error_code"];
    assert_eq!(error, WAITING, "{again}");
}

#[path = "delegated_folder_question_tests.rs"]
mod delegated;

/// Claude sends nothing to its cloud from a folder it doesn't trust, so the
/// person is asked, as for a start here. Codex only sends the task.
#[tokio::test]
async fn a_cloud_start_asks_only_for_the_provider_that_looks_at_the_folder() {
    let on = untrusting().await;
    let state = &on.state;
    let intent = |provider: &str, worktree: Value| -> dure_app::AgentSpawnPreviewIntentV1 {
        serde_json::from_value(json!({
            "schemaVersion": 1, "idempotencyKey": "cloud", "projectId": "project-a",
            "providerId": provider, "agentName": "cloud", "worktree": worktree,
        }))
        .unwrap()
    };
    let cloud = json!({"kind": "cloud"});
    let ask = &state.folder_questions;
    assert!(!ask.asks(state, &intent("claude", cloud.clone())).await);
    let _app = ask.changes().feed();
    assert!(ask.asks(state, &intent("claude", cloud.clone())).await);
    assert!(!ask.asks(state, &intent("codex", cloud)).await);
    let here = json!({"kind": "project_root"});
    assert!(ask.asks(state, &intent("codex", here)).await);
}

#[path = "signed_folder_trust_tests.rs"]
mod signed;

#[tokio::test]
async fn confirmed_cloud_task_waits_for_claudes_folder() {
    use dure_app::AgentTimelineStore as _;
    for (restart, lost, by_agent) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        let mut on = untrusting_chat(None).await;
        let state = &mut on.state;
        let _repo =
            crate::workflow_tests::child_result_delivery_tests::register_child_project(state).await;
        let _app = state.folder_questions.changes().feed();
        let note = "Connect to windmill.lan";
        // Seed a prepared start without contacting GitHub or running Claude.
        let key = "fbad1234-1234-4123-8123-123456789abc";
        let auth = BackendRequestAuthority {
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
        };
        let catalog = crate::projects_catalog(state).await.unwrap();
        let project = catalog.project("child-result-project").unwrap();
        let identity = crate::agent_spawn_api::StartIdentity {
            nonce: &agent_start::nonce(&auth.backend_id, key),
            started_by_agent: by_agent,
        };
        let intent = serde_json::from_value(json!({
            "schemaVersion":1, "idempotencyKey":key, "projectId":"child-result-project",
            "providerId":"claude", "agentName":"review", "agentNameSupplied":true,
            "worktree":{"kind":"cloud"}, "promptDigest":dure_app::AgentSpawnPromptDigestV1::sha256(note)
        })).unwrap();
        let plan = crate::agent_spawn_api::preview_for_start(
            &state.store,
            &state.agent_providers,
            &auth,
            project.projection().clone(),
            intent,
            now_ms().unwrap(),
            (identity, false, None),
        )
        .await
        .unwrap();
        let mut wire = orchestration_backend_request(state, "confirmed", "", Value::Null);
        wire.operation = "agent_spawn.start".into();
        wire.input_origin = Some(dure_app::AgentInputOriginV1::Person);
        wire.expected.required_capabilities = vec![
            "agent_spawn.start.v1".into(),
            "agent_spawn.cloud_claude.v1".into(),
            crate::cloud_task::CAPABILITY.into(),
            dure_app::AGENT_PERSON_INPUT_CAPABILITY_V1.into(),
        ];
        wire.body = json!({"schemaVersion":1,"idempotencyKey":key, "name":"review",
            "note":note,"confirmedPromptDigest":dure_app::AgentSpawnPromptDigestV1::sha256(note),
            "providerId":"claude","worktree":{"kind":"cloud"},
            "place":{"kind":"project","projectId":"child-result-project"}});
        if by_agent {
            let error = dispatch(state, &wire).await.unwrap_err();
            assert_eq!(error.code, "cloud_task_private");
            assert!(!format!("{error:?}").contains("windmill"));
            assert!(questions(state).await.is_empty());
            continue;
        }
        let waiting = dispatch(state, &wire).await.unwrap();
        assert_eq!(
            waiting["receipt"]["recovery"]["error_code"], WAITING,
            "{waiting}"
        );
        assert!(on.launcher.requests().is_empty());
        if restart {
            state.phone_hub.shutdown().await;
            let mut reopened = crate::service_fixture::reopen_goal_runtime_fixture(
                state,
                state.store.database_path(),
            )
            .await;
            reopened.credential_profiles = state.credential_profiles.clone();
            reopened.structured_runtimes = state.structured_runtimes.clone();
            reopened.phone_hub.host(Weak::new()).await.unwrap();
            *state = reopened;
            crate::folder_questions::forget_ended(state).await.unwrap();
        }
        let asked = questions(state).await;
        assert_eq!(asked.len(), 1);
        let folders = &state.folder_questions.folders;
        let id = &plan.operation_id;
        let saved = serde_json::to_string(&folders.of(&state.home, id).unwrap()).unwrap();
        assert!(!saved.contains("windmill"));
        if lost {
            folders.forget(&state.home, id).unwrap();
        }
        on.given.store(true, Ordering::SeqCst);
        let agent = &plan.plan.agent_id;
        assert!(
            state
                .store
                .agent_interaction_for_agent(agent)
                .await
                .unwrap()
                .is_none()
        );
        let result = settle(state, &asked[0], "go_on").await;
        let binding = state
            .store
            .agent_interaction_for_agent(agent)
            .await
            .unwrap();
        if lost {
            assert_eq!(result.unwrap_err().code, "cloud_task_private");
            assert!(binding.is_none());
        } else {
            let started = result.unwrap();
            // EndingChat records the launch and then ends.
            assert!(binding.is_some(), "{started}");
            assert!(questions(state).await.is_empty());
        }
    }
}
