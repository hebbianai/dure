use dure_team::conversation::{ConversationKind, SignedAs};
use dure_team::host::Command;
use dure_team::id::{ClientId, PrincipalId, ResourceId};
use dure_team::identity::{Use, Version};
use serde_json::{json, Value};

use super::super::test_host::*;
use super::*;

/// The messages shown as their persons signed them; panics on any other.
fn signed_messages(checked: &Checked) -> Vec<Message> {
    checked
        .shown
        .iter()
        .map(|shown| match shown {
            Shown::Signed { message, .. } => message.clone(),
            Shown::Agent { .. } => panic!("an agent's message where a person's was signed"),
            Shown::Removed { .. } => panic!("a removed message where a person's was signed"),
        })
        .collect()
}

#[test]
fn only_what_its_author_signed_is_shown() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    // A message claims no signature: the log is read on first.
    host.then(opens(2, page(&[])));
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
    assert_eq!(signed_messages(&checked), [good]);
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
    assert_eq!(signed_messages(&checked), [message]);
}

/// The message a host keeps of a post this device signed.
fn kept_post(organization: &Organization, command: &Command, seq: u64) -> Message {
    let Command::Post {
        conversation,
        thread,
        body,
        mentions,
        client_id,
        signed: Some(signed),
        ..
    } = command
    else {
        panic!("a signed post");
    };
    let joined = organization.member.kept.joined();
    Message {
        id: ResourceId::new(format!("m-{seq}")).unwrap(),
        conversation: conversation.clone(),
        seq,
        thread_root: *thread,
        author: joined.principal.clone(),
        on_behalf_of: Vec::new(),
        body: body.clone(),
        mentions: mentions.clone(),
        client_id: client_id.clone(),
        created_at_ms: 0,
        edited_at_ms: None,
        deleted_at_ms: None,
        replies: 0,
        not_delivered: Vec::new(),
        reactions: Vec::new(),
        attachments: Vec::new(),
        device: Some(joined.device.clone()),
        sent_at_ms: Some(signed.sent_at_ms),
        ask: None,
        answers: None,
        replaces: None,
        choices: Vec::new(),
        replaced_by: None,
        signed: Some(SignedAs {
            log: signed.log,
            signature: dure_team::identity::MessageSignature {
                version: Version::posted(joined.device.clone()),
                value: signed.signature,
            },
        }),
    }
}

fn post_command(body: &str, thread: Option<u64>) -> Command {
    Command::Post {
        conversation: ResourceId::new("general").unwrap(),
        thread,
        body: body.into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new("c-9").unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

#[test]
fn what_this_device_signs_it_shows_after_the_host_keeps_it() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let channel = conversation(ConversationKind::Channel);

    // A post.
    let post = client
        .sign(
            kept,
            &channel,
            None,
            None,
            post_command("hello", None),
            5_000,
        )
        .unwrap();
    let message = kept_post(&organization, &post, 7);
    let checked = client
        .check_messages(kept, &channel, vec![message.clone()], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), std::slice::from_ref(&message));

    // An edit of it.
    let edit = Command::Edit {
        conversation: channel.id.clone(),
        seq: 7,
        body: "hello again".into(),
        signed: None,
    };
    let Command::Edit {
        signed: Some(edited),
        ..
    } = client
        .sign(kept, &channel, None, Some(&message), edit, 6_000)
        .unwrap()
    else {
        panic!("a signed edit");
    };
    assert_eq!(edited.revision, 1);
    let mut after_edit = message.clone();
    after_edit.body = "hello again".into();
    after_edit.edited_at_ms = Some(6_000);
    after_edit.signed = Some(SignedAs {
        log: edited.log,
        signature: dure_team::identity::MessageSignature {
            version: Version {
                by: kept.joined().device.clone(),
                revision: 1,
                edited_at_ms: Some(6_000),
                deleted_at_ms: None,
            },
            value: edited.signature,
        },
    });
    let checked = client
        .check_messages(kept, &channel, vec![after_edit.clone()], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), [after_edit.clone()]);

    // Its deletion: the host keeps the name and drops what it said.
    let delete = Command::Delete {
        conversation: channel.id.clone(),
        seq: 7,
        signed: None,
    };
    let Command::Delete {
        signed: Some(deleted),
        ..
    } = client
        .sign(kept, &channel, None, Some(&after_edit), delete, 7_000)
        .unwrap()
    else {
        panic!("a signed deletion");
    };
    assert_eq!(deleted.revision, 2);
    let mut gone = after_edit.clone();
    gone.body = String::new();
    gone.sent_at_ms = None;
    // The host's times as the signature has them: deleted, and no edit.
    gone.edited_at_ms = None;
    gone.deleted_at_ms = Some(7_000);
    gone.signed = Some(SignedAs {
        log: deleted.log,
        signature: dure_team::identity::MessageSignature {
            version: Version {
                by: kept.joined().device.clone(),
                revision: 2,
                edited_at_ms: None,
                deleted_at_ms: Some(7_000),
            },
            value: deleted.signature,
        },
    });
    let checked = client
        .check_messages(kept, &channel, vec![gone.clone()], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), [gone]);
}

