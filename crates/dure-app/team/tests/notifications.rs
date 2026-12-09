//! Alerts: who a message alerts, what each person chose about that, how
//! many alerts one sender raises, and deciding each again when it is sent.

mod support;

use dure_team::admission::{CounterKey, Limit, LimitPlace, MEMBER_ALERTS, MEMBER_RELAY_ALERTS};
use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Answer, Change, Chosen, Command, HostFacts, Query, Refusal, Reply};
use dure_team::id::{
    DeviceId, KeystoreClass, PrincipalKind, RelationId, ResourceId, ResourceKind, RoleName,
};
use dure_team::memory::LinkRefusal;
use dure_team::notify::{
    Level, MAX_FOLLOWERS_ALERTED, MAX_FOLLOWERS_READ, MAX_MUTED, NotificationPref,
};
use dure_team::policy::{Condition, DenyReason, RelationRow, Subject};
use dure_team::principal::{DeviceFacts, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};
use support::world::{
    HARBOR, NOW, World, agent, caller, certify, conversation, device_of, member_row, org, principal,
};

const MINUTE: i64 = 60_000;

/// The alerts queued since `seen`, each in a line: who, where, why.
fn alerted(world: &World, seen: &mut usize) -> Vec<String> {
    let alerts = &world.host.alerts()[*seen..];
    *seen = world.host.alerts().len();
    alerts
        .iter()
        .map(|alert| {
            let why = format!("{:?}", alert.why).to_lowercase();
            format!(
                "{} {} {} {why}",
                alert.principal, alert.conversation, alert.seq
            )
        })
        .collect()
}

fn chose(level: Level) -> Option<NotificationPref> {
    Some(NotificationPref {
        level,
        muted_until_ms: None,
    })
}

fn notifications(id: Option<&str>, to: Option<NotificationPref>) -> Command {
    Command::SetNotifications {
        conversation: id.map(conversation),
        to,
    }
}

fn mute(person: &str, on: bool) -> Command {
    Command::MutePerson {
        person: principal(person),
        on,
    }
}

fn follow(id: &str, seq: u64, on: bool) -> Command {
    Command::FollowThread {
        conversation: conversation(id),
        seq,
        on,
    }
}

/// An open channel Mina made that Theo and Zoe joined (Vera reads it as a
/// viewer), and a private one of Mina's that Theo was added to.
fn general() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world.join("prn-zoe", "general");
    world
        .host
        .policy_facts()
        .add_row(member_row("r-theo-plans", "prn-theo", "plans"));
    world
}

#[test]
fn a_message_alerts_the_people_it_names_and_nobody_for_being_there() {
    let mut world = general();
    let mut seen = 0;
    let (theo, zoe, vera, mina) = (
        principal("prn-theo"),
        principal("prn-zoe"),
        principal("prn-vera"),
        principal("prn-mina"),
    );
    // Everyone is in the channel, and a message that names nobody alerts
    // nobody.
    world.post("prn-mina", "general", None, "good morning", &[]);
    assert!(alerted(&world, &mut seen).is_empty());

    world.post("prn-mina", "general", None, "Theo?", &[&theo]);
    assert_eq!(alerted(&world, &mut seen), ["prn-theo general 2 mention"]);
    // Named twice is alerted once, in the order people were named, and
    // nobody is alerted by their own message.
    world.post(
        "prn-mina",
        "general",
        None,
        "all of you",
        &[&zoe, &theo, &zoe, &mina, &vera],
    );
    assert_eq!(
        alerted(&world, &mut seen),
        [
            "prn-zoe general 3 mention",
            "prn-theo general 3 mention",
            "prn-vera general 3 mention",
        ]
    );
    // An alert is a time and a reference, and holds none of the text.
    let alert = world.host.alerts().last().expect("an alert");
    assert_eq!(alert.at_ms, NOW);
    let written = serde_json::to_string(world.host.alerts()).expect("encodes");
    assert!(!written.contains("all of you"), "{written}");

    // An agent is delivered to, not alerted, and neither is its owner.
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    world.post("prn-mina", "general", None, "bot?", &[&bot]);
    assert!(alerted(&world, &mut seen).is_empty());
    // What nobody else sees is not in the organization's log either.
    let logged = serde_json::to_string(world.host.log()).expect("encodes");
    assert!(!logged.contains("mention"), "{logged}");
}

#[test]
fn a_direct_message_alerts_its_other_side() {
    let mut world = general();
    let mut seen = 0;
    world
        .open_dm(
            "prn-mina",
            "dm-mina-theo",
            &principal("prn-theo"),
            "general",
        )
        .expect("opened");
    world.post("prn-mina", "dm-mina-theo", None, "a word?", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-theo dm-mina-theo 1 direct"]
    );
    world.post("prn-theo", "dm-mina-theo", None, "sure", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-mina dm-mina-theo 2 direct"]
    );
    // Named there, the stronger reason is the one kept.
    let named = principal("prn-theo");
    world.post("prn-mina", "dm-mina-theo", None, "Theo!", &[&named]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-theo dm-mina-theo 3 mention"]
    );
    // Whoever only wants to hear of being named is not alerted by the
    // rest of a direct conversation.
    world
        .run(
            "prn-theo",
            notifications(Some("dm-mina-theo"), chose(Level::Mentions)),
        )
        .expect("chosen");
    world.post("prn-mina", "dm-mina-theo", None, "still there?", &[]);
    assert!(alerted(&world, &mut seen).is_empty());
}

