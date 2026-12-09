use dure_team::conversation::{Conversation, ConversationKind, Message};
use dure_team::id::{ClientId, PrincipalId};
use dure_team::identity::{InvalidEntry, NoAuthority};
use serde_json::{json, Value};

use super::super::management::NotManaged;
use super::super::test_host::*;
use super::*;

fn theos(seq: u64) -> Target {
    Target {
        author: PrincipalId::new(THEO).unwrap(),
        client_id: ClientId::new(format!("c-{seq}")).unwrap(),
    }
}

fn client_id() -> ClientId {
    ClientId::new("dc-take-down").unwrap()
}

/// What each call sent the host: a read's `read`, or a command's `do`.
fn sent(host: &TestHost) -> Vec<Value> {
    host.seen()
        .iter()
        .map(|seen| {
            let frame: Value = serde_json::from_slice(&seen.frames[0]).unwrap();
            frame["document"].clone()
        })
        .collect()
}

/// An owner's organization with `conversation` listed, its message 6 served
/// next, and the log read on before it.
fn ready(conversation: &Conversation) -> (Organization, TestHost, DeviceClient, Message) {
    let organization = Organization::with_theo_as("organization.owner");
    let (host, client) = listed(&organization, conversation);
    let message = signed(
        &organization,
        conversation,
        organization.head(),
        6,
        "spam",
        None,
    );
    host.seen();
    host.then(opens(3, page(&[])));
    host.then(opens(4, messages_page(vec![message.clone()])));
    (organization, host, client, message)
}

#[test]
fn an_owner_takes_down_the_message_the_window_shows_once_confirmed() {
    let general = conversation(ConversationKind::Channel);
    let (organization, host, client, message) = ready(&general);
    host.then(opens(
        5,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    ));
    let replied = client
        .take_down(
            &organization.member.kept,
            &general.id,
            6,
            None,
            &theos(6),
            &client_id(),
        )
        .unwrap();
    assert_eq!(replied.document, Reply::Done);
    let sent = sent(&host);
    // The log read on, the message as it is now, and the take-down of it by
    // what its author signed.
    assert_eq!(sent[0]["read"], "members");
    assert_eq!(sent[1]["read"], "timeline");
    let command = &sent[2];
    assert_eq!(command["do"], "moderate");
    assert_eq!(command["conversation"], json!(general.id));
    assert_eq!(command["seq"], 6);
    assert_eq!(command["name"]["clientId"], json!(message.client_id));
}

#[test]
fn only_an_owner_takes_a_message_down() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let message = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "spam",
        None,
    );
    host.seen();
    host.then(opens(3, page(&[])));
    host.then(opens(4, messages_page(vec![message])));
    let failed = client
        .take_down(
            &organization.member.kept,
            &general.id,
            6,
            None,
            &theos(6),
            &client_id(),
        )
        .unwrap_err();
    assert_eq!(
        failed.error,
        ClientError::Management(NotManaged::Log(InvalidEntry::NoAuthority(
            NoAuthority::NotAnOwner
        )))
    );
    assert_eq!(sent(&host).len(), 2, "nothing was sent");
}

#[test]
fn a_message_other_than_the_one_the_window_shows_is_not_taken_down() {
    let general = conversation(ConversationKind::Channel);
    let (organization, host, client, _) = ready(&general);
    let failed = client
        .take_down(
            &organization.member.kept,
            &general.id,
            6,
            None,
            &theos(7),
            &client_id(),
        )
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(sent(&host).len(), 2, "nothing was sent");
}

#[test]
fn a_direct_conversation_s_message_is_not_taken_down() {
    let direct = conversation(ConversationKind::Dm);
    let (organization, host, client, _) = ready(&direct);
    let failed = client
        .take_down(
            &organization.member.kept,
            &direct.id,
            6,
            None,
            &theos(6),
            &client_id(),
        )
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(sent(&host).len(), 2, "nothing was sent");
}