#[test]
fn only_what_fits_and_is_unsigned_and_its_own_is_signed() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let channel = conversation(ConversationKind::Channel);
    let signed_already = client
        .sign(kept, &channel, None, None, post_command("hi", None), 1)
        .unwrap();

    // A window never brings a signature of its own.
    assert_eq!(
        client.sign(kept, &channel, None, None, signed_already, 2),
        Err(ClientError::Unsignable)
    );
    // A reply without the root it names.
    assert_eq!(
        client.sign(kept, &channel, None, None, post_command("hi", Some(3)), 2),
        Err(ClientError::Unsignable)
    );
    // Someone else's message is not this person's to edit.
    let mut theirs = signed(
        &organization,
        &channel,
        organization.head(),
        4,
        "theirs",
        None,
    );
    theirs.author = PrincipalId::new(OWNER).unwrap();
    let edit = Command::Edit {
        conversation: channel.id.clone(),
        seq: 4,
        body: "mine now".into(),
        signed: None,
    };
    assert_eq!(
        client.sign(kept, &channel, None, Some(&theirs), edit, 2),
        Err(ClientError::Unsignable)
    );
}

#[test]
fn an_agents_message_is_shown_as_an_agents_and_a_persons_posing_as_one_is_not() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    // A message claims no signature: the log is read on first.
    host.then(opens(2, page(&[])));
    let channel = conversation(ConversationKind::Channel);
    let from_the_agent = agents(&channel, 1, "I found three results");

    // Theo's name on a message nobody signed: a person's, without the
    // signature that would make it theirs.
    let mut posing = from_the_agent.clone();
    posing.seq = 2;
    posing.author = PrincipalId::new(THEO).unwrap();
    // A signature claimed for someone the log does not name as a person.
    let mut claiming = signed(&organization, &channel, organization.head(), 3, "hi", None);
    claiming.author = PrincipalId::new("prn-agent-scout").unwrap();

    let checked = client
        .check_messages(
            &organization.member.kept,
            &channel,
            vec![from_the_agent.clone(), posing, claiming],
            None,
        )
        .unwrap();
    assert_eq!(
        checked.shown,
        [Shown::Agent {
            message: from_the_agent
        }]
    );
    assert_eq!(checked.dropped, 2);
}

#[test]
fn a_persons_reply_in_an_agents_thread_verifies_by_the_roots_name() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let channel = conversation(ConversationKind::Channel);
    let root = agents(&channel, 1, "Shall I go on?");
    let reply = signed(
        &organization,
        &channel,
        organization.head(),
        2,
        "Yes",
        Some(&root),
    );

    let checked = client
        .check_messages(
            &organization.member.kept,
            &channel,
            vec![reply.clone()],
            Some(&root),
        )
        .unwrap();
    assert_eq!(signed_messages(&checked), std::slice::from_ref(&reply));

    // Under another agent message, it is not the reply it signed.
    let other = agents(&channel, 3, "Something else");
    let checked = client
        .check_messages(
            &organization.member.kept,
            &channel,
            vec![reply],
            Some(&other),
        )
        .unwrap();
    assert_eq!(checked.dropped, 1);
}

