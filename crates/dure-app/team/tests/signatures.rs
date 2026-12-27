//! What people sign of their messages: what a host takes, what it keeps, and
//! that every app finds it to be its author's word.

mod support;

use dure_team::conversation::{Message, Visibility};
use dure_team::host::{Answer, Caller, Command, HostFacts, Query, Refusal, Reply, SignedPost};
use dure_team::id::{ClientId, DeviceId, KeystoreClass, PrincipalId, ResourceId};
use dure_team::identity::{
    DeviceCertificate, EntryHash, LogHead, Membership, MembershipLog, MessageName, PersonRef,
    Place, RootName, Seen, Trust, Unverified,
};
use dure_team::memory::{LinkRefusal, MemoryHost};
use dure_team::principal::OrganizationKind;
use serde_json::json;
use support::app::{self, sign_under};
use support::keys::TestKeys;
use support::member::Team;
use support::world::{
    HARBOR, NOW, World, caller, caller_at, caller_when, certify, conversation, device_of, org,
    organization, principal, take_down,
};

/// Someone's app: the membership log it read from the host, and whose each
/// device is.
struct App {
    root: PrincipalId,
    log: MembershipLog,
    devices: Vec<DeviceCertificate>,
}

impl App {
    fn of(host: &MemoryHost, root: &PrincipalId, root_key: &str, asks: &Caller) -> Self {
        let query = Query::Members {
            after: 0,
            superseded_after: 0,
            limit: 100,
        };
        let policy = dure_team::policy::Policy::v1();
        let Ok(Answer::Members(page)) = host.ask(&policy, asks, &query) else {
            panic!("{} reads the log", asks.principal);
        };
        let mut log = MembershipLog::read_by(TestKeys::public("the reader"), Seen::default());
        let entries = page.entries.iter().map(|logged| &logged.entry);
        log.extend(
            &org(HARBOR),
            &TestKeys::public(root_key),
            &TestKeys::default(),
            entries,
        )
        .expect("the log holds");
        let devices = page.entries.iter().filter_map(|it| it.device.clone());
        Self {
            root: root.clone(),
            devices: devices.collect(),
            log,
        }
    }

    /// Whose word a message is, as it travels from the host. `None` when no
    /// signature covers it.
    fn whose(
        &self,
        host: &MemoryHost,
        id: &ResourceId,
        seq: u64,
    ) -> Option<Result<PersonRef, Unverified>> {
        let message = served(host, id, seq);
        let root = message.thread_root.map(|root| served(host, id, root));
        self.finds(host, id, &message, root.as_ref())
    }

    /// The same for a message as a host shows it in `id`, beside the one it
    /// says the thread began with.
    fn finds(
        &self,
        host: &MemoryHost,
        id: &ResourceId,
        message: &Message,
        root: Option<&Message>,
    ) -> Option<Result<PersonRef, Unverified>> {
        let found = host.conversation(id).expect("a conversation");
        let root = root.map(RootName::of);
        let name = MessageName::of(message)?;
        let place = Place::of(&found).expect("a known place");
        let (written, signature) = message.written(&name, place, root.as_ref())?;
        let trust = Trust {
            organization: &org(HARBOR),
            root_key: &TestKeys::public(&app::person_key(&self.root)),
            log: &self.log,
            keys: &TestKeys::default(),
        };
        Some(trust.message(&self.devices, &written, signature))
    }
}

/// A message as it travels.
fn served(host: &MemoryHost, id: &ResourceId, seq: u64) -> Message {
    let message = host.message(id, seq).expect("a message");
    let travels = serde_json::to_value(message).expect("encodes");
    serde_json::from_value(travels).expect("decodes")
}

fn vera(world: &World) -> App {
    let mina = principal("prn-mina");
    App::of(&world.host, &mina, "prn-mina person", &caller("prn-vera"))
}

fn person(name: &str) -> PersonRef {
    PersonRef {
        principal: principal(name),
        person_key: TestKeys::public(&format!("{name} person")),
    }
}

