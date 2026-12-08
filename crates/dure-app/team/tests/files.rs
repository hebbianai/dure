//! Files: who may add one, what a message carries, who fetches it and
//! through what, and how much one member keeps.

mod support;

use dure_team::admission::{Limit, LimitPlace, MEMBER_STORAGE};
use dure_team::conversation::{Message, Visibility};
use dure_team::file::{Attachment, MAX_ATTACHMENTS, Received};
use dure_team::host::{Answer, Command, Disk, Event, HostFacts, Query, Refusal, Reply};
use dure_team::id::{AttachmentId, ClientId, LimitKind, PrincipalId};
use dure_team::identity::{MessageName, Place};
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason, Policy};
use dure_team::principal::OrganizationKind;
use support::world::{NOW, World, agent, caller, conversation, organization, principal, row_on};

const KIB: u64 = 1024;

/// A hash of the right shape. Two files with the same `tag` have the same.
fn sha(tag: u8) -> String {
    format!("{tag:02x}").repeat(32)
}

/// What the host's adapter says of a file of `bytes` it received.
fn received(bytes: u64, tag: u8) -> Received {
    Received {
        media_type: "image/png".to_string(),
        bytes,
        sha256: sha(tag),
    }
}

/// The command the host's adapter builds once it has a file's bytes.
fn upload(id: &str, name: &str, bytes: u64, client: &str) -> Command {
    Command::Upload {
        conversation: conversation(id),
        name: name.to_string(),
        received: received(bytes, 1),
        client_id: ClientId::new(client).expect("valid"),
    }
}

fn uploaded(reply: Result<Reply, Refusal>) -> AttachmentId {
    match reply {
        Ok(Reply::Uploaded { attachment }) => attachment,
        other => panic!("a kept file: {other:?}"),
    }
}

fn agent_uploaded(reply: Result<Reply, LinkRefusal>) -> AttachmentId {
    uploaded(reply.map_err(|refusal| match refusal {
        LinkRefusal::Host(refusal) => refusal,
        LinkRefusal::Home(refusal) => panic!("stopped at home: {refusal:?}"),
    }))
}

/// A post that carries `files`.
fn carrying(world: &mut World, id: &str, body: &str, files: &[&AttachmentId]) -> Command {
    let mut command = world.message(id, None, body, &[]);
    if let Command::Post { attachments, .. } = &mut command {
        *attachments = files.iter().map(|file| (*file).clone()).collect();
    }
    command
}

fn posted(reply: Result<Reply, Refusal>) -> u64 {
    match reply {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("a posted message: {other:?}"),
    }
}

fn fetch(id: &str, seq: u64, file: &AttachmentId) -> Query {
    Query::Attachment {
        conversation: conversation(id),
        seq,
        attachment: file.clone(),
    }
}

fn attachments(world: &World, id: &str, seq: u64) -> Vec<Attachment> {
    world
        .host
        .message(&conversation(id), seq)
        .expect("the message")
        .attachments
}

/// An open channel Mina made and Theo joined, a second one like it, and a
/// private one that is Mina's alone.
fn general() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "side", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world.join("prn-theo", "side");
    world
}

/// Theo's `bot`, seated in the two channels he is in and allowed to add files
/// there. Until a signature covers files, only agents post any in a team.
fn uploader_bot(world: &mut World) -> PrincipalId {
    let bot = world.register("prn-theo", "bot", None);
    for channel in ["general", "side"] {
        world.seat("prn-theo", channel, &bot).expect("seated");
        let id = format!("r-bot-uploads-{channel}");
        let uploads = row_on(&id, &bot, "agent.uploader", channel);
        world.host.policy_facts().add_row(uploads);
    }
    bot
}

/// What `bot` sends, through Theo's backend.
fn by_bot(world: &mut World, command: Command) -> Result<Reply, Refusal> {
    let sent = world.as_agent("prn-theo", "bot", NOW, command);
    sent.map_err(|refusal| match refusal {
        LinkRefusal::Host(refusal) => refusal,
        LinkRefusal::Home(refusal) => panic!("stopped at home: {refusal:?}"),
    })
}

fn storage(max_kib: u32) -> Option<Limit> {
    Some(Limit {
        max: max_kib,
        window_ms: None,
    })
}

