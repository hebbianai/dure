//! The agent doesn't get a message its person deleted (#3633), in one test:
//! every place that keeps a message's words on their way to an agent, with
//! the message deleted there, and what the agent is given after it.
//!
//! The places are not a list kept by hand. Each case brings a message with
//! a word that nothing else writes ([`WORD`]) to one place, and the test reads
//! every table of every database under the backend's folder for that word.
//! What it finds must be in [`PLACES`], and what is in [`PLACES`] must be
//! found: a table or column that newly keeps a message's words fails here
//! until it has a line, beside the case that shows what its agent is given.
//!
//! Each case runs twice. Without the delete the agent must be given the
//! word by every way the case names, which shows that the place is on the
//! way to the agent. With the delete no way may give it.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;

use dure_app::{AgentQueuedTurnStore as _, AgentRecoveryStore as _, ProviderRecoveryStore as _};
use futures_util::FutureExt as _;

use super::*;
use crate::agent_conversation::continuation;
use crate::workflow_tests::inbox_digest_tests::worker_read;
use crate::workflow_tests::team_personal_route_tests::{Mentioned, Turns, counted};

/// A word that only the person's message holds.
const WORD: &str = "saffronkite";

/// The ways an agent is given a message again, or for the first time.
const NEXT_TURN: &str = "the next turn";
const RETRY: &str = "Retry on the failed turn";
const RECOVERY: &str = "the recovery of the failed turn";
const INBOX: &str = "the inbox's read";

/// The cases, each with the ways that give its message to the agent while
/// the message stands.
const CASES: &[(&str, &[&str])] = &[
    ("it waits in the queue", &[NEXT_TURN]),
    ("a turn took it and was cut", &[NEXT_TURN]),
    ("it waits again under a second ID", &[NEXT_TURN]),
    ("a turn took it with another and was cut", &[NEXT_TURN]),
    ("the notice of a cut waits with it", &[NEXT_TURN]),
    ("the turn that took it failed", &[RETRY, RECOVERY]),
    ("it is in a terminal agent's inbox", &[INBOX]),
];

/// Every table and column that keeps a message's words in one of the cases,
/// as "database: table.column".
const PLACES: &[&str] = &[];

/// What one case found.
struct Seen {
    /// Where the word was kept, when the message was deleted and at the end.
    kept: BTreeSet<String>,
    /// What the agent was given after the delete, or is given next, by way.
    given: Vec<(&'static str, String)>,
}

#[tokio::test]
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
        "it waits in the queue" => {
            let (listed, seq) = written().await;
            after(listed, seq, deleted, false).await
        }
        "a turn took it and was cut" => {
            let (listed, seq) = written().await;
            turn_takes(&listed).await;
            after(listed, seq, deleted, true).await
        }
        "it waits again under a second ID" => {
            let (listed, seq) = written().await;
            turn_takes(&listed).await;
            turn_is_cut(&listed).await;
            after(listed, seq, deleted, false).await
        }
        "a turn took it with another and was cut" => {
            let (listed, seq) = written().await;
            write(&listed, "and is the build green?", "other").await;
            turn_takes(&listed).await;
            after(listed, seq, deleted, true).await
        }
        "the notice of a cut waits with it" => {
            let (listed, seq) = written().await;
            write(&listed, "and is the build green?", "other").await;
            turn_takes(&listed).await;
            turn_is_cut(&listed).await;
            tell_the_cut(&listed).await;
            after(listed, seq, deleted, false).await
        }
        "the turn that took it failed" => failed_turn(deleted).await,
        "it is in a terminal agent's inbox" => terminal_inbox(deleted).await,
        other => unreachable!("{other}"),
    }
}

/// The person's direct conversation with a Chat agent whose turn takes
/// nothing in its middle, and their message there, which waits in the
/// agent's queue: its place in the conversation.
async fn written() -> (Listed, u64) {
    let listed = Listed::working().await;
    let seq = write(&listed, &format!("{WORD}, please"), "word").await;
    (listed, seq)
}

/// The person writes `text`, and the route hands it on: its place.
async fn write(listed: &Listed, text: &str, id: &str) -> u64 {
    let chat = &listed.chat;
    let post = personal::post(&listed.dm, text, id);
    personal::command(&chat.state, None, &post).await.unwrap();
    pass(
        &chat.state,
        &listed.opened,
        &mut Route::default(),
        &Runtimes,
    )
    .await
    .unwrap();
    listed.newest().await
}

