//! The audit log: what is recorded, how often, who reads it, and that the
//! chain holds.
//!
//! `testdata/audit-v1.json` is the contract of what an entry's hash is.

mod support;

use dure_team::admission::{Limit, LimitPlace, MEMBER_CHANGES};
use dure_team::audit::{
    AUDIT_WINDOW_MS, AuditEntry, Broken, Denial, FORM, FORM_ABOUT, GENESIS, MAX_DENIALS_RECORDED,
    seal, verify,
};
use dure_team::conversation::{Message, Range, Visibility};
use dure_team::host::{
    Answer, AuditPage, Caller, Change, Command, HostFacts, JoinerFrame, Query, Refusal, Reply,
};
use dure_team::id::{
    DeviceId, InviteId, KeystoreClass, LimitKind, PrincipalId, PrincipalKind, RelationId,
    ResourceId, ResourceKind, RoleName,
};
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, Condition, Context, DenyReason, RelationRow, Subject};
use dure_team::principal::{DeviceFacts, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};
use dure_team::retention::Retention;
use serde::Deserialize;
use support::member::Team;
use support::world::{
    HARBOR, NOW, World, agent, caller, caller_at, caller_when, conversation, member_row, org,
    principal, put_on_device, take_down,
};

#[derive(Deserialize)]
struct Vectors {
    entries: Vec<AuditEntry>,
}

#[test]
fn an_entry_s_hash_is_what_the_vectors_say() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("../testdata/audit-v1.json")).expect("the vectors parse");
    assert!(vectors.entries.len() >= 7);
    let mut previous = GENESIS.to_string();
    for entry in &vectors.entries {
        let sealed = seal(entry.seq, &previous, entry.record.clone());
        assert_eq!(&sealed, entry, "entry {}", entry.seq);
        previous = entry.hash.clone();
    }
    assert_eq!(verify(&vectors.entries, None), Ok(()));
    // The last was denied for a reason this build does not know. It is
    // read as that, and its chain holds all the same: what is hashed is
    // the name it was written with.
    let newest = vectors.entries.last().expect("entries");
    let denied = newest.record.denied.as_ref().expect("denied");
    assert_eq!(
        (denied.reason(), denied.as_str()),
        (DenyReason::Unknown, "not_in_office_hours")
    );
    // What an entry says cannot be changed without its hash showing it:
    // not why it was denied, and not whose backend asked.
    let mut changed = vectors.entries.clone();
    changed[3].record.denied = None;
    assert_eq!(verify(&changed, None), Err(Broken::Hash { seq: 4 }));
    let mut changed = vectors.entries.clone();
    changed[2].record.caller = changed[2].record.principal.clone();
    assert_eq!(verify(&changed, None), Err(Broken::Hash { seq: 3 }));
}

/// The audit log from entry `from` on, each entry in a line: who, what,
/// on what, for whom, and why it was denied.
fn recorded(world: &World, from: &mut usize) -> Vec<String> {
    let entries = world.host.audit();
    let lines = entries[*from..]
        .iter()
        .map(|entry| {
            let record = &entry.record;
            let mut line = format!(
                "{} {} {}",
                record.principal, record.action, record.resource.id
            );
            if !record.for_whom.is_empty() {
                let for_whom: Vec<&str> = record.for_whom.iter().map(|who| who.as_str()).collect();
                line.push_str(&format!(" for {}", for_whom.join(",")));
            }
            if let Some(denied) = &record.denied {
                line.push_str(&format!(" denied {:?}", denied.reason()));
            }
            line
        })
        .collect();
    *from = entries.len();
    lines
}

fn timeline(id: &str) -> Query {
    Query::Timeline {
        conversation: conversation(id),
        range: Range::Latest,
        limit: 10,
    }
}

/// An open channel Mina made and Theo joined, and a private one of
/// Mina's.
fn general() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world
}

#[test]
fn what_changes_who_is_where_or_what_is_set_is_recorded_each_time_it_does() {
    let mut world = general();
    let mut from = 0;
    // Whoever does it, the organization's owner too.
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-mina conversation.create org-harbor",
            "prn-mina conversation.create org-harbor",
            "prn-theo conversation.join general",
        ]
    );
    // Joining again changes nothing, and nothing is recorded.
    world.join("prn-theo", "general");
    assert!(recorded(&world, &mut from).is_empty());

    let add = Command::AddMember {
        conversation: conversation("plans"),
        person: principal("prn-zoe"),
    };
    world.run("prn-mina", add).expect("added");
    let leave = Command::Leave {
        conversation: conversation("general"),
    };
    world.run("prn-theo", leave).expect("left");
    let bot = world.register("prn-theo", "bot", None);
    world
        .seat("prn-theo", "general", &bot)
        .expect_err("no longer a member");
    world.join("prn-theo", "general");
    world.seat("prn-theo", "general", &bot).expect("seated");
    world.limit(
        "agent.posts",
        dure_team::admission::LimitPlace::Organization,
        Some(dure_team::admission::Limit {
            max: 9,
            window_ms: Some(60_000),
        }),
    );
    let keep = Command::SetRetention {
        conversation: None,
        to: Some(Retention::default()),
    };
    world.run("prn-mina", keep).expect("set");
    world
        .open_dm("prn-theo", "dm-theo-zoe", &principal("prn-zoe"), "general")
        .expect("opened");
    world
        .link("prn-theo")
        .publish_chain(&agent("bot"), NOW)
        .expect("published");
    let helper = world.register("prn-theo", "helper", Some("bot"));
    world.seat("prn-theo", "general", &helper).expect("seated");
    let unseat = Command::UnseatAgent {
        conversation: conversation("general"),
        agent: helper.clone(),
    };
    world.run("prn-theo", unseat).expect("unseated");
    world.post("prn-theo", "general", None, "something rude", &[]);
    // Mina made the channel and is in it: joining it changes nothing.
    world.join("prn-mina", "general");
    let moderate = take_down(&world.host, &conversation("general"), 1);
    world.run("prn-mina", moderate).expect("removed");
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-mina conversation.member.add plans".to_string(),
            "prn-theo conversation.leave general".to_string(),
            "prn-theo agent.register org-harbor".to_string(),
            "prn-theo agent.seat.add general denied NoGrant".to_string(),
            "prn-theo conversation.join general".to_string(),
            "prn-theo agent.seat.add general".to_string(),
            "prn-mina organization.manage org-harbor".to_string(),
            "prn-mina organization.manage org-harbor".to_string(),
            "prn-theo dm.open org-harbor".to_string(),
            "prn-theo agent.register org-harbor".to_string(),
            "prn-theo agent.seat.add general".to_string(),
            // Taking an agent out asks whose agent it is.
            format!("prn-theo agent.manage {helper}"),
            "prn-theo message.post general".to_string(),
            "prn-mina message.moderate general".to_string(),
        ]
    );
    // Publishing a chain that is already what the host holds changed
    // nothing. One that differs is recorded on the agent.
    let mut from = world.host.audit().len();
    world
        .host
        .run(
            &world.policy,
            &caller_at("prn-theo", "home-theo"),
            &Command::SetManagers {
                agent: helper.clone(),
                managers: Vec::new(),
            },
        )
        .expect("set");
    assert_eq!(
        recorded(&world, &mut from),
        [format!("prn-theo agent.represent {helper}")]
    );
    // The backend an agent's registration came through is part of the
    // record.
    let registered = &world.host.audit()[5];
    assert_eq!(
        registered.record.home.as_ref().map(|home| home.as_str()),
        Some("home-theo")
    );
    assert_eq!(registered.record.at_ms, NOW);
}