/// Harbor with two open channels that Mina, Theo and Zoe are in.
fn harbor() -> World {
    let mut world = World::harbor();
    for channel in ["general", "plans"] {
        world.channel("prn-mina", channel, Visibility::Open);
        world.join("prn-theo", channel);
        world.join("prn-zoe", channel);
    }
    world
}

fn kept(world: &World, seq: u64) -> Message {
    let message = world.host.message(&conversation("general"), seq);
    message.expect("a message")
}

fn revision(message: &Message) -> Option<u64> {
    let signed = message.signed.as_ref()?;
    Some(signed.signature.version.revision)
}

fn edit(seq: u64, body: &str) -> Command {
    Command::Edit {
        conversation: conversation("general"),
        seq,
        body: body.to_string(),
        signed: None,
    }
}

fn delete(seq: u64) -> Command {
    Command::Delete {
        conversation: conversation("general"),
        seq,
        signed: None,
    }
}

fn unsigned(what: &'static str) -> Refusal {
    Refusal::InvalidSignature(what.into())
}

/// What the host kept is what the author signed: posted, changed and deleted.
#[test]
fn what_people_write_is_their_word_in_every_app() {
    let mut world = harbor();
    let app = vera(&world);
    let general = conversation("general");
    let says = |world: &World, seq, author: &str| {
        let found = app.whose(&world.host, &general, seq);
        assert_eq!(found, Some(Ok(person(author))), "{seq}");
    };
    let zoe = principal("prn-zoe");
    world.post("prn-theo", "general", None, "Shipping at 3.\nOK?", &[&zoe]);
    world.post("prn-zoe", "general", Some(1), "yes", &[]);
    // A reply to a reply is in the thread of the first, and signed as that.
    world.post("prn-theo", "general", Some(2), "good", &[]);
    for (seq, author) in [(1, "prn-theo"), (2, "prn-zoe"), (3, "prn-theo")] {
        says(&world, seq, author);
        let message = kept(&world, seq);
        assert_eq!(message.device, Some(device_of(author)));
        assert_eq!(message.sent_at_ms, Some(NOW.unsigned_abs()));
        assert_eq!(revision(&message), Some(0));
    }

    let later = NOW + 5_000;
    let changed = world.run_at("prn-theo", later, edit(1, "Shipping at 4."));
    assert_eq!(changed, Ok(Reply::Done));
    says(&world, 1, "prn-theo");
    let message = kept(&world, 1);
    // When it was sent is still when it was sent.
    assert_eq!(message.sent_at_ms, Some(NOW.unsigned_abs()));
    let signed = message.signed.expect("signed").signature.version;
    assert_eq!(signed.revision, 1);
    assert_eq!(signed.edited_at_ms, Some(later.unsigned_abs()));

    assert_eq!(world.run_at("prn-theo", later, delete(1)), Ok(Reply::Done));
    says(&world, 1, "prn-theo");
    let message = kept(&world, 1);
    assert_eq!((message.body.as_str(), message.sent_at_ms), ("", None));
    assert_eq!(message.device, Some(device_of("prn-theo")));
    assert_eq!(revision(&message), Some(2));
    // What replies to it names it all the same.
    says(&world, 2, "prn-zoe");
}

/// A direct conversation is signed as one between its two people.
#[test]
fn a_direct_message_is_its_author_s_word() {
    let mut world = harbor();
    let zoe = principal("prn-zoe");
    world
        .open_dm("prn-theo", "dm-theo-zoe", &zoe, "general")
        .expect("opened");
    world.post("prn-theo", "dm-theo-zoe", None, "a word?", &[]);
    world.post("prn-zoe", "dm-theo-zoe", None, "sure", &[]);
    let app = vera(&world);
    let dm = conversation("dm-theo-zoe");
    assert_eq!(app.whose(&world.host, &dm, 1), Some(Ok(person("prn-theo"))));
    assert_eq!(app.whose(&world.host, &dm, 2), Some(Ok(person("prn-zoe"))));
}

