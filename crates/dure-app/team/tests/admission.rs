//! Admission: how much may happen, decided after the rules allowed it.
//!
//! `testdata/admission-v1.json` is the contract of the pure step. The rest
//! runs the host: which limit holds, what is counted against it, and what
//! becomes of a message that goes above one.

mod support;

use dure_team::admission::{
    AGENT_POSTS, AGENT_QUEUED, Admission, Counter, CounterKey, Limit, LimitPlace, MEMBER_MENTIONS,
    MEMBER_RELAYS, Over, Paid, admit, count_after, reach_used,
};
use dure_team::conversation::{NotDelivered, Sender, Visibility};
use dure_team::host::{Command, HostFacts, Refusal, Reply};
use dure_team::id::{LimitKind, PrincipalId};
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason};
use serde::Deserialize;
use support::world::{NOW, World, conversation, principal};

const MINUTE: i64 = 60_000;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
    reach: Vec<Reach>,
}

/// Who pays, and from which budget: `mentions` or `relays`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pays {
    who: PrincipalId,
    from: String,
}

/// Who pays for one delivery to an agent.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reach {
    name: String,
    sender: Sender,
    sending: PrincipalId,
    agent_owner: Option<PrincipalId>,
    pays: Option<Pays>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Case {
    name: String,
    limit: Limit,
    over: String,
    counter: Option<Counter>,
    adding: u32,
    now_ms: i64,
    admission: Expected,
    after: Option<Counter>,
}

#[derive(Deserialize)]
#[serde(
    tag = "is",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Expected {
    Accept,
    Digest { until_ms: i64 },
    Refuse { until_ms: Option<i64> },
}

#[test]
fn the_pure_step_answers_as_the_vectors_say() {
    let vectors: Vectors = serde_json::from_str(include_str!("../testdata/admission-v1.json"))
        .expect("the vectors parse");
    assert!(vectors.cases.len() >= 14);
    for case in vectors.cases {
        let over = match case.over.as_str() {
            "digest" => Over::Digest,
            "refuse" => Over::Refuse,
            other => panic!("{}: unknown over {other}", case.name),
        };
        let expected = match case.admission {
            Expected::Accept => Admission::Accept,
            Expected::Digest { until_ms } => Admission::Digest { until_ms },
            Expected::Refuse { until_ms } => Admission::Refuse { until_ms },
        };
        let admitted = admit(&case.limit, over, case.counter, case.adding, case.now_ms);
        assert_eq!(admitted, expected, "{}", case.name);
        // What is accepted is counted, and the vector says as what. What is
        // not accepted names no count: nothing is stored for it.
        assert_eq!(
            admitted.is_accepted(),
            case.after.is_some(),
            "{}",
            case.name
        );
        if let Some(after) = case.after {
            let counted = count_after(&case.limit, case.counter, case.adding, case.now_ms);
            assert_eq!(counted, after, "{}", case.name);
        }
    }
    assert!(vectors.reach.len() >= 9);
    for case in vectors.reach {
        let expected = match &case.pays {
            None => Paid::Nobody,
            Some(pays) => match pays.from.as_str() {
                "mentions" => Paid::Own(&pays.who),
                "relays" => Paid::Relayed(&pays.who),
                other => panic!("{}: unknown budget {other}", case.name),
            },
        };
        assert_eq!(
            reach_used(&case.sender, &case.sending, case.agent_owner.as_ref()),
            expected,
            "{}",
            case.name
        );
        // Whoever pays is the person whose backend sent it, and nobody
        // else: not the person whose request it says it is.
        if let Some(pays) = &case.pays {
            assert_eq!(pays.who, case.sending, "{}", case.name);
        }
    }
}

fn limit_kind(name: &str) -> LimitKind {
    LimitKind::new(name).expect("a limit name")
}

fn in_conversation(id: &str) -> LimitPlace {
    LimitPlace::Conversation {
        id: conversation(id),
    }
}

fn for_principal(id: &PrincipalId) -> LimitPlace {
    LimitPlace::Principal { id: id.clone() }
}

fn per_minute(max: u32) -> Option<Limit> {
    Some(Limit {
        max,
        window_ms: Some(MINUTE),
    })
}

fn at_once(max: u32) -> Option<Limit> {
    Some(Limit {
        max,
        window_ms: None,
    })
}