#[test]
fn what_others_read_and_write_is_recorded_once_per_window_for_each_of_them() {
    let mut world = general();
    world.join("prn-zoe", "general");
    let mut from = world.host.audit().len();
    let at = |world: &mut World, person: &str, now_ms: i64, command: Command| {
        world.run_at(person, now_ms, command).expect("done");
    };
    // Three posts and a reply by Theo within one window: one entry for
    // posting, one for replying.
    for body in ["one", "two", "three"] {
        let post = world.message("general", None, body, &[]);
        at(&mut world, "prn-theo", NOW, post);
    }
    let reply = world.message("general", Some(1), "a reply", &[]);
    at(&mut world, "prn-theo", NOW, reply);
    let react = Command::React {
        conversation: conversation("general"),
        seq: 1,
        emoji: "👍".to_string(),
        on: true,
    };
    at(&mut world, "prn-zoe", NOW, react);
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq: 1,
        body: "one, corrected".to_string(),
        signed: None,
    };
    at(&mut world, "prn-theo", NOW, edit);
    let upload = Command::Upload {
        conversation: conversation("general"),
        name: "plan.png".to_string(),
        received: dure_team::file::Received {
            media_type: "image/png".to_string(),
            bytes: 1,
            sha256: "ab".repeat(32),
        },
        client_id: dure_team::id::ClientId::new("u-1").expect("valid"),
    };
    let Ok(Reply::Uploaded { attachment }) = world.run("prn-zoe", upload) else {
        panic!("uploaded");
    };
    let plan = world.message("general", None, "the plan", &[]);
    at(&mut world, "prn-zoe", NOW, plan);
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: 2,
        signed: None,
    };
    at(&mut world, "prn-theo", NOW, delete);
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-theo message.post general",
            "prn-theo thread.reply general",
            "prn-zoe reaction.add general",
            "prn-theo message.edit_own general",
            "prn-zoe file.upload general",
            "prn-zoe message.post general",
            "prn-theo message.delete_own general",
        ]
    );
    // Fetching a file and searching are reads like any other: of one
    // conversation, or of everything the asker reads. No person posts a file
    // yet, so one that carries it is put there.
    let general = conversation("general");
    let file = world.host.upload(&general, &attachment).expect("kept").file;
    let plan = world.host.message(&general, 5).expect("the plan");
    world
        .host
        .apply(vec![Change::AppendMessage(Box::new(Message {
            id: conversation("msg-with-a-file"),
            seq: 6,
            client_id: dure_team::id::ClientId::new("c-with-a-file").expect("valid"),
            attachments: vec![file],
            ..plan
        }))]);
    let fetch = Query::Attachment {
        conversation: general,
        seq: 6,
        attachment,
    };
    world.ask("prn-vera", fetch).expect("fetched");
    let search = |id: Option<&str>| Query::Search {
        text: "plan".to_string(),
        kinds: Vec::new(),
        conversation: id.map(conversation),
        before: None,
        limit: 10,
    };
    world
        .ask("prn-zoe", search(Some("general")))
        .expect("found");
    world.ask("prn-zoe", search(None)).expect("found");
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-vera file.read general",
            "prn-zoe conversation.read general",
            // A search of everything: the conversations of Harbor that
            // she reads.
            "prn-zoe conversation.read org-harbor",
        ]
    );
    // Reading is recorded the same way: once for each reader and each
    // conversation, however often they read.
    for _ in 0..3 {
        world.ask("prn-theo", timeline("general")).expect("read");
        world.ask("prn-vera", timeline("general")).expect("read");
    }
    let thread = Query::Thread {
        conversation: conversation("general"),
        root: 1,
        range: Range::Latest,
        limit: 10,
    };
    world.ask("prn-theo", thread).expect("read");
    let watch = Query::Watch {
        cursor: None,
        limit: 10,
    };
    world.ask("prn-theo", watch.clone()).expect("watched");
    world.ask("prn-theo", watch).expect("watched");
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-theo conversation.read general",
            "prn-vera conversation.read general",
            "prn-theo organization.read org-harbor",
        ]
    );
    // What shows no conversation's content, and what a person says of
    // themselves, is not recorded.
    world
        .ask(
            "prn-theo",
            Query::Conversations {
                after: None,
                limit: 10,
            },
        )
        .expect("listed");
    world.ask("prn-theo", Query::Notifications).expect("read");
    let mark = Command::MarkRead {
        conversation: conversation("general"),
        seq: 1,
    };
    at(&mut world, "prn-theo", NOW, mark);
    assert!(recorded(&world, &mut from).is_empty());

    // The last moment of the window is still the window. The next moment
    // begins a new one.
    let last = AUDIT_WINDOW_MS - 1;
    let post = world.message("general", None, "still this window", &[]);
    at(&mut world, "prn-theo", last, post);
    assert!(recorded(&world, &mut from).is_empty());
    let post = world.message("general", None, "the next window", &[]);
    at(&mut world, "prn-theo", AUDIT_WINDOW_MS, post);
    world
        .host
        .ask(
            &world.policy,
            &caller_when("prn-theo", AUDIT_WINDOW_MS),
            &timeline("general"),
        )
        .expect("read");
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-theo message.post general",
            "prn-theo conversation.read general"
        ]
    );
}