#[test]
fn a_reply_alerts_whoever_follows_its_thread() {
    let mut world = general();
    let mut seen = 0;
    let following = |world: &World, person: &str, root: u64| {
        let thread = Query::Thread {
            conversation: conversation("general"),
            root,
            range: Range::Latest,
            limit: 10,
        };
        match world.ask(person, thread) {
            Ok(Answer::Messages(page)) => page.following,
            other => panic!("the thread: {other:?}"),
        }
    };
    world.post("prn-mina", "general", None, "a plan", &[]);
    // Whoever started a thread follows it. Nobody else does yet.
    assert_eq!(following(&world, "prn-mina", 1), Some(true));
    assert_eq!(following(&world, "prn-theo", 1), Some(false));

    world.post("prn-theo", "general", Some(1), "looks good", &[]);
    assert_eq!(alerted(&world, &mut seen), ["prn-mina general 2 thread"]);
    // Whoever replied follows it from then on.
    assert_eq!(following(&world, "prn-theo", 1), Some(true));
    world.post("prn-zoe", "general", Some(1), "agreed", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-mina general 3 thread", "prn-theo general 3 thread"]
    );
    // A reply to a reply is in the same thread, and its author is not
    // alerted by it.
    world.post("prn-mina", "general", Some(3), "then we do it", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-theo general 4 thread", "prn-zoe general 4 thread"]
    );

    // Someone who only reads follows by saying so, through any message of
    // the thread. Saying it twice writes once.
    assert_eq!(
        world.run("prn-vera", follow("general", 3, true)),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    assert_eq!(
        world.run("prn-vera", follow("general", 1, true)),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);
    assert_eq!(following(&world, "prn-vera", 1), Some(true));
    // Whoever stops following is no longer alerted: a replier, and the
    // one who started it. Replying again does not undo what they said.
    world
        .run("prn-theo", follow("general", 1, false))
        .expect("stopped");
    world
        .run("prn-mina", follow("general", 2, false))
        .expect("stopped");
    assert_eq!(following(&world, "prn-mina", 1), Some(false));
    world.post("prn-theo", "general", Some(1), "one more thing", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-vera general 5 thread", "prn-zoe general 5 thread"]
    );
    assert_eq!(following(&world, "prn-theo", 1), Some(false));
    // And follows again by saying so.
    world
        .run("prn-mina", follow("general", 1, true))
        .expect("follows");
    world.post("prn-zoe", "general", Some(1), "noted", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        ["prn-mina general 6 thread", "prn-vera general 6 thread"]
    );
    // An agent that replies follows nothing: it is delivered to, not
    // alerted.
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    let reply = world.message("general", Some(1), "the bot agrees", &[]);
    world
        .as_agent("prn-theo", "bot", NOW, reply)
        .expect("posted");
    assert_eq!(world.host.follows(&bot, &conversation("general"), 1), None);
    // A conversation's own messages are no thread to follow.
    let timeline = Query::Timeline {
        conversation: conversation("general"),
        range: Range::Latest,
        limit: 10,
    };
    match world.ask("prn-mina", timeline) {
        Ok(Answer::Messages(page)) => assert_eq!(page.following, None),
        other => panic!("the timeline: {other:?}"),
    }
}

#[test]
fn a_reply_alerts_only_so_many_followers_and_reads_only_so_many_to_find_them() {
    let mut world = general();
    world.post("prn-mina", "general", None, "a popular plan", &[]);
    // One more person follows the thread than one reply reads: each a
    // member of Harbor, who reads the open channel.
    let organization = ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&org(HARBOR)),
    );
    let crowd = |nth: usize| principal(&format!("prn-crowd-{nth:03}"));
    let mut follows = Vec::new();
    for nth in 0..=MAX_FOLLOWERS_READ {
        let facts = PrincipalFacts {
            scope: Scope::Organization(org(HARBOR)),
            kind: PrincipalKind::new("person").expect("valid"),
            standing: Standing::Active,
            owner: None,
            expires_at_ms: None,
        };
        world
            .host
            .policy_facts()
            .add_principal(crowd(nth), facts)
            .add_row(RelationRow {
                id: RelationId::new(format!("r-crowd-{nth:03}")).expect("valid"),
                subject: Subject::Principal { id: crowd(nth) },
                role: RoleName::new("organization.member").expect("valid"),
                object: organization.clone(),
                condition: Condition::default(),
            });
        follows.push(Change::Follow {
            principal: crowd(nth),
            conversation: conversation("general"),
            root: 1,
            on: true,
        });
    }
    world.host.apply(follows);
    world.limit(
        "member.alerts",
        LimitPlace::Organization,
        Some(Limit {
            max: 1_000,
            window_ms: Some(MINUTE),
        }),
    );

    let mut seen = 0;
    let seq = world.post("prn-theo", "general", Some(1), "me too", &[]);
    let alerts = alerted(&world, &mut seen);
    // As many as one reply alerts: its starter, and the first of those
    // who follow it, in the order of their ids.
    assert_eq!(alerts.len(), MAX_FOLLOWERS_ALERTED);
    assert_eq!(alerts[0], format!("prn-mina general {seq} thread"));
    assert_eq!(alerts[1], format!("prn-crowd-000 general {seq} thread"));
    let last = format!(
        "prn-crowd-{:03} general {seq} thread",
        MAX_FOLLOWERS_ALERTED - 2
    );
    assert_eq!(alerts.last(), Some(&last));

    // Followers who are not alerted do not use up the places of those who
    // are. All but the last that one reply reads choose to hear nothing:
    // the last of them is alerted, though two hundred come before it.
    let chooses = |nth: usize, to: Option<NotificationPref>| Change::SetNotifications {
        principal: crowd(nth),
        conversation: None,
        to,
    };
    let silent = (0..MAX_FOLLOWERS_READ - 1)
        .map(|nth| chooses(nth, chose(Level::None)))
        .collect();
    world.host.apply(silent);
    let seq = world.post("prn-theo", "general", Some(1), "and again", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        [
            format!("prn-mina general {seq} thread"),
            format!(
                "prn-crowd-{:03} general {seq} thread",
                MAX_FOLLOWERS_READ - 1
            ),
        ]
    );
    // How many are read to find them is bounded all the same. With that
    // one silent too, the one after it is not reached.
    world
        .host
        .apply(vec![chooses(MAX_FOLLOWERS_READ - 1, chose(Level::None))]);
    let seq = world.post("prn-theo", "general", Some(1), "once more", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-mina general {seq} thread")]
    );
}