/// Harbor with an open channel everyone is in, Mina's `lead` and
/// `reviewer` (which `lead` manages) and Theo's `bot`, all seated there.
struct Seated {
    world: World,
    lead: PrincipalId,
    reviewer: PrincipalId,
    bot: PrincipalId,
}

fn seated() -> Seated {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "side", Visibility::Open);
    for person in ["prn-theo", "prn-zoe"] {
        world.join(person, "general");
        world.join(person, "side");
    }
    let lead = world.register("prn-mina", "lead", None);
    let reviewer = world.register("prn-mina", "reviewer", Some("lead"));
    let bot = world.register("prn-theo", "bot", None);
    for channel in ["general", "side"] {
        world.seat("prn-mina", channel, &lead).expect("seated");
        world
            .seat("prn-mina", channel, &reviewer)
            .expect("seated beside its manager");
        world.seat("prn-theo", channel, &bot).expect("seated");
    }
    Seated {
        world,
        lead,
        reviewer,
        bot,
    }
}

fn posted(reply: Result<Reply, Refusal>) -> (u64, Vec<NotDelivered>) {
    match reply {
        Ok(Reply::Posted { seq, not_delivered }) => (seq, not_delivered),
        other => panic!("a posted message: {other:?}"),
    }
}

fn agent_posted(reply: Result<Reply, LinkRefusal>) -> (u64, Vec<NotDelivered>) {
    posted(reply.map_err(|refusal| match refusal {
        LinkRefusal::Host(refusal) => refusal,
        LinkRefusal::Home(refusal) => panic!("stopped at home: {refusal:?}"),
    }))
}

fn stopped(agent: &PrincipalId, limit: &str, until_ms: Option<i64>) -> NotDelivered {
    NotDelivered {
        agent: agent.clone(),
        limit: limit_kind(limit),
        until_ms,
    }
}

#[test]
fn an_agent_that_posts_too_often_is_told_to_gather_the_rest_into_one() {
    let Seated { mut world, .. } = seated();
    world.limit("agent.posts", in_conversation("general"), per_minute(2));

    let first = world.message("general", None, "one", &[]);
    for body in [first.clone(), world.message("general", None, "two", &[])] {
        agent_posted(world.as_agent("prn-mina", "lead", NOW, body));
    }
    // The third is not posted: nothing is written, and the agent learns
    // when the window ends.
    let written = world.host.written();
    let third = world.message("general", None, "three", &[]);
    assert_eq!(
        world.as_agent("prn-mina", "lead", NOW, third.clone()),
        Err(LinkRefusal::Host(Refusal::Limited {
            limit: limit_kind("agent.posts"),
            digest: true,
            until_ms: Some(MINUTE),
        }))
    );
    assert_eq!(world.host.written(), written);

    // Sending again what was posted is answered, and is not a post.
    assert_eq!(
        agent_posted(world.as_agent("prn-mina", "lead", NOW, first)).0,
        1
    );
    assert_eq!(world.host.written(), written);
    // The limit is the agent's in that conversation: another agent posts
    // there, and the same agent posts elsewhere.
    let other = world.message("general", None, "from the bot", &[]);
    agent_posted(world.as_agent("prn-theo", "bot", NOW, other));
    let elsewhere = world.message("side", None, "elsewhere", &[]);
    agent_posted(world.as_agent("prn-mina", "lead", NOW, elsewhere));
    // A person is not counted at all.
    for body in ["a", "b", "c", "d"] {
        world.post("prn-mina", "general", None, body, &[]);
    }

    // The last moment of the window is still the window; the next is not.
    assert!(
        world
            .as_agent("prn-mina", "lead", MINUTE - 1, third.clone())
            .is_err()
    );
    agent_posted(world.as_agent("prn-mina", "lead", MINUTE, third));
}

