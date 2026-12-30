//! Files in the personal workspace over this backend's local operations
//! (#2651): the person and an agent send each other files in parts, and
//! each reads the other's through the message that carries it.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dure_team::host::Command;
use dure_team::id::{AttachmentId, ResourceId};
use sha2::{Digest, Sha256};

use super::team_personal_tests::{client, command, refused, register, request, turned_on};
use super::*;
use crate::team::Opened;

/// The beginning of a PNG, and some more.
pub(super) const PLAN: &[u8] = b"\x89PNG\r\n\x1a\n the plan, in two parts";

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn with_agent(mut body: Value, agent: Option<&str>) -> Value {
    if let Some(agent) = agent {
        body["agent"] = json!({ "agentId": agent });
    }
    body
}

/// Begins an upload of `bytes` named `name`, as the person or `agent`, for
/// `conversation`, or with none as an agent's for its person.
async fn begin(
    state: &ServiceState,
    agent: Option<&str>,
    conversation: Option<&ResourceId>,
    name: &str,
    bytes: &[u8],
    id: &str,
) -> Result<Value, BackendDispatchError> {
    let mut body = json!({
        "schemaVersion": 1,
        "do": "begin",
        "name": name,
        "clientId": id,
        "bytes": bytes.len(),
        "sha256": sha256(bytes),
    });
    if let Some(conversation) = conversation {
        body["conversation"] = json!(conversation);
    }
    request(state, "team.personal_upload", with_agent(body, agent)).await
}

async fn part(
    state: &ServiceState,
    upload: &Value,
    offset: usize,
    bytes: &[u8],
) -> Result<Value, BackendDispatchError> {
    let body = json!({
        "schemaVersion": 1,
        "do": "part",
        "upload": upload,
        "offset": offset,
        "data": STANDARD.encode(bytes),
    });
    request(state, "team.personal_upload", body).await
}

async fn cancel(state: &ServiceState, upload: &Value) -> Value {
    let body = json!({ "schemaVersion": 1, "do": "cancel", "upload": upload });
    request(state, "team.personal_upload", body).await.unwrap()
}

async fn end(state: &ServiceState, upload: &Value) -> Result<Value, BackendDispatchError> {
    let body = json!({ "schemaVersion": 1, "do": "end", "upload": upload });
    request(state, "team.personal_upload", body).await
}

/// Uploads `bytes` in two parts, as the person or `agent`, as [`begin`]
/// does: the file's id.
pub(super) async fn upload(
    state: &ServiceState,
    agent: Option<&str>,
    conversation: Option<&ResourceId>,
    name: &str,
    bytes: &[u8],
) -> AttachmentId {
    let id = format!("u-{name}");
    upload_as(state, agent, conversation, name, bytes, &id).await
}

/// [`upload`], under the client id `id`: a file sent again has another.
pub(super) async fn upload_as(
    state: &ServiceState,
    agent: Option<&str>,
    conversation: Option<&ResourceId>,
    name: &str,
    bytes: &[u8],
    id: &str,
) -> AttachmentId {
    let begun = begin(state, agent, conversation, name, bytes, id)
        .await
        .unwrap();
    let id = &begun["upload"];
    let half = bytes.len() / 2;
    let first = part(state, id, 0, &bytes[..half]).await.unwrap();
    assert_eq!(first["received"], half);
    let whole = part(state, id, half, &bytes[half..]).await.unwrap();
    assert_eq!(whole["received"], bytes.len());
    let ended = end(state, id).await.unwrap();
    assert_eq!(ended["reply"]["reply"], "uploaded", "{ended}");
    serde_json::from_value(ended["reply"]["attachment"].clone()).unwrap()
}