#[test]
fn whoever_may_read_the_audit_is_not_recorded_reading_and_writing() {
    let mut world = general();
    let mut from = world.host.audit().len();
    // Mina owns Harbor. The audit is a record of what others did.
    world.post("prn-mina", "general", None, "hello", &[]);
    world.ask("prn-mina", timeline("general")).expect("read");
    world
        .ask(
            "prn-mina",
            Query::Watch {
                cursor: None,
                limit: 10,
            },
        )
        .expect("watched");
    assert!(recorded(&world, &mut from).is_empty());
    // The audit is hers to read whether or not she confirmed this request
    // on a device that holds Harbor's key: reading a conversation asks
    // for no such thing, and is not recorded for her either way.
    let unconfirmed = Caller {
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
        ..caller("prn-mina")
    };
    world
        .host
        .ask(&world.policy, &unconfirmed, &timeline("general"))
        .expect("read");
    assert!(recorded(&world, &mut from).is_empty());

    // Theo owned Harbor for a while. That row has run out and is still
    // stored: the audit is not his to read, so what he reads is recorded.
    let lapsed = RelationRow {
        id: RelationId::new("r-org-theo-owner").expect("valid"),
        subject: Subject::Principal {
            id: principal("prn-theo"),
        },
        role: RoleName::new("organization.owner").expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            ResourceKind::new("organization").expect("valid"),
            ResourceId::new(HARBOR).expect("valid"),
        ),
        condition: Condition {
            expires_at_ms: Some(NOW - 1),
            ..Condition::default()
        },
    };
    world.host.policy_facts().add_row(lapsed);
    world.ask("prn-theo", timeline("general")).expect("read");
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-theo conversation.read general"]
    );

    // Zoe owns Harbor on her laptop only: that row holds on no other
    // device. What she reads from the laptop is an owner's reading. What
    // she reads from her phone is not, and is recorded.
    world.join("prn-zoe", "general");
    let (laptop, phone) = (
        DeviceId::new("mdev-zoe-1").expect("valid"),
        DeviceId::new("mdev-zoe-2").expect("valid"),
    );
    for device in [&laptop, &phone] {
        world.host.policy_facts().add_device(
            device.clone(),
            DeviceFacts {
                principal: principal("prn-zoe"),
                standing: Standing::Active,
                expires_at_ms: None,
                keystore: KeystoreClass::new("os_bound").expect("valid"),
            },
        );
    }
    let bound = RelationRow {
        id: RelationId::new("r-org-zoe-owner").expect("valid"),
        subject: Subject::Principal {
            id: principal("prn-zoe"),
        },
        role: RoleName::new("organization.owner").expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            ResourceKind::new("organization").expect("valid"),
            ResourceId::new(HARBOR).expect("valid"),
        ),
        condition: Condition {
            devices: Some(vec![laptop.clone()]),
            ..Condition::default()
        },
    };
    world.host.policy_facts().add_row(bound);
    let mut from = world.host.audit().len();
    let on = |device: &DeviceId| Caller {
        device: Some(device.clone()),
        ..caller("prn-zoe")
    };
    for device in [&laptop, &phone] {
        world
            .host
            .ask(&world.policy, &on(device), &timeline("general"))
            .expect("read");
    }
    let lines = recorded(&world, &mut from);
    assert_eq!(lines, ["prn-zoe conversation.read general"]);
    assert_eq!(
        world.host.audit().last().expect("recorded").record.device,
        Some(phone)
    );
}

#[test]
fn each_device_of_a_reader_is_recorded_on_its_own() {
    let mut world = general();
    for device in ["mdev-theo-1", "mdev-theo-2"] {
        world.host.policy_facts().add_device(
            DeviceId::new(device).expect("valid"),
            DeviceFacts {
                principal: principal("prn-theo"),
                standing: Standing::Active,
                expires_at_ms: None,
                keystore: KeystoreClass::new("os_bound").expect("valid"),
            },
        );
    }
    let on = |device: &str| {
        let mut caller = caller("prn-theo");
        caller.device = Some(DeviceId::new(device).expect("valid"));
        caller
    };
    let before = world.host.audit().len();
    for device in ["mdev-theo-1", "mdev-theo-2", "mdev-theo-1"] {
        world
            .host
            .ask(&world.policy, &on(device), &timeline("general"))
            .expect("read");
    }
    let devices: Vec<Option<String>> = world.host.audit()[before..]
        .iter()
        .map(|entry| {
            entry
                .record
                .device
                .as_ref()
                .map(|device| device.to_string())
        })
        .collect();
    assert_eq!(
        devices,
        [
            Some("mdev-theo-1".to_string()),
            Some("mdev-theo-2".to_string())
        ]
    );
}

/// What someone reads is not recorded where the audit is theirs to read.
/// Where other programs can use their key it is not, also for an owner.
#[test]
fn an_owner_is_recorded_on_a_device_that_can_confirm_nothing() {
    let mut world = general();
    let mut from = world.host.audit().len();
    world.ask("prn-mina", timeline("general")).expect("read");
    assert!(recorded(&world, &mut from).is_empty());
    put_on_device(&mut world.host, "prn-mina", KeystoreClass::OS_UNBOUND);
    world.ask("prn-mina", timeline("general")).expect("read");
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-mina conversation.read general"]
    );
}

