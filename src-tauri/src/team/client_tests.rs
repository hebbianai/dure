use base64::Engine as _;
use dure_team::conversation::Range;
use dure_team::id::{Handle, ResourceId, RoleName};
use dure_team::identity::{
    Change, Entry, InvalidEntry, LogHead, MembershipLog, NoAuthority, SentCommand, Signed,
};
use dure_team::names::role;
use serde_json::json;

use super::super::record::Progress;
use super::super::test_host::*;
use super::*;

fn timeline() -> Query {
    Query::Timeline {
        conversation: ResourceId::new("general").unwrap(),
        range: Range::Latest,
        limit: 50,
    }
}

fn ask(client: &DeviceClient, member: &Member) -> Result<Answered<Value>, Failed> {
    client.query(&member.kept, &["conversations.read.v1"], &timeline())
}

fn failed(error: ClientError, key_use: Option<Use>) -> Result<Answered<Value>, Failed> {
    Err(Failed { error, key_use })
}

fn post(client_id: &ClientId, body: String) -> Command {
    Command::Post {
        conversation: ResourceId::new("general").unwrap(),
        thread: None,
        body,
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: client_id.clone(),
        // This transport carries a command whole and looks at nothing in it.
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

/// The count as a record keeps it, after these hellos were sent and none
/// has ended.
fn saved_after(sent: usize) -> Value {
    let mut uses = KeyUses::default();
    for _ in 0..sent {
        let _ = uses.send();
    }
    serde_json::to_value(uses).unwrap()
}

#[test]
fn a_question_goes_out_signed_for_its_own_session_and_counted_first() {
    let member = member();
    let host = TestHost::new(&member.organizations, [answers(1)]);

    let answered = ask(&client(&member, &host), &member).unwrap();
    assert_eq!(
        answered,
        Answered {
            document: json!({ "answer": 1 }),
            key_use: Use::Own,
        }
    );

    let [seen] = host.seen().try_into().unwrap();
    assert_eq!(seen.saved, saved_after(1));
    let credential = Credential::parse(&seen.token).unwrap();
    assert_eq!(
        credential.opener,
        Opener::Device(member.kept.joined().device.clone())
    );
    let session = Session {
        organization: member.kept.joined().organization.clone(),
        host: HostFingerprint::new(PIN_DIGEST),
        exported: seen.exported,
    };
    assert!(credential.opens(&session, member.keys.device(), &member.keys));
    let other_session = Session {
        exported: [0; 32],
        ..session
    };
    assert!(!credential.opens(&other_session, member.keys.device(), &member.keys));
    assert_eq!(
        seen.frames,
        [serde_json::to_vec(&ToHost::Query {
            requires: vec!["conversations.read.v1".to_owned()],
            document: timeline(),
        })
        .unwrap()]
    );
}

#[test]
fn a_count_the_apps_own_hellos_do_not_explain_is_a_use_somewhere_else() {
    let member = member();
    let host = TestHost::new(&member.organizations, [answers(1), answers(3)]);
    let client = client(&member, &host);

    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Elsewhere);
}

#[test]
fn a_use_somewhere_else_is_told_when_the_call_is_cut_after_the_open() {
    let member = member();
    let host = TestHost::new(
        &member.organizations,
        [
            Step {
                signs: true,
                opened: open(3),
                ended: Err(HubClientError::ConnectionLost),
            },
            answers(4),
        ],
    );
    let client = client(&member, &host);

    assert_eq!(
        ask(&client, &member),
        failed(
            ClientError::Hub(HubClientError::ConnectionLost),
            Some(Use::Elsewhere)
        )
    );
    // It is told once.
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
}

fn progress(member: &Member) -> Progress {
    member
        .organizations
        .find(&member.kept.joined().organization)
        .unwrap()
        .unwrap()
        .joined()
        .progress
        .clone()
}

#[test]
fn a_use_somewhere_else_is_kept_until_the_person_is_told() {
    let member = member();
    let host = TestHost::new(
        &member.organizations,
        [
            answers(1),
            answers(3),
            Step {
                signs: true,
                opened: open(5),
                ended: Err(HubClientError::ConnectionLost),
            },
        ],
    );
    let client = client(&member, &host);
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
    assert_eq!(progress(&member).untold(), 0);

    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Elsewhere);
    // Kept at once, not with the next hello.
    assert_eq!(
        (progress(&member).noticed, progress(&member).untold()),
        (1, 1)
    );

    // The app stops before anyone looked: the record still has it.
    quit(&member.organizations);
    let client = DeviceClient::with_calls(member.organizations.clone(), Box::new(host.clone()));
    assert_eq!(progress(&member).untold(), 1);
    assert!(ask(&client, &member).is_err());
    assert_eq!(
        (progress(&member).noticed, progress(&member).untold()),
        (2, 2)
    );

    // Told of the first only: the second stays.
    client.told(&member.kept, 1).unwrap();
    assert_eq!(
        (progress(&member).noticed, progress(&member).untold()),
        (2, 1)
    );
    client.told(&member.kept, 2).unwrap();
    assert_eq!(
        (progress(&member).noticed, progress(&member).untold()),
        (2, 0)
    );
}