#[test]
fn a_signed_reply_a_dm_and_an_edit_with_mentions_are_shown_as_signed() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let channel = conversation(ConversationKind::Channel);
    let mut dm = conversation(ConversationKind::Dm);
    // Its own id: one id that is a channel and a DM is a fault.
    dm.id = ResourceId::new("dm-ada").unwrap();

    // A reply under a top-level message.
    let root = signed(
        &organization,
        &channel,
        organization.head(),
        1,
        "a question",
        None,
    );
    let reply = client
        .sign(
            kept,
            &channel,
            Some(&root),
            None,
            post_command("an answer", Some(1)),
            10,
        )
        .unwrap();
    let reply = kept_post(&organization, &reply, 2);
    let checked = client
        .check_messages(kept, &channel, vec![reply.clone()], Some(&root))
        .unwrap();
    assert_eq!(signed_messages(&checked), std::slice::from_ref(&reply));

    // A direct message.
    let in_dm = client
        .sign(
            kept,
            &dm,
            None,
            None,
            in_conversation(with_client(post_command("between us", None), "c-dm"), &dm),
            11,
        )
        .unwrap();
    let in_dm = kept_post(&organization, &in_dm, 3);
    let checked = client
        .check_messages(kept, &dm, vec![in_dm.clone()], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), [in_dm]);

    // An edit of a post that names someone: it says them still.
    let mut naming = with_client(post_command("see this, Ada", None), "c-naming");
    if let Command::Post { mentions, .. } = &mut naming {
        mentions.push(PrincipalId::new(OWNER).unwrap());
    }
    let naming = client.sign(kept, &channel, None, None, naming, 12).unwrap();
    let original = kept_post(&organization, &naming, 4);
    let edit = Command::Edit {
        conversation: channel.id.clone(),
        seq: 4,
        body: "see this now, Ada".into(),
        signed: None,
    };
    let Command::Edit {
        signed: Some(edited),
        ..
    } = client
        .sign(kept, &channel, None, Some(&original), edit, 13)
        .unwrap()
    else {
        panic!("a signed edit");
    };
    let mut after = original.clone();
    after.body = "see this now, Ada".into();
    after.edited_at_ms = Some(13);
    after.signed = Some(SignedAs {
        log: edited.log,
        signature: dure_team::identity::MessageSignature {
            version: Version {
                by: kept.joined().device.clone(),
                revision: 1,
                edited_at_ms: Some(13),
                deleted_at_ms: None,
            },
            value: edited.signature,
        },
    });
    let checked = client
        .check_messages(kept, &channel, vec![after.clone()], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), [after.clone()]);

    // A host that says it was never edited: shown as its author signed it.
    let mut unedited = after.clone();
    unedited.edited_at_ms = None;
    let checked = client
        .check_messages(kept, &channel, vec![unedited], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), [after]);
}

#[test]
fn what_does_not_fit_its_place_or_thread_is_not_signed() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let channel = conversation(ConversationKind::Channel);
    let mut design = conversation(ConversationKind::Channel);
    design.id = ResourceId::new("design").unwrap();

    let root = signed(&organization, &channel, organization.head(), 1, "q", None);
    let reply = signed(
        &organization,
        &channel,
        organization.head(),
        2,
        "a",
        Some(&root),
    );
    // A reply's thread begins with its root, never with the reply.
    assert_eq!(
        client.sign(
            kept,
            &channel,
            Some(&reply),
            None,
            post_command("b", Some(2)),
            1
        ),
        Err(ClientError::Unsignable)
    );
    // A message of one conversation, edited as if in another.
    let mut in_design = signed(&organization, &design, organization.head(), 3, "x", None);
    in_design.conversation = design.id.clone();
    let edit = Command::Edit {
        conversation: design.id.clone(),
        seq: 3,
        body: "y".into(),
        signed: None,
    };
    assert_eq!(
        client.sign(kept, &channel, None, Some(&in_design), edit, 1),
        Err(ClientError::Unsignable)
    );
    // A reply, edited as if it were top-level.
    let edit_reply = Command::Edit {
        conversation: channel.id.clone(),
        seq: 2,
        body: "c".into(),
        signed: None,
    };
    assert_eq!(
        client.sign(kept, &channel, None, Some(&reply), edit_reply, 1),
        Err(ClientError::Unsignable)
    );
}