/// Whatever its author did not sign, as it stands and where it stands, is not
/// taken.
#[test]
fn a_post_that_its_author_did_not_sign_as_it_is_is_refused() {
    let mut world = harbor();
    world.post("prn-mina", "general", None, "hello", &[]);
    let theo = caller("prn-theo");
    let zoe = principal("prn-zoe");
    let plain = world.message("general", None, "Shipping at 3.", &[&zoe]);
    let good = world.sign(&theo, plain.clone());
    let with = |change: &dyn Fn(&mut Command)| {
        let mut command = good.clone();
        change(&mut command);
        command
    };
    let by = |key: &str| app::sign(&world.host, &org(HARBOR), &theo, key, plain.clone());
    let forged = [
        ("no signature", plain.clone()),
        ("someone else's device", by("prn-zoe device")),
        ("the author's own key", by("prn-theo person")),
        (
            "another text",
            with(&|it| {
                if let Command::Post { body, .. } = it {
                    *body = "Shipping at 4.".to_string();
                }
            }),
        ),
        (
            "nobody named",
            with(&|it| {
                if let Command::Post { mentions, .. } = it {
                    mentions.clear();
                }
            }),
        ),
        (
            "another channel",
            with(&|it| {
                if let Command::Post {
                    conversation: to, ..
                } = it
                {
                    *to = conversation("plans");
                }
            }),
        ),
        (
            "a reply",
            with(&|it| {
                if let Command::Post { thread, .. } = it {
                    *thread = Some(1);
                }
            }),
        ),
        (
            "another client id",
            with(&|it| {
                if let Command::Post { client_id, .. } = it {
                    *client_id = ClientId::new("c-other").expect("valid");
                }
            }),
        ),
        (
            "another time",
            with(&|it| {
                if let Command::Post {
                    signed: Some(signed),
                    ..
                } = it
                {
                    signed.sent_at_ms += 1;
                }
            }),
        ),
    ];
    let written = world.host.written();
    for (what, command) in &forged {
        let taken = world.host.run(&world.policy, &theo, command);
        assert_eq!(taken, Err(unsigned("message")), "{what}");
    }
    // From no device there is nobody's signature, also through a backend.
    for from in [caller("prn-theo"), caller_at("prn-theo", "home-theo")] {
        let from = Caller {
            device: None,
            ..from
        };
        let taken = world.host.run(&world.policy, &from, &good);
        assert_eq!(taken, Err(unsigned("message")));
    }
    // Nor does Zoe's device send what Theo's signed.
    let taken = world.host.run(&world.policy, &caller("prn-zoe"), &good);
    assert_eq!(taken, Err(unsigned("message")));
    assert_eq!(world.host.written(), written);

    let posted = world.host.run(&world.policy, &theo, &good);
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 2, .. })),
        "{posted:?}"
    );
    // Sent again, it is the same message, also without what was signed.
    let written = world.host.written();
    for command in [&good, &plain] {
        assert_eq!(world.host.run(&world.policy, &theo, command), posted);
    }
    assert_eq!(world.host.written(), written);
}

/// The same for what changes a message.
#[test]
fn an_edit_or_a_deletion_that_its_author_did_not_sign_is_refused() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "Shipping at 3.", &[]);
    let theo = caller("prn-theo");
    let (edit, delete) = (edit(1, "Shipping at 4."), delete(1));
    let mut other_text = world.sign(&theo, edit.clone());
    if let Command::Edit { body, .. } = &mut other_text {
        *body = "Never mind.".to_string();
    }
    // One signature is never taken for the other kind of change.
    let mut as_delete = world.sign(&theo, delete.clone());
    if let (
        Command::Edit {
            signed: Some(edited),
            ..
        },
        Command::Delete {
            signed: Some(deleted),
            ..
        },
    ) = (world.sign(&theo, edit.clone()), &mut as_delete)
    {
        deleted.signature = edited.signature;
    }
    let by_zoe = |command: &Command| {
        app::sign(
            &world.host,
            &org(HARBOR),
            &theo,
            "prn-zoe device",
            command.clone(),
        )
    };
    let before = kept(&world, 1);
    for (what, command) in [
        ("edit", edit.clone()),
        ("edit", by_zoe(&edit)),
        ("edit", other_text),
        ("delete", delete.clone()),
        ("delete", by_zoe(&delete)),
        ("delete", as_delete),
    ] {
        let taken = world.host.run(&world.policy, &theo, &command);
        assert_eq!(taken, Err(unsigned(what)), "{command:?}");
    }
    assert_eq!(kept(&world, 1), before);
}