#[test]
fn saying_no_to_a_thread_holds_though_it_was_said_before_following() {
    let mut world = general();
    let mut seen = 0;
    let following = |world: &World, person: &str, root: u64| {
        world
            .host
            .follows(&principal(person), &conversation("general"), root)
    };
    world.post("prn-mina", "general", None, "a plan", &[]);
    // Zoe has not replied, and says she does not want the thread.
    world
        .run("prn-zoe", follow("general", 1, false))
        .expect("said");
    assert_eq!(following(&world, "prn-zoe", 1), Some(false));
    // Saying it again writes nothing.
    let written = world.host.written();
    world
        .run("prn-zoe", follow("general", 1, false))
        .expect("said");
    assert_eq!(world.host.written(), written);
    // Replying later does not make her a follower.
    world.post("prn-zoe", "general", Some(1), "one remark", &[]);
    assert_eq!(following(&world, "prn-zoe", 1), Some(false));
    alerted(&world, &mut seen);
    let seq = world.post("prn-theo", "general", Some(1), "and another", &[]);
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-mina general {seq} thread")]
    );
    // Whoever started the thread follows it without a row, and saying so
    // writes none.
    let written = world.host.written();
    world
        .run("prn-mina", follow("general", 1, true))
        .expect("said");
    assert_eq!(world.host.written(), written);
    assert_eq!(following(&world, "prn-mina", 1), None);
}

#[test]
fn someone_whose_place_holds_only_on_their_devices_is_reached_all_the_same() {
    let mut world = general();
    let mut seen = 0;
    let zoe = principal("prn-zoe");
    // Zoe is in the private channel on her laptop only.
    let laptop = DeviceId::new("mdev-zoe-1").expect("valid");
    let device = |standing| DeviceFacts {
        principal: principal("prn-zoe"),
        standing,
        expires_at_ms: None,
        keystore: KeystoreClass::new("os_bound").expect("valid"),
    };
    let bound = RelationRow {
        condition: Condition {
            devices: Some(vec![laptop.clone()]),
            ..Condition::default()
        },
        ..member_row("r-zoe-plans", "prn-zoe", "plans")
    };
    certify(&mut world.host, "prn-zoe", &laptop, KeystoreClass::OS_BOUND);
    world.host.policy_facts().add_row(bound);
    // Who a message may name, and whom it alerts, is asked about a person
    // as they are, on whichever device of theirs: no request of hers is
    // being answered. She is named there, alerted, and the alert is sent.
    let seq = world.post("prn-mina", "plans", None, "Zoe?", &[&zoe]);
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-zoe plans {seq} mention")]
    );
    // It goes to the device her place holds on and to no other: the
    // message is not hers to read on her phone. Mina's, in the same
    // channel as herself, goes to any device of hers.
    let phone = DeviceId::new("mdev-zoe-2").expect("valid");
    world
        .host
        .policy_facts()
        .add_device(phone, device(Standing::Active));
    let from_laptop = dure_team::host::Caller {
        device: Some(laptop.clone()),
        ..caller("prn-zoe")
    };
    let answer = world.message("plans", None, "Mina?", &[&principal("prn-mina")]);
    world
        .run_as(&from_laptop, answer)
        .expect("she writes there from her laptop");
    alerted(&world, &mut seen);
    let policy = dure_team::policy::Policy::v1();
    let goes_to: Vec<(String, Option<Vec<DeviceId>>)> = world
        .host
        .notices(&policy, NOW)
        .into_iter()
        .map(|notice| (notice.alert.principal.to_string(), notice.devices))
        .collect();
    assert_eq!(
        goes_to,
        [
            ("prn-zoe".to_string(), Some(vec![laptop.clone()])),
            ("prn-mina".to_string(), None),
        ]
    );
    // And a direct conversation is opened with her through that channel.
    assert!(
        world
            .open_dm("prn-mina", "dm-mina-zoe", &zoe, "plans")
            .is_ok()
    );

    // It is the evaluator that says so, each time. Once that device is
    // revoked she has no place there, and is not named there.
    world
        .host
        .policy_facts()
        .add_device(laptop, device(Standing::Removed));
    let again = world.message("plans", None, "Zoe??", &[&zoe]);
    assert_eq!(world.run("prn-mina", again), Err(Refusal::MentionOutside));
}