/// The running turn takes what waits, as a provider that steers does.
async fn turn_takes(listed: &Listed) {
    let chat = &listed.chat;
    let binding = chat.page().await.binding;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    for _ in 0..4 {
        let taken = chat.state.agent_conversations.start_queued_turn(&binding);
        if !matches!(taken.await, Ok(Some(_))) {
            break;
        }
    }
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
}

/// The provider ends in the middle of its turn, and another takes its place.
async fn turn_is_cut(listed: &Listed) {
    let chat = &listed.chat;
    let binding = chat.page().await.binding;
    replace_runtime(&chat.state, &binding, chat.provider.clone()).await;
}

/// One step of Dure's loop for the agent while its provider takes nothing:
/// a cut that is still to be told is queued as its notice.
async fn tell_the_cut(listed: &Listed) {
    let chat = &listed.chat;
    let agent = &chat.conversation.binding.agent_id;
    let _ = continuation::advance(&chat.state, agent, None).await;
}

/// Dure goes on: the steps its loop takes for the agent, with a provider
/// that takes what it is given.
async fn dure_goes_on(listed: &Listed) {
    let chat = &listed.chat;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    let agent = &chat.conversation.binding.agent_id;
    for _ in 0..4 {
        let _ = continuation::advance(&chat.state, agent, None).await;
    }
}

/// The rest of a Chat agent's case: the person deletes message `seq`
/// when `deleted`, the turn is cut when `cut`, and Dure goes on.
async fn after(listed: Listed, seq: u64, deleted: bool, cut: bool) -> Seen {
    let root = listed.chat._root.path().to_owned();
    let mut kept = places(&root).await;
    let heard = listed.chat.provider.heard().len();
    if deleted {
        listed.delete(seq).await;
    }
    if cut {
        turn_is_cut(&listed).await;
    }
    dure_goes_on(&listed).await;
    kept.extend(places(&root).await);
    let given = given(&listed, heard).await;
    Seen { kept, given }
}

/// What a Chat agent was given since its provider had heard `heard` inputs,
/// and what it is given next: what waits in its queue, and a cut that is
/// still to be told. What Retry on a failed turn sends is the message its
/// failure names.
async fn given(listed: &Listed, heard: usize) -> Vec<(&'static str, String)> {
    let chat = &listed.chat;
    let (store, page) = (&chat.state.store, chat.page().await);
    let session = &page.binding.interaction_session_id;
    let mut given: Vec<(&'static str, String)> = Vec::new();
    for input in &chat.provider.heard()[heard..] {
        given.push((NEXT_TURN, input.clone()));
    }
    let waits = store.read_queued_agent_turns(session, 0).await.unwrap();
    for input in waits.inputs {
        let kept = store.inspect_agent_input(session, &input.client_message_id);
        if let Some(kept) = kept.await.unwrap() {
            given.push((NEXT_TURN, kept.intent().input.clone()));
        }
    }
    let told = continuation::cut_turn::cut_to_tell(store, &page.binding, now_ms().unwrap());
    if let Ok(Some(cut)) = told.await {
        given.push((NEXT_TURN, format!("{cut:?}")));
    }
    if let Some(input) = page.latest_failure.and_then(|failure| failure.user_input) {
        given.push((RETRY, input));
    }
    given
}

/// The turn that took the message fails at a usage limit, and Dure waits
/// for the reset to continue it. What Retry sends is read from the failure,
/// and what the recovery gives at the reset from the turn it prepares then.
async fn failed_turn(deleted: bool) -> Seen {
    let (mut listed, seq) = written().await;
    let queue = listed.chat.queue().await;
    turn_takes(&listed).await;
    let root = listed.chat._root.path().to_owned();
    let binding = listed.chat.page().await.binding;
    let store = Arc::clone(&listed.chat.state.store);
    let id = AgentClientMessageIdV1::new(&queue[0]).unwrap();
    let taken = store.agent_input_effect(&binding.interaction_session_id, &id);
    let taken = taken.await.unwrap().unwrap().intent;
    let at = listed.chat.conversation.at_ms();
    // Continuing after a reset is on since before the turn failed.
    let policy = dure_app::ProviderRecoveryPolicyPutV1 {
        schema_version: 1,
        provider_id: binding.provider_id.clone(),
        expected_revision: 0,
        idempotency_key: "continue-after-reset".into(),
        enabled: false,
        accounts: Vec::new(),
        continue_after_reset: true,
        groups: Vec::new(),
        go_on_with: None,
        terminals_go_on_with: None,
    };
    store
        .put_provider_recovery_policy(&policy, at)
        .await
        .unwrap();
    let row = |item: &str, of_turn: bool, body| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(item).unwrap(),
            turn_id: of_turn.then(|| taken.turn_id.clone()),
            client_message_id: Some(id.clone()),
            provider_message_id: None,
            body,
            created_at_ms: at + 1,
        },
    };
    let rows = vec![
        row(
            "word-taken",
            true,
            dure_app::AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown: taken.input.clone(),
            },
        ),
        row(
            "word-reset",
            false,
            dure_app::AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                value: json!({ "resetsAtMs": at + 10_000 }),
            },
        ),
        row(
            "word-failed",
            true,
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some("usage_limit".into()),
            },
        ),
    ];
    listed
        .chat
        .conversation
        .commit(&listed.chat.state, rows)
        .await;
    let waits = store.prepare_agent_recovery(&binding.agent_id, at + 2, None);
    let waits = waits
        .await
        .unwrap()
        .and_then(dure_app::AgentRecoveryAttemptV1::into_conversation);

    let mut kept = places(&root).await;
    let heard = listed.chat.provider.heard().len();
    if deleted {
        listed.delete(seq).await;
    }
    let mut given = given(&listed, heard).await;
    if let Some(waits) = waits
        && let Some(reset) = waits.resume_at_ms
    {
        let sent = store.prepare_agent_recovery_turn(&waits.attempt_id, reset);
        if let Some(sent) = sent.await.unwrap() {
            given.push((RECOVERY, sent.intent.input));
        }
    }
    kept.extend(places(&root).await);
    Seen { kept, given }
}

