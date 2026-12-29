//! The agent doesn't get a message its person deleted (#3633), in one test:
//! each place in the backend's databases that keeps a message's words on
//! their way to an agent, with the message deleted there, and what the agent
//! is given after it.
//!
//! The places are not a list kept by hand. Each case brings a message with
//! a word that nothing else writes ([`WORD`]) to one place, and the test reads
//! every table of every database under the backend's folder for that word.
//! What it finds must be in [`PLACES`], and what is in [`PLACES`] must be
//! found: a table or column that newly keeps a message's words in one of
//! these cases fails here until it has a line, beside the case that shows
//! what its agent is given. Words that a Host holds, or that were typed
//! into a terminal, are in no database and past taking back.
//!
//! Each case runs twice. Without the delete the agent must be given the
//! word by every way the case names, which shows that the place is on the
//! way to the agent. With the delete no way may give it.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;

use dure_app::AgentQueuedTurnStore as _;
use futures_util::FutureExt as _;

use super::*;
use crate::agent_conversation::continuation;
use crate::agent_inbox::{InboxMessageIds, withdraw_all};
use crate::workflow_tests::agent_conversation_recovery_tests::{
    headless_chat_fixture, provider_ends,
};
use crate::workflow_tests::child_result_delivery_tests::parent_message;
use crate::workflow_tests::inbox_digest_tests::worker_read;
use crate::workflow_tests::team_personal_route_tests::{Mentioned, Turns, counted};

/// A word that only the person's message holds.
const WORD: &str = "saffronkite";

/// The ways an agent is given a message again, or for the first time.
const NEXT_TURN: &str = "the next turn";
const RETRY: &str = "Retry on the failed turn";
const INBOX: &str = "the inbox's read";

/// The cases, each with the ways that give its message to the agent while
/// the message stands.
const CASES: &[(&str, &[&str])] = &[
    ("it waits in the queue", &[NEXT_TURN]),
    ("a turn holds it when its provider ends", &[NEXT_TURN]),
    (
        "a turn holds it with another when its provider ends",
        &[NEXT_TURN],
    ),
    ("the notice of a cut turn waits with it", &[NEXT_TURN]),
    (
        "the notice of a cut turn waits with it and another",
        &[NEXT_TURN],
    ),
    ("a turn gave it back under a second ID", &[NEXT_TURN]),
    ("a turn holds it and gives it back", &[NEXT_TURN]),
    ("the turn that took it failed", &[RETRY]),
    ("it is in a terminal agent's inbox", &[INBOX]),
    (
        "it waits for a digest in a terminal agent's inbox",
        &[INBOX],
    ),
];

/// Every table and column that keeps a message's words in one of the cases,
/// as "database: table.column".
const PLACES: &[&str] = &[
    // The queue: a message that waits, also under a second ID, and the
    // notice of a cut turn.
    "domain.sqlite: agent_queued_turns.record_json",
    // The conversation: what a failed turn offers for sending again and
    // what its recovery gives.
    "domain.sqlite: agent_timeline_rows.body_json",
    // What a turn took: the recovery's second read.
    "domain.sqlite: agent_turn_effects.intent_json",
    // A terminal agent's inbox, and the request that opened the message
    // there, which answers the same request again and no reader.
    "domain.sqlite: workflow_interactions.record_json",
    "domain.sqlite: workflow_interaction_idempotency.entry_json",
    // Work's own conversation, which the route reads.
    "team/personal/org-*/team.sqlite3: message.body",
];