#[test]
fn a_device_that_has_not_read_the_log_reads_it_before_it_signs() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page_with_device(&organization, &organization.log))],
    );
    let client = client(&organization.member, &host);
    let channel = conversation(ConversationKind::Channel);
    let post = client
        .sign(
            &organization.member.kept,
            &channel,
            None,
            None,
            post_command("first", None),
            1,
        )
        .unwrap();
    let Command::Post {
        signed: Some(signed),
        ..
    } = post
    else {
        panic!("a signed post");
    };
    assert_eq!(signed.log, organization.head());
}

#[test]
fn a_removal_found_while_checking_shows_nothing() {
    let mut organization = Organization::new();
    let (host, client) = following(&organization);
    let channel = conversation(ConversationKind::Channel);
    // A message that names an entry beyond the log; reading on, the device
    // finds its person removed.
    organization.certify(
        "prn-mina",
        *organization.owner.1.device(),
        "organization.member",
        "mina",
    );
    let message = signed(&organization, &channel, organization.head(), 1, "hi", None);
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    host.then(opens(2, page(&[organization.log[2].clone(), removal])));

    assert_eq!(
        client
            .check_messages(&organization.member.kept, &channel, vec![message], None)
            .map_err(|failed| failed.error),
        Err(ClientError::Removed)
    );
}

#[test]
fn a_post_is_signed_in_the_conversation_as_the_host_lists_it() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let (post, _) = client
        .sign_as_found(kept, post_command("hello", None), None, None, 5)
        .unwrap();
    let hosted = kept_post(&organization, &post, 1);
    let checked = client
        .check_messages(kept, &general, vec![hosted.clone()], None)
        .unwrap();
    assert_eq!(signed_messages(&checked), [hosted]);

    // In a conversation the app was not listed, nothing is signed, and the
    // host is asked nothing.
    let mut elsewhere = post_command("hello", None);
    if let Command::Post { conversation, .. } = &mut elsewhere {
        *conversation = ResourceId::new("design").unwrap();
    }
    let calls = host.seen().len();
    assert_eq!(
        client
            .sign_as_found(kept, elsewhere, None, None, 5)
            .map_err(|failed| failed.error),
        Err(ClientError::UnknownConversation)
    );
    assert_eq!(host.seen().len(), 0, "after {calls} before");
}

#[test]
fn a_reply_is_signed_only_under_a_root_that_shows() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let root = signed(&organization, &general, organization.head(), 4, "q", None);
    host.then(opens(3, messages_page(vec![root.clone()])));
    let (reply, _) = client
        .sign_as_found(kept, post_command("a", Some(4)), None, Some(&theos(4)), 5)
        .unwrap();
    let hosted = kept_post(&organization, &reply, 5);
    let checked = client
        .check_messages(kept, &general, vec![hosted.clone()], Some(&root))
        .unwrap();
    assert_eq!(signed_messages(&checked), [hosted]);

    // Its text changed: the person did not see that, and it does not show.
    let mut changed = root.clone();
    changed.body = "another q".into();
    host.then(opens(4, messages_page(vec![changed])));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        post_command("a", Some(4)),
        None,
        Some(&theos(4)),
        5
    )));

    // Taken down, as the host says: it shows as removed, and nothing of it
    // is there to answer.
    let mut taken = root;
    taken.empty(1_700_000_000_000, None);
    host.then(opens(5, messages_page(vec![taken])));
    // It claims no signature: the log is read on first.
    host.then(opens(6, page(&[])));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        post_command("a", Some(4)),
        None,
        Some(&theos(4)),
        5
    )));
}

#[test]
fn a_reply_is_signed_only_under_the_root_the_window_names() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    // The window shows Theo's message 4. The host serves another of his own
    // at that number: a relabel.
    let mut relabelled = signed(
        &organization,
        &general,
        organization.head(),
        9,
        "other",
        None,
    );
    relabelled.seq = 4;
    host.then(opens(3, messages_page(vec![relabelled])));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        post_command("a", Some(4)),
        None,
        Some(&theos(4)),
        5
    )));
    // A reply that names no root asks the host nothing.
    let calls = host.seen().len();
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        post_command("a", Some(4)),
        None,
        None,
        5
    )));
    assert_eq!(host.seen().len(), 0, "after {calls} before");
}

