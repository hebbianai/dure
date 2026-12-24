//! A delegated worker waits for the same question as any start (#3460).

use super::*;

fn delegation() -> DelegateOnceRequestV1 {
    let mut request = super::super::super::request();
    request.provider_id = ProviderIdV1::new("claude").unwrap();
    request
}

async fn delegate(state: &ServiceState) -> Value {
    delegate_once(state, delegation()).await.unwrap()
}

fn row(answer: &Value) -> OperationIdV1 {
    OperationIdV1::new(answer["receipt"]["dispatchId"].as_str().unwrap()).unwrap()
}

async fn stored(state: &ServiceState) -> DelegateOnceReceiptV1 {
    let key = delegation().idempotency_key;
    let receipt = state.store.delegate_once_receipt(&key).await.unwrap();
    receipt.unwrap()
}

#[tokio::test]
async fn a_delegated_worker_waits_until_its_folder_is_trusted() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let _here = state.folder_questions.answering_here();
    let waiting = delegate(state).await;
    assert_eq!(waiting["receipt"]["status"], "starting", "{waiting}");
    assert!(on.launcher.requests().is_empty());

    let asked = questions(state).await;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["folder"], waiting["waitingForFolderTrust"]);
    assert_eq!(asked[0]["providerId"], "claude");
    assert_eq!(asked[0]["account"], Value::Null);
    assert_eq!(asked[0]["agentName"], delegation().task.summary);
    assert_eq!(asked[0]["parent"], json!({"agentId": "coordinator-1"}));

    // Neither going on nor asking again answers it.
    let same = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(same["receipt"]["status"], "starting", "{same}");
    delegate(state).await;
    assert!(on.launcher.requests().is_empty());
    assert_eq!(questions(state).await, asked);

    on.given.store(true, Ordering::SeqCst);
    let started = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(started["receipt"]["status"], "active", "{started}");
    assert_eq!(on.launcher.requests().len(), 1);
    assert!(questions(state).await.is_empty());
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
    // Whoever delegated reads the same worker.
    assert_eq!(
        delegate(state).await["receipt"]["session"],
        started["receipt"]["session"]
    );
    assert_eq!(on.launcher.requests().len(), 1);
}

#[tokio::test]
async fn a_folder_the_person_does_not_trust_ends_the_delegated_task() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let _here = state.folder_questions.answering_here();
    delegate(state).await;
    let asked = questions(state).await;
    let ended = settle(state, &asked[0], "end").await.unwrap();
    assert_eq!(ended["receipt"]["status"], "start_failed", "{ended}");
    assert_eq!(ended["receipt"]["startErrorCode"], DECLINED);
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
    on.given.store(true, Ordering::SeqCst);
    assert_eq!(delegate(state).await["receipt"]["status"], "start_failed");
    assert!(on.launcher.requests().is_empty());
}

/// Its app signs answers for the server, and none counts for a delegation yet.
#[tokio::test]
async fn a_delegated_worker_does_not_wait_where_no_app_can_answer_for_it() {
    let on = untrusting().await;
    let _app = on.state.folder_questions.changes().feed();
    let started = delegate(&on.state).await;
    assert_eq!(started["receipt"]["status"], "active", "{started}");
    assert_eq!(on.launcher.requests().len(), 1);
}

/// An older backend on the same store knows no such row and deletes it.
#[tokio::test]
async fn a_delegation_whose_question_was_deleted_can_be_sent_again() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let _here = state.folder_questions.answering_here();
    let waiting = delegate(state).await;
    let deleted = state.store.release_agent_start(&row(&waiting)).await;
    assert!(deleted.unwrap());
    assert_eq!(
        stored(state).await.status,
        WorkflowDispatchStateV1::Starting
    );
    delegate(state).await;
    assert_eq!(questions(state).await.len(), 1, "asked again");
    on.given.store(true, Ordering::SeqCst);
    state
        .store
        .release_agent_start(&row(&waiting))
        .await
        .unwrap();
    assert_eq!(delegate(state).await["receipt"]["status"], "active");
}

#[tokio::test]
async fn a_delegation_that_is_not_the_recorded_one_starts_nothing() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let _here = state.folder_questions.answering_here();
    delegate(state).await;
    let asked = questions(state).await;
    let file = on._root.path().join("domain.sqlite");
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(file);
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    let changed = sqlx::query("UPDATE workflow_tasks SET instructions = 'Something else.'");
    assert_eq!(changed.execute(&pool).await.unwrap().rows_affected(), 1);
    on.given.store(true, Ordering::SeqCst);
    settle(state, &asked[0], "go_on").await.unwrap_err();
    assert!(on.launcher.requests().is_empty());
}

/// The path is trusted, but it leads to another folder than the person saw.
#[tokio::test]
async fn a_delegated_worker_asks_again_about_a_folder_that_was_replaced() {
    let on = untrusting().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    let _here = state.folder_questions.answering_here();
    let id = WorkspaceIdV1::new("workspace-1").unwrap();
    let mut workspace = state.store.workspace(&id).await.unwrap().unwrap();
    workspace.root_path = on.folder.clone();
    state.store.upsert_workspace(&workspace).await.unwrap();
    let waiting = delegate(state).await;
    let folder = PathBuf::from(waiting["waitingForFolderTrust"].as_str().unwrap());
    fs::rename(&folder, folder.with_extension("before")).unwrap();
    fs::create_dir(&folder).unwrap();
    on.given.store(true, Ordering::SeqCst);
    let asked = questions(state).await;
    let again = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(again["receipt"]["status"], "starting", "{again}");
    assert!(on.launcher.requests().is_empty());
    let started = settle(state, &asked[0], "go_on").await.unwrap();
    assert_eq!(started["receipt"]["status"], "active", "{started}");
}

/// A row of a later Dure is no start and no delegation.
#[tokio::test]
async fn a_row_of_an_unknown_kind_is_left_alone() {
    let on = untrusting().await;
    let state = &on.state;
    let mut rows = Vec::new();
    for id in ["later.1", "dispatch.short"] {
        let held = dure_app::HeldAgentStartV1 {
            operation_id: OperationIdV1::new(id).unwrap(),
            folder: on.folder.clone(),
            prompt: None,
            held_at_ms: 1,
        };
        state.store.hold_agent_start(&held).await.unwrap();
        rows.push(held);
    }
    crate::folder_questions::forget_ended(state).await.unwrap();
    assert!(questions(state).await.is_empty());
    for held in &rows {
        for outcome in ["go_on", "end"] {
            let question = json!({"operationId": held.operation_id});
            settle(state, &question, outcome).await.unwrap_err();
        }
    }
    rows.sort_by(|a, b| a.operation_id.cmp(&b.operation_id));
    assert_eq!(state.store.held_agent_starts().await.unwrap(), rows);
}