/// A terminal agent has the message in its inbox and has not read it yet.
/// What it is given is what its inbox's read answers, and the words it is
/// woken with.
async fn terminal_inbox(deleted: bool) -> Seen {
    let mentioned = Mentioned::start().await;
    let root = mentioned._root.path().to_owned();
    let (seq, _) = mentioned.mention(&format!("{WORD}, please"), "word").await;
    let turns = Turns::new(counted(0, false));
    mentioned.pass(&mut Route::default(), &turns).await;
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
    let start = json!(0);
    let read = worker_read(
        &mentioned.state,
        &mentioned.context,
        "word-read",
        &start,
        128,
        None,
    );
    let read = read.await.to_string();
    let woken = format!("{:?}", mentioned.wakes.requests());
    kept.extend(places(&root).await);
    let given = vec![(INBOX, read), (INBOX, woken)];
    Seen { kept, given }
}

/// Every table and column of every database under `root` that holds the
/// word now, as "database: table.column". Each database is read from a copy
/// of its file and of what it has written ahead: the backend keeps some of
/// its databases to itself, and the copy takes no lock of theirs.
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
            let database = path.strip_prefix(root).unwrap().display().to_string();
            let copy = copies.path().join("copy.sqlite");
            let beside = |file: &Path, end: &str| {
                std::path::PathBuf::from(format!("{}{end}", file.display()))
            };
            for end in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(beside(&copy, end));
            }
            std::fs::copy(&path, &copy).unwrap();
            if beside(&path, "-wal").exists() {
                std::fs::copy(beside(&path, "-wal"), beside(&copy, "-wal")).unwrap();
            }
            let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&copy);
            let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
            let tables: Vec<String> =
                sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            for table in tables {
                let columns: Vec<String> =
                    sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
                        .bind(&table)
                        .fetch_all(&pool)
                        .await
                        .unwrap();
                for column in columns {
                    let holds = format!(
                        "SELECT EXISTS (SELECT 1 FROM \"{table}\" \
                         WHERE instr(CAST(\"{column}\" AS TEXT), ?1) > 0)"
                    );
                    // The names are the database's own.
                    let holds: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(holds))
                        .bind(WORD)
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                    if holds != 0 {
                        found.insert(format!("{database}: {table}.{column}"));
                    }
                }
            }
            pool.close().await;
        }
    }
    found
}