/// What one case found.
struct Seen {
    /// Where the word was kept, when the message was deleted and at the end.
    kept: BTreeSet<String>,
    /// What the agent was given after the delete, or is given next, by way.
    given: Vec<(&'static str, String)>,
}

#[tokio::test]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn the_agent_is_given_no_deleted_message_from_any_place_that_keeps_one() {
    let mut wrong = Vec::new();
    let mut found = BTreeSet::new();
    for (name, ways) in CASES {
        for deleted in [false, true] {
            let run = std::panic::AssertUnwindSafe(case(name, deleted)).catch_unwind();
            let Ok(seen) = run.await else {
                wrong.push(format!("{name} (deleted: {deleted}): the case did not run"));
                continue;
            };
            let gives: BTreeSet<&str> = seen
                .given
                .iter()
                .filter(|(_, text)| text.contains(WORD))
                .map(|(way, _)| *way)
                .collect();
            eprintln!("{name} (deleted: {deleted}): kept in {:?}", seen.kept);
            eprintln!("{name} (deleted: {deleted}): given {:?}", seen.given);
            let expected: BTreeSet<&str> = if deleted {
                BTreeSet::new()
            } else {
                ways.iter().copied().collect()
            };
            if gives != expected {
                wrong.push(format!(
                    "{name} (deleted: {deleted}): the agent is given the message by {gives:?}, \
                     not by {expected:?}"
                ));
            }
            found.extend(seen.kept);
        }
    }
    let listed: BTreeSet<String> = PLACES.iter().map(|place| (*place).to_owned()).collect();
    for place in found.difference(&listed) {
        wrong.push(format!(
            "{place} keeps a message's words and has no line in PLACES"
        ));
    }
    for place in listed.difference(&found) {
        wrong.push(format!(
            "{place} is in PLACES, and no case keeps a message's words there"
        ));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

async fn case(name: &str, deleted: bool) -> Seen {
    match name {
        "it waits in the queue" => queued(deleted).await,
        "a turn holds it when its provider ends" => cut_turn(deleted, false, false).await,
        "a turn holds it with another when its provider ends" => {
            cut_turn(deleted, true, false).await
        }
        "the notice of a cut turn waits with it" => cut_turn(deleted, false, true).await,
        "the notice of a cut turn waits with it and another" => cut_turn(deleted, true, true).await,
        "a turn gave it back under a second ID" => given_back(deleted, false).await,
        "a turn holds it and gives it back" => given_back(deleted, true).await,
        "the turn that took it failed" => failed_turn(deleted).await,
        "it is in a terminal agent's inbox" => terminal_inbox(deleted).await,
        "it waits for a digest in a terminal agent's inbox" => terminal_digest(deleted).await,
        other => unreachable!("{other}"),
    }
}

/// The person's direct conversation with a Chat agent whose turn takes
/// nothing in its middle, and their message there, which waits in the
/// agent's queue: its place in the conversation.
async fn written() -> (Listed, u64) {
    let listed = Listed::working().await;
    let chat = &listed.chat;
    let post = personal::post(&listed.dm, &format!("{WORD}, please"), "word");
    personal::command(&chat.state, None, &post).await.unwrap();
    pass(
        &chat.state,
        &listed.opened,
        &mut Route::default(),
        &Runtimes,
    )
    .await
    .unwrap();
    let seq = listed.newest().await;
    (listed, seq)
}

/// What Retry on a failed turn sends: the message its failure names.
fn retry(page: dure_app::AgentTimelinePageV1) -> Option<(&'static str, String)> {
    let input = page.latest_failure.and_then(|failure| failure.user_input);
    input.map(|input| (RETRY, input))
}

/// The message waits in the queue of a Chat agent, the person deletes it in
/// Work, and the agent's turn takes what waits.
async fn queued(deleted: bool) -> Seen {
    let (listed, seq) = written().await;
    let chat = &listed.chat;
    let root = chat._root.path().to_owned();
    let mut kept = places(&root).await;
    let heard = chat.provider.heard().len();
    if deleted {
        listed.delete(seq).await;
    }
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let agent = &chat.conversation.binding.agent_id;
    for _ in 0..4 {
        let _ = continuation::advance(&chat.state, agent, None).await;
    }
    kept.extend(places(&root).await);
    let mut given: Vec<(&'static str, String)> = Vec::new();
    for input in &chat.provider.heard()[heard..] {
        given.push((NEXT_TURN, input.clone()));
    }
    given.extend(retry(chat.page().await));
    Seen { kept, given }
}

/// The person's message `id`, as one input of the turn that takes it.
fn input(binding: &AgentInteractionBindingV1, id: &str, text: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("turn-taken").unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: text.into(),
        requested_at_ms: binding.updated_at_ms + 1,
    }
}

/// A turn takes the person's message, as its provider's acknowledgement
/// says: the message begins the turn, or joins it when `joins`.
async fn takes(state: &ServiceState, intent: AgentStartTurnIntentV1, joins: bool) {
    let person = Some(AgentInputOriginV1::Person);
    if joins {
        let joined = state.store.record_agent_steer_intent(&intent, person);
        joined.await.unwrap();
    } else {
        let begun = state.store.record_agent_turn_intent(&intent, person);
        begun.await.unwrap();
    }
    let acknowledged = dure_app::AgentCompleteTurnEffectV1 {
        schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: intent.interaction_session_id,
        runtime: intent.runtime,
        client_message_id: intent.client_message_id,
        state: dure_app::AgentTurnEffectStateV1::Accepted,
        provider_receipt: Some(json!({ "accepted": true })),
        updated_at_ms: intent.requested_at_ms,
    };
    let acknowledged = state.store.complete_agent_turn_effect(&acknowledged);
    acknowledged.await.unwrap();
}

/// The sender of the message deleted it: what Work's delete asks of the
/// agent's side for each delivery (`phone_hub/personal_delivery.rs`).
async fn sender_deletes(state: &ServiceState, binding: &AgentInteractionBindingV1) {
    let ids = InboxMessageIds {
        interaction_id: "message.message-word".into(),
        input_id: "message-word".into(),
    };
    let taken_back = withdraw_all(state, &binding.agent_id, &ids, true);
    taken_back.await.unwrap();
}

/// What waits in the conversation's queue, as the agent is given it next.
async fn waits(state: &ServiceState, binding: &AgentInteractionBindingV1) -> Vec<String> {
    let (store, session) = (&state.store, &binding.interaction_session_id);
    let queue = store.read_queued_agent_turns(session, 0).await.unwrap();
    let mut waits = Vec::new();
    for input in queue.inputs {
        let kept = store.inspect_agent_input(session, &input.client_message_id);
        if let Some(kept) = kept.await.unwrap() {
            waits.push(kept.intent().input.clone());
        }
    }
    waits
}

/// A Chat agent's turn holds the message, with another one when `other`,
/// and its provider ends in the middle of that turn. The relaunch cuts the
/// turn, and Dure gives what the turn held again: the message alone in
/// place of the notice of the cut, or the notice with both. The person
/// deletes the message while the turn holds it, or, when `told`, once that
/// notice waits in the queue.
async fn cut_turn(deleted: bool, other: bool, told: bool) -> Seen {
    let (root, state, binding, runtime, mut loops) = headless_chat_fixture(false).await;
    // Nothing starts what waits by itself: each step of the conversation's
    // loop is taken here.
    let conversation = loops.pop().unwrap();
    conversation.abort();
    let _ = conversation.await;
    let agent = &binding.agent_id;
    let step = async || {
        let _ = continuation::advance(&state, agent, None).await;
    };
    let current = async || {
        let current = state.store.agent_interaction_for_agent(agent).await;
        current.unwrap().unwrap()
    };

    let word = input(&binding, "message-word", &format!("{WORD}, please"));
    takes(&state, word, false).await;
    if other {
        let other = input(&binding, "message-other", "and is the build green?");
        takes(&state, other, true).await;
    }
    let mut kept = places(root.path()).await;
    if deleted && !told {
        sender_deletes(&state, &binding).await;
    }
    provider_ends(&state, &binding, false).await;
    // A step asks for the relaunch that cuts the turn, and one after it
    // queues what the turn held.
    let relaunched = eventually(async || {
        step().await;
        let current = current().await;
        let runs = state.agent_conversation_runtimes.resolve(&current).is_ok();
        let queued = !waits(&state, &current).await.is_empty();
        current.runtime != binding.runtime && runs && (queued || !told)
    })
    .await;
    relaunched.expect("the conversation never came back");
    if told {
        kept.extend(places(root.path()).await);
        if deleted {
            sender_deletes(&state, &binding).await;
        }
    }
    for _ in 0..4 {
        step().await;
    }
    kept.extend(places(root.path()).await);
    let current = current().await;
    let mut given: Vec<(&'static str, String)> = Vec::new();
    for input in runtime.commands.inputs.lock().unwrap().iter() {
        given.push((NEXT_TURN, input.clone()));
    }
    for input in waits(&state, &current).await {
        given.push((NEXT_TURN, input));
    }
    let told = continuation::cut_turn::cut_to_tell(&state.store, &current, now_ms().unwrap());
    if let Ok(Some(cut)) = told.await {
        given.push((NEXT_TURN, format!("{cut:?}")));
    }
    let service = state.agent_conversations.service();
    let page = crate::timeline_bridge_test_support::newest_page(service, &current);
    given.extend(retry(page.await));
    for task in loops {
        task.abort();
    }
    Seen { kept, given }
}

/// A turn that ends without reading a message it took, or whose provider
/// refuses it, gives it back: it waits again under a second ID. The person
/// deletes the message once it waits there, or, when `held`, while the turn
/// still holds it.
async fn given_back(deleted: bool, held: bool) -> Seen {
    let (root, state, binding, runtime, mut loops) = headless_chat_fixture(false).await;
    let conversation = loops.pop().unwrap();
    conversation.abort();
    let _ = conversation.await;

    let word = input(&binding, "message-word", &format!("{WORD}, please"));
    state
        .store
        .record_agent_turn_intent(&word, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    let again = dure_app::refused_steer_queue_id("message-word");
    let again = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new(&again).unwrap(),
        turn_id: AgentTurnIdV1::new(&again).unwrap(),
        ..word.clone()
    };
    let mut kept = places(root.path()).await;
    if deleted && held {
        sender_deletes(&state, &binding).await;
    }
    state
        .store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: word.interaction_session_id,
            runtime: word.runtime,
            client_message_id: word.client_message_id,
            state: dure_app::AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "turn_not_running" })),
            updated_at_ms: word.requested_at_ms,
        })
        .await
        .unwrap();
    state.store.enqueue_agent_turn(&again, None).await.unwrap();
    kept.extend(places(root.path()).await);
    if deleted && !held {
        sender_deletes(&state, &binding).await;
    }
    for _ in 0..4 {
        let _ = continuation::advance(&state, &binding.agent_id, None).await;
    }
    kept.extend(places(root.path()).await);
    let mut given: Vec<(&'static str, String)> = Vec::new();
    for input in runtime.commands.inputs.lock().unwrap().iter() {
        given.push((NEXT_TURN, input.clone()));
    }
    for input in waits(&state, &binding).await {
        given.push((NEXT_TURN, input));
    }
    let service = state.agent_conversations.service();
    let page = crate::timeline_bridge_test_support::newest_page(service, &binding);
    given.extend(retry(page.await));
    for task in loops {
        task.abort();
    }
    Seen { kept, given }
}