/// The bytes the workspace keeps: each file under its store's folder.
pub(super) fn kept_files(opened: &Opened) -> Vec<PathBuf> {
    fn walk(folder: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(&opened.received.with_file_name("files"), &mut found);
    found
}

/// The person's direct conversation with `agent`, which this backend runs.
pub(super) async fn direct_with(state: &ServiceState, agent: &str) -> ResourceId {
    let registered = command(state, None, &register(agent)).await.unwrap();
    let open = Command::OpenDm {
        with: serde_json::from_value(registered["reply"]["principal"].clone()).unwrap(),
        via: None,
    };
    let opened = command(state, None, &open).await.unwrap();
    serde_json::from_value(opened["reply"]["id"].clone()).unwrap()
}

fn carrying(conversation: &ResourceId, file: &AttachmentId, id: &str) -> Command {
    Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: "the plan".to_string(),
        mentions: Vec::new(),
        attachments: vec![file.clone()],
        client_id: client(id),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

async fn read(
    state: &ServiceState,
    agent: Option<&str>,
    at: (&ResourceId, u64, &AttachmentId),
    offset: usize,
    limit: usize,
) -> Result<Value, BackendDispatchError> {
    let (conversation, seq, file) = at;
    let body = json!({
        "schemaVersion": 1,
        "conversation": conversation,
        "seq": seq,
        "attachment": file,
        "offset": offset,
        "limit": limit,
    });
    request(state, "team.personal_file", with_agent(body, agent)).await
}

/// The person sends their agent a file and the agent sends one back, each
/// in parts. Each reads the other's through the message that carries it, in
/// pieces, and a file is what its bytes say it is, whatever its name.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_person_and_an_agent_send_each_other_files() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let status = request(&state, "team.status", json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let offered = status["personal"]["features"].as_array().unwrap();
    assert!(offered.contains(&json!("files.v1")), "{status}");
    let direct = direct_with(&state, "agent-lead").await;

    let mut sent = Vec::new();
    for (sender, reader, name) in [
        (None, Some("agent-lead"), "plan.txt"),
        (Some("agent-lead"), None, "plan.png"),
    ] {
        let file = upload(&state, sender, Some(&direct), name, PLAN).await;
        let post = carrying(&direct, &file, &format!("c-{name}"));
        let posted = command(&state, sender, &post).await.unwrap();
        let seq = posted["reply"]["seq"].as_u64().expect("posted");
        sent.push((seq, file.clone()));

        let at = (&direct, seq, &file);
        let first = read(&state, reader, at, 0, 8).await.unwrap();
        assert_eq!(first["file"]["name"], name, "{first}");
        assert_eq!(first["file"]["mediaType"], "image/png", "{first}");
        assert_eq!(first["file"]["bytes"], PLAN.len());
        assert_eq!(first["more"], true, "{first}");
        let rest = read(&state, reader, at, 8, 1 << 20).await.unwrap();
        assert_eq!(rest["more"], false, "{rest}");
        let mut bytes = STANDARD.decode(first["data"].as_str().unwrap()).unwrap();
        bytes.extend(STANDARD.decode(rest["data"].as_str().unwrap()).unwrap());
        assert_eq!(bytes, PLAN);
    }
    let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
    assert_eq!(kept_files(&opened).len(), 2);

    // A file is read only through a message that carries it.
    let (seq, file) = &sent[0];
    let unsent = upload(&state, None, Some(&direct), "unsent.png", PLAN).await;
    let read_unsent = read(&state, Some("agent-lead"), (&direct, *seq, &unsent), 0, 8).await;
    let read_unsent = read_unsent.unwrap();
    assert!(read_unsent["refused"].is_object(), "{read_unsent}");

    // Another agent of this backend reads nothing of a conversation that
    // isn't its own, not even a file its message carries.
    known_agent(&state, "agent-other", "project-one").await;
    command(&state, None, &register("agent-other"))
        .await
        .unwrap();
    let elsewhere = read(&state, Some("agent-other"), (&direct, *seq, file), 0, 8).await;
    let elsewhere = elsewhere.unwrap();
    assert!(elsewhere["refused"].is_object(), "{elsewhere}");
    assert_eq!(elsewhere.get("data"), None, "{elsewhere}");
}

/// An upload goes on only as its beginning said: a name and a size the
/// rules take, in order, no more bytes than it named, and the bytes it
/// named. Anything else is refused, and it ends with nothing kept.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_upload_is_kept_only_as_its_beginning_said() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let direct = direct_with(&state, "agent-lead").await;

    let mut huge = json!({
        "schemaVersion": 1,
        "do": "begin",
        "conversation": direct,
        "name": "huge.bin",
        "clientId": "u-huge",
        "bytes": 32 * 1024 * 1024 + 1,
        "sha256": sha256(b""),
    });
    let refused_huge = request(&state, "team.personal_upload", huge.clone()).await;
    let refused_huge = refused_huge.unwrap();
    assert_eq!(
        refused_huge["refused"]["refused"], "invalid_file",
        "{refused_huge}"
    );
    assert_eq!(
        refused_huge["refused"]["why"], "too_large",
        "{refused_huge}"
    );
    let named = begin(&state, None, Some(&direct), "../plan.png", PLAN, "u-path").await;
    let named = named.unwrap();
    assert_eq!(named["refused"]["why"], "path", "{named}");
    huge["sha256"] = json!("not a hash");
    let unread = request(&state, "team.personal_upload", huge).await;
    assert_eq!(refused(unread), "team_request_invalid");

    let begun = begin(&state, None, Some(&direct), "plan.png", PLAN, "u-1")
        .await
        .unwrap();
    let id = &begun["upload"];
    let skipped = part(&state, id, 4, PLAN).await;
    assert_eq!(refused(skipped), "team_request_invalid");
    let mut longer = PLAN.to_vec();
    longer.push(b'!');
    let past = part(&state, id, 0, &longer).await;
    assert_eq!(refused(past), "team_request_invalid");
    // As many bytes as it named, and other ones.
    let mut other = PLAN.to_vec();
    other[0] = b'x';
    part(&state, id, 0, &other).await.unwrap();
    assert_eq!(refused(end(&state, id).await), "team_request_invalid");
    // Ended, it is gone.
    assert_eq!(refused(end(&state, id).await), "team_upload_lost");
    let late = part(&state, id, 0, PLAN).await;
    assert_eq!(refused(late), "team_upload_lost");

    // Eight come in at once, and one let go of makes room for the next.
    let mut coming = Vec::new();
    for at in 0..8 {
        let id = format!("u-at-{at}");
        let begun = begin(&state, None, Some(&direct), "plan.png", PLAN, &id).await;
        coming.push(begun.unwrap()["upload"].clone());
    }
    let ninth = begin(&state, None, Some(&direct), "plan.png", PLAN, "u-ninth").await;
    assert_eq!(refused(ninth), "team_upload_busy");
    part(&state, &coming[0], 0, PLAN).await.unwrap();
    assert_eq!(cancel(&state, &coming[0]).await["cancelled"], true);
    assert_eq!(cancel(&state, &coming[0]).await["cancelled"], false);
    let gone = part(&state, &coming[0], PLAN.len(), b"").await;
    assert_eq!(refused(gone), "team_upload_lost");
    let ninth = begin(&state, None, Some(&direct), "plan.png", PLAN, "u-ninth").await;
    coming[0] = ninth.unwrap()["upload"].clone();
    for upload in &coming {
        cancel(&state, upload).await;
    }

    // Begun again with the same client id, as after a break, it takes the
    // place of the one before.
    let before = begin(&state, None, Some(&direct), "plan.png", PLAN, "u-2").await;
    let before = before.unwrap()["upload"].clone();
    let again = begin(&state, None, Some(&direct), "plan.png", PLAN, "u-2").await;
    let again = again.unwrap()["upload"].clone();
    assert_ne!(before, again);
    let gone = part(&state, &before, 0, PLAN).await;
    assert_eq!(refused(gone), "team_upload_lost");
    // Only the one still coming in holds bytes: the one it replaced let go.
    let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
    let kept = kept_files(&opened);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(
        kept[0]
            .parent()
            .is_some_and(|folder| folder.ends_with("incoming"))
    );

    // The part that came last, sent again, is answered alike and not written
    // twice: the upload still ends with the bytes it named.
    let (head, tail) = PLAN.split_at(PLAN.len() / 2);
    let first = part(&state, &again, 0, head).await.unwrap();
    assert_eq!(first["received"], head.len());
    let repeated = part(&state, &again, 0, head).await.unwrap();
    assert_eq!(repeated["received"], head.len());
    let across = part(&state, &again, 1, head).await;
    assert_eq!(refused(across), "team_request_invalid");
    part(&state, &again, head.len(), tail).await.unwrap();
    let ended = end(&state, &again).await.unwrap();
    assert_eq!(ended["reply"]["reply"], "uploaded", "{ended}");
    assert_eq!(kept_files(&opened).len(), 1);
}

/// A phone sends longer parts, which its computer cuts into these. When the
/// answer to one is lost, all of it comes again: what is there already is not
/// written twice, and the rest goes on from there.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_long_part_sent_again_goes_on_from_what_is_there() {
    const PIECE: usize = 128 * 1024;
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let direct = direct_with(&state, "agent-lead").await;
    let long: Vec<u8> = (0..8 * PIECE).map(|at| (at % 251) as u8).collect();
    for came in [8, 3] {
        let id = format!("u-{came}");
        let begun = begin(&state, None, Some(&direct), "long.bin", &long, &id).await;
        let upload = begun.unwrap()["upload"].clone();
        for (at, piece) in long.chunks(PIECE).enumerate().take(came) {
            part(&state, &upload, at * PIECE, piece).await.unwrap();
        }
        for (at, piece) in long.chunks(PIECE).enumerate() {
            let taken = part(&state, &upload, at * PIECE, piece).await.unwrap();
            assert_eq!(taken["received"], came.max(at + 1) * PIECE);
        }
        let ended = end(&state, &upload).await.unwrap();
        assert_eq!(ended["reply"]["reply"], "uploaded", "{ended}");
    }
}