#[test]
fn what_an_agent_does_is_recorded_with_the_people_it_was_working_for() {
    let mut world = general();
    let lead = world.register("prn-mina", "lead", None);
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.seat("prn-theo", "general", &bot).expect("seated");
    let mut from = world.host.audit().len();

    // Mina's own agent, working for her alone: recorded, though she may
    // read the audit herself.
    let read = |world: &mut World, owner: &str, name: &str| {
        world
            .link(owner)
            .ask_as_agent(&agent(name), &timeline("general"), NOW)
            .expect("read");
    };
    read(&mut world, "prn-mina", "lead");
    read(&mut world, "prn-mina", "lead");
    // Theo's bot for Theo alone, and then for what Mina asked of it: two
    // entries in one window, since it read for someone else.
    read(&mut world, "prn-theo", "bot");
    world.post("prn-mina", "general", None, "bot, look", &[&bot]);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    read(&mut world, "prn-theo", "bot");
    let answer = world.message("general", None, "looked", &[]);
    world
        .as_agent("prn-theo", "bot", NOW, answer)
        .expect("posted");
    assert_eq!(
        recorded(&world, &mut from),
        [
            format!("{lead} conversation.read general"),
            format!("{bot} conversation.read general"),
            format!("{bot} conversation.read general for prn-mina"),
            format!("{bot} message.post general for prn-mina"),
        ]
    );
    let entry = world.host.audit().pop().expect("an entry");
    assert_eq!(
        entry.record.home.as_ref().map(|home| home.as_str()),
        Some("home-theo")
    );
    // With the device its backend was reached through, when that is proved.
    let laptop = DeviceId::new("mdev-theo-1").expect("valid");
    world.host.policy_facts().add_device(
        laptop.clone(),
        DeviceFacts {
            principal: principal("prn-theo"),
            standing: Standing::Active,
            expires_at_ms: None,
            keystore: KeystoreClass::new("os_bound").expect("valid"),
        },
    );
    let through = Caller {
        device: Some(laptop.clone()),
        acting: Some(dure_team::host::Acting {
            agent: bot,
            for_delivery: None,
        }),
        ..caller_at("prn-theo", "home-theo")
    };
    let read = world
        .host
        .ask(&world.policy, &through, &timeline("general"));
    assert!(read.is_ok());
    let entry = world.host.audit().pop().expect("an entry");
    assert_eq!(entry.record.device, Some(laptop));
}

#[test]
fn a_denial_is_recorded_once_per_window_whoever_was_denied() {
    let mut world = general();
    let mut from = world.host.audit().len();
    let no_grant = Refusal::Denied(DenyReason::NoGrant);
    // Zoe is not in the private channel. She asks three times.
    for _ in 0..3 {
        assert_eq!(
            world.ask("prn-zoe", timeline("plans")),
            Err(no_grant.clone())
        );
    }
    let post = world.message("plans", None, "let me in", &[]);
    assert_eq!(world.run("prn-zoe", post), Err(no_grant.clone()));
    // Theo owns nothing, so he sets no limit. Mina owns Harbor and is
    // still nobody in a private channel she left: her denial is recorded
    // like anyone's.
    let limit = Command::SetLimit {
        limit: LimitKind::new("agent.posts").expect("valid"),
        place: dure_team::admission::LimitPlace::Organization,
        to: None,
    };
    // Twice, and recorded once: a denial is, whatever was denied.
    assert_eq!(world.run("prn-theo", limit.clone()), Err(no_grant.clone()));
    assert_eq!(world.run("prn-theo", limit), Err(no_grant.clone()));
    world.channel("prn-theo", "theirs", Visibility::Private);
    assert_eq!(
        world.ask("prn-mina", timeline("theirs")),
        Err(no_grant.clone())
    );
    // What comes from no device is another reason, and so another entry. It
    // says that Mina is there, and that counts for nothing.
    let deviceless = Caller {
        device: None,
        ..caller("prn-mina")
    };
    let audit = Query::Audit {
        after: 0,
        limit: 10,
    };
    assert_eq!(
        world.host.ask(&world.policy, &deviceless, &audit),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );
    assert_eq!(
        recorded(&world, &mut from),
        [
            "prn-zoe conversation.read plans denied NoGrant",
            "prn-zoe message.post plans denied NoGrant",
            "prn-theo organization.manage org-harbor denied NoGrant",
            "prn-theo conversation.create org-harbor",
            "prn-mina conversation.read theirs denied NoGrant",
            "prn-mina audit.read org-harbor denied NeedsAttestation",
        ]
    );

    // What is refused for what it says, and not for who asked, is no
    // denial: a message that does not exist, a text that is no text.
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq: 99,
        body: "nothing there".to_string(),
        signed: None,
    };
    assert_eq!(world.run("prn-theo", edit), Err(Refusal::UnknownMessage));
    let empty = world.message("general", None, "  ", &[]);
    assert_eq!(
        world.run("prn-theo", empty),
        Err(Refusal::InvalidBody("empty".into()))
    );
    assert!(recorded(&world, &mut from).is_empty());

    // Someone who is nobody in Harbor is recorded as who the transport
    // said they were.
    let stranger = caller("prn-ines");
    assert_eq!(
        world
            .host
            .ask(&world.policy, &stranger, &timeline("general")),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-ines conversation.read general denied UnknownPrincipal"]
    );
    // The next window records the same denial again.
    let later = caller_when("prn-zoe", AUDIT_WINDOW_MS);
    assert_eq!(
        world.host.ask(&world.policy, &later, &timeline("plans")),
        Err(no_grant)
    );
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-zoe conversation.read plans denied NoGrant"]
    );
}

