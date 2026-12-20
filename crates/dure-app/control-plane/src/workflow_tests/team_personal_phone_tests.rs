//! What this backend's agents say to the person, as the person's phones read
//! and answer it (#2824).

use super::team_personal_tests::{add, command, latest, notes, post, query, switch};
use super::*;
use crate::phone_hub::test_support::{held, personal_phones};
use dure_hub_protocol::watch::{Change, Changes as _};
use dure_phone_hub::agent_chat::BackendFailure;
use dure_phone_hub::permission::{Asks, PhonePermission};
use dure_phone_hub::personal::PersonalBackend;
use dure_team::host::Command;
use dure_team::id::ResourceId;

const AGENT: &str = "agent-login";
const SOON: Duration = Duration::from_secs(10);

/// The backend, hosting, with one agent in a conversation with its person.
struct Backend {
    _root: TempDir,
    state: Arc<ServiceState>,
    phones: Arc<dyn PersonalBackend>,
    conversation: ResourceId,
}

async fn backend() -> Backend {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let hosted = state.phone_hub.host(Arc::downgrade(&state)).await;
    hosted.unwrap();
    switch(&state, true).await;
    known_agent(&state, AGENT, "project-one").await;
    let conversation = notes(&state).await;
    add(&state, AGENT, &conversation).await;
    Backend {
        phones: Arc::new(personal_phones(&state).await),
        _root: root,
        state,
        conversation,
    }
}

impl Backend {
    /// What a phone is answered: one that writes while `permission` holds, or
    /// one that only reads.
    async fn ask(
        &self,
        operation: &'static str,
        body: Value,
        permission: Option<PhonePermission>,
    ) -> Result<Value, BackendFailure> {
        let phones = Arc::clone(&self.phones);
        let asking = move || {
            let asks = permission.as_ref().map_or(Asks::Reads, Asks::Writes);
            phones.request(operation, body, SOON, asks)
        };
        tokio::task::spawn_blocking(asking).await.unwrap()
    }

    async fn read(&self) -> Result<Value, BackendFailure> {
        let query = json!({ "schemaVersion": 1, "query": latest(&self.conversation) });
        self.ask("team.personal_query", query, None).await
    }

    async fn write(
        &self,
        command: &Command,
        permission: PhonePermission,
    ) -> Result<Value, BackendFailure> {
        let command = json!({ "schemaVersion": 1, "command": command });
        self.ask("team.personal_command", command, Some(permission))
            .await
    }

    async fn agent_says(&self, text: &str, id: &str) {
        let said = command(
            &self.state,
            Some(AGENT),
            &post(&self.conversation, text, id),
        )
        .await;
        assert_eq!(said.unwrap()["reply"]["reply"], "posted");
    }
}

/// A phone reads what the desktop reads, and answers as the person. The same
/// answer sent again is kept once, and a phone that was removed writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_reads_and_answers_as_the_person() {
    let backend = backend().await;
    backend.agent_says("Which one, A or B?", "c-agent-1").await;
    let answer = post(&backend.conversation, "B, please.", "c-phone-1");
    for _ in 0..2 {
        let kept = backend.write(&answer, PhonePermission::always()).await;
        assert_eq!(kept.unwrap()["reply"]["reply"], "posted");
    }
    let late = post(&backend.conversation, "A, then.", "c-phone-2");
    let removed = PhonePermission::told_by(|| false);
    let refused = backend.write(&late, removed).await.unwrap_err();
    assert_eq!(refused.code, "phone_not_paired");

    let read = backend.read().await.unwrap();
    let desktop = query(&backend.state, None, &latest(&backend.conversation)).await;
    assert_eq!(read, desktop.unwrap());
    let messages = read["answer"]["with"]["messages"].as_array().unwrap();
    let said: Vec<_> = messages.iter().map(|message| &message["body"]).collect();
    assert_eq!(said, ["Which one, A or B?", "B, please."], "{read}");
    let status = json!({ "schemaVersion": 1 });
    let status = crate::phone_hub::personal_ops::dispatch(&backend.state, "team.status", &status);
    let person = status.await.unwrap()["personal"]["person"].clone();
    assert_eq!(messages[1]["author"], person, "{read}");
}

/// Whoever turns the hub on or off holds it while its phones are let go. A
/// phone's request is answered meanwhile, so neither waits for the other.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_is_answered_while_the_hub_is_held() {
    let backend = backend().await;
    let _held = held(&backend.state.phone_hub).await;
    backend.read().await.expect("answered");
    let answer = post(&backend.conversation, "B, please.", "c-phone-1");
    let kept = backend.write(&answer, PhonePermission::always()).await;
    assert_eq!(kept.unwrap()["reply"]["reply"], "posted");
}

/// A phone's watch tells of a message, and of one read on the computer, which
/// the list counts. It ends with the workspace.
#[tokio::test(flavor = "multi_thread")]
async fn a_phones_watch_tells_what_was_said_and_read() {
    let backend = backend().await;
    let phones = Arc::clone(&backend.phones);
    let watching = tokio::task::spawn_blocking(move || phones.changes(SOON));
    let mut changes = Some(watching.await.unwrap().expect("a watch"));
    let mut next = async |wait: Duration| {
        let watched = changes.take().expect("the watch");
        let waiting = tokio::task::spawn_blocking(move || (watched.next(wait), watched));
        let (change, watched) = waiting.await.unwrap();
        changes = Some(watched);
        change
    };
    assert_eq!(next(Duration::from_millis(200)).await, Change::Silent);

    backend.agent_says("Which one, A or B?", "c-agent-1").await;
    assert_eq!(next(SOON).await, Change::Changed);
    assert_eq!(next(Duration::from_millis(200)).await, Change::Silent);

    let read = Command::MarkRead {
        conversation: backend.conversation.clone(),
        seq: 1,
    };
    command(&backend.state, None, &read).await.unwrap();
    assert_eq!(next(SOON).await, Change::Changed);

    backend.state.phone_hub.shutdown().await;
    assert_eq!(next(SOON).await, Change::Ended);
}