/// A turn takes the message, the person deletes it while the turn holds
/// it, and the turn fails at a usage limit (#5119). This provider takes
/// nothing more in the middle of a turn, so what tells the agent that the
/// message was taken back waits, and the failure is still the newest thing
/// in the conversation: what Retry sends is read from it.
///
/// The recovery that continues such a turn at the reset reads the same
/// message from the same rows: the store's own test has that way
/// (`a_recovery_gives_no_message_its_sender_deleted_while_it_waited`), and
/// the failed turn that took a notice with several messages inside it
/// (`a_failed_turn_gives_no_notice_again_that_holds_a_deleted_message`).
async fn failed_turn(deleted: bool) -> Seen {
    let (mut listed, seq) = written().await;
    let queue = listed.chat.queue().await;
    // The running turn takes what waits, as a provider that steers does,
    // and nothing after it.
    let running = listed.chat.page().await.binding;
    let steers = &listed.chat.provider.lacks_steering;
    steers.store(false, Ordering::SeqCst);
    let conversations = &listed.chat.state.agent_conversations;
    let taken = conversations.start_queued_turn(&running);
    taken.await.unwrap().unwrap();
    steers.store(true, Ordering::SeqCst);
    let root = listed.chat._root.path().to_owned();
    let store = Arc::clone(&listed.chat.state.store);
    let id = AgentClientMessageIdV1::new(&queue[0]).unwrap();
    let taken = store.agent_input_effect(&running.interaction_session_id, &id);
    let taken = taken.await.unwrap().unwrap().intent;
    let at = listed.chat.conversation.at_ms();
    let row = |item: &str, body| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(item).unwrap(),
            turn_id: Some(taken.turn_id.clone()),
            client_message_id: Some(id.clone()),
            provider_message_id: None,
            body,
            created_at_ms: at + 1,
        },
    };
    let said = dure_app::AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown: taken.input.clone(),
    };
    let said = vec![row("word-taken", said)];
    let chat = &mut listed.chat;
    chat.conversation.commit(&chat.state, said).await;

    let mut kept = places(&root).await;
    let heard = listed.chat.provider.heard().len();
    if deleted {
        listed.delete(seq).await;
    }
    let failed = dure_app::AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::TurnFailed,
        detail: Some("usage_limit".into()),
    };
    let failed = vec![row("word-failed", failed)];
    let chat = &mut listed.chat;
    chat.conversation.commit(&chat.state, failed).await;

    let mut given: Vec<(&'static str, String)> = Vec::new();
    for input in &listed.chat.provider.heard()[heard..] {
        given.push((NEXT_TURN, input.clone()));
    }
    for input in waits(&listed.chat.state, &running).await {
        given.push((NEXT_TURN, input));
    }
    given.extend(retry(listed.chat.page().await));
    kept.extend(places(&root).await);
    Seen { kept, given }
}