#[test]
fn only_so_many_denials_are_recorded_for_one_caller_in_one_window() {
    let mut world = general();
    // Theo's backend speaks for two agents of his.
    for name in ["bot", "helper"] {
        world.register("prn-theo", name, None);
    }
    let recorded = |world: &World| world.host.audit().len();
    // Zoe asks for one conversation after another that she may not read,
    // or that does not exist: each would be an entry of its own, with a
    // name she chose.
    let ask = |world: &World, person: &str, nth: usize, now_ms: i64| {
        let query = timeline(&format!("guess-{nth}"));
        assert_eq!(
            world
                .host
                .ask(&world.policy, &caller_when(person, now_ms), &query),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    };
    let before = recorded(&world);
    for nth in 0..MAX_DENIALS_RECORDED + 5 {
        ask(&world, "prn-zoe", nth, NOW);
    }
    // Twenty one by one, and one more that says more were denied her and
    // are not recorded. So using the bound up to be denied unseen is seen.
    let hers = world.host.audit()[before..].to_vec();
    assert_eq!(hers.len(), MAX_DENIALS_RECORDED + 1);
    let reason = |entry: &AuditEntry| entry.record.denied.clone().expect("a denial");
    for entry in &hers[..MAX_DENIALS_RECORDED] {
        assert_eq!(reason(entry).reason(), DenyReason::NoGrant);
    }
    let last = hers.last().expect("entries");
    assert_eq!(reason(last), Denial::more_not_recorded());
    assert_eq!(reason(last).as_str(), "more_not_recorded");
    assert_eq!(
        last.record.resource.id.as_str(),
        format!("guess-{MAX_DENIALS_RECORDED}")
    );
    // The bound is each caller's own, and each window's.
    ask(&world, "prn-theo", 0, NOW);
    assert_eq!(recorded(&world), before + MAX_DENIALS_RECORDED + 2);
    ask(&world, "prn-zoe", 99, AUDIT_WINDOW_MS);
    assert_eq!(recorded(&world), before + MAX_DENIALS_RECORDED + 3);
    // What she is allowed is recorded as before: the bound is on denials.
    world
        .host
        .ask(
            &world.policy,
            &caller_when("prn-zoe", NOW),
            &timeline("general"),
        )
        .expect("read");
    assert_eq!(recorded(&world), before + MAX_DENIALS_RECORDED + 4);

    // A caller is a person with every agent their backend speaks for:
    // what Theo's agents are denied counts with what he was. One agent
    // more records no denial more.
    let before = recorded(&world);
    for nth in 0..MAX_DENIALS_RECORDED + 5 {
        for name in ["bot", "helper"] {
            let guess = timeline(&format!("guess-{name}-{nth}"));
            let denied = world
                .link("prn-theo")
                .ask_as_agent(&agent(name), &guess, NOW);
            assert_eq!(
                denied.map(|_| ()),
                Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
            );
        }
    }
    // One of his twenty was his own, above: nineteen of his agents', and
    // the one that says more follow.
    let theirs = world.host.audit()[before..].to_vec();
    assert_eq!(theirs.len(), MAX_DENIALS_RECORDED);
    for entry in &theirs {
        assert_eq!(entry.record.caller, principal("prn-theo"));
        assert_ne!(entry.record.principal, entry.record.caller);
    }
    assert_eq!(
        reason(theirs.last().expect("entries")),
        Denial::more_not_recorded()
    );
    assert_eq!(verify(&world.host.audit(), None), Ok(()));
}

/// A window is five minutes and no more. What was recorded while the host's
/// clock was ahead, or behind, is of another window, and hides nothing of
/// this one.
#[test]
fn what_was_recorded_in_another_window_hides_nothing_of_this_one() {
    let mut world = general();
    let mut from = world.host.audit().len();
    let mut asks = |world: &mut World, at: i64| {
        let theo = caller_when("prn-theo", at);
        let policy = world.policy.clone();
        for _ in 0..2 {
            world
                .host
                .ask(&policy, &theo, &timeline("general"))
                .expect("read");
            world
                .host
                .ask(&policy, &theo, &timeline("plans"))
                .expect_err("denied");
        }
        recorded(world, &mut from)
    };
    let once = [
        "prn-theo conversation.read general",
        "prn-theo conversation.read plans denied NoGrant",
    ];
    let year = 365 * 24 * 60 * 60 * 1_000;
    // The clock is a year ahead, and is set right.
    assert_eq!(asks(&mut world, NOW + year), once);
    assert_eq!(asks(&mut world, NOW), once);
    // It is set back to a window that was recorded before.
    assert_eq!(asks(&mut world, NOW + 3 * AUDIT_WINDOW_MS), once);
    assert!(asks(&mut world, NOW + 1).is_empty());

    // More denials than one window records, in a window to come.
    let ahead = caller_when("prn-theo", NOW + 2 * year);
    let policy = world.policy.clone();
    for number in 0..=MAX_DENIALS_RECORDED {
        let nowhere = timeline(&format!("no-such-{number}"));
        world
            .host
            .ask(&policy, &ahead, &nowhere)
            .expect_err("denied");
    }
    let filled = recorded(&world, &mut from).len();
    assert_eq!(filled, MAX_DENIALS_RECORDED + 1);
    let later = caller_when("prn-theo", NOW + year + AUDIT_WINDOW_MS);
    world
        .host
        .ask(&policy, &later, &timeline("plans"))
        .expect_err("denied");
    assert_eq!(recorded(&world, &mut from), once[1..]);
}

#[test]
fn what_a_person_says_of_themselves_is_recorded_only_when_it_is_denied() {
    let mut world = general();
    world.post("prn-mina", "plans", None, "the plan", &[]);
    let mut from = world.host.audit().len();
    let mark = |id: &str| Command::MarkRead {
        conversation: conversation(id),
        seq: 1,
    };
    let follow = |id: &str| Command::FollowThread {
        conversation: conversation(id),
        seq: 1,
        on: true,
    };
    let choose = |id: Option<&str>| Command::SetNotifications {
        conversation: id.map(conversation),
        to: None,
    };
    let mute = Command::MutePerson {
        person: principal("prn-mina"),
        on: true,
    };
    // Theo reads the open channel. What he says there of himself is his.
    world.post("prn-mina", "general", None, "hello", &[]);
    for command in [
        mark("general"),
        follow("general"),
        choose(None),
        mute.clone(),
    ] {
        world.run("prn-theo", command).expect("done");
    }
    world
        .ask("prn-theo", Query::Notifications)
        .expect("answered");
    assert!(recorded(&world, &mut from).is_empty());

    // Zoe is not in the private channel. Asking after it this way is
    // asking after a place that is not hers, and is recorded as any
    // denial is: once, whichever way she asks.
    for command in [mark("plans"), follow("plans"), choose(Some("plans"))] {
        assert_eq!(
            world.run("prn-zoe", command),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    }
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-zoe conversation.read plans denied NoGrant"]
    );
    // Someone who is nobody in Harbor chooses nothing there.
    let stranger = caller("prn-ines");
    for command in [choose(None), mute] {
        assert_eq!(
            world.host.run(&world.policy, &stranger, &command),
            Err(Refusal::Denied(DenyReason::UnknownPrincipal))
        );
    }
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-ines organization.read org-harbor denied UnknownPrincipal"]
    );
    // And when she searches everything she is answered with nothing, not
    // refused: there is no read to record.
    let everywhere = Query::Search {
        text: "plan".to_string(),
        kinds: Vec::new(),
        conversation: None,
        before: None,
        limit: 10,
    };
    assert!(
        world
            .host
            .ask(&world.policy, &stranger, &everywhere)
            .is_ok()
    );
    assert!(recorded(&world, &mut from).is_empty());
}