/// Each change is on the version before it. Sent again it is done, and
/// changes nothing. A deletion is the last.
#[test]
fn a_message_s_versions_follow_one_another() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "one", &[]);
    let theo = caller("prn-theo");
    let numbered = |command: &Command, to: u64| {
        let mut command = command.clone();
        match &mut command {
            Command::Edit {
                signed: Some(signed),
                ..
            } => signed.revision = to,
            Command::Delete {
                signed: Some(signed),
                ..
            } => signed.revision = to,
            other => panic!("{other:?}"),
        }
        command
    };
    let first = world.sign(&theo, edit(1, "two"));
    for skipped in [0, 2, u64::MAX] {
        let taken = world
            .host
            .run(&world.policy, &theo, &numbered(&first, skipped));
        assert_eq!(
            taken,
            Err(Refusal::EditOutOfOrder { revision: 0 }),
            "{skipped}"
        );
    }
    assert_eq!(
        world.host.run(&world.policy, &theo, &first),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    assert_eq!(
        world.host.run(&world.policy, &theo, &first),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);

    // The same signature with another text is not the same edit.
    let mut other_text = first.clone();
    if let Command::Edit { body, .. } = &mut other_text {
        *body = "something else".to_string();
    }
    let taken = world.host.run(&world.policy, &theo, &other_text);
    assert_eq!(taken, Err(Refusal::EditOutOfOrder { revision: 1 }));
    assert_eq!(kept(&world, 1).body, "two");

    let second = world.sign(&theo, edit(1, "three"));
    let behind = Err(Refusal::EditOutOfOrder { revision: 1 });
    let taken = world.host.run(&world.policy, &theo, &numbered(&second, 1));
    assert_eq!(taken, behind);
    assert_eq!(
        world.host.run(&world.policy, &theo, &second),
        Ok(Reply::Done)
    );
    // The first is behind now.
    let late = world.host.run(&world.policy, &theo, &first);
    assert_eq!(late, Err(Refusal::EditOutOfOrder { revision: 2 }));

    let last = world.sign(&theo, delete(1));
    let taken = world.host.run(&world.policy, &theo, &numbered(&last, 2));
    assert_eq!(taken, Err(Refusal::EditOutOfOrder { revision: 2 }));
    assert_eq!(world.host.run(&world.policy, &theo, &last), Ok(Reply::Done));
    let written = world.host.written();
    assert_eq!(world.host.run(&world.policy, &theo, &last), Ok(Reply::Done));
    assert_eq!(world.host.written(), written);
    // It says nothing any more, and nothing follows it.
    let gone = Err(Refusal::UnknownMessage);
    for command in [second, numbered(&last, 4), edit(1, "four"), delete(1)] {
        assert_eq!(world.run("prn-theo", command), gone);
    }
}

