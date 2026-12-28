//! Values the app kept for a project (#4625), as the backend holds them.
use super::offers::{direct, offer};
use super::timed_offers::attempt;
use super::until::{closed_workspace_db, system_now};
use super::*;
use std::time::Duration;

const ENTRY: &str = "0123456789abcdef0123456789abcdef";
const NEWER: &str = "fedcba9876543210fedcba9876543210";

async fn app(state: &ServiceState, body: Value) -> Result<Value, BackendDispatchError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let with = [personal_secret::KEPT.to_owned()];
    personal_secret::dispatch(state, None, &body, &format!("kept-{id}"), &with).await
}

/// Whether the lead's command is given the value; without one it asks.
async fn gets(state: &ServiceState, command: &str) -> bool {
    let answer = attempt(state, command).await;
    answer.is_ok_and(|answer| answer["value"] == MARKER)
}

/// Puts the agents' workspace in `folder`, as moving them there does.
async fn move_to(state: &ServiceState, folder: &Path) -> String {
    let id = WorkspaceIdV1::new("lookup-workspace").unwrap();
    let mut workspace = state.store.workspace(&id).await.unwrap().unwrap();
    std::fs::create_dir_all(folder).unwrap();
    workspace.root_path = folder.to_str().unwrap().into();
    workspace.updated_at_ms += 1;
    state.store.upsert_workspace(&workspace).await.unwrap();
    let folder = std::fs::canonicalize(folder).unwrap();
    folder.to_str().unwrap().to_owned()
}

async fn in_a_project() -> (TempDir, Arc<ServiceState>, String) {
    let (root, state) = setup().await;
    let now = system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    state.phone_hub.secrets.test().elapsed = Some(Duration::from_secs(10));
    let project = move_to(&state, &root.path().join("site")).await;
    (root, state, project)
}

fn from(mut body: Value, project: &str, entry: &str) -> Value {
    body["kept"] = json!({"project": project, "entry": entry});
    body
}

fn until(mut body: Value, action: &str) -> Value {
    body[action]["deadlineMs"] = json!(system_now() + 3_600_000);
    body
}

fn end(entry: &str) -> Value {
    json!({"schemaVersion":1,"endKept":entry})
}