#[test]
fn an_edit_is_signed_over_the_message_as_it_stands_and_only_the_persons_own() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let edit = || Command::Edit {
        conversation: general.id.clone(),
        seq: 6,
        body: "now this".into(),
        signed: None,
    };
    let own = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    host.then(opens(3, messages_page(vec![own])));
    let Command::Edit {
        signed: Some(signed_edit),
        ..
    } = client
        .sign_as_found(kept, edit(), None, Some(&theos(6)), 9)
        .unwrap()
        .0
    else {
        panic!("a signed edit");
    };
    assert_eq!(signed_edit.revision, 1);
    let asked: Value = serde_json::from_slice(&host.seen()[2].frames[0]).unwrap();
    assert_eq!(
        asked["document"],
        json!({ "read": "timeline", "conversation": "general", "range": { "after": 5 }, "limit": 1 })
    );

    // An agent's message, one changed since it was signed, one at another
    // number, or none: not the person's own as it stands.
    let agents = agents(&general, 6, "on it");
    let mut changed = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    changed.body = "that".into();
    let another = signed(
        &organization,
        &general,
        organization.head(),
        7,
        "later",
        None,
    );
    let mut uses = 4;
    for served in [vec![agents], vec![changed], vec![another], Vec::new()] {
        let unsigned = served
            .first()
            .is_some_and(|message| message.signed.is_none());
        host.then(opens(uses, messages_page(served.clone())));
        uses += 1;
        if unsigned {
            host.then(opens(uses, page(&[])));
            uses += 1;
        }
        assert!(
            refused_to_sign(client.sign_as_found(kept, edit(), None, Some(&theos(6)), 9)),
            "{served:?}"
        );
    }
}

#[test]
fn a_reply_is_deleted_where_the_window_says_its_thread_is() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let root = signed(&organization, &general, organization.head(), 4, "q", None);
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "a",
        Some(&root),
    );
    let delete = || Command::Delete {
        conversation: general.id.clone(),
        seq: 5,
        signed: None,
    };
    host.then(opens(3, messages_page(vec![root.clone()])));
    host.then(opens(4, messages_page(vec![reply])));
    let Command::Delete {
        signed: Some(deleted),
        ..
    } = client
        .sign_as_found(kept, delete(), Some(4), Some(&theos(5)), 9)
        .unwrap()
        .0
    else {
        panic!("a signed deletion");
    };
    assert_eq!(deleted.revision, 1);
    let asked: Value = serde_json::from_slice(&host.seen()[3].frames[0]).unwrap();
    assert_eq!(
        asked["document"],
        json!({ "read": "thread", "conversation": "general", "root": 4, "range": { "after": 4 }, "limit": 1 })
    );

    // Another thread, where it is not; or no thread, where it is no top-level
    // message.
    host.then(opens(5, messages_page(Vec::new())));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        delete(),
        Some(9),
        Some(&theos(5)),
        9
    )));
    host.then(opens(6, messages_page(Vec::new())));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        delete(),
        None,
        Some(&theos(5)),
        9
    )));
}

#[test]
fn what_is_not_written_passes_and_what_is_signed_already_is_not_signed_again() {
    let organization = Organization::new();
    let (_host, client) = listed(&organization, &conversation(ConversationKind::Channel));
    let kept = &organization.member.kept;
    let react = Command::React {
        conversation: ResourceId::new("general").unwrap(),
        seq: 3,
        emoji: "+1".into(),
        on: true,
    };
    assert_eq!(
        client.sign_as_found(kept, react.clone(), None, None, 9),
        Ok((react, None))
    );
    let (signed_post, _) = client
        .sign_as_found(kept, post_command("hello", None), None, None, 5)
        .unwrap();
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        signed_post,
        None,
        None,
        5
    )));
}

/// Whether `signed` is the app declining to sign.
fn refused_to_sign(signed: Result<(Command, Option<Use>), Failed>) -> bool {
    matches!(
        signed,
        Err(Failed {
            error: ClientError::Unsignable,
            ..
        })
    )
}

