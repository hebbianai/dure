use std::sync::Weak;
use super::*;
use crate::agent_start;

async fn backend() -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    let (root, mut state, launcher, deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    state.phone_hub.host(Weak::new()).await.unwrap();
    (root, state, launcher, deliverer)
}

fn note(key: &str, place: Value) -> Value {
    json!({"schemaVersion":1, "idempotencyKey":key, "note":"Write release notes",
        "providerId":"codex", "interactionPreference":"native_cli", "place":place,
        "worktree":{"kind":"project_root"}})
}

async fn start(state: &ServiceState, body: Value) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "start", "", Value::Null);
    wire.operation = agent_start::OPERATION.into();
    wire.expected.required_capabilities = vec![agent_start::CAPABILITY.into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn messages(state: &ServiceState, conversation: Value) -> Vec<Value> {
    let result = crate::phone_hub::personal_ops::dispatch(state, "team.personal_query", &json!({
        "schemaVersion":1, "query":{"read":"timeline", "conversation":conversation, "range":"latest", "limit":50}
    })).await.unwrap();
    result["answer"]["with"]["messages"].as_array().unwrap().clone()
}

#[tokio::test]
async fn a_registered_project_uses_run_and_keeps_the_persons_first_note_once() {
    let (_root, state, _, _) = backend().await;
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let request = note("start-project", json!({"kind":"project","projectId":"child-result-project"}));
    let sent = start(&state, request.clone()).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(sent["receipt"]["plan"]["request"]["agentName"], "write-release-notes");
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["receipt"], sent["receipt"]);
    assert_eq!(again["conversation"], sent["conversation"]);
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["body"], "Write release notes");
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None).await.unwrap();
    assert_eq!(kept[0]["author"], json!(opened.person));
    assert!(opened.pending(&home, None, 20).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_nested_plain_folder_is_registered_exactly_when_sent() {
    let (root, state, _, _) = backend().await;
    let selected = root.path().join("chosen/nested");
    fs::create_dir_all(&selected).unwrap();
    register_project(&state.projects_catalog_path, "outer".into(), "Outer".into(),
        root.path().canonicalize().unwrap().to_str().unwrap().into()).unwrap();
    let mut request = note("start-folder", json!({"kind":"folder","path":selected}));
    request["prepareOnly"] = json!(true);
    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["place"]["path"], json!(selected.canonicalize().unwrap()));
    assert_ne!(sent["place"]["projectId"], "outer");
    assert!(!selected.join(".git").exists());
    assert_eq!(projects_catalog(&state).await.unwrap().projections().len(), 2);
}

#[tokio::test]
async fn no_project_owns_a_folder_without_registering_a_project_or_repository() {
    let (_root, state, _, _) = backend().await;
    let sent = start(&state, note("start-alone", json!({"kind":"no_project"}))).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(sent["place"]["kind"], "no_project");
    let agent = sent["receipt"]["plan"]["agentId"].as_str().unwrap();
    let directory = state.agent_directory_root.join(agent);
    assert_eq!(sent["place"]["path"], json!(directory));
    assert!(directory.is_dir());
    assert!(!directory.join(".git").exists());
    assert!(projects_catalog(&state).await.unwrap().projections().is_empty());
    assert!(sent.get("presentationProject").is_none());
    let raw = sent["receipt"].clone();
    let read: dure_app::AgentSpawnJournalReceiptV1 = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), raw, "the existing receipt reader accepts the unchanged plan shape");
}

#[tokio::test]
async fn names_are_reserved_by_the_backend_before_an_agent_launches() {
    let (_root, state, _, _) = backend().await;
    let mut first = note("first-name", json!({"kind":"no_project"}));
    first["prepareOnly"] = json!(true);
    let mut second = first.clone();
    second["idempotencyKey"] = json!("second-name");
    let (first, second) = tokio::join!(start(&state, first), start(&state, second));
    let names = [first.unwrap(), second.unwrap()].map(|result| result["receipt"]["plan"]["request"]["agentName"].as_str().unwrap().to_owned());
    assert_eq!(names.into_iter().collect::<BTreeSet<_>>(), BTreeSet::from(["write-release-notes".into(), "write-release-notes-2".into()]));
}

#[tokio::test]
async fn an_older_peer_refuses_the_new_capability_before_any_effect() {
    let (_root, mut state, _, _) = backend().await;
    state.descriptor.capabilities.retain(|capability| capability != agent_start::CAPABILITY);
    let refused = start(&state, note("old-peer", json!({"kind":"no_project"}))).await.unwrap_err();
    assert!(refused.code.contains("capabil"), "{refused:?}");
    assert!(!state.agent_directory_root.exists());
}

#[tokio::test]
async fn restart_between_the_first_note_and_launch_reuses_one_delivery_and_one_message() {
    let (_root, state, launcher, _) = backend().await;
    let request = note("restart-first-note", json!({"kind":"no_project"}));
    let mut prepare = request.clone();
    prepare["prepareOnly"] = json!(true);
    let planned = start(&state, prepare).await.unwrap();
    assert!(launcher.requests().is_empty());
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None).await.unwrap();
    assert!(opened.pending(&home, None, 20).await.unwrap().is_empty(), "the personal route cannot double-deliver the launch note");
    drop(opened);
    state.phone_hub.shutdown().await;
    let (mut reopened, launcher) = reopen_fixture_service_state(&state, &state.descriptor.database_path).await;
    make_fixture_mutation_authority(&mut reopened);
    launcher.outcomes.lock().unwrap().push_back(LaunchOutcome::Succeed);
    reopened.phone_hub.host(Weak::new()).await.unwrap();
    let sent = start(&reopened, request.clone()).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert_eq!(sent["conversation"], planned["conversation"]);
    let again = start(&reopened, request).await.unwrap();
    assert_eq!(again["receipt"], sent["receipt"]);
    assert_eq!(launcher.requests().len(), 1, "one runtime launch after recovery");
    assert_eq!(messages(&reopened, sent["conversation"]["conversation"].clone()).await.len(), 1);
    let status = show_agent_spawn(&reopened, serde_json::from_value(json!({
        "schemaVersion":1,"idempotencyKey":"restart-first-note","includeStart":true
    })).unwrap()).await.unwrap();
    assert_eq!(status["conversation"], sent["conversation"]);
    assert_eq!(status["place"], sent["place"]);
}
