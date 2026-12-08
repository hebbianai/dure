use dure_team::id::{PrincipalId, ResourceId};
use serde_json::json;

use super::super::keys::KeysError;
use super::super::keystore::KeystoreError;
use super::super::record::RecordError;
use super::*;

fn conversation() -> ResourceId {
    ResourceId::new("general").unwrap()
}

fn client_id() -> ClientId {
    ClientId::new("c-1").unwrap()
}

fn post(thread: Option<u64>, mentions: Vec<PrincipalId>) -> Command {
    Command::Post {
        conversation: conversation(),
        thread,
        body: "hello".into(),
        mentions,
        attachments: Vec::new(),
        client_id: client_id(),
    }
}

fn read(document: serde_json::Value) -> Command {
    serde_json::from_value(document).unwrap()
}

#[test]
fn a_window_sends_only_what_a_person_does_in_the_channels_view() {
    assert_eq!(
        person_requires(&post(None, Vec::new())),
        Some(vec!["messages.post.v1"])
    );
    assert_eq!(
        person_requires(&post(Some(4), vec![PrincipalId::new("prn-theo").unwrap()])),
        Some(vec!["messages.post.v1", "threads.v1", "mentions.people.v1"])
    );
    for (document, feature) in [
        (
            json!({"do": "create_channel", "id": "plans", "name": "plans", "visibility": "private", "clientId": "c-2"}),
            "conversations.manage.v1",
        ),
        (
            json!({"do": "edit", "conversation": "general", "seq": 3, "body": "hi"}),
            "messages.post.v1",
        ),
        (
            json!({"do": "delete", "conversation": "general", "seq": 3}),
            "messages.post.v1",
        ),
        (
            json!({"do": "react", "conversation": "general", "seq": 3, "emoji": "+1", "on": true}),
            "reactions.v1",
        ),
        (
            json!({"do": "mark_read", "conversation": "general", "seq": 3}),
            "read_state.v1",
        ),
    ] {
        assert_eq!(
            person_requires(&read(document.clone())),
            Some(vec![feature]),
            "{document}"
        );
    }

    // Commands of agents, of the host's adapters, of moderators and owners'
    // settings, and those this build does not know, are never a window's.
    for document in [
        json!({"do": "upload", "conversation": "general", "attachment": "f-1", "name": "a", "bytes": 1, "sha256": "00", "clientId": "c-3"}),
        json!({"do": "moderate", "conversation": "general", "seq": 3}),
        json!({"do": "settle", "delivery": "d-1", "state": "delivered"}),
        json!({"do": "something_new"}),
    ] {
        let command: Result<Command, _> = serde_json::from_value(document.clone());
        if let Ok(command) = command {
            assert_eq!(person_requires(&command), None, "{document}");
        }
    }
    assert_eq!(person_requires(&Command::Unsupported), None);
}

#[test]
fn a_post_with_files_is_not_a_windows() {
    let mut with_file = post(None, Vec::new());
    if let Command::Post { attachments, .. } = &mut with_file {
        attachments.push(serde_json::from_value(json!("f-1")).unwrap());
    }
    assert_eq!(person_requires(&with_file), None);
}

#[test]
fn a_call_names_the_commands_own_client_id_or_a_fresh_one() {
    assert_eq!(own_client_id(&post(None, Vec::new())), Some(&client_id()));
    let edit = read(json!({"do": "edit", "conversation": "general", "seq": 3, "body": "hi"}));
    assert_eq!(own_client_id(&edit), None);

    let (one, two) = (fresh_client_id().unwrap(), fresh_client_id().unwrap());
    assert_ne!(one, two);
    assert!(one.as_str().starts_with("dc-") && one.as_str().len() == 35);
}

fn failed(error: ClientError) -> TeamError {
    Failed {
        error,
        key_use: None,
    }
    .into()
}