#[test]
fn what_an_agent_changes_counts_as_what_it_posts() {
    let Seated { mut world, .. } = seated();
    world.limit("agent.posts", in_conversation("general"), per_minute(2));
    let edit = |seq: u64, body: &str| Command::Edit {
        conversation: conversation("general"),
        seq,
        body: body.to_string(),
        signed: None,
    };

    // One message and one change to it are the two the agent may write.
    let first = world.message("general", None, "thinking", &[]);
    let (seq, _) = agent_posted(world.as_agent("prn-mina", "lead", NOW, first));
    assert_eq!(
        world.as_agent("prn-mina", "lead", NOW, edit(seq, "an answer")),
        Ok(Reply::Done)
    );
    // Everyone watching is told of a change as of a message. A third
    // write is not made, whichever it is, and writes nothing.
    let written = world.host.written();
    let limited = Err(LinkRefusal::Host(Refusal::Limited {
        limit: limit_kind("agent.posts"),
        digest: true,
        until_ms: Some(MINUTE),
    }));
    assert_eq!(
        world.as_agent("prn-mina", "lead", NOW, edit(seq, "a better answer")),
        limited
    );
    let more = world.message("general", None, "and more", &[]);
    assert_eq!(world.as_agent("prn-mina", "lead", NOW, more), limited);
    assert_eq!(world.host.written(), written);
    // A change that is refused for what it is counts against nothing.
    assert_eq!(
        world.as_agent("prn-mina", "lead", MINUTE, edit(seq, "  ")),
        Err(LinkRefusal::Host(Refusal::InvalidBody("empty".into())))
    );
    for body in ["one", "two"] {
        assert_eq!(
            world.as_agent("prn-mina", "lead", MINUTE, edit(seq, body)),
            Ok(Reply::Done)
        );
    }
    // A person's changes are not counted.
    let theirs = world.post("prn-mina", "general", None, "draft", &[]);
    for body in ["a", "b", "c", "d"] {
        assert_eq!(world.run("prn-mina", edit(theirs, body)), Ok(Reply::Done));
    }
}

#[test]
fn the_narrowest_limit_set_is_the_one_that_holds() {
    let Seated {
        mut world, lead, ..
    } = seated();
    // How many posts of an agent are taken in one minute, by posting until
    // one is refused. Each count starts a minute later than the last.
    let mut minute = 0;
    let mut taken = |world: &mut World, owner: &str, name: &str, channel: &str| {
        minute += 1;
        let now = minute * MINUTE;
        let mut count = 0;
        loop {
            let message = world.message(channel, None, "again", &[]);
            match world.as_agent(owner, name, now, message) {
                // A limit that never holds is a failure, not a test that
                // never ends.
                Ok(_) if count >= 10 * AGENT_POSTS.default.max => panic!("never limited"),
                Ok(_) => count += 1,
                Err(LinkRefusal::Host(Refusal::Limited { .. })) => return count,
                Err(other) => panic!("a post or a limit: {other:?}"),
            }
        }
    };

    // No limit is set: the built-in one holds.
    assert_eq!(
        taken(&mut world, "prn-mina", "lead", "general"),
        AGENT_POSTS.default.max
    );

    world.limit("agent.posts", LimitPlace::Organization, per_minute(5));
    world.limit("agent.posts", in_conversation("general"), per_minute(3));
    world.limit("agent.posts", for_principal(&lead), per_minute(1));
    // For the principal, before the conversation, before the organization.
    assert_eq!(taken(&mut world, "prn-mina", "lead", "general"), 1);
    assert_eq!(taken(&mut world, "prn-mina", "lead", "side"), 1);
    assert_eq!(taken(&mut world, "prn-theo", "bot", "general"), 3);
    assert_eq!(taken(&mut world, "prn-theo", "bot", "side"), 5);

    // Removing a limit lets the next wider one hold again.
    world.limit("agent.posts", for_principal(&lead), None);
    assert_eq!(taken(&mut world, "prn-mina", "lead", "general"), 3);
    world.limit("agent.posts", in_conversation("general"), None);
    assert_eq!(taken(&mut world, "prn-mina", "lead", "general"), 5);
}

