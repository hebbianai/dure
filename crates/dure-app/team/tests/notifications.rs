//! Alerts: who a message alerts, what each person chose about that, how
//! many alerts one sender raises, and deciding each again when it is sent.

mod support;

use dure_team::admission::{CounterKey, Limit, LimitPlace, MEMBER_ALERTS};
use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Answer, Change, Chosen, Command, HostFacts, Query, Refusal, Reply};
use dure_team::id::{PrincipalKind, RelationId, ResourceId, ResourceKind, RoleName};
use dure_team::memory::LinkRefusal;
use dure_team::notify::{Level, MAX_FOLLOWERS_ALERTED, MAX_MUTED, NotificationPref};
use dure_team::policy::{Condition, DenyReason, RelationRow, Subject};
use dure_team::principal::{PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};
use support::world::{HARBOR, NOW, World, agent, caller, conversation, member_row, org, principal};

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
    let open = Command::OpenDm {
        id: conversation("dm-mina-theo"),
        with: principal("prn-theo"),
        via: conversation("general"),
    };
    world.run("prn-mina", open).expect("opened");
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
        ["prn-zoe general 5 thread", "prn-vera general 5 thread"]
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
fn a_reply_alerts_only_so_many_followers() {
    let mut world = general();
    world.post("prn-mina", "general", None, "a popular plan", &[]);
    // One more person than one reply alerts follows the thread: each a
    // member of Harbor, who reads the open channel.
    let organization = ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&org(HARBOR)),
    );
    let mut follows = Vec::new();
    for nth in 0..=MAX_FOLLOWERS_ALERTED {
        let person = principal(&format!("prn-crowd-{nth:02}"));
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
            .add_principal(person.clone(), facts)
            .add_row(RelationRow {
                id: RelationId::new(format!("r-crowd-{nth:02}")).expect("valid"),
                subject: Subject::Principal { id: person.clone() },
                role: RoleName::new("organization.member").expect("valid"),
                object: organization.clone(),
                condition: Condition::default(),
            });
        follows.push(Change::Follow {
            principal: person,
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
    world.post("prn-theo", "general", Some(1), "me too", &[]);
    let alerts = alerted(&world, &mut seen);
    // Its starter, and the first so many of those who follow it.
    assert_eq!(alerts.len(), 1 + MAX_FOLLOWERS_ALERTED);
    assert_eq!(alerts[0], "prn-mina general 2 thread");
    assert_eq!(alerts[1], "prn-crowd-00 general 2 thread");
    let last = format!(
        "prn-crowd-{:02} general 2 thread",
        MAX_FOLLOWERS_ALERTED - 1
    );
    assert_eq!(alerts.last(), Some(&last));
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
    assert_eq!(
        world.run("prn-mina", mute("prn-nobody", true)),
        Err(Refusal::UnknownPrincipal)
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
    };
    world.run("prn-mina", delete).expect("deleted");
    assert!(send(&mut world, NOW).is_empty());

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