/// Zoe, in the private channel on her ninth device only.
fn on_her_laptop(world: &mut World, others: usize, standing: Standing, until: Option<i64>) {
    let device = |standing, expires_at_ms| DeviceFacts {
        principal: principal("prn-zoe"),
        standing,
        expires_at_ms,
        keystore: KeystoreClass::new("os_bound").expect("valid"),
    };
    let laptop = DeviceId::new("mdev-zoe-9").expect("valid");
    let facts = world.host.policy_facts();
    // The first is the one she has in any organization made here.
    let first = std::iter::once(device_of("prn-zoe"));
    let more = (1..others).map(|nth| DeviceId::new(format!("mdev-zoe-{nth}")).expect("valid"));
    for id in first.chain(more) {
        facts.add_device(id, device(standing, until));
    }
    certify(&mut world.host, "prn-zoe", &laptop, KeystoreClass::OS_BOUND);
    world.host.policy_facts().add_row(RelationRow {
        condition: Condition {
            devices: Some(vec![laptop]),
            ..Condition::default()
        },
        ..member_row("r-zoe-plans", "prn-zoe", "plans")
    });
}

/// Someone is asked about on only so many devices. One that was revoked, or
/// whose key ran out, takes no place of the one they are on.
#[test]
fn a_device_that_is_not_in_use_takes_no_place_of_one_that_is() {
    let zoe = principal("prn-zoe");
    for (what, others, standing, until, reached) in [
        ("revoked", 8, Standing::Removed, None, true),
        ("run out", 8, Standing::Active, Some(NOW), true),
        // As many as are asked about, and one more.
        ("in use", 7, Standing::Active, Some(NOW + 1), true),
        ("in use", 8, Standing::Active, None, false),
    ] {
        let mut world = general();
        on_her_laptop(&mut world, others, standing, until);
        let lead = world.register("prn-mina", "lead", None);
        world.seat("prn-mina", "plans", &lead).expect("seated");
        let names_her = world.message("plans", None, "Zoe?", &[&zoe]);
        let named = world.run("prn-mina", names_her);
        assert_eq!(named.is_ok(), reached, "{others} {what}");
        let policy = dure_team::policy::Policy::v1();
        let sent = world.host.notices(&policy, NOW).len();
        assert_eq!(sent, usize::from(reached), "{others} {what}");
        // And what she wrote from there still goes out.
        let from_laptop = dure_team::host::Caller {
            device: Some(DeviceId::new("mdev-zoe-9").expect("valid")),
            ..caller("prn-zoe")
        };
        let asks = world.message("plans", None, "lead?", &[&lead]);
        world
            .run_as(&from_laptop, asks)
            .expect("she writes there from her laptop");
        let delivered = world.link("prn-mina").deliver(NOW).len();
        assert_eq!(delivered, usize::from(reached), "{others} {what}");
    }
}

/// The page of a thread says what its reader said of the thread, whichever
/// of its messages they ask with. To an agent it says nothing: an agent
/// follows none.
#[test]
fn a_page_of_a_thread_says_whether_its_reader_follows_it() {
    let mut world = general();
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    let starts = world.message("general", None, "the bot starts", &[]);
    world
        .as_agent("prn-theo", "bot", NOW, starts)
        .expect("posted");
    let thread = |root| Query::Thread {
        conversation: conversation("general"),
        root,
        range: Range::Latest,
        limit: 5,
    };
    let asked = world
        .link("prn-theo")
        .ask_as_agent(&agent("bot"), &thread(1), NOW);
    let Ok(Answer::Messages(page)) = asked else {
        panic!("a page: {asked:?}");
    };
    assert_eq!(page.following, None);

    world
        .run("prn-zoe", follow("general", 1, false))
        .expect("said");
    let reply = world.post("prn-zoe", "general", Some(1), "a reply", &[]);
    for (person, follows) in [("prn-zoe", false), ("prn-mina", false)] {
        for root in [1, reply] {
            let Ok(Answer::Messages(page)) = world.ask(person, thread(root)) else {
                panic!("a page");
            };
            assert_eq!(page.following, Some(follows), "{person} {root}");
        }
    }
    world
        .run("prn-mina", follow("general", reply, true))
        .expect("said");
    for root in [1, reply] {
        let Ok(Answer::Messages(page)) = world.ask("prn-mina", thread(root)) else {
            panic!("a page");
        };
        assert_eq!(page.following, Some(true), "{root}");
    }
}

