use dure_team::conversation::{ConversationKind, SignedAs, Visibility};
use dure_team::host::{Answer, Logged, MembersPage};
use dure_team::id::{ClientId, DeviceKind, PrincipalId, ResourceId};
use dure_team::identity::{Content, LogEntry, LogHead, MemberDevice, Signed, Version, Written};
use serde_json::{json, Value};

use super::super::test_host::*;
use super::*;

fn conversation(kind: ConversationKind) -> Conversation {
    let (visibility, parties) = match kind {
        ConversationKind::Dm => (
            Visibility::Private,
            Some([
                PrincipalId::new(OWNER).unwrap(),
                PrincipalId::new(THEO).unwrap(),
            ]),
        ),
        _ => (Visibility::Open, None),
    };
    Conversation {
        id: ResourceId::new("general").unwrap(),
        kind,
        visibility,
        name: Some("general".into()),
        parties,
        last_seq: 10,
        purged_through: 0,
    }
}

/// The log as the host serves it, with the certificate of Theo's device
/// beside his own entry.
fn page_with_device(organization: &Organization, entries: &[LogEntry]) -> Value {
    let joined = organization.member.kept.joined();
    let certificate = Signed::sign(
        MemberDevice {
            principal: joined.principal.clone(),
            device: joined.device.clone(),
            device_key: joined.device_key,
            device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
            keystore_class: joined.keystore_class.clone(),
        },
        organization.id(),
        &organization.member.keys,
        organization.member.keys.person(),
    )
    .unwrap();
    let page = MembersPage {
        entries: entries
            .iter()
            .map(|entry| Logged {
                entry: entry.clone(),
                device: (entry.statement.seq == 2).then(|| certificate.clone()),
            })
            .collect(),
        superseded: Vec::new(),
        more: false,
    };
    json!({ "frame": "answer", "document": serde_json::to_value(Answer::Members(page)).unwrap() })
}

/// A message Theo's device signed, in `conversation` at log `head`.
fn signed(
    organization: &Organization,
    conversation: &Conversation,
    head: LogHead,
    seq: u64,
    body: &str,
    root: Option<&Message>,
) -> Message {
    let joined = organization.member.kept.joined();
    let client_id = ClientId::new(format!("c-{seq}")).unwrap();
    let name = MessageName {
        principal: joined.principal.clone(),
        device: joined.device.clone(),
        client_id: client_id.clone(),
    };
    let root_name = root.map(RootName::of);
    let written = Written {
        name: &name,
        place: Place::of(conversation).unwrap(),
        head,
        thread_root: root_name.as_ref(),
        content: Some(Content {
            sent_at_ms: 1_000,
            body,
            mentions: &[],
        }),
    };
    let signature = written
        .sign(
            organization.id(),
            Version::posted(joined.device.clone()),
            &organization.member.keys,
            &joined.device_key,
        )
        .unwrap();
    Message {
        id: ResourceId::new(format!("m-{seq}")).unwrap(),
        conversation: conversation.id.clone(),
        seq,
        thread_root: root.map(|root| root.seq),
        author: joined.principal.clone(),
        on_behalf_of: Vec::new(),
        body: body.into(),
        mentions: Vec::new(),
        client_id,
        created_at_ms: 0,
        edited_at_ms: None,
        deleted_at_ms: None,
        replies: 0,
        not_delivered: Vec::new(),
        reactions: Vec::new(),
        attachments: Vec::new(),
        device: Some(joined.device.clone()),
        sent_at_ms: Some(1_000),
        signed: Some(SignedAs {
            log: head,
            signature,
        }),
    }
}

/// A client that followed the organization's log, Theo's device certificate
/// with it.
fn following(organization: &Organization) -> (TestHost, DeviceClient) {
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page_with_device(organization, &organization.log))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    (host, client)
}

#[test]
fn only_what_its_author_signed_is_shown() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let channel = conversation(ConversationKind::Channel);
    let head = organization.head();
    let good = signed(&organization, &channel, head, 1, "hello", None);

    let mut changed = signed(&organization, &channel, head, 2, "hello", None);
    changed.body = "goodbye".into();
    let mut someone_else = signed(&organization, &channel, head, 3, "hello", None);
    someone_else.author = PrincipalId::new(OWNER).unwrap();
    let mut unsigned = signed(&organization, &channel, head, 4, "hello", None);
    unsigned.signed = None;
    // Nobody signs an agent's message.
    let mut no_device = signed(&organization, &channel, head, 5, "hello", None);
    no_device.device = None;
    let checked = client
        .check_messages(
            &organization.member.kept,
            &channel,
            vec![good.clone(), changed, someone_else, unsigned, no_device],
            None,
        )
        .unwrap();
    assert_eq!(checked.shown, [good]);
    assert_eq!(checked.dropped, 4);
}

#[test]
fn a_device_its_author_did_not_certify_signs_nothing_shown() {
    let organization = Organization::new();
    // The log, served without the certificate of Theo's device.
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    let channel = conversation(ConversationKind::Channel);
    let message = signed(
        &organization,
        &channel,
        organization.head(),
        1,
        "hello",
        None,
    );

    let checked = client
        .check_messages(&organization.member.kept, &channel, vec![message], None)
        .unwrap();
    assert_eq!((checked.shown.len(), checked.dropped), (0, 1));
}

#[test]
fn a_reply_is_shown_only_under_the_root_it_signed() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let channel = conversation(ConversationKind::Channel);
    let head = organization.head();
    let root = signed(&organization, &channel, head, 1, "a question", None);
    let other_root = signed(&organization, &channel, head, 2, "another", None);
    let reply = signed(&organization, &channel, head, 3, "an answer", Some(&root));

    let check = |root: Option<&Message>| {
        client
            .check_messages(
                &organization.member.kept,
                &channel,
                vec![reply.clone()],
                root,
            )
            .unwrap()
            .dropped
    };
    assert_eq!(check(Some(&root)), 0);
    assert_eq!(check(Some(&other_root)), 1);
    assert_eq!(check(None), 1);
}

#[test]
fn a_message_in_another_place_than_it_signed_is_not_shown() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let channel = conversation(ConversationKind::Channel);
    let dm = conversation(ConversationKind::Dm);
    let in_the_dm = signed(
        &organization,
        &dm,
        organization.head(),
        1,
        "between us",
        None,
    );

    let checked = client
        .check_messages(&organization.member.kept, &channel, vec![in_the_dm], None)
        .unwrap();
    assert_eq!(checked.dropped, 1);
}

#[test]
fn a_message_beyond_the_log_is_shown_once_the_log_reaches_it() {
    let mut organization = Organization::new();
    let (host, client) = following(&organization);
    // Mina came in after the device last read the log; Theo signed at that
    // newer entry.
    organization.certify(
        "prn-mina",
        *organization.owner.1.device(),
        "organization.member",
        "mina",
    );
    let channel = conversation(ConversationKind::Channel);
    let message = signed(&organization, &channel, organization.head(), 1, "hi", None);
    host.then(opens(2, page(&organization.log[2..])));

    let checked = client
        .check_messages(
            &organization.member.kept,
            &channel,
            vec![message.clone()],
            None,
        )
        .unwrap();
    assert_eq!(checked.shown, [message]);
}