#[test]
fn a_file_is_kept_then_carried_by_a_message_and_fetched_through_it() {
    let mut world = general();
    let bot = uploader_bot(&mut world);
    let logged = world.host.log().len();
    let file = uploaded(by_bot(
        &mut world,
        upload("general", "plan.png", 2 * KIB, "u-1"),
    ));
    // A file nobody can reach yet is nothing a watcher is told of.
    assert_eq!(world.host.log().len(), logged);
    let kept = world
        .host
        .upload(&conversation("general"), &file)
        .expect("kept");
    assert_eq!(
        (
            kept.uploader.as_str(),
            kept.member.as_str(),
            kept.attached_to
        ),
        (bot.as_str(), "prn-theo", None)
    );
    assert_eq!(kept.created_at_ms, NOW);

    let post = carrying(&mut world, "general", "the plan", &[&file]);
    let seq = posted(by_bot(&mut world, post.clone()));
    let carried = Attachment {
        id: file.clone(),
        name: "plan.png".to_string(),
        media_type: "image/png".to_string(),
        bytes: 2 * KIB,
        sha256: sha(1),
    };
    assert_eq!(
        attachments(&world, "general", seq),
        std::slice::from_ref(&carried)
    );
    let kept = world
        .host
        .upload(&conversation("general"), &file)
        .expect("kept");
    assert_eq!(kept.attached_to, Some(seq));
    // Sending the post again is answered as before, and attaches nothing
    // twice.
    assert_eq!(posted(by_bot(&mut world, post)), seq);

    // Whoever reads files in the conversation fetches it through the
    // message: a member, someone who only reads the open channel, a viewer.
    for reader in ["prn-mina", "prn-theo", "prn-zoe", "prn-vera"] {
        assert_eq!(
            world.ask(reader, fetch("general", seq, &file)),
            Ok(Answer::Attachment(carried.clone())),
            "{reader}"
        );
    }
    // A watcher is sent the message with what it carries.
    let watched = match world.ask(
        "prn-zoe",
        Query::Watch {
            after: 0,
            limit: 200,
        },
    ) {
        Ok(Answer::Watched(watched)) => watched,
        other => panic!("watched: {other:?}"),
    };
    let sent: Vec<&Attachment> = watched
        .events
        .iter()
        .filter_map(|sent| match &sent.event {
            Event::Posted(message) => Some(&message.attachments),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(sent, [&carried]);
}

#[test]
fn only_who_may_add_files_to_a_conversation_does() {
    let mut world = general();
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    // Zoe reads the open channel without having joined, Vera only views
    // the organization, and Theo is not in the private channel.
    for (person, channel) in [
        ("prn-zoe", "general"),
        ("prn-vera", "general"),
        ("prn-theo", "plans"),
    ] {
        assert_eq!(
            world.run(person, upload(channel, "plan.png", KIB, "u-1")),
            denied,
            "{person} in {channel}"
        );
    }
    // A conversation that does not exist is refused as one he may not add
    // to: nothing says which it is.
    assert_eq!(
        world.run("prn-theo", upload("nowhere", "plan.png", KIB, "u-1")),
        denied
    );
    // A person adds a file on a device that holds the organization's key.
    let mut unattested = caller("prn-theo");
    unattested.context.attested = Attested::No;
    assert_eq!(
        world.host.run(
            &world.policy,
            &unattested,
            &upload("general", "plan.png", KIB, "u-1")
        ),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );

    // An agent adds files only where its owner let it: a seat alone does
    // not.
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    assert_eq!(
        world.as_agent(
            "prn-theo",
            "bot",
            NOW,
            upload("general", "log.txt", KIB, "u-2")
        ),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );
    world
        .host
        .policy_facts()
        .add_row(row_on("r-bot-uploads", &bot, "agent.uploader", "general"));
    let file = agent_uploaded(world.as_agent(
        "prn-theo",
        "bot",
        NOW,
        upload("general", "log.txt", KIB, "u-2"),
    ));
    // The agent's file counts against the person it belongs to.
    let kept = world
        .host
        .upload(&conversation("general"), &file)
        .expect("kept");
    assert_eq!(
        (kept.uploader, kept.member),
        (bot.clone(), principal("prn-theo"))
    );
    assert_eq!(world.host.stored_kibibytes(&principal("prn-theo")), 1);
    assert_eq!(world.host.stored_kibibytes(&bot), 0);
}

#[test]
fn a_file_is_refused_when_its_name_or_what_was_received_is_not_acceptable() {
    let mut world = general();
    let written = world.host.written();
    let with = |name: &str, change: fn(&mut Received)| {
        let mut file = received(KIB, 1);
        change(&mut file);
        Command::Upload {
            conversation: conversation("general"),
            name: name.to_string(),
            received: file,
            client_id: ClientId::new("u-1").expect("valid"),
        }
    };
    for (command, why) in [
        (with("", |_| {}), "empty"),
        (with("../plan.png", |_| {}), "path"),
        (with("two\nlines", |_| {}), "not_one_line"),
        (with("plan.png", |file| file.bytes = 0), "no_bytes"),
        (with("plan.png", |file| file.bytes = u64::MAX), "too_large"),
        (
            with("plan.png", |file| {
                file.media_type = "text/html; x".to_string()
            }),
            "media_type",
        ),
        (
            with("plan.png", |file| file.sha256 = "abc".to_string()),
            "sha256",
        ),
    ] {
        assert_eq!(
            world.run("prn-theo", command.clone()),
            Err(Refusal::InvalidFile(why.into())),
            "{command:?}"
        );
    }
    assert_eq!(world.host.written(), written);
}

#[test]
fn sending_a_file_twice_keeps_it_once() {
    let mut world = general();
    let first = uploaded(world.run("prn-theo", upload("general", "plan.png", KIB, "u-1")));
    let written = world.host.written();
    // The same request again is answered with the file that is kept, even
    // when the host would take no new file now.
    world.host.set_disk(Disk::Low);
    assert_eq!(
        uploaded(world.run("prn-theo", upload("general", "plan.png", KIB, "u-1"))),
        first
    );
    world.host.set_disk(Disk::Enough);
    // Under the same name for the request, anything else is a mistake:
    // other bytes, or another conversation.
    let other_bytes = Command::Upload {
        conversation: conversation("general"),
        name: "plan.png".to_string(),
        received: received(KIB, 2),
        client_id: ClientId::new("u-1").expect("valid"),
    };
    let other_size = upload("general", "plan.png", 2 * KIB, "u-1");
    let elsewhere = upload("side", "plan.png", KIB, "u-1");
    for command in [other_bytes, other_size, elsewhere] {
        assert_eq!(
            world.run("prn-theo", command.clone()),
            Err(Refusal::ClientIdReused),
            "{command:?}"
        );
    }
    assert_eq!(world.host.written(), written);
    // The name is the uploader's own: Mina's request of the same name is
    // another file, though its bytes are the same. Nothing is ever
    // answered with someone else's file.
    let hers = uploaded(world.run("prn-mina", upload("general", "plan.png", KIB, "u-1")));
    assert_ne!(hers, first);
    assert_eq!(world.host.stored_kibibytes(&principal("prn-mina")), 1);
}

/// No signature covers a file yet. A host could take it away, and what is left
/// would still be its author's word. So a person's message with a file is not
/// taken in a team, signed or not, and no app takes one for someone's word.
#[test]
fn a_person_posts_no_file_until_a_signature_covers_it() {
    let mut world = general();
    let file = uploaded(world.run("prn-theo", upload("general", "plan.png", 9, "c-plan")));
    let with_file = carrying(&mut world, "general", "I agree to this", &[&file]);
    let theo = caller("prn-theo");
    let unsigned = Err(Refusal::InvalidSignature("message".into()));
    let taken = world.host.run(&world.policy, &theo, &with_file);
    assert_eq!(taken, unsigned);
    assert_eq!(world.run("prn-theo", with_file), unsigned);

    let seq = world.post("prn-theo", "general", None, "I agree to this", &[]);
    let general = conversation("general");
    let message = world.host.message(&general, seq).expect("the message");
    let found = world.host.conversation(&general).expect("a channel");
    let name = MessageName::of(&message).expect("a name");
    let place = Place::of(&found).expect("a place");
    assert!(message.written(&name, place, None).is_some());
    let kept = world.host.upload(&general, &file).expect("kept");
    let served_with_one = Message {
        attachments: vec![kept.file],
        ..message
    };
    assert!(served_with_one.written(&name, place, None).is_none());
}

/// Where nobody signs there is nothing a file could be left out of.
#[test]
fn a_person_posts_files_in_their_own_organization() {
    let roles: &[&str] = &["organization.owner", "organization.member"];
    let people = [("prn-mina", roles)];
    let mut host = organization("org-mina", OrganizationKind::Personal, &people);
    let (policy, mina) = (Policy::v1(), caller("prn-mina"));
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Private,
        client_id: ClientId::new("c-notes").expect("valid"),
    };
    let notes = conversation("notes");
    host.run_naming(&policy, &mina, &create, &notes)
        .expect("created");
    let file = uploaded(host.run(&policy, &mina, &upload("notes", "plan.png", KIB, "u-1")));
    let post = Command::Post {
        conversation: notes.clone(),
        thread: None,
        body: "the plan".to_string(),
        mentions: Vec::new(),
        attachments: vec![file.clone()],
        client_id: ClientId::new("c-plan").expect("valid"),
        signed: None,
    };
    let seq = posted(host.run(&policy, &mina, &post));
    let message = host.message(&notes, seq).expect("the message");
    assert_eq!(message.attachments[0].id, file);
}

#[test]
fn a_message_carries_only_its_author_s_own_unattached_files_of_that_conversation() {
    let mut world = general();
    uploader_bot(&mut world);
    let theirs = uploaded(world.run("prn-mina", upload("general", "hers.png", KIB, "u-1")));
    let elsewhere = uploaded(by_bot(&mut world, upload("side", "side.png", KIB, "u-2")));
    let used = uploaded(by_bot(
        &mut world,
        upload("general", "used.png", KIB, "u-3"),
    ));
    let free = uploaded(by_bot(
        &mut world,
        upload("general", "free.png", KIB, "u-4"),
    ));
    let post = carrying(&mut world, "general", "one", &[&used]);
    posted(by_bot(&mut world, post));
    let nothing = AttachmentId::new("att-none").expect("valid");

    // Someone else's file, one of another conversation, one a message
    // already carries and one that does not exist are refused alike, and
    // with them the whole message.
    let written = world.host.written();
    for file in [&theirs, &elsewhere, &used, &nothing] {
        let post = carrying(&mut world, "general", "with a file", &[&free, file]);
        assert_eq!(
            by_bot(&mut world, post),
            Err(Refusal::UnknownAttachment),
            "{file}"
        );
    }
    assert_eq!(world.host.written(), written);

    // A file named twice is carried once.
    let twice = carrying(&mut world, "general", "twice", &[&free, &free]);
    let seq = posted(by_bot(&mut world, twice));
    let carried: Vec<AttachmentId> = attachments(&world, "general", seq)
        .into_iter()
        .map(|file| file.id)
        .collect();
    assert_eq!(carried, [free]);
}

#[test]
fn a_message_carries_only_so_many_files_in_the_order_they_were_named() {
    let mut world = general();
    uploader_bot(&mut world);
    let files: Vec<AttachmentId> = (0..=MAX_ATTACHMENTS)
        .map(|nth| {
            let command = upload("general", &format!("f{nth}.png"), KIB, &format!("u-{nth}"));
            uploaded(by_bot(&mut world, command))
        })
        .collect();
    let all: Vec<&AttachmentId> = files.iter().collect();
    let too_many = carrying(&mut world, "general", "all of them", &all);
    assert_eq!(
        by_bot(&mut world, too_many),
        Err(Refusal::TooManyAttachments)
    );
    let mut most: Vec<&AttachmentId> = all[..MAX_ATTACHMENTS].to_vec();
    most.reverse();
    let post = carrying(&mut world, "general", "as many as one carries", &most);
    let seq = posted(by_bot(&mut world, post));
    let carried: Vec<AttachmentId> = attachments(&world, "general", seq)
        .into_iter()
        .map(|file| file.id)
        .collect();
    let named: Vec<AttachmentId> = most.into_iter().cloned().collect();
    assert_eq!(carried, named);
}

#[test]
fn a_message_says_something_or_carries_a_file() {
    let mut world = general();
    uploader_bot(&mut world);
    let file = uploaded(by_bot(
        &mut world,
        upload("general", "plan.png", KIB, "u-1"),
    ));
    let empty = carrying(&mut world, "general", "", &[]);
    assert_eq!(
        by_bot(&mut world, empty),
        Err(Refusal::InvalidBody("empty".into()))
    );
    // Beside a file the text may be empty, and is otherwise held to what
    // any text is.
    let blank = carrying(&mut world, "general", "  ", &[&file]);
    assert_eq!(
        by_bot(&mut world, blank),
        Err(Refusal::InvalidBody("empty".into()))
    );
    let bell = carrying(&mut world, "general", "a\u{7}", &[&file]);
    assert_eq!(
        by_bot(&mut world, bell),
        Err(Refusal::InvalidBody("control_character".into()))
    );
    let only_file = carrying(&mut world, "general", "", &[&file]);
    let seq = posted(by_bot(&mut world, only_file));

    // Its author may give it words and take them away again. A message
    // with no file may not be emptied.
    let edit = |seq: u64, body: &str| Command::Edit {
        conversation: conversation("general"),
        seq,
        body: body.to_string(),
        signed: None,
    };
    assert_eq!(by_bot(&mut world, edit(seq, "the plan")), Ok(Reply::Done));
    assert_eq!(by_bot(&mut world, edit(seq, "")), Ok(Reply::Done));
    let words = carrying(&mut world, "general", "words", &[]);
    let plain = posted(by_bot(&mut world, words));
    assert_eq!(
        by_bot(&mut world, edit(plain, "")),
        Err(Refusal::InvalidBody("empty".into()))
    );
}

#[test]
fn whoever_may_no_longer_add_files_attaches_none() {
    let mut world = general();
    let bot = uploader_bot(&mut world);
    let file = agent_uploaded(world.as_agent(
        "prn-theo",
        "bot",
        NOW,
        upload("general", "log.txt", KIB, "u-1"),
    ));
    // Its owner takes the bot's files away between the upload and the post.
    let row = world
        .host
        .rows()
        .iter()
        .find(|row| row.role.as_str() == "agent.uploader")
        .expect("the row")
        .id
        .clone();
    world.host.policy_facts().remove_row(&row);
    let _ = bot;

    let with_file = carrying(&mut world, "general", "the log", &[&file]);
    assert_eq!(
        world.as_agent("prn-theo", "bot", NOW, with_file),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );
    // It still posts words.
    let words = carrying(&mut world, "general", "no log, then", &[]);
    assert!(world.as_agent("prn-theo", "bot", NOW, words).is_ok());
}

#[test]
fn a_file_is_fetched_only_through_a_message_that_carries_it() {
    let mut world = general();
    let bot = uploader_bot(&mut world);
    let _ = bot;
    let file = uploaded(by_bot(
        &mut world,
        upload("general", "plan.png", KIB, "u-1"),
    ));
    let unknown = Err(Refusal::UnknownAttachment);
    // Carried by no message, it is fetched by nobody: not by its uploader
    // either.
    world.post("prn-theo", "general", None, "words", &[]);
    for seq in [0, 1, 2] {
        assert_eq!(world.ask("prn-theo", fetch("general", seq, &file)), unknown);
    }
    let post = carrying(&mut world, "general", "the plan", &[&file]);
    let seq = posted(by_bot(&mut world, post));
    assert_eq!(seq, 2);

    // Through that message, and no other: not another message, another
    // conversation, or another file's name.
    assert!(world.ask("prn-mina", fetch("general", 2, &file)).is_ok());
    let nothing = AttachmentId::new("att-none").expect("valid");
    assert_eq!(world.ask("prn-mina", fetch("general", 1, &file)), unknown);
    assert_eq!(world.ask("prn-mina", fetch("general", 9, &file)), unknown);
    assert_eq!(world.ask("prn-mina", fetch("side", 2, &file)), unknown);
    assert_eq!(
        world.ask("prn-mina", fetch("general", 2, &nothing)),
        unknown
    );

    // An agent seated there reads files as it reads messages.
    let as_bot =
        world
            .link("prn-theo")
            .ask_as_agent(&agent("bot"), &fetch("general", 2, &file), NOW);
    assert!(matches!(as_bot, Ok(Answer::Attachment(_))), "{as_bot:?}");

    // Whoever may not read files there learns nothing of what is there: a
    // file that exists and one that does not are refused alike.
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "plans", &lead).expect("seated");
    let uploads = row_on("r-lead-uploads", &lead, "agent.uploader", "plans");
    world.host.policy_facts().add_row(uploads);
    let file = upload("plans", "secret.png", KIB, "u-9");
    let secret = agent_uploaded(world.as_agent("prn-mina", "lead", NOW, file));
    let post = carrying(&mut world, "plans", "for Mina only", &[&secret]);
    world
        .as_agent("prn-mina", "lead", NOW, post)
        .expect("posted");
    for (seq, file) in [(1, &secret), (1, &nothing), (7, &secret)] {
        assert_eq!(
            world.ask("prn-theo", fetch("plans", seq, file)),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    }
    assert!(world.ask("prn-mina", fetch("plans", 1, &secret)).is_ok());
}

#[test]
fn deleting_a_message_drops_its_files_and_frees_what_they_took() {
    let mut world = general();
    uploader_bot(&mut world);
    let file = uploaded(by_bot(
        &mut world,
        upload("general", "plan.png", 3 * KIB, "u-1"),
    ));
    let kept = uploaded(by_bot(
        &mut world,
        upload("general", "other.png", KIB, "u-2"),
    ));
    let post = carrying(&mut world, "general", "the plan", &[&file]);
    let seq = posted(by_bot(&mut world, post));
    assert_eq!(world.host.stored_kibibytes(&principal("prn-theo")), 4);

    let delete = Command::Delete {
        conversation: conversation("general"),
        seq,
        signed: None,
    };
    by_bot(&mut world, delete).expect("deleted");
    assert!(attachments(&world, "general", seq).is_empty());
    assert_eq!(
        world.ask("prn-theo", fetch("general", seq, &file)),
        Err(Refusal::UnknownAttachment)
    );
    // The file is gone with its bytes. One no message carried stays.
    assert_eq!(world.host.upload(&conversation("general"), &file), None);
    assert!(world.host.upload(&conversation("general"), &kept).is_some());
    assert_eq!(world.host.stored_kibibytes(&principal("prn-theo")), 1);
    // And it is not carried again.
    let again = carrying(&mut world, "general", "once more", &[&file]);
    assert_eq!(by_bot(&mut world, again), Err(Refusal::UnknownAttachment));
}

#[test]
fn a_member_keeps_only_so_much() {
    let mut world = general();
    let bot = uploader_bot(&mut world);
    let _ = bot;
    let theo = LimitPlace::Principal {
        id: principal("prn-theo"),
    };
    world.limit("member.storage", theo.clone(), storage(10));
    let over = Refusal::Limited {
        limit: LimitKind::new("member.storage").expect("a limit name"),
        digest: false,
        until_ms: None,
    };
    let mut clients = 0;
    let mut add = |world: &mut World, bytes: u64| {
        clients += 1;
        world.run(
            "prn-theo",
            upload("general", "f.png", bytes, &format!("s-{clients}")),
        )
    };

    let file = upload("general", "f.png", 4 * KIB, "b-first");
    let first = uploaded(by_bot(&mut world, file));
    uploaded(add(&mut world, 4 * KIB));
    // A file weighs its bytes rounded up to the kibibyte: one byte past two
    // kibibytes does not fit in the two that are left, and two do.
    let written = world.host.written();
    assert_eq!(add(&mut world, 2 * KIB + 1), Err(over.clone()));
    assert_eq!(world.host.written(), written);
    uploaded(add(&mut world, 2 * KIB));
    assert_eq!(add(&mut world, 1), Err(over.clone()));

    // Each file is rounded up on its own, in what is kept as in what comes
    // in: no file weighs nothing, however small and however many. Ten
    // files of one byte are the ten kibibytes he may keep.
    let small = LimitPlace::Principal {
        id: principal("prn-zoe"),
    };
    world.join("prn-zoe", "general");
    world.limit("member.storage", small, storage(10));
    let one_byte = |world: &mut World, nth: usize| {
        world.run(
            "prn-zoe",
            upload("general", "dot.png", 1, &format!("z-{nth}")),
        )
    };
    for nth in 0..10 {
        uploaded(one_byte(&mut world, nth));
    }
    assert_eq!(one_byte(&mut world, 10), Err(over.clone()));
    assert_eq!(
        world.host.stored_kibibytes(&principal("prn-zoe")),
        10,
        "ten files of one byte weigh ten kibibytes"
    );

    // What his agent adds is his too. Mina's is her own.
    assert_eq!(
        world.as_agent(
            "prn-theo",
            "bot",
            NOW,
            upload("general", "log.txt", 1, "b-1")
        ),
        Err(LinkRefusal::Host(over.clone()))
    );
    uploaded(world.run("prn-mina", upload("general", "hers.png", 4 * KIB, "m-1")));

    // What exists is the count: deleting the message that carried a file
    // makes room for as much.
    let post = carrying(&mut world, "general", "the first", &[&first]);
    let seq = posted(by_bot(&mut world, post));
    assert_eq!(add(&mut world, 1), Err(over.clone()));
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq,
        signed: None,
    };
    by_bot(&mut world, delete).expect("deleted");
    uploaded(add(&mut world, 4 * KIB));
    assert_eq!(add(&mut world, 1), Err(over));

    // The narrowest limit holds: the organization's for everyone, and one
    // member's own for that member.
    world.limit("member.storage", LimitPlace::Organization, storage(1));
    assert!(
        world
            .run("prn-mina", upload("general", "more.png", 1, "m-2"))
            .is_err()
    );
    world.limit("member.storage", theo, None);
    assert!(add(&mut world, 1).is_err());
    // With none set, the built-in one does.
    world.limit("member.storage", LimitPlace::Organization, None);
    uploaded(add(&mut world, 1));
    assert_eq!(MEMBER_STORAGE.default.max, 1024 * 1024);
    assert_eq!(MEMBER_STORAGE.default.window_ms, None);
}