#[test]
fn whether_a_key_or_a_record_exists_is_never_told_apart() {
    let told: Vec<String> = [
        ClientError::Keys(KeysError::Keystore(KeystoreError::Missing)),
        ClientError::Keys(KeysError::Keystore(KeystoreError::Exists)),
        ClientError::Record(RecordError::Keystore(KeystoreError::Missing)),
        ClientError::Record(RecordError::Missing),
        ClientError::Record(RecordError::Tampered),
        ClientError::NotSigned,
        ClientError::Host,
    ]
    .into_iter()
    .map(|error| serde_json::to_string(&failed(error)).unwrap())
    .collect();
    assert!(
        told.iter()
            .all(|one| one == r#"{"code":"team_unavailable"}"#),
        "{told:?}"
    );
}

#[test]
fn a_refusal_reaches_a_window_as_its_typed_reason_alone() {
    let refused = failed(ClientError::Refused(json!({
        "refused": "denied",
        "why": "no_grant",
        "note": "text of the host's own",
    })));
    assert_eq!(refused.code, "team_refused");
    assert_eq!(
        serde_json::to_value(&refused).unwrap(),
        json!({ "code": "team_refused", "refusal": { "refused": "denied", "why": "no_grant" } })
    );

    // A reason this build does not know is only that.
    let unknown = failed(ClientError::Refused(
        json!({ "refused": "something_new", "why": { "secret": 1 } }),
    ));
    let told = serde_json::to_string(&unknown).unwrap();
    assert!(!told.contains("secret"), "{told}");

    // What the count said goes along.
    let with_use: TeamError = Failed {
        error: ClientError::Hub(dure_hub_client::HubClientError::ConnectionLost),
        key_use: Some(Use::Elsewhere),
    }
    .into();
    assert_eq!(
        serde_json::to_value(&with_use).unwrap(),
        json!({ "code": "team_unreachable", "keyUse": "elsewhere" })
    );
}

#[test]
fn how_a_watch_ended_is_told_by_its_code() {
    assert_eq!(
        serde_json::to_value(TeamWatchNews::from(WatchEnd::Stopped)).unwrap(),
        json!({ "news": "ended", "code": "team_stopped" })
    );
    assert_eq!(
        serde_json::to_value(TeamWatchNews::from(WatchEnd::Refused(
            json!({ "refused": "unsupported" })
        )))
        .unwrap(),
        json!({ "news": "ended", "code": "team_refused", "refusal": { "refused": "unsupported" } })
    );
    assert_eq!(
        serde_json::to_value(TeamWatchNews::from(WatchEnd::Failed(
            ClientError::NotSigned
        )))
        .unwrap(),
        json!({ "news": "ended", "code": "team_unavailable" })
    );
    assert_eq!(
        serde_json::to_value(TeamWatchNews::Silent).unwrap(),
        json!({ "news": "silent" })
    );
}

#[test]
fn a_window_holds_one_watch_per_organization_and_loses_it_with_its_page() {
    let state = TeamState::default();
    let (first, second, other) = (
        WatchStop::default(),
        WatchStop::default(),
        WatchStop::default(),
    );
    state.hold("main".into(), "org-harbor", first.clone());
    state.hold("win-2".into(), "org-cove", other.clone());

    // A second watch of one organization ends the first.
    state.hold("win-2".into(), "org-harbor", second.clone());
    assert!(first.stopped() && !second.stopped());
    // The first one's end does not release the second.
    state.release("org-harbor", &first);
    state.stop_one("main", "org-harbor");
    assert!(!second.stopped());

    // A page that loads again or closes loses its watches, and only its own.
    state.stop_page("win-2");
    assert!(second.stopped() && other.stopped());

    let last = WatchStop::default();
    state.hold("main".into(), "org-harbor", last.clone());
    state.stop_all();
    assert!(last.stopped());
}

#[test]
fn only_the_channels_windows_reach_the_team_commands() {
    let build = include_str!("../../build.rs");
    assert!(
        build.contains(r#".commands(&["workspaces", "command", "told", "watch", "watch_stop"])"#)
    );

    let team: serde_json::Value =
        serde_json::from_str(include_str!("../../capabilities/team.json")).unwrap();
    assert_eq!(team["windows"], json!(["main", "win-*"]));
    assert_eq!(team["permissions"], json!(["team:default"]));
    assert!(!include_str!("../../capabilities/default.json").contains("team:"));
}