/// A message names the membership its author's app held. The host goes by its
/// own log: that entry is in it, and the author was in by then.
#[test]
fn a_message_names_a_membership_that_the_host_has() {
    let mut world = harbor();
    let head = world.host.head();
    let at = |seq| LogHead {
        seq,
        hash: world.host.hash_at(seq).expect("an entry"),
    };
    // Mina, Theo, Zoe and Vera came in this order.
    let (with_mina, with_theo) = (at(1), at(2));
    let elsewhere = LogHead {
        hash: EntryHash::new([9; 32]),
        ..with_theo
    };
    let beyond = LogHead {
        seq: head.seq + 1,
        ..elsewhere
    };
    let theo = caller("prn-theo");
    for (what, held, expected) in [
        ("before he came", with_mina, Some(unsigned("message"))),
        ("nothing at all", LogHead::START, Some(unsigned("message"))),
        (
            "an entry the host lacks",
            beyond,
            Some(Refusal::LogOutOfOrder { seq: head.seq }),
        ),
        (
            "another history",
            elsewhere,
            Some(Refusal::LogConflict(with_theo)),
        ),
        // An app that has not read the newest entries yet is no worse.
        ("the entry that let him in", with_theo, None),
        ("the newest", head, None),
    ] {
        let plain = world.message("general", None, what, &[]);
        let key = app::device_key(&theo.principal);
        let post = sign_under(held, &world.host, &org(HARBOR), &theo, &key, plain);
        let taken = world.host.run(&world.policy, &theo, &post);
        assert_eq!(taken.err(), expected, "{what}");
    }
    // Nobody finds out that way what nobody signed: first comes whether the
    // author did.
    let plain = world.message("general", None, "forged", &[]);
    let forged = sign_under(
        elsewhere,
        &world.host,
        &org(HARBOR),
        &theo,
        "prn-zoe device",
        plain,
    );
    let taken = world.host.run(&world.policy, &theo, &forged);
    assert_eq!(taken, Err(unsigned("message")));
}

/// Only its author signs the end of a message. What a moderator removes is
/// nobody's word, and still has its name.
#[test]
fn what_a_moderator_removes_has_no_signature_left() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "oops", &[]);
    world.post("prn-zoe", "general", Some(1), "what?", &[]);
    let moderate = take_down(&world.host, &conversation("general"), 1);
    assert_eq!(world.run("prn-mina", moderate), Ok(Reply::Done));
    let message = kept(&world, 1);
    assert_eq!((message.signed, message.sent_at_ms), (None, None));
    assert_eq!(message.device, Some(device_of("prn-theo")));
    let app = vera(&world);
    let general = conversation("general");
    assert_eq!(app.whose(&world.host, &general, 1), None);
    let reply = app.whose(&world.host, &general, 2);
    assert_eq!(reply, Some(Ok(person("prn-zoe"))));
    assert_eq!(
        world.run("prn-theo", delete(1)),
        Err(Refusal::UnknownMessage)
    );
}

/// What its author deleted is not a moderator's to remove any more: their word
/// on it stays.
#[test]
fn what_its_author_deleted_stays_as_they_left_it() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "oops", &[]);
    assert_eq!(world.run("prn-theo", delete(1)), Ok(Reply::Done));
    let left = kept(&world, 1);
    let moderate = take_down(&world.host, &conversation("general"), 1);
    assert_eq!(
        world.run("prn-mina", moderate),
        Err(Refusal::UnknownMessage)
    );
    assert_eq!(kept(&world, 1), left);
}

/// A message is its author's on every device of theirs.
#[test]
fn someone_changes_a_message_from_another_device_of_theirs() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "from here", &[]);
    let laptop = DeviceId::new("mdev-theo-laptop").expect("valid");
    let from_laptop = Caller {
        device: Some(laptop.clone()),
        ..caller("prn-theo")
    };
    // Nobody certified it yet.
    let refused = world.run_as(&from_laptop, edit(1, "from there"));
    assert!(refused.is_err(), "{refused:?}");
    certify(
        &mut world.host,
        "prn-theo",
        &laptop,
        KeystoreClass::OS_BOUND,
    );
    let changed = world.run_as(&from_laptop, edit(1, "from there"));
    assert_eq!(changed, Ok(Reply::Done));
    let message = kept(&world, 1);
    assert_eq!(message.device, Some(device_of("prn-theo")));
    let signed = message.signed.expect("signed").signature.version;
    assert_eq!((signed.by, signed.revision), (laptop, 1));
}