/// Who is in a conversation shows nothing said there: asking it is recorded
/// only when it is denied, and then as reading the conversation, once a
/// window.
#[test]
fn asking_who_is_in_a_conversation_is_recorded_only_when_it_is_denied() {
    let world = general();
    let mut from = world.host.audit().len();
    let members = |id: &str| Query::ChannelMembers {
        conversation: conversation(id),
        after: None,
        limit: 10,
    };
    world.ask("prn-theo", members("general")).expect("answered");
    world.ask("prn-mina", members("plans")).expect("answered");
    assert!(recorded(&world, &mut from).is_empty());
    for _ in 0..2 {
        assert_eq!(
            world.ask("prn-zoe", members("plans")),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    }
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-zoe conversation.read plans denied NoGrant"]
    );
}

#[test]
fn one_person_changes_who_is_where_only_so_often() {
    let mut world = general();
    let theo = LimitPlace::Principal {
        id: principal("prn-theo"),
    };
    // He joined the channel once already, in this same minute: that was
    // the first of five.
    let five_a_minute = Some(Limit {
        max: 5,
        window_ms: Some(60_000),
    });
    world.limit("member.changes", theo, five_a_minute);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    let leave = Command::Leave {
        conversation: conversation("general"),
    };
    // Leaving and joining can be done for ever, and each is recorded. So
    // one person does only so much of it in a while.
    let before = world.host.audit().len();
    for command in [&leave, &join, &leave, &join] {
        assert_eq!(world.run("prn-theo", command.clone()), Ok(Reply::Done));
    }
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", leave.clone()),
        Err(Refusal::Limited {
            limit: LimitKind::new("member.changes").expect("a limit name"),
            digest: false,
            until_ms: Some(60_000),
        })
    );
    // Over the limit it changes nothing: he is still in. That he came to it
    // is recorded.
    assert_eq!(world.host.written(), written);
    let last = &world.host.audit()[before + 4..];
    let denied = |entry: &AuditEntry| {
        entry
            .record
            .denied
            .as_ref()
            .map(|it| it.as_str().to_string())
    };
    let denied: Vec<_> = last.iter().map(denied).collect();
    assert_eq!(denied, [Some("limited_member_changes".to_string())]);
    world.post("prn-theo", "general", None, "still here", &[]);
    // What changes nothing is not counted, nor refused: joining where he
    // is already in.
    let written = world.host.written();
    assert_eq!(world.run("prn-theo", join.clone()), Ok(Reply::Done));
    assert_eq!(world.host.written(), written);
    // Someone else has their own count, and so does the next minute.
    world.join("prn-zoe", "general");
    assert_eq!(world.run_at("prn-theo", 60_000, leave), Ok(Reply::Done));
    // With none set, the built-in one holds.
    assert_eq!(
        (MEMBER_CHANGES.default.max, MEMBER_CHANGES.default.window_ms),
        (60, Some(600_000))
    );
}

/// Whoever speaks for an agent that is not theirs to speak for is recorded as
/// the person the transport proved, with the agent they spoke for, whatever
/// they asked for in its name.
#[test]
fn a_backend_that_speaks_for_an_agent_that_is_not_its_own_is_recorded() {
    let mut world = general();
    let lead = world.register("prn-mina", "lead", None);
    let chief = world.register("prn-mina", "chief", None);
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.post("prn-theo", "general", None, "lead?", &[&lead]);
    let to_lead = world.host.deliveries().next().expect("one").id.clone();
    let as_agent = |agent: &PrincipalId, home: &str, for_delivery| Caller {
        acting: Some(dure_team::host::Acting {
            agent: agent.clone(),
            for_delivery,
        }),
        ..caller_at("prn-theo", home)
    };
    let list = Query::Conversations {
        after: None,
        limit: 10,
    };
    let denials = |world: &World, from: &mut usize| -> Vec<String> {
        let entries = world.host.audit();
        let lines = entries[*from..].iter().map(|entry| {
            let record = &entry.record;
            assert_eq!(record.caller, principal("prn-theo"));
            let denied = record.denied.as_ref().expect("denied");
            let (who, what) = (&record.principal, &record.action);
            format!("{who} {what} {} {}", record.resource.id, denied.as_str())
        });
        let lines = lines.collect();
        *from = entries.len();
        lines
    };
    let mut from = world.host.audit().len();
    // Mina's agents, each of which he tries: one entry for each, whatever he
    // asks for, a list included that is recorded for nobody.
    for agent in [&lead, &chief] {
        let forged = as_agent(agent, "home-theo", None);
        for query in [&timeline("general"), &list] {
            assert_eq!(
                world.host.ask(&world.policy, &forged, query),
                Err(Refusal::Denied(DenyReason::Reserved))
            );
        }
    }
    assert_eq!(
        denials(&world, &mut from),
        [&lead, &chief].map(|agent| format!("prn-theo agent.represent {agent} reserved"))
    );
    // His own, from a backend it does not run on, and with a delivery that
    // went to someone else's.
    for (forged, refusal, why) in [
        (
            as_agent(&bot, "home-stolen", None),
            Refusal::WrongHome,
            "wrong_home",
        ),
        (
            as_agent(&bot, "home-theo", Some(to_lead)),
            Refusal::UnknownDelivery,
            "unknown_delivery",
        ),
    ] {
        let asked = world.host.ask(&world.policy, &forged, &timeline("general"));
        assert_eq!(asked, Err(refusal));
        assert_eq!(
            denials(&world, &mut from),
            [format!("prn-theo agent.represent {bot} {why}")]
        );
    }
}

