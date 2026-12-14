use dure_team::conversation::{Conversation, ConversationKind, Message};
use dure_team::id::{ClientId, Handle, PrincipalId, RoleName};
use dure_team::identity::{Change, InvalidEntry, Member as Certified, NoAuthority};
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
    // Listed as holding no message: listing it reads nothing back. Its
    // message verified, so it is one the app may write in.
    let direct = Conversation {
        last_seq: 0,
        ..conversation(ConversationKind::Dm)
    };
    let (organization, host, client, message) = ready(&direct);
    client
        .check_messages(&organization.member.kept, &direct, vec![message], None)
        .unwrap();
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

/// An owner's organization with `conversation` listed, and nothing asked
/// of the host since.
fn owner(conversation: &Conversation) -> (Organization, TestHost, DeviceClient) {
    let organization = Organization::with_theo_as("organization.owner");
    let (host, client) = listed(&organization, conversation);
    host.seen();
    (organization, host, client)
}

fn done(uses: u64) -> Step {
    opens(
        uses,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    )
}

/// The window's name for `message`.
fn naming(message: &Message) -> Target {
    Target {
        author: message.author.clone(),
        client_id: message.client_id.clone(),
    }
}

#[test]
fn an_agent_s_message_and_a_reply_are_taken_down_too() {
    let general = conversation(ConversationKind::Channel);
    let (organization, host, client) = owner(&general);
    let kept = &organization.member.kept;
    let agents = agents(&general, 6, "spam");
    host.then(opens(3, page(&[])));
    host.then(opens(4, messages_page(vec![agents.clone()])));
    // A message that claims no signature: the log is read on first.
    host.then(opens(5, page(&[])));
    host.then(done(6));
    client
        .take_down(kept, &general.id, 6, None, &naming(&agents), &client_id())
        .unwrap();
    assert_eq!(sent(&host)[3]["do"], "moderate");

    let root = signed(&organization, &general, organization.head(), 7, "ok", None);
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        8,
        "spam",
        Some(&root),
    );
    host.then(opens(7, page(&[])));
    host.then(opens(8, messages_page(vec![root])));
    host.then(opens(9, messages_page(vec![reply.clone()])));
    host.then(done(10));
    client
        .take_down(kept, &general.id, 8, Some(7), &naming(&reply), &client_id())
        .unwrap();
    let sent = sent(&host);
    assert_eq!(sent[2]["read"], "thread");
    assert_eq!(
        (&sent[3]["do"], &sent[3]["seq"]),
        (&json!("moderate"), &json!(8))
    );
}

#[test]
fn a_channel_named_with_nothing_a_person_can_read_is_still_moderated() {
    // A name the prompt cannot show, and one too long to keep: the prompt
    // gives the channel's id.
    for name in ["spam\u{200b}".to_owned(), "x".repeat(81)] {
        let general = Conversation {
            name: Some(name),
            ..conversation(ConversationKind::Channel)
        };
        let (organization, host, client, message) = ready(&general);
        host.then(done(5));
        client
            .take_down(
                &organization.member.kept,
                &general.id,
                6,
                None,
                &naming(&message),
                &client_id(),
            )
            .unwrap();
        assert_eq!(sent(&host)[2]["do"], "moderate");
    }
}

#[test]
fn a_log_that_does_not_hold_judges_nothing() {
    let general = conversation(ConversationKind::Channel);
    let (organization, host, client) = owner(&general);
    // Said to be the owner's, and signed with Theo's key.
    let forged = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        Change::Member {
            by: principal(OWNER),
            member: Certified {
                principal: principal("prn-eve"),
                person_key: organization.theo(),
                role: RoleName::new("organization.owner").unwrap(),
                handle: Handle::new("eve").unwrap(),
                display_name: "eve".into(),
            },
        },
    );
    host.then(opens(3, page(&[forged])));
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
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(sent(&host).len(), 1, "only the log was read");
}