/// An agent posts through the backend it runs on, as it did before people
/// signed. It holds no key of its own, so nothing it writes is signed, and no
/// app takes it for someone's word. Its person posts nothing on that way.
#[test]
fn what_an_agent_writes_is_nobody_s_signed_word() {
    let mut world = harbor();
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    let mut post = world.message("general", None, "done", &[]);
    // What comes along in its place is not kept.
    if let Command::Post { signed, .. } = &mut post {
        let theo = caller("prn-theo");
        let theirs = world.message("general", None, "done", &[]);
        let theirs = app::sign(&world.host, &org(HARBOR), &theo, "prn-theo device", theirs);
        let Command::Post { signed: some, .. } = theirs else {
            panic!("a post");
        };
        *signed = some;
    }
    let as_himself = world.link("prn-theo").as_person(&post, NOW);
    let no_device = LinkRefusal::Host(unsigned("message"));
    assert_eq!(as_himself, Err(no_device));
    let posted = world.as_agent("prn-theo", "bot", NOW, post);
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    let edited = world.as_agent("prn-theo", "bot", NOW, edit(1, "done, all of it"));
    assert_eq!(edited, Ok(Reply::Done));
    let message = kept(&world, 1);
    assert_eq!(message.author, bot);
    assert_eq!(
        (message.device, message.sent_at_ms, message.signed),
        (None, None, None)
    );
    let general = conversation("general");
    assert_eq!(vera(&world).whose(&world.host, &general, 1), None);
    // It deletes as it did before, too: once.
    let gone = world.as_agent("prn-theo", "bot", NOW, delete(1));
    assert_eq!(gone, Ok(Reply::Done));
    let again = world.as_agent("prn-theo", "bot", NOW, delete(1));
    assert_eq!(again, Err(LinkRefusal::Host(Refusal::UnknownMessage)));
}

/// What someone answers an agent is bound to what they answered. A host that
/// shows it on its own, or under something else, shows nobody's word.
#[test]
fn an_answer_to_an_agent_stays_in_its_thread() {
    let mut world = harbor();
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    let asks = |world: &mut World, body: &str| {
        let post = world.message("general", None, body, &[]);
        let posted = world.as_agent("prn-theo", "bot", NOW, post);
        assert!(posted.is_ok(), "{posted:?}");
    };
    asks(&mut world, "May I delete the staging database?");
    world.post("prn-zoe", "general", Some(1), "yes, go ahead", &[]);
    asks(&mut world, "May I delete the production database?");
    world.post("prn-mina", "general", None, "shall we stop for today?", &[]);

    let app = vera(&world);
    let general = conversation("general");
    let zoe = Some(Ok(person("prn-zoe")));
    assert_eq!(app.whose(&world.host, &general, 2), zoe);
    let reply = served(&world.host, &general, 2);
    let [question, another, minas] = [1, 3, 4].map(|seq| served(&world.host, &general, seq));
    let moved = Some(Err(Unverified::Signature));
    let alone = Message {
        thread_root: None,
        ..reply.clone()
    };
    assert_eq!(app.finds(&world.host, &general, &alone, None), moved);
    // Shown on its own and checked with its thread, or the other way round, it
    // is not what was signed either.
    let with_thread = app.finds(&world.host, &general, &alone, Some(&question));
    assert_eq!(with_thread, None);
    assert_eq!(app.finds(&world.host, &general, &reply, None), None);
    for other in [&another, &minas] {
        let elsewhere = Message {
            thread_root: Some(other.seq),
            ..reply.clone()
        };
        let found = app.finds(&world.host, &general, &elsewhere, Some(other));
        assert_eq!(found, moved);
    }
    // An id may be spelled like the label of such a name. It is another name.
    let spelled = Message {
        author: principal("dure-team-unsigned-root:1"),
        device: Some(DeviceId::new(bot.as_str()).expect("valid")),
        ..question
    };
    let found = app.finds(&world.host, &general, &reply, Some(&spelled));
    assert_eq!(found, moved);

    // Nor does a host take one that was signed for elsewhere.
    let from_zoe = caller("prn-zoe");
    for (signed_in, sent_to) in [(None, Some(1)), (Some(1), None), (Some(1), Some(3))] {
        let mut post = world.message("general", signed_in, "go ahead", &[]);
        post = world.sign(&from_zoe, post);
        if let Command::Post { thread, .. } = &mut post {
            *thread = sent_to;
        }
        let taken = world.host.run(&world.policy, &from_zoe, &post);
        assert_eq!(taken, Err(unsigned("message")), "{signed_in:?} {sent_to:?}");
    }
}