/// A terminal agent has the message in its inbox and was not woken with
/// it: an earlier message woke the agent. It lists its inbox's Events,
/// which gives it no words, and the person deletes the message. What the
/// agent is given is what its inbox answers when it asks for the message.
async fn terminal_inbox(deleted: bool) -> Seen {
    let mentioned = Mentioned::start().await;
    let root = mentioned._root.path().to_owned();
    let turns = Turns::new(counted(0, false));
    let mut route = Route::default();
    mentioned.mention("first, a hello", "hello").await;
    mentioned.pass(&mut route, &turns).await;
    let (seq, id) = mentioned.mention(&format!("{WORD}, please"), "word").await;
    mentioned.pass(&mut route, &turns).await;
    let start = json!(0);
    let listed = worker_read(
        &mentioned.state,
        &mentioned.context,
        "word-listed",
        &start,
        128,
        None,
    );
    listed.await;
    let mut kept = places(&root).await;
    if deleted {
        let delete = dure_team::host::Command::Delete {
            conversation: mentioned.notes.clone(),
            seq,
            signed: None,
        };
        personal::command(&mentioned.state, None, &delete)
            .await
            .unwrap();
        let mut route = mentioned.restart().await;
        mentioned.pass(&mut route, &turns).await;
    }
    let message = mentioned.message_of(&id).await.to_string();
    kept.extend(places(&root).await);
    let given = vec![(INBOX, message)];
    Seen { kept, given }
}