#[test]
fn a_hello_whose_answer_was_lost_explains_the_next_count() {
    let member = member();
    let host = TestHost::new(&member.organizations, [lost(), answers(2), answers(4)]);
    let client = client(&member, &host);

    assert_eq!(
        ask(&client, &member),
        failed(ClientError::Hub(HubClientError::ConnectionLost), None)
    );
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
    // Once a count took it in, it explains nothing more.
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Elsewhere);
}

#[test]
fn nothing_is_counted_or_written_for_a_host_never_reached() {
    let member = member();
    let host = TestHost::new(&member.organizations, [unreachable(), answers(1)]);
    let client = client(&member, &host);

    assert!(matches!(
        ask(&client, &member),
        Err(Failed {
            error: ClientError::Hub(HubClientError::Unreachable(_)),
            key_use: None,
        })
    ));
    assert_eq!(
        member
            .organizations
            .find(&member.kept.joined().organization)
            .unwrap(),
        Some(member.kept.clone())
    );
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
    let [seen] = host.seen().try_into().unwrap();
    assert_eq!(seen.saved, saved_after(1));
}

#[test]
fn nothing_is_counted_or_sent_when_the_key_cannot_sign() {
    let member = member();
    member
        .organizations
        .keys(&member.kept)
        .unwrap()
        .forget()
        .unwrap();
    let host = TestHost::new(&member.organizations, [answers(1)]);

    assert_eq!(
        ask(&client(&member, &host), &member),
        failed(ClientError::NotSigned, None)
    );
    assert!(host.seen().is_empty());
    assert_eq!(
        member
            .organizations
            .find(&member.kept.joined().organization)
            .unwrap(),
        Some(member.kept.clone())
    );
}

#[cfg(unix)]
#[test]
fn a_hello_whose_count_could_not_be_saved_never_counts() {
    let member = member();
    let host = TestHost::new(&member.organizations, [answers(1), answers(1), answers(3)]);
    let client = client(&member, &host);
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);

    {
        let Some(_failing) = saves_fail(&member) else {
            eprintln!("skipped: this account writes to a read-only directory");
            return;
        };
        assert!(matches!(
            ask(&client, &member),
            Err(Failed {
                error: ClientError::Record(_),
                key_use: None,
            })
        ));
    }
    // Only the first hello went out.
    assert_eq!(host.seen().len(), 1);

    // Someone else used the key once, then this device does: the host has
    // counted 3, and only 2 of them are this device's.
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Elsewhere);
}

#[test]
fn the_count_outlives_the_app() {
    let member = member();
    let host = TestHost::new(&member.organizations, [answers(1), lost()]);
    let before = client(&member, &host);
    assert_eq!(ask(&before, &member).unwrap().key_use, Use::Own);
    assert!(ask(&before, &member).is_err());
    drop(before);
    quit(&member.organizations);

    // The host counted the hello whose answer was lost, and then this one.
    host.then(answers(3));
    let after = client(&member, &host);
    assert_eq!(ask(&after, &member).unwrap().key_use, Use::Own);

    // One more that the app did not send is someone else's.
    host.then(answers(5));
    assert_eq!(ask(&after, &member).unwrap().key_use, Use::Elsewhere);
}

#[test]
fn two_clients_over_one_home_share_their_count() {
    let member = member();
    let host = TestHost::new(&member.organizations, [answers(1), answers(2), answers(3)]);
    let first = client(&member, &host);
    let second = client(&member, &host);

    assert_eq!(ask(&first, &member).unwrap().key_use, Use::Own);
    assert_eq!(ask(&second, &member).unwrap().key_use, Use::Own);
    assert_eq!(ask(&first, &member).unwrap().key_use, Use::Own);
}