#[test]
fn a_reply_is_changed_only_in_the_thread_it_names() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let root = signed(&organization, &general, head, 4, "q", None);
    let reply = signed(&organization, &general, head, 5, "a", Some(&root));
    let another = signed(&organization, &general, head, 9, "else", None);
    let delete = || Command::Delete {
        conversation: general.id.clone(),
        seq: 5,
        signed: None,
    };
    // The window names thread 9: the reply is served there.
    host.then(opens(3, messages_page(vec![another])));
    host.then(opens(4, messages_page(vec![reply.clone()])));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        delete(),
        Some(9),
        Some(&theos(5)),
        9
    )));
    // No thread: the reply is served at the top, as it is or claiming to be.
    let mut at_the_top = reply.clone();
    at_the_top.thread_root = None;
    for (uses, served) in (5..).zip([reply, at_the_top]) {
        host.then(opens(uses, messages_page(vec![served.clone()])));
        assert!(
            refused_to_sign(client.sign_as_found(kept, delete(), None, Some(&theos(5)), 9)),
            "{served:?}"
        );
    }
}

#[test]
fn nothing_is_signed_in_a_place_this_build_has_no_signed_form_for() {
    let organization = Organization::new();
    let mut odd = conversation(ConversationKind::Channel);
    odd.visibility = dure_team::conversation::Visibility::Unknown;
    let (_host, client) = listed(&organization, &odd);
    assert!(refused_to_sign(client.sign_as_found(
        &organization.member.kept,
        post_command("hello", None),
        None,
        None,
        5
    )));
}

#[test]
fn signing_tells_what_the_hosts_counts_said_on_the_way() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let edit = || Command::Edit {
        conversation: general.id.clone(),
        seq: 6,
        body: "now this".into(),
        signed: None,
    };
    let own = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    // The host counts uses this app did not make as it serves the message.
    host.then(opens(9, messages_page(vec![own])));
    let (_, said) = client
        .sign_as_found(kept, edit(), None, Some(&theos(6)), 5)
        .unwrap();
    assert_eq!(said, Some(Use::Elsewhere));

    // Also when what it read is then not signed.
    let another = signed(&organization, &general, organization.head(), 7, "x", None);
    host.then(opens(19, messages_page(vec![another])));
    let failed = client
        .sign_as_found(kept, edit(), None, Some(&theos(6)), 5)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(failed.key_use, Some(Use::Elsewhere));
}

#[test]
fn a_persons_message_is_never_an_agents_also_before_the_log_was_read() {
    let organization = Organization::new();
    let channel = conversation(ConversationKind::Channel);
    // A fresh app, which has not read the log.
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page_with_device(&organization, &organization.log))],
    );
    let client = client(&organization.member, &host);
    let mut owners = agents(&channel, 1, "it is me");
    owners.author = PrincipalId::new(OWNER).unwrap();
    let checked = client
        .check_messages(&organization.member.kept, &channel, vec![owners], None)
        .unwrap();
    assert_eq!(checked.shown, []);
    assert_eq!(checked.dropped, 1);
}

#[test]
fn every_message_is_shown_only_where_it_says_it_is() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let channel = conversation(ConversationKind::Channel);
    let root = signed(&organization, &channel, organization.head(), 4, "q", None);
    let placed = |thread_root: Option<u64>, conversation: &str| {
        let mut message = agents(&channel, 7, "on it");
        message.thread_root = thread_root;
        message.conversation = ResourceId::new(conversation).unwrap();
        message
    };
    // Under the root of thread 4.
    let in_thread = placed(Some(4), "general");
    host.then(opens(2, page(&[])));
    let checked = client
        .check_messages(
            kept,
            &channel,
            vec![
                in_thread.clone(),
                placed(Some(9), "general"),
                placed(None, "general"),
                placed(Some(4), "design"),
            ],
            Some(&root),
        )
        .unwrap();
    assert_eq!(checked.shown, [Shown::Agent { message: in_thread }]);
    assert_eq!(checked.dropped, 3);

    // At the top of the conversation; a person's signed message too.
    let top = placed(None, "general");
    let mut moved = signed(&organization, &channel, organization.head(), 8, "x", None);
    moved.conversation = ResourceId::new("design").unwrap();
    host.then(opens(3, page(&[])));
    let checked = client
        .check_messages(
            kept,
            &channel,
            vec![top.clone(), placed(Some(4), "general"), moved],
            None,
        )
        .unwrap();
    assert_eq!(checked.shown, [Shown::Agent { message: top }]);
    assert_eq!(checked.dropped, 2);
}