#[test]
fn only_who_manages_the_organization_sets_a_limit_and_only_one_that_can_hold() {
    let Seated {
        mut world, lead, ..
    } = seated();
    let set = |limit: &str, place: LimitPlace, to: Option<Limit>| Command::SetLimit {
        limit: limit_kind(limit),
        place,
        to,
    };
    let posts = |to| set("agent.posts", LimitPlace::Organization, to);

    assert_eq!(
        world.run("prn-theo", posts(per_minute(5))),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // Mina manages Harbor, on a device that holds its key.
    let mut unattested = support::world::caller("prn-mina");
    unattested.context.attested = Attested::No;
    assert_eq!(
        world
            .host
            .run(&world.policy, &unattested, &posts(per_minute(5))),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );

    let refused = [
        (
            set("agent.naps", LimitPlace::Organization, per_minute(5)),
            Refusal::UnknownLimit,
        ),
        (
            set("agent.posts", in_conversation("nowhere"), per_minute(5)),
            Refusal::UnknownConversation,
        ),
        (
            set(
                "agent.posts",
                for_principal(&principal("prn-nobody")),
                per_minute(5),
            ),
            Refusal::UnknownPrincipal,
        ),
        (
            posts(at_once(5)),
            Refusal::InvalidLimit("window_missing".into()),
        ),
        (
            set("agent.queued", for_principal(&lead), per_minute(5)),
            Refusal::InvalidLimit("window_not_counted".into()),
        ),
        (
            set("agent.incoming", in_conversation("general"), per_minute(5)),
            Refusal::InvalidLimit("not_counted_there".into()),
        ),
        (
            posts(Some(Limit {
                max: 5,
                window_ms: Some(1),
            })),
            Refusal::InvalidLimit("window_out_of_range".into()),
        ),
    ];
    let written = world.host.written();
    for (command, refusal) in refused {
        assert_eq!(
            world.run("prn-mina", command.clone()),
            Err(refusal),
            "{command:?}"
        );
    }
    assert_eq!(world.host.written(), written);

    // Setting writes the limit, and one count against what one person does to
    // manage the organization. Setting the same again, or removing what is not there,
    // writes nothing.
    assert_eq!(world.run("prn-mina", posts(per_minute(5))), Ok(Reply::Done));
    assert_eq!(world.host.written(), written + 2);
    assert_eq!(world.run("prn-mina", posts(per_minute(5))), Ok(Reply::Done));
    assert_eq!(world.host.written(), written + 2);
    let absent = set("agent.posts", in_conversation("general"), None);
    assert_eq!(world.run("prn-mina", absent), Ok(Reply::Done));
    assert_eq!(world.host.written(), written + 2);
    // A limit of none is one that can hold.
    assert_eq!(world.run("prn-mina", posts(per_minute(0))), Ok(Reply::Done));
    let message = world.message("general", None, "nothing gets in", &[]);
    assert!(world.as_agent("prn-mina", "lead", NOW, message).is_err());
}

#[test]
fn a_person_reaches_other_people_s_agents_only_so_often() {
    let Seated {
        mut world,
        lead,
        reviewer,
        bot,
    } = seated();
    world.limit(
        "member.mentions",
        for_principal(&principal("prn-theo")),
        per_minute(3),
    );

    // One message that reaches two of Mina's agents counts twice.
    let both = world.message("general", None, "both of you", &[&lead, &reviewer]);
    let (seq, not_delivered) = posted(world.run("prn-theo", both));
    assert!(not_delivered.is_empty());
    let delivered = world.delivered("general", seq);
    assert_eq!(delivered.len(), 2);
    assert!([&lead, &reviewer].iter().all(|it| delivered.contains(it)));

    // The next has room for one more. The message is posted all the same,
    // and says whom it did not reach, why, and until when.
    let again = world.message("general", None, "and again", &[&lead, &reviewer]);
    let (seq, not_delivered) = posted(world.run("prn-theo", again.clone()));
    // Sent again, it is answered as it was the first time.
    assert_eq!(
        posted(world.run("prn-theo", again)),
        (seq, not_delivered.clone())
    );
    let over = stopped(&reviewer, "member.mentions", Some(MINUTE));
    assert_eq!(not_delivered, std::slice::from_ref(&over));
    assert_eq!(world.delivered("general", seq), std::slice::from_ref(&lead));
    let stored = world
        .host
        .message(&conversation("general"), seq)
        .expect("the message is there");
    assert_eq!(stored.not_delivered, [over]);

    // His own agent costs nobody else: it is neither counted nor stopped.
    for _ in 0..5 {
        let own = world.message("general", None, "mine", &[&bot]);
        let (seq, not_delivered) = posted(world.run("prn-theo", own));
        assert!(not_delivered.is_empty());
        assert_eq!(world.delivered("general", seq), std::slice::from_ref(&bot));
    }
    // Zoe has her own count, and the next minute is a new one for Theo.
    let zoe = world.message("general", None, "from Zoe", &[&lead]);
    assert!(posted(world.run("prn-zoe", zoe)).1.is_empty());
    let later = world.message("general", None, "a minute later", &[&lead]);
    assert!(posted(world.run_at("prn-theo", MINUTE, later)).1.is_empty());
}

/// How much of `person`'s reach to other people's agents is used by
/// their own requests.
fn reach_used_by(world: &World, person: &str) -> u32 {
    let key = CounterKey::of(&MEMBER_MENTIONS, Some(&principal(person)), None);
    world.host.counter(&key).map_or(0, |counter| counter.count)
}

/// How much `person`'s agents have sent on to other people's agents on
/// someone else's request.
fn relays_used_by(world: &World, person: &str) -> u32 {
    let key = CounterKey::of(&MEMBER_RELAYS, Some(&principal(person)), None);
    world.host.counter(&key).map_or(0, |counter| counter.count)
}

#[test]
fn a_member_s_agents_reach_no_further_than_the_member() {
    let Seated {
        mut world,
        lead,
        reviewer,
        bot,
    } = seated();
    world.limit(
        "member.mentions",
        for_principal(&principal("prn-theo")),
        per_minute(3),
    );
    world.limit(
        "member.mentions",
        for_principal(&principal("prn-mina")),
        per_minute(2),
    );

    // Theo's own mention and what his bot writes for him are one count:
    // his.
    let own = world.message("general", None, "lead?", &[&lead]);
    assert!(posted(world.run("prn-theo", own)).1.is_empty());
    for body in ["his bot asks too", "and again"] {
        let message = world.message("general", None, body, &[&lead]);
        let reply = world.as_agent("prn-theo", "bot", NOW, message);
        assert!(agent_posted(reply).1.is_empty());
    }
    assert_eq!(reach_used_by(&world, "prn-theo"), 3);
    // Neither reaches further this minute: not the bot, and not Theo.
    let fourth = world.message("general", None, "one too many", &[&reviewer]);
    assert_eq!(
        agent_posted(world.as_agent("prn-theo", "bot", NOW, fourth)).1,
        [stopped(&reviewer, "member.mentions", Some(MINUTE))]
    );
    let fifth = world.message("general", None, "nor Theo himself", &[&lead]);
    assert_eq!(
        posted(world.run("prn-theo", fifth)).1,
        [stopped(&lead, "member.mentions", Some(MINUTE))]
    );
    assert_eq!(reach_used_by(&world, "prn-theo"), 3);

    // What the bot sends on for Mina is paid for by Theo, whose backend
    // sends it: from his relays, which are a budget of their own. His own
    // reach is used up and her request still goes on. Her reach is used
    // by what she asked of the bot herself, and by nothing the bot does.
    let asked = world.message("general", None, "bot, ask my reviewer", &[&bot]);
    assert!(posted(world.run("prn-mina", asked)).1.is_empty());
    assert_eq!(reach_used_by(&world, "prn-mina"), 1);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    let relayed = world.message("general", None, "Mina asks through me", &[&reviewer]);
    let (seq, not_delivered) = agent_posted(world.as_agent("prn-theo", "bot", NOW, relayed));
    assert!(not_delivered.is_empty());
    assert_eq!(
        world.delivered("general", seq),
        std::slice::from_ref(&reviewer)
    );
    assert_eq!(
        (
            reach_used_by(&world, "prn-mina"),
            reach_used_by(&world, "prn-theo"),
            relays_used_by(&world, "prn-theo"),
            relays_used_by(&world, "prn-mina"),
        ),
        (1, 3, 1, 0)
    );

    // Her own agents among themselves cost nobody.
    let among = world.message("general", None, "reviewer, look", &[&reviewer]);
    let reply = world.as_agent("prn-mina", "lead", NOW, among);
    assert!(agent_posted(reply).1.is_empty());
    assert_eq!(reach_used_by(&world, "prn-mina"), 1);
}

#[test]
fn naming_someone_s_delivery_never_spends_what_is_theirs() {
    let Seated {
        mut world,
        lead,
        reviewer,
        bot,
    } = seated();
    let (mina, theo) = (principal("prn-mina"), principal("prn-theo"));
    world.limit("member.mentions", for_principal(&mina), per_minute(2));
    world.limit("member.relays", for_principal(&theo), per_minute(3));
    // Mina asks Theo's bot once. That is the one thing of hers that is
    // spent: her own mention of someone else's agent.
    let asked = world.message("general", None, "bot, a word", &[&bot]);
    assert!(posted(world.run("prn-mina", asked)).1.is_empty());
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    assert_eq!(reach_used_by(&world, "prn-mina"), 1);

    // Theo's backend names that delivery for every message the bot writes
    // from then on. Which delivery a turn started with is a backend's own
    // word, so it moves no cost onto the person it names: each message
    // that reaches her agents is one of Theo's relays, until those are
    // used up, and her count never moves.
    for nth in 0..3 {
        let relayed = world.message("general", None, &format!("for Mina, {nth}"), &[&lead]);
        let reply = world.as_agent("prn-theo", "bot", NOW, relayed);
        assert!(agent_posted(reply).1.is_empty(), "relay {nth}");
    }
    let once_more = world.message("general", None, "and once more", &[&reviewer]);
    assert_eq!(
        agent_posted(world.as_agent("prn-theo", "bot", NOW, once_more)).1,
        [stopped(&reviewer, "member.relays", Some(MINUTE))]
    );
    assert_eq!(
        (
            reach_used_by(&world, "prn-mina"),
            relays_used_by(&world, "prn-mina"),
            relays_used_by(&world, "prn-theo"),
        ),
        (1, 0, 3)
    );
    // She still reaches whom she likes with what is hers.
    let hers = world.message("general", None, "bot, thank you", &[&bot]);
    assert!(posted(world.run("prn-mina", hers)).1.is_empty());
    assert_eq!(reach_used_by(&world, "prn-mina"), 2);
}

#[test]
fn a_teammate_s_requests_use_the_owner_s_relays_and_not_the_owner_s_own_reach() {
    let Seated {
        mut world,
        lead,
        bot,
        ..
    } = seated();
    let theo = principal("prn-theo");
    world.limit("member.mentions", for_principal(&theo), per_minute(2));
    world.limit("member.relays", for_principal(&theo), per_minute(1));
    let asked = world.message("general", None, "bot, ask my lead", &[&bot]);
    assert!(posted(world.run("prn-mina", asked)).1.is_empty());
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);

    // Mina asks Theo's bot for more than Theo lets his agents relay. The
    // first goes on, and the second does not.
    let first = world.message("general", None, "Mina asks", &[&lead]);
    assert!(
        agent_posted(world.as_agent("prn-theo", "bot", NOW, first))
            .1
            .is_empty()
    );
    let second = world.message("general", None, "Mina asks again", &[&lead]);
    assert_eq!(
        agent_posted(world.as_agent("prn-theo", "bot", NOW, second)).1,
        [stopped(&lead, "member.relays", Some(MINUTE))]
    );
    // None of that used what Theo may ask for himself. With his relays
    // used up by a teammate, his own two mentions still reach.
    assert_eq!(
        (
            reach_used_by(&world, "prn-theo"),
            relays_used_by(&world, "prn-theo")
        ),
        (0, 1)
    );
    for body in ["lead?", "lead??"] {
        let own = world.message("general", None, body, &[&lead]);
        assert!(posted(world.run("prn-theo", own)).1.is_empty(), "{body}");
    }
    assert_eq!(reach_used_by(&world, "prn-theo"), 2);
    // With no limit set, the built-in one holds, and it is the same for
    // both.
    assert_eq!(
        (MEMBER_RELAYS.default.max, MEMBER_RELAYS.default.window_ms),
        (
            MEMBER_MENTIONS.default.max,
            MEMBER_MENTIONS.default.window_ms
        )
    );
}