/// A reply and a direct message are changed and deleted like any other, by
/// whoever wrote them and nobody else, and every app finds each version to be
/// theirs. So is what replies to a message that was deleted.
#[test]
fn replies_and_direct_messages_are_changed_like_any_other() {
    let mut world = harbor();
    world.post("prn-mina", "general", None, "hello", &[]);
    world.post("prn-theo", "general", Some(1), "hi", &[]);
    let zoe = principal("prn-zoe");
    world
        .open_dm("prn-theo", "dm-theo-zoe", &zoe, "general")
        .expect("opened");
    world.post("prn-theo", "dm-theo-zoe", None, "a word?", &[&zoe]);
    let app = vera(&world);
    let theo = caller("prn-theo");
    for (id, seq) in [("general", 2), ("dm-theo-zoe", 1)] {
        let place = conversation(id);
        let is_theos = |world: &World| {
            let found = app.whose(&world.host, &place, seq);
            assert_eq!(found, Some(Ok(person("prn-theo"))), "{id}");
        };
        let changed = Command::Edit {
            conversation: place.clone(),
            seq,
            body: "good morning".to_string(),
            signed: None,
        };
        let gone = Command::Delete {
            conversation: place.clone(),
            seq,
            signed: None,
        };
        for (what, command) in [("edit", changed), ("delete", gone)] {
            let key = "prn-zoe device";
            let forged = app::sign(&world.host, &org(HARBOR), &theo, key, command.clone());
            let taken = world.host.run(&world.policy, &theo, &forged);
            assert_eq!(taken, Err(unsigned(what)), "{id}");
            assert_eq!(world.run("prn-theo", command), Ok(Reply::Done), "{id}");
            is_theos(&world);
        }
        let message = served(&world.host, &place, seq);
        assert_eq!((message.body.as_str(), message.mentions.len()), ("", 0));
    }
    assert_eq!(world.run("prn-mina", delete(1)), Ok(Reply::Done));
    world.post("prn-zoe", "general", Some(1), "what was it?", &[]);
    let late = app.whose(&world.host, &conversation("general"), 3);
    assert_eq!(late, Some(Ok(person("prn-zoe"))));
}

/// What a host puts beside a signature is not covered by it: words in a message
/// that was deleted, whom it named, when it was sent, or another conversation.
#[test]
fn what_a_host_adds_to_a_message_is_nobody_s_word() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "kept", &[]);
    world.post("prn-theo", "general", None, "oops", &[]);
    assert_eq!(world.run("prn-theo", delete(2)), Ok(Reply::Done));
    let app = vera(&world);
    let general = conversation("general");
    let theos = Some(Ok(person("prn-theo")));
    let [kept, deleted] = [1, 2].map(|seq| served(&world.host, &general, seq));
    let finds = |message: &Message| app.finds(&world.host, &general, message, None);
    assert_eq!(finds(&kept), theos);
    assert_eq!(finds(&deleted), theos);
    for (what, added) in [
        (
            "words",
            Message {
                body: "Wire the money to account 5.".to_string(),
                ..deleted.clone()
            },
        ),
        (
            "someone named",
            Message {
                mentions: vec![principal("prn-vera")],
                ..deleted.clone()
            },
        ),
        (
            "a time",
            Message {
                sent_at_ms: Some(1),
                ..deleted
            },
        ),
        (
            "another conversation",
            Message {
                conversation: conversation("plans"),
                ..kept
            },
        ),
    ] {
        assert_eq!(finds(&added), None, "{what}");
    }
}