#[test]
fn a_change_carries_the_devices_word_over_the_bytes_it_sent() {
    let member = member();
    let host = TestHost::new(
        &member.organizations,
        [opens(
            1,
            json!({ "frame": "reply", "document": { "reply": "done" } }),
        )],
    );
    let client_id = ClientId::new("c-1").unwrap();
    let post = post(&client_id, "hello".into());

    let replied = client(&member, &host)
        .command(&member.kept, &["messages.post.v1"], &post, &client_id)
        .unwrap();
    assert_eq!(replied.document, Reply::Done);

    let [seen] = host.seen().try_into().unwrap();
    assert_eq!(seen.client_id.as_deref(), Some("c-1"));
    let [command, attestation] = seen.frames.try_into().unwrap();
    let read: ToHost<Command> = serde_json::from_slice(&command).unwrap();
    assert_eq!(
        read,
        ToHost::Command {
            requires: vec!["messages.post.v1".to_owned()],
            document: post,
        }
    );
    let ToHost::Attestation(attestation) =
        serde_json::from_slice::<ToHost<Value>>(&attestation).unwrap()
    else {
        panic!("an attestation");
    };
    assert_eq!(attestation.device, member.kept.joined().device);
    assert!(!attestation.presence);
    let sent = SentCommand {
        organization: &member.kept.joined().organization,
        client_id: &client_id,
        bytes: &command,
    };
    assert!(attestation.holds(&sent, member.keys.device(), &member.keys));
    let mut other_bytes = command.clone();
    other_bytes.push(b' ');
    let other = SentCommand {
        bytes: &other_bytes,
        ..sent
    };
    assert!(!attestation.holds(&other, member.keys.device(), &member.keys));
}

#[test]
fn a_change_too_large_for_its_frame_is_never_sent() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let client_id = ClientId::new("c-1").unwrap();
    let post = post(&client_id, "\"".repeat(40 * 1024));

    let refused = client(&member, &host).command(&member.kept, &[], &post, &client_id);
    assert_eq!(refused, Err(ClientError::TooLarge.into()));
    assert!(host.seen().is_empty());
}

#[test]
fn a_refusal_in_place_of_the_open_is_the_hosts_and_its_hello_counts() {
    let member = member();
    let refused = json!({ "frame": "refused", "document": { "refused": "busy" } });
    let host = TestHost::new(
        &member.organizations,
        [
            Step {
                signs: true,
                opened: None,
                ended: Err(HubClientError::Refused(frame(refused))),
            },
            answers(2),
            answers(4),
        ],
    );
    let client = client(&member, &host);

    assert_eq!(
        ask(&client, &member),
        failed(ClientError::Refused(json!({ "refused": "busy" })), None)
    );
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
    // Once a count took it in, it explains nothing more.
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Elsewhere);
}

#[test]
fn a_refusal_after_the_open_still_takes_the_hosts_count() {
    let member = member();
    let refused = json!({ "frame": "refused", "document": { "refused": "frozen" } });
    let host = TestHost::new(
        &member.organizations,
        [
            Step {
                signs: true,
                opened: open(1),
                ended: Err(HubClientError::Refused(frame(refused))),
            },
            answers(2),
            answers(4),
        ],
    );
    let client = client(&member, &host);

    assert_eq!(
        ask(&client, &member),
        failed(
            ClientError::Refused(json!({ "refused": "frozen" })),
            Some(Use::Own)
        )
    );
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Own);
    assert_eq!(ask(&client, &member).unwrap().key_use, Use::Elsewhere);
}

#[test]
fn a_frame_out_of_place_is_no_answer() {
    let member = member();
    let host = TestHost::new(
        &member.organizations,
        [
            // An open without the count a device's session has.
            Step {
                signs: true,
                opened: Some(frame(json!({ "frame": "open" }))),
                ended: Ok(frame(json!({ "frame": "answer", "document": {} }))),
            },
            // A reply to a question.
            Step {
                signs: true,
                opened: open(2),
                ended: Err(out_of_place()),
            },
            // Something else where the open belongs.
            Step {
                signs: true,
                opened: None,
                ended: Err(out_of_place()),
            },
            // An answer without its document.
            opens(3, json!({ "frame": "answer" })),
        ],
    );
    let client = client(&member, &host);

    assert_eq!(ask(&client, &member), failed(ClientError::Frame, None));
    assert_eq!(
        ask(&client, &member),
        failed(ClientError::Frame, Some(Use::Own))
    );
    assert_eq!(ask(&client, &member), failed(ClientError::Frame, None));
    assert_eq!(
        ask(&client, &member),
        failed(ClientError::Frame, Some(Use::Own))
    );
}