#[test]
fn a_delivery_that_one_limit_stops_uses_up_none_of_the_others() {
    let Seated {
        mut world,
        lead,
        reviewer,
        ..
    } = seated();
    world.limit(
        "member.mentions",
        for_principal(&principal("prn-theo")),
        per_minute(2),
    );
    world.limit("agent.incoming", for_principal(&lead), per_minute(1));

    let first = world.message("general", None, "lead?", &[&lead]);
    assert!(posted(world.run("prn-theo", first)).1.is_empty());
    assert_eq!(reach_used_by(&world, "prn-theo"), 1);
    // The lead takes no more from others this minute. Theo's reach is
    // asked first and has room, and the delivery is still not made: so it
    // uses none of his reach.
    let second = world.message("general", None, "lead??", &[&lead]);
    assert_eq!(
        posted(world.run("prn-theo", second)).1,
        [stopped(&lead, "agent.incoming", Some(MINUTE))]
    );
    assert_eq!(reach_used_by(&world, "prn-theo"), 1);
    // His second mention of the minute therefore still reaches someone.
    let third = world.message("general", None, "reviewer, then", &[&reviewer]);
    let (seq, not_delivered) = posted(world.run("prn-theo", third));
    assert!(not_delivered.is_empty());
    assert_eq!(
        world.delivered("general", seq),
        std::slice::from_ref(&reviewer)
    );
    assert_eq!(reach_used_by(&world, "prn-theo"), 2);
    // The same holds inside one message. A minute later the lead has taken
    // its one again: of the two the next message names, the lead is
    // stopped and uses nothing, and the reviewer is reached and counted.
    let alone = world.message("general", None, "lead, a minute later", &[&lead]);
    assert!(posted(world.run_at("prn-theo", MINUTE, alone)).1.is_empty());
    let both = world.message("general", None, "both of you", &[&lead, &reviewer]);
    let (seq, not_delivered) = posted(world.run_at("prn-theo", MINUTE, both));
    assert_eq!(
        not_delivered,
        [stopped(&lead, "agent.incoming", Some(2 * MINUTE))]
    );
    assert_eq!(
        world.delivered("general", seq),
        std::slice::from_ref(&reviewer)
    );
    assert_eq!(reach_used_by(&world, "prn-theo"), 2);
}