/// So is a backend that says who manages an agent that runs on another one.
#[test]
fn a_backend_that_speaks_of_an_agent_on_another_one_is_recorded() {
    let mut world = general();
    let bot = world.register("prn-theo", "bot", None);
    let mut from = world.host.audit().len();
    let chain = Command::SetManagers {
        agent: bot.clone(),
        managers: Vec::new(),
    };
    let elsewhere = caller_at("prn-theo", "home-stolen");
    assert_eq!(
        world.host.run(&world.policy, &elsewhere, &chain),
        Err(Refusal::WrongHome)
    );
    let entry = world.host.audit().pop().expect("an entry");
    assert_eq!(recorded(&world, &mut from).len(), 1);
    assert_eq!(
        entry.record.denied,
        Some(Denial::try_from("wrong_home".to_string()).expect("valid"))
    );
    assert_eq!(entry.record.resource.id.as_str(), bot.as_str());
}

/// A search of everything is recorded when there is something its asker
/// reads, and by nothing else: not by their place in the organization.
#[test]
fn a_search_of_everything_is_recorded_when_it_covers_anything() {
    let everywhere = Query::Search {
        text: "plan".to_string(),
        kinds: Vec::new(),
        conversation: None,
        before: None,
        limit: 10,
    };
    let mut world = general();
    let mut from = world.host.audit().len();
    // Ines is in a private channel and has no place in the organization.
    world.host.policy_facts().add_principal(
        principal("prn-ines"),
        PrincipalFacts {
            scope: Scope::Organization(org(HARBOR)),
            kind: PrincipalKind::new("person").expect("valid"),
            standing: Standing::Active,
            owner: None,
            expires_at_ms: Some(NOW + 1),
        },
    );
    put_on_device(&mut world.host, "prn-ines", KeystoreClass::OS_BOUND);
    let searches = |world: &World, at: i64| {
        let asker = caller_when("prn-ines", at);
        let asked = world.host.ask(&world.policy, &asker, &everywhere);
        assert!(asked.is_ok(), "{asked:?}");
    };
    searches(&world, NOW);
    assert!(recorded(&world, &mut from).is_empty());
    world
        .host
        .policy_facts()
        .add_row(member_row("r-ines-plans", "prn-ines", "plans"));
    // Once she runs out she reads nothing.
    searches(&world, NOW + 1);
    assert!(recorded(&world, &mut from).is_empty());
    searches(&world, NOW);
    assert_eq!(
        recorded(&world, &mut from),
        ["prn-ines conversation.read org-harbor"]
    );
}

/// The store looks at the time an entry has, and not at where it stands:
/// a clock that went back puts an older one behind a newer.
#[test]
fn a_clock_that_went_back_records_nothing_twice_in_a_window() {
    let mut world = general();
    world.join("prn-zoe", "general");
    let mut from = world.host.audit().len();
    for (person, at) in [
        ("prn-theo", AUDIT_WINDOW_MS + 5),
        ("prn-zoe", AUDIT_WINDOW_MS - 1),
        ("prn-theo", AUDIT_WINDOW_MS + 6),
    ] {
        let reader = caller_when(person, at);
        let read = world.host.ask(&world.policy, &reader, &timeline("general"));
        assert!(read.is_ok());
    }
    assert_eq!(recorded(&world, &mut from).len(), 2);
}

#[test]
fn only_who_may_read_the_audit_reads_it_and_the_chain_holds() {
    let mut world = general();
    world.post("prn-theo", "general", None, "hello", &[]);
    world.ask("prn-theo", timeline("general")).expect("read");
    let audit = |after: u64, limit: usize| Query::Audit { after, limit };
    assert_eq!(
        world.ask("prn-theo", audit(0, 10)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // Not her agent either, though she may.
    let lead = world.register("prn-mina", "lead", None);
    assert_eq!(
        world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &audit(0, 10), NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );

    // Mina reads it a page at a time, oldest first.
    let page = |world: &World, after: u64, limit: usize| -> AuditPage {
        match world.ask("prn-mina", audit(after, limit)) {
            Ok(Answer::Audit(page)) => page,
            other => panic!("a page of the audit: {other:?}"),
        }
    };
    let first = page(&world, 0, 3);
    let seqs: Vec<u64> = first.entries.iter().map(|entry| entry.seq).collect();
    assert_eq!((seqs, first.more), (vec![1, 2, 3], true));
    assert_eq!(verify(&first.entries, None), Ok(()));
    let rest = page(&world, 3, usize::MAX);
    assert!(!rest.more);
    assert_eq!(verify(&rest.entries, first.entries.last()), Ok(()));
    // Reading the audit is itself recorded, once per window, for whoever
    // reads it.
    let reads: Vec<&AuditEntry> = rest
        .entries
        .iter()
        .filter(|entry| entry.record.action.as_str() == "audit.read")
        .collect();
    let who: Vec<(&str, Option<DenyReason>)> = reads
        .iter()
        .map(|entry| {
            let denied = entry.record.denied.as_ref().map(|denied| denied.reason());
            (entry.record.principal.as_str(), denied)
        })
        .collect();
    assert_eq!(
        who,
        [
            ("prn-theo", Some(DenyReason::NoGrant)),
            (lead.as_str(), Some(DenyReason::NoGrant)),
            ("prn-mina", None),
        ]
    );

    // A page of exactly what is left says that nothing follows.
    let total = world.host.audit().len() as u64;
    let last_two = page(&world, total - 2, 2);
    assert_eq!((last_two.entries.len(), last_two.more), (2, false));

    // The whole log is one chain from its first entry, and a limit of
    // none is a limit of one.
    let whole = world.host.audit();
    assert_eq!(verify(&whole, None), Ok(()));
    assert_eq!(whole.first().map(|entry| entry.seq), Some(1));
    assert_eq!(page(&world, 0, 0).entries.len(), 1);
    assert_eq!(
        world.run(
            "prn-mina",
            Command::Join {
                conversation: conversation("general")
            }
        ),
        Ok(Reply::Done)
    );
    assert_eq!(verify(&world.host.audit(), None), Ok(()));
}

/// An entry that names whom it is about is in the audit's second form
/// (`testdata/audit-v2.json`): one line more is hashed, and whom it is about,
/// taken away, added or changed, breaks the hash.
#[test]
fn an_entry_about_someone_hashes_as_the_vectors_say() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("../testdata/audit-v2.json")).expect("the vectors parse");
    let mut previous = GENESIS.to_string();
    for entry in &vectors.entries {
        let sealed = seal(entry.seq, &previous, entry.record.clone());
        assert_eq!(&sealed, entry, "entry {}", entry.seq);
        previous = entry.hash.clone();
    }
    assert_eq!(verify(&vectors.entries, None), Ok(()));
    let forms: Vec<&str> = vectors
        .entries
        .iter()
        .map(|entry| entry.form.as_str())
        .collect();
    assert_eq!(forms, [FORM, FORM_ABOUT, FORM_ABOUT, FORM]);
    let zoe = principal("prn-zoe");
    for (at, about) in [(1, None), (0, Some(zoe.clone())), (1, Some(zoe))] {
        let mut changed = vectors.entries.clone();
        changed[at].record.about = about;
        let seq = changed[at].seq;
        assert_eq!(verify(&changed, None), Err(Broken::Hash { seq }), "{at}");
    }
}