#[tokio::test(flavor = "multi_thread")]
async fn the_backend_names_the_agents_project_and_only_when_asked() {
    let (_root, state, project) = in_a_project().await;
    let card = asked(&state).await;
    let ahead = direct(&state, LEAD).await;
    for target in [
        json!({"conversation":card["conversation"],"seq":card["seq"]}),
        ahead,
    ] {
        let plain = json!({"schemaVersion":1,"preview":target});
        let told = app(&state, plain.clone()).await.unwrap();
        assert!(told["ready"] == true && told.get("project").is_none());
        let mut asks = plain;
        asks["kept"] = json!({});
        assert_eq!(app(&state, asks.clone()).await.unwrap()["project"], project);
        // A client from before it can't ask.
        assert!(secret(&state, None, asks).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_is_one_release_and_a_value_given_ahead_until_is_repeated() {
    let (_root, state, project) = in_a_project().await;
    let card = asked(&state).await;
    let body = until(give(&card, MARKER), "give");
    let given = app(&state, from(body, &project, ENTRY)).await.unwrap();
    assert_eq!(given["given"]["state"], "held");
    assert!(!given.to_string().contains(ENTRY));
    let used = attempt(&state, "npm publish").await.unwrap();
    assert!(used["value"] == MARKER && !used.to_string().contains(ENTRY));
    let again = attempt(&state, "npm publish --tag next").await.unwrap();
    assert!(again["value"].is_null() && again["asked"].is_object());

    let (_root, state, project) = in_a_project().await;
    let target = direct(&state, LEAD).await;
    let body = until(offer(&target, "npm token"), "sendFirst");
    let accepted = app(&state, from(body, &project, ENTRY)).await.unwrap();
    assert!(accepted["accepted"]["seq"].is_u64());
    assert!(gets(&state, "npm publish").await);
    assert!(gets(&state, "npm publish --tag next").await);
    let back = json!({"schemaVersion":1,"takeBack":{
        "conversation":target["conversation"],"seq":accepted["accepted"]["seq"]}});
    assert_eq!(app(&state, back).await.unwrap()["takenBack"], true);
    assert!(!gets(&state, "npm publish").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_an_entry_ends_all_of_it_and_refuses_a_late_give() {
    let (_root, state, project) = in_a_project().await;
    let lead = direct(&state, LEAD).await;
    let other = direct(&state, OTHER).await;
    let ahead = |target: &Value, label: &str| until(offer(target, label), "sendFirst");
    for (target, label, entry) in [
        (&lead, "npm token", ENTRY),
        (&other, "npm token", ENTRY),
        (&lead, "another", NEWER),
    ] {
        let body = from(ahead(target, label), &project, entry);
        assert!(app(&state, body).await.unwrap()["accepted"].is_object());
    }
    assert!(gets(&state, "npm publish").await);
    for _ in 0..2 {
        assert_eq!(app(&state, end(ENTRY)).await.unwrap()["ended"], true);
    }
    assert!(!gets(&state, "npm publish").await);
    let mut kept = run(LEAD, "NPM_TOKEN", "npm publish", "/work/site");
    kept["run"]["label"] = json!("another");
    let with = [
        personal_secret::SEND_FIRST.to_owned(),
        personal_secret::RELEASE_ONCE.to_owned(),
        personal_secret::SEND_FIRST_UNTIL.to_owned(),
    ];
    let peer = made_up(300);
    let still = personal_secret::dispatch(&state, Some(&peer), &kept, "still", &with).await;
    assert!(still.unwrap()["value"] == MARKER);

    let late = from(ahead(&lead, "late"), &project, ENTRY);
    assert!(app(&state, late).await.unwrap()["refused"].is_object());
    let fresh = from(ahead(&lead, "fresh"), &project, NEWER);
    assert!(app(&state, fresh).await.unwrap()["accepted"].is_object());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_ended_during_a_give_or_a_release_delivers_nothing() {
    let (_root, state, project) = in_a_project().await;
    let target = direct(&state, LEAD).await;
    let pause = Arc::new(tokio::sync::Barrier::new(2));
    state.phone_hub.secrets.test().pause_give = Some(pause.clone());
    let ends = async {
        pause.wait().await;
        app(&state, end(ENTRY)).await.unwrap();
        pause.wait().await;
    };
    let body = from(offer(&target, "npm token"), &project, ENTRY);
    let (given, ()) = tokio::join!(app(&state, body), ends);
    assert!(given.unwrap()["accepted"].is_null());

    let body = until(offer(&target, "npm token"), "sendFirst");
    let body = from(body, &project, NEWER);
    assert!(app(&state, body).await.unwrap()["accepted"].is_object());
    state.phone_hub.secrets.test().pause_use = Some(pause.clone());
    let ends = async {
        pause.wait().await;
        app(&state, end(NEWER)).await.unwrap();
        pause.wait().await;
    };
    let (used, ()) = tokio::join!(gets(&state, "npm publish"), ends);
    assert!(!used);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_gives_at_once_are_one_release() {
    let (_root, state, project) = in_a_project().await;
    let card = asked(&state).await;
    let press = || app(&state, from(give(&card, MARKER), &project, ENTRY));
    let (first, second) = tokio::join!(press(), press());
    let given = [first, second]
        .into_iter()
        .flatten()
        .filter(|answer| answer["given"].is_object());
    assert_eq!(given.count(), 1);
    assert!(gets(&state, "npm publish").await);
    assert!(!gets(&state, "npm publish").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_moved_to_another_project_is_given_nothing() {
    let (root, state, project) = in_a_project().await;
    let card = asked(&state).await;
    let target = direct(&state, LEAD).await;
    let moved = move_to(&state, &root.path().join("elsewhere")).await;
    for body in [give(&card, MARKER), offer(&target, "ahead")] {
        let refused = app(&state, from(body, &project, ENTRY)).await.unwrap();
        assert_eq!(refused["refused"]["refused"], "secret.target_unavailable");
    }
    // One that could not be kept goes only where the person meant it to.
    let mut unkept = give(&card, MARKER);
    unkept["kept"] = json!({"project": project});
    let refused = app(&state, unkept).await.unwrap();
    assert_eq!(refused["refused"]["refused"], "secret.target_unavailable");
    let mut unkept = offer(&target, "not kept");
    unkept["kept"] = json!({"project": moved});
    assert!(app(&state, unkept).await.unwrap()["accepted"].is_object());
    // The card is still open, for a value of the project it is in now.
    let body = from(give(&card, MARKER), &moved, ENTRY);
    assert!(app(&state, body).await.unwrap()["given"].is_object());
}

#[tokio::test(flavor = "multi_thread")]
async fn neither_the_entry_nor_the_value_is_written_down() {
    let (root, state, project) = in_a_project().await;
    let target = direct(&state, LEAD).await;
    let body = until(offer(&target, "npm token"), "sendFirst");
    app(&state, from(body, &project, ENTRY)).await.unwrap();
    assert!(gets(&state, "npm publish").await);
    app(&state, end(ENTRY)).await.unwrap();
    closed_workspace_db(&state).await;
    let mut folders = vec![root.path().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).unwrap().flatten() {
            if item.file_type().unwrap().is_dir() {
                folders.push(item.path());
            } else if let Ok(bytes) = std::fs::read(item.path()) {
                for marker in [MARKER, ENTRY] {
                    let found = bytes
                        .windows(marker.len())
                        .any(|at| at == marker.as_bytes());
                    assert!(!found, "{}", item.path().display());
                }
            }
        }
    }
}