#[test]
fn an_agent_takes_only_so_much_from_others_and_everything_from_its_owner() {
    let Seated {
        mut world,
        lead,
        bot,
        ..
    } = seated();
    world.limit("agent.incoming", for_principal(&lead), per_minute(2));

    for person in ["prn-theo", "prn-zoe"] {
        let message = world.message("general", None, "a question", &[&lead]);
        assert!(posted(world.run(person, message)).1.is_empty());
    }
    // A third from anyone else is posted and not delivered: from a person,
    // and from someone else's agent.
    let over = [stopped(&lead, "agent.incoming", Some(MINUTE))];
    let third = world.message("general", None, "one more", &[&lead]);
    assert_eq!(posted(world.run("prn-zoe", third)).1, over);
    let relayed = world.message("general", None, "from the bot", &[&lead]);
    assert_eq!(
        agent_posted(world.as_agent("prn-theo", "bot", NOW, relayed)).1,
        over
    );
    // Also when the bot works on what Mina herself asked: the request came
    // back to her agent through Theo's, so it is not wholly hers.
    let asked = world.message("general", None, "bot, ask my lead", &[&bot]);
    assert!(posted(world.run("prn-mina", asked)).1.is_empty());
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    let came_back = world.message("general", None, "Mina asks through me", &[&lead]);
    assert_eq!(
        agent_posted(world.as_agent("prn-theo", "bot", NOW, came_back)).1,
        over
    );

    // Its owner's own request is not someone else's: Mina reaches it, and
    // so does her other agent working for her alone.
    let owner = world.message("general", None, "from Mina", &[&lead]);
    let (seq, not_delivered) = posted(world.run("prn-mina", owner));
    assert!(not_delivered.is_empty());
    assert_eq!(world.delivered("general", seq), std::slice::from_ref(&lead));
    let own_agent = world.message("general", None, "from the reviewer", &[&lead]);
    let (seq, not_delivered) = agent_posted(world.as_agent("prn-mina", "reviewer", NOW, own_agent));
    assert!(not_delivered.is_empty());
    assert_eq!(world.delivered("general", seq), std::slice::from_ref(&lead));
    // And none of that was counted: the next minute starts from nothing,
    // and takes two from others again.
    for _ in 0..2 {
        let message = world.message("general", None, "next minute", &[&lead]);
        assert!(
            posted(world.run_at("prn-theo", MINUTE, message))
                .1
                .is_empty()
        );
    }
    let message = world.message("general", None, "and a third", &[&lead]);
    assert_eq!(
        posted(world.run_at("prn-theo", MINUTE, message)).1,
        [stopped(&lead, "agent.incoming", Some(2 * MINUTE))]
    );
}