/// A terminal agent holds other agents' messages for a digest. The sender
/// takes one back before the digest fires. What the agent is given is both
/// the digest wake handoff and what its inbox answers when it reads the
/// message.
async fn terminal_digest(deleted: bool) -> Seen {
    let (root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (context, mut body) = prepare_exact_session_message(&state).await;
    crate::inbox_wake_policy::invoke(
        &state,
        crate::inbox_wake_policy::PUT,
        &json!({
            "schemaVersion": 1,
            "agentId": "coordinator-1",
            "batchMs": 60_000,
            "caller": Value::Null,
        }),
        None,
    )
    .await
    .unwrap();
    let now = now_ms().unwrap();
    for (offset, (id, text)) in [
        ("digest-word", format!("{WORD}, please")),
        ("digest-other", "follow-up".to_owned()),
    ]
    .into_iter()
    .enumerate()
    {
        body["idempotencyKey"] = json!(id);
        body["interactionId"] = json!(id);
        body["descriptionMarkdown"] = json!(text);
        body["openedAtMs"] = json!(now + offset as i64);
        body["sender"] = json!({ "label": "worker" });
        invoke_orchestration(
            &state,
            id,
            "interaction.message.open.exact-session",
            body.clone(),
        )
        .await;
    }
    let mut kept = places(root.path()).await;
    if deleted {
        let agent = AgentIdV1::new("coordinator-1").unwrap();
        let ids = InboxMessageIds {
            interaction_id: "digest-word".into(),
            input_id: "digest-word".into(),
        };
        withdraw_all(&state, &agent, &ids, true).await.unwrap();
    }
    crate::interaction_wake::retry_queued_wakes(
        &state,
        now + 60_005,
        &mut std::collections::HashMap::new(),
    )
    .await;
    let mut given: Vec<(&'static str, String)> = deliverer
        .requests()
        .into_iter()
        .map(|request| (INBOX, request.handoff))
        .collect();
    assert_eq!(given.len(), 1);
    if deleted {
        assert!(!given[0].1.contains("2 unread messages"));
    }
    let message = parent_message(&state, &context, "digest-word")
        .await
        .to_string();
    given.push((INBOX, message));
    kept.extend(places(root.path()).await);
    Seen { kept, given }
}

/// Every table and column of every database under `root` that holds the
/// word now, as "database: table.column".
async fn places(root: &Path) -> BTreeSet<String> {
    let copies = TempDir::new().unwrap();
    let mut found = BTreeSet::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let mut head = [0_u8; 16];
            let read = std::fs::File::open(&path).and_then(|mut file| file.read_exact(&mut head));
            if read.is_err() || &head != b"SQLite format 3\0" {
                continue;
            }
            // A personal workspace's folder is named for its organization.
            let database: Vec<String> = path
                .strip_prefix(root)
                .unwrap()
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .map(|part| match part.starts_with("org-") {
                    true => "org-*".to_owned(),
                    false => part,
                })
                .collect();
            let database = database.join("/");
            // The backend may write between the two copies of a database:
            // such a copy does not open, and is taken again.
            let mut tries = 0;
            let held = loop {
                match held_in(&path, copies.path()).await {
                    Ok(held) => break held,
                    Err(_) if tries < 4 => tries += 1,
                    Err(error) => panic!("{database}: {error}"),
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            };
            for column in held {
                found.insert(format!("{database}: {column}"));
            }
        }
    }
    found
}

/// The columns of the database at `path` that hold the word, as
/// "table.column". The database is read from a copy of its file and of what
/// it has written ahead, in `copies`: the backend keeps some of its
/// databases to itself, and the copy takes no lock of theirs.
async fn held_in(
    path: &Path,
    copies: &Path,
) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
    let copy = copies.join("copy.sqlite");
    let beside =
        |file: &Path, end: &str| std::path::PathBuf::from(format!("{}{end}", file.display()));
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(beside(&copy, end));
    }
    std::fs::copy(path, &copy)?;
    if beside(path, "-wal").exists() {
        std::fs::copy(beside(path, "-wal"), beside(&copy, "-wal"))?;
    }
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&copy);
    let pool = sqlx::SqlitePool::connect_with(options).await?;
    let mut held = Vec::new();
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
            .fetch_all(&pool)
            .await?;
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
            .bind(&table)
            .fetch_all(&pool)
            .await?;
        for column in columns {
            let holds = format!(
                "SELECT EXISTS (SELECT 1 FROM \"{table}\" \
                 WHERE instr(CAST(\"{column}\" AS TEXT), ?1) > 0)"
            );
            // The names are the database's own.
            let holds: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(holds))
                .bind(WORD)
                .fetch_one(&pool)
                .await?;
            if holds != 0 {
                held.push(format!("{table}.{column}"));
            }
        }
    }
    pool.close().await;
    Ok(held)
}
