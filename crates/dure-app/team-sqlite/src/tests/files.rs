//! Files (#2651), between a person and their agent in a personal
//! workspace: a file's bytes are kept with its row, carried by a message,
//! fetched through it, and go with it, or a day after they came when no
//! message carries them. The store answers as the in-memory host does
//! throughout.

use std::fs;
use std::path::PathBuf;

use dure_team::file::Received;
use dure_team::host::{Answer, Caller, Command, HostFacts, Query, Refusal, Reply};
use dure_team::id::{AttachmentId, ClientId, PrincipalId, ResourceId};
use dure_team::retention::UNATTACHED_FOR_MS;

use super::kept::{acting, local, own_agent};
use super::support::{Both, NOW, look, post};
use crate::error::StoreError;

/// The beginning of a PNG, and some more.
const PLAN: &[u8] = b"\x89PNG\r\n\x1a\n the plan";

fn folder(both: &Both) -> PathBuf {
    both.directory.path().join("files")
}

/// The files whose bytes are kept, by name.
fn kept(both: &Both) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder(both)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| entry.expect("an entry").file_name())
        .map(|name| name.into_string().expect("a name"))
        .filter(|name| name != "incoming")
        .collect();
    names.sort();
    names
}

/// How many files are on their way in.
fn incoming(both: &Both) -> usize {
    fs::read_dir(folder(both).join("incoming")).map_or(0, Iterator::count)
}

fn uploaded(reply: Result<Reply, Refusal>) -> AttachmentId {
    match reply {
        Ok(Reply::Uploaded { attachment }) => attachment,
        other => panic!("an upload: {other:?}"),
    }
}

/// `files` in a post of `conversation`.
fn post_of(conversation: &ResourceId, body: &str, files: &[&AttachmentId]) -> Command {
    let mut command = post(conversation, None, body);
    if let Command::Post { attachments, .. } = &mut command {
        *attachments = files.iter().map(|file| (*file).clone()).collect();
    }
    command
}

/// Posts `files` as `caller`, and says the message's number.
async fn post_with(
    both: &mut Both,
    caller: &Caller,
    conversation: &ResourceId,
    body: &str,
    files: &[&AttachmentId],
) -> u64 {
    match both.run(caller, &post_of(conversation, body, files)).await {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    }
}

/// What both say of a message and of a member's files.
async fn agree_on(both: &Both, conversation: &ResourceId, seq: u64, member: &PrincipalId) {
    let (at, of) = (conversation.clone(), member.clone());
    let stored = look(&both.store, move |facts| {
        (facts.message(&at, seq), facts.stored_kibibytes(&of))
    })
    .await
    .expect("looked");
    let held = (
        both.memory.message(conversation, seq),
        both.memory.stored_kibibytes(member),
    );
    assert_eq!(stored, held);
}

/// Sweeps both at `at_ms`, and says how many files the store dropped.
async fn sweep(both: &mut Both, at_ms: i64) -> Result<usize, StoreError> {
    both.memory.sweep(&both.policy, at_ms);
    both.store.sweep_files(at_ms).await
}

async fn upload_of(both: &Both, conversation: &ResourceId, file: &AttachmentId) -> bool {
    let (at, id) = (conversation.clone(), file.clone());
    let stored = look(&both.store, move |facts| facts.upload(&at, &id).is_some());
    let stored = stored.await.expect("looked");
    assert_eq!(stored, both.memory.upload(conversation, file).is_some());
    stored
}

#[tokio::test]
async fn a_file_is_kept_with_its_bytes_carried_by_a_message_and_goes_with_it() {
    let (mut both, mina) = Both::personal().await;
    let (lead, dm) = own_agent(&mut both, &mina, "lead").await;
    let (person, agent) = (local(&mina, NOW), acting(&mina, &lead, NOW));
    let file = uploaded(both.upload(&agent, &dm, "plan.png", PLAN, "u-1").await);
    assert_eq!(kept(&both), [file.as_str()]);
    assert_eq!(incoming(&both), 0);

    // The same file sent again is kept once, and what came in again goes.
    let again = uploaded(both.upload(&agent, &dm, "plan.png", PLAN, "u-1").await);
    assert_eq!(again, file);
    assert_eq!(kept(&both), [file.as_str()]);
    assert_eq!(incoming(&both), 0);
    // Other bytes under that request are refused, and go too.
    let other = both.upload(&agent, &dm, "plan.png", b"other", "u-1").await;
    assert_eq!(other, Err(Refusal::ClientIdReused));
    assert_eq!(incoming(&both), 0);

    // Nobody else attaches the agent's file.
    let taken = both.run(&person, &post_of(&dm, "mine", &[&file])).await;
    assert_eq!(taken, Err(Refusal::UnknownAttachment));
    let seq = post_with(&mut both, &agent, &dm, "the plan", &[&file]).await;
    // The agent's files count against its person.
    agree_on(&both, &dm, seq, &mina).await;
    let fetch = Query::Attachment {
        conversation: dm.clone(),
        seq,
        attachment: file.clone(),
    };
    let Ok(Answer::Attachment(fetched)) = both.ask(&person, &fetch).await else {
        panic!("the person fetches it");
    };
    assert_eq!(fetched.media_type, "image/png");
    assert_eq!(fetched.bytes, PLAN.len() as u64);
    assert_eq!(both.store.read_file(&file, 0, 1024).expect("read"), PLAN);
    assert_eq!(
        both.store.read_file(&file, 8, 4).expect("read"),
        &PLAN[8..12]
    );
    assert_eq!(both.store.read_file(&file, 30, 4).expect("read"), b"");

    // A message carries a file once: no second message takes it.
    let twice = post_of(&dm, "again", &[&file]);
    let refused = both.run(&agent, &twice).await;
    assert_eq!(refused, Err(Refusal::UnknownAttachment));

    let delete = Command::Delete {
        conversation: dm.clone(),
        seq,
        signed: None,
    };
    assert_eq!(both.run(&agent, &delete).await, Ok(Reply::Done));
    assert!(!upload_of(&both, &dm, &file).await);
    assert!(kept(&both).is_empty());
    agree_on(&both, &dm, seq, &mina).await;
}