#[test]
fn a_message_writes_no_count_but_those_everyone_has() {
    let Seated { mut world, .. } = seated();
    // A person's message that reaches no agent, where no run is counted:
    // the message, its author's read mark and one log entry, and what its
    // author and what everyone wrote.
    let written = world.host.written();
    world.post("prn-zoe", "general", None, "hello", &[]);
    assert_eq!(world.host.written(), written + 5);
    // An agent's message that reaches nobody: the message, one more count
    // against its own rate and one log entry. Its read mark stays where it
    // was, since it had not read what came before.
    let message = world.message("general", None, "noted", &[]);
    agent_posted(world.as_agent("prn-mina", "lead", NOW, message));
    assert_eq!(world.host.written(), written + 5 + 5);
}

#[test]
fn nothing_more_is_queued_for_an_agent_than_may_wait_for_it() {
    let Seated {
        mut world, lead, ..
    } = seated();
    world.limit("agent.queued", for_principal(&lead), at_once(2));

    for _ in 0..2 {
        let message = world.message("general", None, "queued", &[&lead]);
        assert!(posted(world.run("prn-mina", message)).1.is_empty());
    }
    // Two wait. A third is not queued, whoever sends it: the owner too.
    let third = world.message("general", None, "too many", &[&lead]);
    assert_eq!(
        posted(world.run("prn-mina", third)).1,
        [stopped(&lead, "agent.queued", None)]
    );
    // The queue itself is the count: nothing is kept for it.
    let queued = CounterKey::of(&AGENT_QUEUED, Some(&lead), None);
    assert_eq!(world.host.counter(&queued), None);
    // Once the agent's backend has taken what waited, there is room again.
    world.link("prn-mina").deliver(NOW);
    let after = world.message("general", None, "room again", &[&lead]);
    assert!(posted(world.run("prn-mina", after)).1.is_empty());
}

