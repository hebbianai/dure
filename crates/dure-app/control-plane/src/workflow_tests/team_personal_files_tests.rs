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

/// Begins an upload of `bytes` named `name`, as the person or `agent`.
async fn begin(
    state: &ServiceState,
    agent: Option<&str>,
    conversation: &ResourceId,
    name: &str,
    bytes: &[u8],
    id: &str,
) -> Result<Value, BackendDispatchError> {
    let body = json!({
        "schemaVersion": 1,
        "do": "begin",
        "conversation": conversation,
        "name": name,
        "clientId": id,
        "bytes": bytes.len(),
        "sha256": sha256(bytes),
    });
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

async fn end(state: &ServiceState, upload: &Value) -> Result<Value, BackendDispatchError> {
    let body = json!({ "schemaVersion": 1, "do": "end", "upload": upload });
    request(state, "team.personal_upload", body).await
}

/// Uploads `bytes` in two parts, as the person or `agent`: the file's id.
pub(super) async fn upload(
    state: &ServiceState,
    agent: Option<&str>,
    conversation: &ResourceId,
    name: &str,
    bytes: &[u8],
) -> AttachmentId {
    let begun = begin(
        state,
        agent,
        conversation,
        name,
        bytes,
        &format!("u-{name}"),
    )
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
async fn direct_with(state: &ServiceState, agent: &str) -> ResourceId {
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

    for (sender, reader, name) in [
        (None, Some("agent-lead"), "plan.txt"),
        (Some("agent-lead"), None, "plan.png"),
    ] {
        let file = upload(&state, sender, &direct, name, PLAN).await;
        let post = carrying(&direct, &file, &format!("c-{name}"));
        let posted = command(&state, sender, &post).await.unwrap();
        let seq = posted["reply"]["seq"].as_u64().expect("posted");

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
    let file = upload(&state, None, &direct, "unsent.png", PLAN).await;
    let unsent = read(&state, Some("agent-lead"), (&direct, 1, &file), 0, 8).await;
    let unsent = unsent.unwrap();
    assert!(unsent["refused"].is_object(), "{unsent}");
}

/// An upload goes on only as its beginning said: in order, no more bytes
/// than it named, and the bytes it named. Anything else is refused, and it
/// ends with nothing kept.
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
    assert_eq!(refused(refused_huge), "team_upload_too_large");
    huge["sha256"] = json!("not a hash");
    let unread = request(&state, "team.personal_upload", huge).await;
    assert_eq!(refused(unread), "team_request_invalid");

    let begun = begin(&state, None, &direct, "plan.png", PLAN, "u-1")
        .await
        .unwrap();
    let id = &begun["upload"];
    let skipped = part(&state, id, 4, PLAN).await;
    assert_eq!(refused(skipped), "team_upload_part_invalid");
    let mut longer = PLAN.to_vec();
    longer.push(b'!');
    let past = part(&state, id, 0, &longer).await;
    assert_eq!(refused(past), "team_upload_part_invalid");
    // As many bytes as it named, and other ones.
    let mut other = PLAN.to_vec();
    other[0] = b'x';
    part(&state, id, 0, &other).await.unwrap();
    assert_eq!(refused(end(&state, id).await), "team_upload_mismatch");
    // Ended, it is gone.
    assert_eq!(refused(end(&state, id).await), "team_upload_unknown");
    let late = part(&state, id, 0, PLAN).await;
    assert_eq!(refused(late), "team_upload_unknown");

    // What the rules refuse is their answer, as for any command.
    let begun = begin(&state, None, &direct, "../plan.png", PLAN, "u-2")
        .await
        .unwrap();
    let id = &begun["upload"];
    part(&state, id, 0, PLAN).await.unwrap();
    let ended = end(&state, id).await.unwrap();
    assert_eq!(ended["refused"]["refused"], "invalid_file", "{ended}");
    assert_eq!(ended["refused"]["why"], "path", "{ended}");
    let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
    let kept = kept_files(&opened);
    assert!(kept.is_empty(), "{kept:?}");
}