#[tokio::test]
async fn a_file_that_is_not_kept_leaves_nothing_behind() {
    let (mut both, mina) = Both::personal().await;
    let (_, dm) = own_agent(&mut both, &mina, "lead").await;
    let person = local(&mina, NOW);
    let refused = both.upload(&person, &dm, "../plan.png", PLAN, "u-1").await;
    assert_eq!(refused, Err(Refusal::InvalidFile("path".into())));
    assert!(kept(&both).is_empty());
    assert_eq!(incoming(&both), 0);

    // Nor does an upload that brings no bytes: the rules would keep it, and
    // the store does not keep a row whose bytes are nowhere.
    let bare = Command::Upload {
        conversation: dm.clone(),
        name: "plan.png".to_string(),
        received: Received {
            media_type: "image/png".to_string(),
            bytes: 1,
            sha256: "0".repeat(64),
        },
        client_id: ClientId::new("u-2").expect("a client id"),
    };
    let ran = both.store.run(person, bare).await;
    assert!(
        matches!(ran, Err(StoreError::Conflict("file bytes"))),
        "{ran:?}"
    );
    let by_client = look(&both.store, move |facts| {
        let client = ClientId::new("u-2").expect("a client id");
        facts.upload_by_client(&mina, &client)
    });
    assert_eq!(by_client.await.expect("looked"), None);
}

#[tokio::test]
async fn a_file_no_message_carries_goes_a_day_after_it_came() {
    let (mut both, mina) = Both::personal().await;
    let (_, dm) = own_agent(&mut both, &mina, "lead").await;
    let person = local(&mina, NOW);
    let waits = uploaded(both.upload(&person, &dm, "draft.png", PLAN, "u-1").await);
    let carried = uploaded(both.upload(&person, &dm, "plan.png", PLAN, "u-2").await);
    let seq = post_with(&mut both, &person, &dm, "the plan", &[&carried]).await;

    let day = NOW + UNATTACHED_FOR_MS;
    assert_eq!(sweep(&mut both, day).await.expect("swept"), 0);
    assert!(upload_of(&both, &dm, &waits).await);
    assert_eq!(kept(&both).len(), 2);

    assert_eq!(sweep(&mut both, day + 1).await.expect("swept"), 1);
    assert!(!upload_of(&both, &dm, &waits).await);
    assert!(upload_of(&both, &dm, &carried).await);
    assert_eq!(kept(&both), [carried.as_str()]);
    agree_on(&both, &dm, seq, &mina).await;
    assert_eq!(sweep(&mut both, day + 2).await.expect("swept"), 0);
}

#[tokio::test]
async fn bytes_no_row_keeps_go_when_the_store_opens() {
    let (mut both, mina) = Both::personal().await;
    let (_, dm) = own_agent(&mut both, &mina, "lead").await;
    let file = uploaded(
        both.upload(&local(&mina, NOW), &dm, "plan.png", PLAN, "u-1")
            .await,
    );
    // A crash between a row going and its bytes going, and one while bytes
    // came in. Something that is no file of the store's stays.
    fs::write(folder(&both).join("att-0000"), b"left").expect("written");
    fs::write(folder(&both).join("notes.txt"), b"mine").expect("written");
    fs::write(folder(&both).join("incoming").join("0f0f"), b"half").expect("written");
    both.reopen().await;
    assert_eq!(kept(&both), [file.as_str(), "notes.txt"]);
    assert_eq!(incoming(&both), 0);
    assert!(upload_of(&both, &dm, &file).await);
}