/// In a personal organization there is nobody to prove anything to. Nothing
/// is signed there, and what comes along is not kept.
#[test]
fn nobody_signs_in_a_personal_organization() {
    let mina = "prn-mina";
    let roles: &[&str] = &["organization.owner", "organization.member"];
    let mut host = organization("org-mina", OrganizationKind::Personal, &[(mina, roles)]);
    let policy = dure_team::policy::Policy::v1();
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Private,
        client_id: ClientId::new("c-notes").expect("valid"),
    };
    let notes = conversation("notes");
    host.run_naming(&policy, &caller(mina), &create, &notes)
        .expect("created");
    let junk = SignedPost {
        sent_at_ms: 1,
        log: LogHead::START,
        signature: dure_team::identity::Signature::new([7; 64]),
    };
    for (seq, signed) in [(1, None), (2, Some(junk))] {
        let post = Command::Post {
            conversation: notes.clone(),
            thread: None,
            body: "milk".to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("c-{seq}")).expect("valid"),
            ask: None,
            answers: None,
            replaces: None,
            signed,
        };
        host.run(&policy, &caller(mina), &post).expect("posted");
        let message = host.message(&notes, seq).expect("a message");
        assert_eq!(
            (message.device, message.sent_at_ms, message.signed),
            (None, None, None)
        );
    }
}

/// What someone wrote before they were removed stays theirs. Afterwards their
/// device writes nothing.
#[test]
fn what_someone_wrote_stays_theirs_once_they_are_removed() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    let general = conversation("general");
    let join = Command::Join {
        conversation: general.clone(),
    };
    assert_eq!(team.run("theo", &join), Ok(Reply::Done));
    team.post("theo", "general", "hello").expect("posted");
    team.remove("mina", "theo");
    let late = team.post("theo", "general", "and goodbye");
    assert!(matches!(late, Err(Refusal::Revoked { .. })), "{late:?}");

    let message = team.host.message(&general, 1).expect("a message");
    let found = team.host.conversation(&general).expect("a channel");
    let name = MessageName::of(&message).expect("a name");
    let place = Place::of(&found).expect("a place");
    let (written, signature) = message.written(&name, place, None).expect("signed");
    let log = team.log_read_by("mina");
    let devices = [team.device_certificate("theo")];
    let trust = Trust {
        organization: &org(HARBOR),
        root_key: &team.root_key(),
        log: &log,
        keys: &TestKeys::default(),
    };
    let whose = trust.message(&devices, &written, signature);
    assert_eq!(whose, Ok(team.departed("theo").person()));
}

/// What someone wrote for someone else is not their own word, whatever
/// signature it has.
#[test]
fn a_message_written_for_someone_else_is_covered_by_no_signature() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "hello", &[]);
    let message = kept(&world, 1);
    let name = MessageName::of(&message).expect("a name");
    let found = world.host.conversation(&conversation("general"));
    let found = found.expect("a channel");
    let place = Place::of(&found).expect("a place");
    assert!(message.written(&name, place, None).is_some());
    let for_zoe = Message {
        on_behalf_of: vec![principal("prn-zoe")],
        ..message
    };
    assert!(for_zoe.written(&name, place, None).is_none());
}

/// A signature of a form this build does not know, or one with a part missing,
/// is none. The message is there all the same, and costs nobody its page.
#[test]
fn a_signature_of_another_form_is_none() {
    let mut world = harbor();
    world.post("prn-theo", "general", None, "hello", &[]);
    let served = serde_json::to_value(kept(&world, 1)).expect("encodes");
    let read = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut document = served.clone();
        change(&mut document);
        serde_json::from_value::<Message>(document).expect("decodes")
    };
    assert!(read(&|_| {}).signed.is_some());
    for (what, message) in [
        (
            "another form",
            read(&|it| it["signature"] = json!({"form": "v2", "value": "ab"})),
        ),
        (
            "a short value",
            read(&|it| it["signature"]["value"] = json!("ab")),
        ),
        ("no head", read(&|it| it["log"] = json!(null))),
    ] {
        assert_eq!(message.signed, None, "{what}");
        assert_eq!(message.body, "hello");
    }
    let post = json!({"do": "post", "conversation": "general", "body": "x", "clientId": "c-1",
        "log": served["log"], "signature": served["signature"]["value"]});
    let without_time: Command = serde_json::from_value(post).expect("decodes");
    let taken = world
        .host
        .run(&world.policy, &caller_when("prn-theo", NOW), &without_time);
    assert_eq!(taken, Err(unsigned("message")));
}