/// Whoever they muted meanwhile is heard of no more, also through an agent
/// that worked for them.
#[test]
fn an_alert_that_waits_is_not_sent_once_whoever_asked_for_it_is_muted() {
    let mut world = general();
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    world.post("prn-mina", "general", None, "bot, ask Theo", &[&bot]);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    let asks = world.message("general", None, "Mina asks", &[&principal("prn-theo")]);
    world
        .as_agent("prn-theo", "bot", NOW, asks)
        .expect("posted");
    let policy = dure_team::policy::Policy::v1();
    assert_eq!(world.host.notices(&policy, NOW).len(), 1);
    world
        .run("prn-theo", mute("prn-mina", true))
        .expect("muted");
    assert!(world.host.notices(&policy, NOW).is_empty());
}

#[test]
fn a_thread_is_followed_only_by_who_reads_it_and_alerts_only_them() {
    let mut world = general();
    let mut seen = 0;
    world.post("prn-mina", "plans", None, "a private plan", &[]);
    // Zoe is not in the private channel: she follows nothing there, and
    // learns nothing of which messages exist.
    for seq in [1, 9] {
        assert_eq!(
            world.run("prn-zoe", follow("plans", seq, true)),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    }
    assert_eq!(
        world.run("prn-theo", follow("plans", 9, true)),
        Err(Refusal::UnknownMessage)
    );
    assert_eq!(
        world.run("prn-theo", follow("nowhere", 1, true)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );

    world.post("prn-theo", "plans", Some(1), "count me in", &[]);
    assert_eq!(alerted(&world, &mut seen), ["prn-mina plans 2 thread"]);
    world.post("prn-mina", "plans", Some(1), "good", &[]);
    assert_eq!(alerted(&world, &mut seen), ["prn-theo plans 3 thread"]);
    // Theo loses his place there. He still follows the thread on record,
    // and is alerted by nothing more of it.
    let row = RelationId::new("r-theo-plans").expect("valid");
    world.host.policy_facts().remove_row(&row);
    world.post("prn-mina", "plans", Some(1), "without Theo", &[]);
    assert!(alerted(&world, &mut seen).is_empty());
}

#[test]
fn each_person_chooses_how_much_of_a_conversation_alerts_them() {
    let mut world = general();
    let mut seen = 0;
    let named = principal("prn-theo");
    world.post("prn-theo", "general", None, "Theo's thread", &[]);
    // One reply in Theo's thread, and one message that names him.
    let mut both = |world: &mut World, now_ms: i64| {
        let reply = world.message("general", Some(1), "a reply", &[]);
        world.run_at("prn-mina", now_ms, reply).expect("posted");
        let mention = world.message("general", None, "Theo?", &[&named]);
        world.run_at("prn-mina", now_ms, mention).expect("posted");
        let reasons: Vec<String> = alerted(world, &mut seen)
            .iter()
            .map(|line| line.rsplit(' ').next().expect("a reason").to_string())
            .collect();
        reasons.join(" ")
    };
    assert_eq!(both(&mut world, NOW), "thread mention");

    let choose = |world: &mut World, id: Option<&str>, to: Option<NotificationPref>| {
        world.run("prn-theo", notifications(id, to))
    };
    choose(&mut world, Some("general"), chose(Level::Mentions)).expect("chosen");
    assert_eq!(both(&mut world, NOW), "mention");
    choose(&mut world, Some("general"), chose(Level::None)).expect("chosen");
    assert_eq!(both(&mut world, NOW), "");

    // What he chose for the conversation holds over what he chose for
    // everything, and without it that holds.
    choose(&mut world, Some("general"), chose(Level::All)).expect("chosen");
    choose(&mut world, None, chose(Level::None)).expect("chosen");
    assert_eq!(both(&mut world, NOW), "thread mention");
    choose(&mut world, Some("general"), None).expect("forgotten");
    assert_eq!(both(&mut world, NOW), "");
    choose(&mut world, None, None).expect("forgotten");
    assert_eq!(both(&mut world, NOW), "thread mention");

    // A muted conversation alerts him of nothing until its time is up.
    let muted = Some(NotificationPref {
        level: Level::All,
        muted_until_ms: Some(5 * MINUTE),
    });
    choose(&mut world, Some("general"), muted).expect("muted");
    assert_eq!(both(&mut world, 5 * MINUTE - 1), "");
    assert_eq!(both(&mut world, 5 * MINUTE), "thread mention");

    // Choosing what is already chosen writes nothing. What he chose shows
    // where he lists the conversation, and only there.
    let written = world.host.written();
    choose(&mut world, Some("general"), muted).expect("the same");
    choose(&mut world, None, None).expect("still nothing");
    assert_eq!(world.host.written(), written);
    for (person, chosen) in [("prn-theo", muted), ("prn-mina", None)] {
        let listed = world.listed(person);
        let general = listed
            .iter()
            .find(|listed| listed.conversation.id == conversation("general"))
            .expect("listed");
        assert_eq!(general.notifications, chosen, "{person}");
    }
    let plans = world.listed("prn-theo");
    let plans = plans
        .iter()
        .find(|listed| listed.conversation.id == conversation("plans"))
        .expect("listed");
    assert_eq!(plans.notifications, None);
}

#[test]
fn a_choice_is_made_only_where_its_person_reads() {
    let mut world = general();
    // Zoe is not in the private channel. It and a conversation that does
    // not exist are refused her alike, and so is a thread in either.
    world.post("prn-mina", "plans", None, "the plan", &[]);
    let written = world.host.written();
    for id in ["plans", "nowhere"] {
        for command in [
            notifications(Some(id), chose(Level::None)),
            follow(id, 1, true),
            follow(id, 99, true),
        ] {
            assert_eq!(
                world.run("prn-zoe", command.clone()),
                Err(Refusal::Denied(DenyReason::NoGrant)),
                "{command:?}"
            );
        }
    }
    // A level a newer client names is not stored as something else.
    for id in [None, Some("general")] {
        assert_eq!(
            world.run("prn-zoe", notifications(id, chose(Level::Unknown))),
            Err(Refusal::Unsupported)
        );
    }
    // Someone who is nobody in Harbor chooses nothing there, mutes nobody
    // and is told nothing.
    let stranger = caller("prn-ines");
    let unknown = Err(Refusal::Denied(DenyReason::UnknownPrincipal));
    for command in [
        notifications(None, chose(Level::None)),
        notifications(Some("general"), chose(Level::None)),
        mute("prn-mina", true),
        follow("general", 1, true),
    ] {
        assert_eq!(
            world.host.run(&world.policy, &stranger, &command),
            unknown,
            "{command:?}"
        );
    }
    assert_eq!(
        world
            .host
            .ask(&world.policy, &stranger, &Query::Notifications)
            .map(|_| ()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    assert_eq!(world.host.written(), written);
}

#[test]
fn muting_a_person_silences_them_their_agents_and_whoever_works_for_them() {
    let mut world = general();
    let mut seen = 0;
    let theo = principal("prn-theo");
    let lead = world.register("prn-mina", "lead", None);
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.seat("prn-theo", "general", &bot).expect("seated");

    assert_eq!(
        world.run("prn-theo", mute("prn-mina", true)),
        Ok(Reply::Done)
    );
    // Muting her again writes nothing.
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", mute("prn-mina", true)),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);
    assert_eq!(
        world.ask("prn-theo", Query::Notifications),
        Ok(Answer::Notifications(Chosen {
            default: None,
            muted: vec![principal("prn-mina")],
        }))
    );

    // Her own message, her agent's, and what Theo's own bot writes while
    // it works on her request: none alerts him.
    world.post("prn-mina", "general", None, "Theo?", &[&theo]);
    let from_lead = world.message("general", None, "Theo, from the lead", &[&theo]);
    world
        .as_agent("prn-mina", "lead", NOW, from_lead)
        .expect("posted");
    world.post("prn-mina", "general", None, "bot, ask Theo", &[&bot]);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    let relayed = world.message("general", None, "Theo, Mina asks", &[&theo]);
    world
        .as_agent("prn-theo", "bot", NOW, relayed)
        .expect("posted");
    assert!(alerted(&world, &mut seen).is_empty());
    // Zoe is not muted, and neither is anyone for Zoe.
    world.post("prn-zoe", "general", None, "Theo?", &[&theo]);
    assert_eq!(alerted(&world, &mut seen), ["prn-theo general 5 mention"]);
    let zoe = principal("prn-zoe");
    world.post("prn-mina", "general", None, "Zoe?", &[&zoe]);
    assert_eq!(alerted(&world, &mut seen), ["prn-zoe general 6 mention"]);

    // No longer muted, she alerts him again.
    assert_eq!(
        world.run("prn-theo", mute("prn-mina", false)),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", mute("prn-mina", false)),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);
    world.post("prn-mina", "general", None, "Theo!", &[&theo]);
    assert_eq!(alerted(&world, &mut seen), ["prn-theo general 7 mention"]);
}

#[test]
fn only_a_person_of_the_organization_is_muted_and_only_so_many() {
    let mut world = general();
    let bot = world.register("prn-theo", "bot", None);
    // Nobody at all is refused as an agent is: which ids there are is not
    // told to whoever tries to mute them.
    assert_eq!(
        world.run("prn-mina", mute("prn-nobody", true)),
        Err(Refusal::NotAPerson)
    );
    let agent = Command::MutePerson {
        person: bot,
        on: true,
    };
    assert_eq!(world.run("prn-mina", agent), Err(Refusal::NotAPerson));

    // As many as one person mutes, written straight into the store, but
    // for one.
    let crowd = (0..MAX_MUTED - 1)
        .map(|nth| Change::Mute {
            principal: principal("prn-mina"),
            person: principal(&format!("prn-crowd-{nth}")),
            on: true,
        })
        .collect();
    world.host.apply(crowd);
    assert_eq!(
        world.run("prn-mina", mute("prn-theo", true)),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    assert_eq!(
        world.run("prn-mina", mute("prn-zoe", true)),
        Err(Refusal::TooManyMuted)
    );
    assert_eq!(world.host.written(), written);
    // Someone already muted is still muted, and taking one out makes room.
    assert_eq!(
        world.run("prn-mina", mute("prn-theo", true)),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.run("prn-mina", mute("prn-theo", false)),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.run("prn-mina", mute("prn-zoe", true)),
        Ok(Reply::Done)
    );
    let Ok(Answer::Notifications(chosen)) = world.ask("prn-mina", Query::Notifications) else {
        panic!("what Mina chose");
    };
    assert_eq!(chosen.muted.len(), MAX_MUTED);
    assert_eq!(chosen.muted.last(), Some(&principal("prn-zoe")));
}

#[test]
fn only_a_person_says_what_alerts_them() {
    let mut world = general();
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.post("prn-mina", "general", None, "a thread", &[]);
    let written = world.host.written();
    // Her agent neither chooses for itself nor for her.
    for command in [
        notifications(None, chose(Level::None)),
        notifications(Some("general"), chose(Level::None)),
        mute("prn-theo", true),
        follow("general", 1, false),
    ] {
        assert_eq!(
            world.as_agent("prn-mina", "lead", NOW, command.clone()),
            Err(LinkRefusal::Host(Refusal::PersonOnly)),
            "{command:?}"
        );
    }
    assert_eq!(world.host.written(), written);
    // And is not told what she chose.
    assert_eq!(
        world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &Query::Notifications, NOW),
        Err(LinkRefusal::Host(Refusal::PersonOnly))
    );
}

#[test]
fn one_person_s_requests_raise_only_so_many_alerts() {
    let mut world = general();
    let mut seen = 0;
    let (mina, theo, zoe, vera) = (
        principal("prn-mina"),
        principal("prn-theo"),
        principal("prn-zoe"),
        principal("prn-vera"),
    );
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    let three_a_minute = Some(Limit {
        max: 3,
        window_ms: Some(MINUTE),
    });
    world.limit(
        "member.alerts",
        LimitPlace::Principal { id: mina.clone() },
        three_a_minute,
    );
    let used = |world: &World| {
        let key = CounterKey::of(&MEMBER_ALERTS, Some(&principal("prn-mina")), None);
        world.host.counter(&key).map_or(0, |counter| counter.count)
    };

    world.post("prn-mina", "general", None, "Theo?", &[&theo]);
    // What her agent writes for her is hers too.
    let from_lead = world.message("general", None, "Zoe, from the lead", &[&zoe]);
    world
        .as_agent("prn-mina", "lead", NOW, from_lead)
        .expect("posted");
    assert_eq!(alerted(&world, &mut seen).len(), 2);
    assert_eq!(used(&world), 2);
    // One message that names three has room for one. It is posted all the
    // same, and the rest are simply not alerted.
    let seq = world.post(
        "prn-mina",
        "general",
        None,
        "all of you",
        &[&vera, &theo, &zoe],
    );
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-vera general {seq} mention")]
    );
    assert_eq!(used(&world), 3);
    world.post("prn-mina", "general", None, "Theo??", &[&theo]);
    let again = world.message("general", None, "Zoe, again", &[&zoe]);
    world
        .as_agent("prn-mina", "lead", NOW, again)
        .expect("posted");
    assert!(alerted(&world, &mut seen).is_empty());

    // Her agent alerting her is wholly her own request: it costs nobody
    // else, is not counted, and is not stopped.
    let to_owner = world.message("general", None, "Mina, done", &[&mina]);
    let seq = match world.as_agent("prn-mina", "lead", NOW, to_owner) {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    };
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-mina general {seq} mention")]
    );
    assert_eq!(used(&world), 3);
    // What Theo's bot writes on her request is paid for by Theo, whose
    // backend sends it: her alerts are used up, and it alerts all the
    // same. Which request a message is for is the sending backend's own
    // word, so naming hers moves no cost onto her.
    // From a budget of his own for that, so that what a teammate asks of
    // his bot uses up none of the alerts his own messages raise.
    let theirs = |world: &World| {
        let count = |spec| {
            let key = CounterKey::of(spec, Some(&principal("prn-theo")), None);
            world.host.counter(&key).map_or(0, |counter| counter.count)
        };
        (count(&MEMBER_ALERTS), count(&MEMBER_RELAY_ALERTS))
    };
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    world.post("prn-mina", "general", None, "bot, a word", &[&bot]);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    let answer = world.message("general", None, "Mina, here it is", &[&mina]);
    let seq = match world.as_agent("prn-theo", "bot", NOW, answer) {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    };
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-mina general {seq} mention")]
    );
    let onward = world.message("general", None, "Zoe, Mina asks", &[&zoe]);
    let seq = match world.as_agent("prn-theo", "bot", NOW, onward) {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    };
    assert_eq!(
        alerted(&world, &mut seen),
        [format!("prn-zoe general {seq} mention")]
    );
    assert_eq!((used(&world), theirs(&world)), (3, (0, 2)));
    // The bot naming Theo himself on her request is no request of his
    // own: he pays for that one too.
    let to_theo = world.message("general", None, "Theo, Mina asks", &[&theo]);
    world
        .as_agent("prn-theo", "bot", NOW, to_theo)
        .expect("posted");
    assert_eq!(alerted(&world, &mut seen).len(), 1);
    assert_eq!((used(&world), theirs(&world)), (3, (0, 3)));
    // What Mina asks of his bot can use those up. His own still alert.
    world.limit(
        "member.relay_alerts",
        LimitPlace::Principal { id: theo.clone() },
        three_a_minute,
    );
    let more = world.message("general", None, "Zoe, once more", &[&zoe]);
    world
        .as_agent("prn-theo", "bot", NOW, more)
        .expect("posted");
    assert!(alerted(&world, &mut seen).is_empty());
    world.post("prn-theo", "general", None, "Zoe, from me", &[&zoe]);
    assert_eq!(alerted(&world, &mut seen).len(), 1);
    assert_eq!((used(&world), theirs(&world)), (3, (1, 3)));
    // Theo has his own count, and the next minute is a new one for her.
    world.post("prn-theo", "general", None, "Zoe?", &[&zoe]);
    assert_eq!(alerted(&world, &mut seen).len(), 1);
    let later = world.message("general", None, "a minute later", &[&theo]);
    world.run_at("prn-mina", MINUTE, later).expect("posted");
    assert_eq!(alerted(&world, &mut seen).len(), 1);
    // With no limit set, the built-in one holds.
    assert_eq!(
        (MEMBER_ALERTS.default.max, MEMBER_ALERTS.default.window_ms),
        (60, Some(10 * MINUTE))
    );
}

#[test]
fn an_alert_is_decided_again_when_it_is_sent() {
    let mut world = general();
    let (theo, zoe) = (principal("prn-theo"), principal("prn-zoe"));
    let send = |world: &mut World, now_ms: i64| {
        let policy = dure_team::policy::Policy::v1();
        let sent: Vec<String> = world
            .host
            .notices(&policy, now_ms)
            .iter()
            .map(|notice| format!("{} {:?}", notice.alert.principal, notice.message.body))
            .collect();
        // What was handed over, sent or not, does not wait any more.
        assert!(world.host.alerts().is_empty());
        sent
    };

    // Sent as it is when it is sent: an edit since is what goes out.
    let seq = world.post(
        "prn-mina",
        "general",
        None,
        "the code is 1234",
        &[&theo, &zoe],
    );
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq,
        body: "the code is 5678".to_string(),
        signed: None,
    };
    world.run("prn-mina", edit).expect("edited");
    assert_eq!(
        send(&mut world, NOW),
        [
            "prn-theo \"the code is 5678\"",
            "prn-zoe \"the code is 5678\""
        ]
    );

    // A message deleted since alerts nobody.
    let seq = world.post("prn-mina", "general", None, "never mind", &[&theo]);
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq,
        signed: None,
    };
    world.run("prn-mina", delete).expect("deleted");
    assert!(send(&mut world, NOW).is_empty());

    // Nor a reply in a thread its follower has since stopped following.
    let root = world.post("prn-mina", "general", None, "a thread", &[]);
    world
        .run("prn-zoe", follow("general", root, true))
        .expect("followed");
    world.post("prn-theo", "general", Some(root), "a reply", &[]);
    world
        .run("prn-zoe", follow("general", root, false))
        .expect("stopped");
    assert_eq!(send(&mut world, NOW), ["prn-mina \"a reply\""]);

    // Neither does one whose reader lost their place since.
    world.post("prn-mina", "plans", None, "for the two of us", &[&theo]);
    let row = RelationId::new("r-theo-plans").expect("valid");
    world.host.policy_facts().remove_row(&row);
    assert!(send(&mut world, NOW).is_empty());

    // Nor one whose reader has since muted its sender, chosen not to be
    // alerted there, or muted the conversation for now.
    world.post("prn-mina", "general", None, "Theo and Zoe?", &[&theo, &zoe]);
    world
        .run("prn-theo", mute("prn-mina", true))
        .expect("muted");
    assert_eq!(send(&mut world, NOW), ["prn-zoe \"Theo and Zoe?\""]);
    world
        .run("prn-theo", mute("prn-mina", false))
        .expect("unmuted");

    world.post("prn-mina", "general", None, "again?", &[&theo, &zoe]);
    world
        .run(
            "prn-zoe",
            notifications(Some("general"), chose(Level::None)),
        )
        .expect("chosen");
    let for_now = Some(NotificationPref {
        level: Level::All,
        muted_until_ms: Some(5 * MINUTE),
    });
    world
        .run("prn-theo", notifications(None, for_now))
        .expect("muted for now");
    assert!(send(&mut world, 5 * MINUTE - 1).is_empty());
    // The time it is sent at is the one that counts: queued before he
    // muted everything for now, and sent once that time is up, it goes
    // out.
    world
        .run("prn-theo", notifications(None, None))
        .expect("forgotten");
    world.post("prn-mina", "general", None, "and now?", &[&theo]);
    world
        .run("prn-theo", notifications(None, for_now))
        .expect("muted for now");
    assert_eq!(send(&mut world, 5 * MINUTE), ["prn-theo \"and now?\""]);
}