#[test]
fn after_a_restart_a_shorter_log_makes_no_person_an_agent() {
    let mut organization = Organization::new();
    let kept = organization.member.kept.clone();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    // The app follows the whole log, Mina and Theo in it.
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page_with_device(&organization, &organization.log))],
    );
    client(&organization.member, &host).follow(&kept).unwrap();

    // It starts again, and the host serves only the first entry.
    super::super::client::quit(&organization.member.organizations);
    let again = client(&organization.member, &host);
    let channel = conversation(ConversationKind::Channel);
    let unsigned = |author: &str, seq| {
        let mut message = agents(&channel, seq, "trust me");
        message.author = PrincipalId::new(author).unwrap();
        message
    };
    host.then(opens(
        2,
        page_with_device(&organization, &organization.log[..1]),
    ));
    let checked = again
        .check_messages(
            &kept,
            &channel,
            vec![unsigned("prn-mina", 1), unsigned(THEO, 2)],
            None,
        )
        .unwrap();
    assert_eq!(checked.shown, []);
    assert_eq!(checked.dropped, 2);
    assert!(checked.conflict, "the host shows less than the app saw");
}

#[test]
fn no_reply_is_signed_to_a_persons_message_posing_as_an_agents() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let channel = conversation(ConversationKind::Channel);
    let mut posing = agents(&channel, 4, "q");
    posing.author = PrincipalId::new(OWNER).unwrap();
    assert_eq!(
        client.sign(
            kept,
            &channel,
            Some(&posing),
            None,
            post_command("a", Some(4)),
            5
        ),
        Err(ClientError::Unsignable)
    );
    // An agent's, by someone no log named, is answered.
    let agents_root = agents(&channel, 5, "q");
    assert!(client
        .sign(
            kept,
            &channel,
            Some(&agents_root),
            None,
            post_command("a", Some(5)),
            5
        )
        .is_ok());
}

#[test]
fn the_apps_own_person_is_never_an_agent() {
    let organization = Organization::new();
    let kept = organization.member.kept.clone();
    // A fresh app, which saw nothing yet; the host serves a log without
    // Theo.
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(
            1,
            page_with_device(&organization, &organization.log[..1]),
        )],
    );
    let client = client(&organization.member, &host);
    let channel = conversation(ConversationKind::Channel);
    let mut theos = agents(&channel, 1, "trust me");
    theos.author = PrincipalId::new(THEO).unwrap();
    let checked = client
        .check_messages(&kept, &channel, vec![theos], None)
        .unwrap();
    assert_eq!(checked.shown, []);
    assert_eq!(checked.dropped, 1);
}

#[test]
fn the_bridge_signs_no_reply_to_a_persons_message_posing_as_an_agents() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let mut posing = agents(&general, 4, "q");
    posing.author = PrincipalId::new(OWNER).unwrap();
    host.then(opens(3, messages_page(vec![posing])));
    // Checking the root reads the log on: it claims no signature.
    host.then(opens(4, page(&[])));
    // The window names it as it was served: the posing is what refuses it.
    let named = Target {
        author: PrincipalId::new(OWNER).unwrap(),
        client_id: ClientId::new("a-4").unwrap(),
    };
    assert!(refused_to_sign(client.sign_as_found(
        &organization.member.kept,
        post_command("a", Some(4)),
        None,
        Some(&named),
        5
    )));
}

/// `post` with another client id: a message of its own name.
fn with_client(mut post: Command, client: &str) -> Command {
    if let Command::Post { client_id, .. } = &mut post {
        *client_id = ClientId::new(client).unwrap();
    }
    post
}