/// Whom a request was about is recorded beside who asked, for an owner to read:
/// whose message was taken down, whom a member put in a conversation, who was
/// taken out.
#[test]
fn whom_a_request_was_about_is_recorded() {
    let mut team = Team::founded("mina");
    team.without_hurry();
    for name in ["theo", "zoe"] {
        team.add(name, "organization.member");
    }
    team.channel("mina", "general", Visibility::Open);
    team.channel("mina", "plans", Visibility::Private);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("theo", &join), Ok(Reply::Done));
    assert!(team.post("theo", "general", "mine").is_ok());
    let take_down = take_down(&team.host, &conversation("general"), 1);
    assert_eq!(team.run("mina", &take_down), Ok(Reply::Done));
    let add = Command::AddMember {
        conversation: conversation("plans"),
        person: team.id("zoe"),
    };
    assert_eq!(team.run("mina", &add), Ok(Reply::Done));
    let held = Command::SetLimit {
        limit: LimitKind::new("member.writes").expect("a limit"),
        place: LimitPlace::Principal {
            id: team.id("theo"),
        },
        to: Some(Limit {
            max: 5,
            window_ms: Some(AUDIT_WINDOW_MS),
        }),
    };
    assert_eq!(team.run("mina", &held), Ok(Reply::Done));
    let theo_held = {
        let entries = team.host.audit();
        let set = entries
            .iter()
            .rev()
            .find(|entry| entry.record.action.as_str() == "organization.manage");
        set.expect("the limit is recorded").record.about.clone()
    };
    team.remove("mina", "theo");
    let about = |action: &str| {
        let entries = team.host.audit();
        let entry = entries
            .iter()
            .rev()
            .find(|entry| entry.record.action.as_str() == action);
        let entry = entry.unwrap_or_else(|| panic!("{action} is recorded"));
        (entry.form.clone(), entry.record.about.clone())
    };
    let theo = Some(team.id("theo"));
    let zoe = Some(team.id("zoe"));
    assert_eq!(
        about("message.moderate"),
        (FORM_ABOUT.to_string(), theo.clone())
    );
    assert_eq!(
        about("conversation.member.add"),
        (FORM_ABOUT.to_string(), zoe)
    );
    assert_eq!(
        about("member.revoke"),
        (FORM_ABOUT.to_string(), theo.clone())
    );
    assert_eq!(theo_held, theo);
    // Zoe was let in last: her entry names her. Whom an owner answered while
    // they waited is nobody to the other owners (D0 11), so it names nobody.
    assert_eq!(
        about("member.confirm"),
        (FORM_ABOUT.to_string(), Some(team.id("zoe")))
    );
    assert_eq!(about("member.answer"), (FORM.to_string(), None));
    // What is about nobody else stays in the first form.
    assert_eq!(about("conversation.join"), (FORM.to_string(), None));
    assert_eq!(verify(&team.host.audit(), None), Ok(()));
}

/// A join that failed is recorded with why, as asked by whoever held the
/// invite. One under an invite the host does not have writes nothing: who holds
/// no invite of the organization writes nothing to its audit (D0 5.2).
#[test]
fn a_join_that_failed_is_recorded_with_why() {
    let mut team = Team::founded("mina");
    let eve = team.invite("eve", "organization.member", &[]);
    let before = team.host.audit().len();
    let refused = team.send(&eve, &JoinerFrame::Unsupported);
    assert_eq!(refused, Err(Refusal::Unsupported));
    let entries = team.host.audit();
    let [failed] = &entries[before..] else {
        panic!("one entry: {:?}", &entries[before..]);
    };
    let record = &failed.record;
    let holder = PrincipalId::of_invite(&eve.invite);
    assert_eq!((&record.principal, &record.caller), (&holder, &holder));
    assert_eq!(record.action.as_str(), "organization.join");
    let denied = record.denied.as_ref().map(Denial::as_str);
    assert_eq!((denied, &record.about), (Some("unsupported"), &None));
    assert_eq!(verify(&entries, None), Ok(()));

    let nobody = support::member::Joining {
        invite: InviteId::new("inv-nobody").expect("an id"),
        ..eve
    };
    let audited = team.host.audit().len();
    assert!(team.send(&nobody, &JoinerFrame::Unsupported).is_err());
    assert_eq!(team.host.audit().len(), audited);
}

/// Seating an agent names it: the conversation is what it is recorded on.
#[test]
fn seating_an_agent_names_it() {
    let mut world = general();
    let scout = world.register("prn-theo", "scout", None);
    assert_eq!(world.seat("prn-theo", "general", &scout), Ok(Reply::Done));
    let entries = world.host.audit();
    let seated = entries
        .iter()
        .rev()
        .find(|entry| entry.record.action.as_str() == "agent.seat.add");
    let seated = seated.expect("the seat is recorded");
    assert_eq!(seated.record.about, Some(scout));
    assert_eq!(seated.form, FORM_ABOUT);
}