#[test]
fn agents_that_only_answer_each_other_are_paused_until_a_person_writes() {
    let Seated {
        mut world,
        lead,
        bot,
        ..
    } = seated();
    world.limit(
        "conversation.agent_run",
        in_conversation("general"),
        at_once(3),
    );
    let to_bot = |world: &mut World, channel: &str| {
        let message = world.message(channel, None, "over to you", &[&bot]);
        agent_posted(world.as_agent("prn-mina", "lead", NOW, message))
    };
    let to_lead = |world: &mut World, channel: &str| {
        let message = world.message(channel, None, "and back", &[&lead]);
        agent_posted(world.as_agent("prn-theo", "bot", NOW, message))
    };

    // A person's own mention starts nothing: it is not part of a run.
    let asked = world.message("general", None, "you two sort it out", &[&lead]);
    assert!(posted(world.run("prn-zoe", asked)).1.is_empty());
    assert!(to_bot(&mut world, "general").1.is_empty());
    assert!(to_lead(&mut world, "general").1.is_empty());
    assert!(to_bot(&mut world, "general").1.is_empty());
    // Three deliveries from agent to agent, and no person in between. The
    // fourth message is posted and wakes nobody.
    let (seq, not_delivered) = to_lead(&mut world, "general");
    assert_eq!(
        not_delivered,
        [stopped(&lead, "conversation.agent_run", None)]
    );
    assert!(world.delivered("general", seq).is_empty());
    assert_eq!(
        to_bot(&mut world, "general").1,
        [stopped(&bot, "conversation.agent_run", None)]
    );
    // The run is that conversation's. Elsewhere the two still reach each
    // other, under the limit that holds there.
    assert!(to_bot(&mut world, "side").1.is_empty());
    // The pause holds agents, not people: a person still reaches one.
    let person = world.message("general", None, "lead, stop", &[&lead]);
    let (seq, not_delivered) = posted(world.run("prn-theo", person));
    assert!(not_delivered.is_empty());
    assert_eq!(world.delivered("general", seq), std::slice::from_ref(&lead));

    // That was a person writing there, so the run started over. So does
    // one who names nobody.
    for _ in 0..3 {
        assert!(to_lead(&mut world, "general").1.is_empty());
    }
    assert_eq!(
        to_lead(&mut world, "general").1,
        [stopped(&lead, "conversation.agent_run", None)]
    );
    world.post("prn-zoe", "general", None, "carry on", &[]);
    for _ in 0..3 {
        assert!(to_bot(&mut world, "general").1.is_empty());
    }
    assert_eq!(
        to_bot(&mut world, "general").1,
        [stopped(&bot, "conversation.agent_run", None)]
    );
    // An agent's own message does not end a run, with or without a
    // mention.
    let aside = world.message("general", None, "thinking aloud", &[]);
    agent_posted(world.as_agent("prn-mina", "lead", NOW, aside));
    assert_eq!(
        to_bot(&mut world, "general").1,
        [stopped(&bot, "conversation.agent_run", None)]
    );
}