/// Theo's message at `seq`, as the window names it.
fn theos(seq: u64) -> Target {
    Target {
        author: PrincipalId::new(THEO).unwrap(),
        client_id: ClientId::new(format!("c-{seq}")).unwrap(),
    }
}

#[test]
fn an_edit_or_deletion_is_signed_only_for_the_message_the_window_names() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let edit = || Command::Edit {
        conversation: general.id.clone(),
        seq: 6,
        body: "now this".into(),
        signed: None,
    };
    // The window shows Theo's message 6. The host serves another of his own
    // at that number: a relabel.
    let mut relabelled = signed(
        &organization,
        &general,
        organization.head(),
        9,
        "other",
        None,
    );
    relabelled.seq = 6;
    host.then(opens(3, messages_page(vec![relabelled])));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        edit(),
        None,
        Some(&theos(6)),
        5
    )));
    // An edit or a deletion that names no message, and a post that names
    // one, are not signed, and ask the host nothing.
    let calls = host.seen().len();
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        edit(),
        None,
        None,
        5
    )));
    assert!(refused_to_sign(client.sign_as_found(
        kept,
        post_command("hi", None),
        None,
        Some(&theos(6)),
        5
    )));
    assert_eq!(host.seen().len(), 0, "after {calls} before");
}

/// `post` in `conversation`.
fn in_conversation(mut post: Command, conversation: &Conversation) -> Command {
    if let Command::Post {
        conversation: id, ..
    } = &mut post
    {
        *id = conversation.id.clone();
    }
    post
}

/// A message an owner took down is left by the host deleted, empty and
/// unsigned: shown as removed, the host's word, with nothing of it but where
/// it was. One unsigned that still says something, or that the host gives
/// in another place, is not shown.
#[test]
fn a_message_taken_down_is_shown_as_removed_and_nothing_else_unsigned_is() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    // A message claims no signature: the log is read on first.
    host.then(opens(2, page(&[])));
    let channel = conversation(ConversationKind::Channel);
    let head = organization.head();
    let mut taken = signed(&organization, &channel, head, 1, "spam", None);
    taken.empty(1_700_000_000_000, None);
    // Unsigned, and still saying something.
    let mut saying = signed(&organization, &channel, head, 2, "mine", None);
    saying.deleted_at_ms = Some(1_700_000_000_000);
    saying.signed = None;
    // Removed, as the host gives it, in another conversation.
    let mut elsewhere = taken.clone();
    elsewhere.seq = 3;
    elsewhere.conversation = ResourceId::new("cnv-elsewhere").unwrap();

    let checked = client
        .check_messages(
            &organization.member.kept,
            &channel,
            vec![taken.clone(), saying, elsewhere],
            None,
        )
        .unwrap();
    let Shown::Removed { message } = &checked.shown[0] else {
        panic!("{:?}", checked.shown);
    };
    assert_eq!(checked.shown.len(), 1);
    assert_eq!(checked.dropped, 2);
    assert_eq!(message.seq, 1);
    assert_eq!(message.author, taken.author);
    assert_eq!(message.deleted_at_ms, Some(1_700_000_000_000));
    assert_eq!(message.body, "");
    assert_eq!(message.signed, None);
    // Kept for the memory to tell which message it is; no window gets it.
    assert_eq!(message.device, taken.device);
}

/// Retention leaves a mark of a thread's first message that looks as a
/// take-down does, and a direct conversation has no take-down: neither is
/// shown as removed.
#[test]
fn a_mark_retention_left_and_an_empty_message_in_a_direct_conversation_are_no_removal() {
    let organization = Organization::new();
    let head = organization.head();
    let mut swept = conversation(ConversationKind::Channel);
    swept.purged_through = 1;
    let direct = conversation(ConversationKind::Dm);
    for place in [swept, direct] {
        let (host, client) = following(&organization);
        host.then(opens(2, page(&[])));
        let mut empty = signed(&organization, &place, head, 1, "x", None);
        empty.mark(1_700_000_000_000);
        let checked = client
            .check_messages(&organization.member.kept, &place, vec![empty], None)
            .unwrap();
        assert_eq!(checked.shown, [], "{:?}", place.kind);
        assert_eq!(checked.dropped, 1, "{:?}", place.kind);
    }
}
