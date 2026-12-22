use std::path::Path;

use super::*;
use crate::folder_questions::{DECLINED, LIST, SETTLE, WAITING};
use crate::provider_credential_profile::{
    NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
    ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
};

/// A provider record that trusts every folder or none.
struct Trust {
    given: Arc<AtomicBool>,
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

    fn workspace_trusted(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _workspace: &Path,
    ) -> Result<bool, &'static str> {
        Ok(self.given.load(Ordering::SeqCst))
    }
}

/// A backend whose Claude trusts nothing yet, and the folder to start in.
async fn untrusting() -> (TempDir, ServiceState, FakeLauncher, Arc<AtomicBool>, String) {
    let (root, mut state, launcher, _) = backend().await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    let given = Arc::new(AtomicBool::new(false));
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(Trust {
            given: Arc::clone(&given),
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
        }),
    ));
    let folder = root.path().join("elsewhere/a folder");
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap().to_str().unwrap().to_string();
    (root, state, launcher, given, folder)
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
async fn a_start_waits_only_where_an_app_can_ask() {
    let (_root, state, launcher, _, folder) = untrusting().await;
    // Reading the questions, as an Agent can, is no app that asks them.
    assert!(questions(&state).await.is_empty());
    start(&state, claude("nobody-to-ask", &folder))
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 1);
    assert!(questions(&state).await.is_empty());
}

#[tokio::test]
async fn a_start_in_an_untrusted_folder_waits_until_the_folder_is_trusted() {
    let (_root, mut state, launcher, given, folder) = untrusting().await;
    let mut changes = state.folder_questions.shown().feed();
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
    let same = settle(&state, &asked[0], "go_on").await.unwrap();
    assert_eq!(same["receipt"]["recovery"]["error_code"], WAITING);
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["receipt"]["recovery"]["error_code"], WAITING);
    assert!(launcher.requests().is_empty());
    assert_eq!(questions(&state).await, asked);

    given.store(true, Ordering::SeqCst);
    let mut changes = state.folder_questions.shown().feed();
    let started = settle(&state, &asked[0], "go_on").await.unwrap();
    assert_eq!(started["receipt"]["state"], "succeeded", "{started}");
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(launcher.requests()[0].working_directory, folder);
    assert!(changes.queued().is_some(), "the app hears it is answered");
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
    let gone = settle(&state, &asked[0], "go_on").await.unwrap_err();
    assert_eq!(gone.code, "agent_spawn_operation_not_found");
}

#[tokio::test]
async fn dont_trust_ends_only_that_start() {
    let (_root, state, launcher, _, folder) = untrusting().await;
    state.folder_questions.shown();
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