#[test]
fn a_host_low_on_disk_takes_no_more_files_and_still_takes_messages() {
    let mut world = general();
    world.host.set_disk(Disk::Low);
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", upload("general", "plan.png", KIB, "u-1")),
        Err(Refusal::DiskLow)
    );
    assert_eq!(world.host.written(), written);
    // A team that could not talk could not say its disk is full.
    world.post("prn-theo", "general", None, "the disk is nearly full", &[]);
    world.host.set_disk(Disk::Enough);
    uploaded(world.run("prn-theo", upload("general", "plan.png", KIB, "u-1")));
}

#[test]
fn a_host_whose_disk_is_full_takes_nothing_more_and_still_takes_things_away() {
    let mut world = general();
    world.join("prn-zoe", "general");
    let said = world.post("prn-theo", "general", None, "before", &[]);
    let sent = world.message("general", None, "sent before", &[]);
    let seq = world.run("prn-theo", sent.clone()).expect("posted");
    let react = |on| Command::React {
        conversation: conversation("general"),
        seq: said,
        emoji: "+1".to_string(),
        on,
    };
    world.run("prn-zoe", react(true)).expect("reacted");

    world.host.set_disk(Disk::Full);
    let written = world.host.written();
    let post = world.message("general", None, "one more", &[]);
    let reply = world.message("general", Some(said), "one more", &[]);
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq: said,
        body: "a longer text than before".to_string(),
        signed: None,
    };
    let channel = Command::CreateChannel {
        name: "another".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-another").expect("valid"),
    };
    let file = upload("general", "plan.png", KIB, "u-1");
    for adds in [post.clone(), reply, edit, channel, file] {
        assert_eq!(
            world.run("prn-theo", adds.clone()),
            Err(Refusal::DiskLow),
            "{adds:?}"
        );
    }
    assert_eq!(world.run("prn-mina", react(true)), Err(Refusal::DiskLow));
    assert_eq!(world.host.written(), written);

    // What was sent before is answered as it was.
    assert_eq!(world.run("prn-theo", sent), Ok(seq));
    // Space is made, and people leave, as ever.
    world.run("prn-zoe", react(false)).expect("taken back");
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: said,
        signed: None,
    };
    world.run("prn-theo", delete).expect("deleted");
    let read = Command::MarkRead {
        conversation: conversation("general"),
        seq: said,
    };
    world.run("prn-zoe", read).expect("marked read");
    let leave = Command::Leave {
        conversation: conversation("general"),
    };
    world.run("prn-zoe", leave).expect("left");

    world.host.set_disk(Disk::Enough);
    world.run("prn-theo", post).expect("posted");
}