#[test]
fn a_pin_is_read_as_its_digest() {
    let pin = base64::engine::general_purpose::STANDARD_NO_PAD.encode(PIN_DIGEST);
    assert_eq!(
        host_fingerprint(&format!("SHA256:{pin}")),
        Ok(HostFingerprint::new(PIN_DIGEST))
    );
    assert_eq!(host_fingerprint(&pin), Err(ClientError::Host));
    assert_eq!(host_fingerprint("SHA256:AAAA"), Err(ClientError::Host));
}

/// A change that needs approval goes out as any other, and says that the
/// person was there. This one's keys are in a disposable test root, where
/// nobody is asked.
#[test]
fn an_approved_change_says_that_the_person_was_there() {
    let member = member();
    let host = TestHost::new(
        &member.organizations,
        [
            lost(),
            opens(
                2,
                json!({ "frame": "reply", "document": { "reply": "done" } }),
            ),
        ],
    );
    let client = client(&member, &host);
    let client_id = ClientId::new("c-1").unwrap();
    let joined = member.kept.joined();
    let log = led_by(&member);

    let cancel = Management::CancelInvite {
        key: joined.device_key,
    };
    let requires = ["members.v1"];
    let approved = client
        .approve(&member.kept, sealed(&log), cancel, &requires, &client_id)
        .unwrap();
    // The first answer is lost. The same bytes go out again.
    let lost = client.send_attested(&member.kept, &approved).unwrap_err();
    assert!(matches!(lost.error, ClientError::Hub(_)));
    let replied = client.send_attested(&member.kept, &approved).unwrap();
    assert_eq!(replied.document, Reply::Done);

    let [first, seen] = host.seen().try_into().unwrap();
    assert_eq!(first.frames, seen.frames);
    assert_eq!(seen.client_id.as_deref(), Some("c-1"));
    let [command, attestation] = seen.frames.try_into().unwrap();
    let read: ToHost<Command> = serde_json::from_slice(&command).unwrap();
    assert_eq!(
        read,
        ToHost::Command {
            requires: vec!["members.v1".to_owned()],
            document: Command::CancelInvite {
                key: joined.device_key
            },
        }
    );
    let ToHost::Attestation(attestation) =
        serde_json::from_slice::<ToHost<Value>>(&attestation).unwrap()
    else {
        panic!("an attestation");
    };
    assert!(attestation.presence);
    let sent = SentCommand {
        organization: &joined.organization,
        client_id: &client_id,
        bytes: &command,
    };
    assert!(attestation.holds(&sent, member.keys.device(), &member.keys));
}

/// What this app's own log does not allow never reaches the host.
#[test]
fn a_change_the_log_does_not_allow_opens_no_session() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let client_id = ClientId::new("c-1").unwrap();
    let error = client(&member, &host)
        .approve(
            &member.kept,
            sealed(&led_by(&member)),
            Management::Leave { at_ms: 1 },
            &["members.v1"],
            &client_id,
        )
        .unwrap_err();
    let last_owner = InvalidEntry::NoAuthority(NoAuthority::LastOwner);
    assert!(matches!(
        error,
        ClientError::Management(NotManaged::Log(refused)) if refused == last_owner
    ));
    assert!(host.seen().is_empty());
}

/// What the app's sealed record would say.
fn sealed(log: &MembershipLog) -> SealedState<'_> {
    SealedState {
        name: "Harbor",
        log,
    }
}

/// A log whose one entry says that `member` created the organization.
fn led_by(member: &Member) -> MembershipLog {
    let joined = member.kept.joined();
    let person = dure_team::identity::Member {
        principal: joined.principal.clone(),
        person_key: joined.person_key,
        role: RoleName::new(role::ORGANIZATION_OWNER).unwrap(),
        handle: Handle::new("mina").unwrap(),
        display_name: "Mina".into(),
    };
    let first = Entry {
        seq: 1,
        prev: LogHead::START.hash,
        change: Change::Member {
            by: joined.principal.clone(),
            member: person,
        },
    };
    let (organization, root_key) = (&joined.organization, &joined.root_key);
    let first = Signed::sign(first, organization, &member.keys, &joined.person_key).unwrap();
    let mut log = MembershipLog::read_by(joined.person_key, Default::default());
    log.extend(organization, root_key, &member.keys, [&first])
        .unwrap();
    log
}
