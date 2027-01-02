//! A frozen organization is read-only (D0 6, and the lead's ruling on #1433
//! of 2026-12-09): every query is answered, and every command is refused but
//! for what its owners do about an incident and anyone's leave.

mod support;

use std::collections::BTreeSet;

use dure_team::admission::LimitPlace;
use dure_team::conversation::{Range, Visibility};
use dure_team::file::Received;
use dure_team::host::{
    Answer, AskTo, Command, Event, Logged, Query, Refusal, Reply, Settlement, Watched,
    goes_on_frozen,
};
use dure_team::id::{AgentRef, ClientId, DeliveryId, LimitKind};
use dure_team::identity::LogEntry;
use dure_team::policy::{Attested, DenyReason};
use support::member::{Joining, Team, random};
use support::world::{conversation, principal, take_down};

/// Mina owns Harbor; Theo and Sam are members in #general, where Theo wrote
/// the first message; Zed asked to join and waits; Kai holds an invite he
/// has not used.
struct Harbor {
    team: Team,
    kai: Joining,
}

fn harbor() -> Harbor {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.add("sam", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    for name in ["theo", "sam"] {
        let join = Command::Join {
            conversation: conversation("general"),
        };
        assert_eq!(team.run(name, &join), Ok(Reply::Done), "{name}");
    }
    assert!(team.post("theo", "general", "spam").is_ok());
    let zed = team.invite("zed", "organization.member", &[]);
    team.ask_to_join(&zed);
    let kai = team.invite("kai", "organization.member", &[]);
    Harbor { team, kai }
}

fn freeze(team: &mut Team) {
    let policy = team.policy.clone();
    assert!(team.host.freeze(&policy), "frozen now");
}

/// A signed log entry, for the commands that carry one.
fn some_entry(team: &Team) -> Box<LogEntry> {
    match team.removal("mina", "theo") {
        Command::RemoveMember { statement } => statement,
        other => panic!("a removal: {other:?}"),
    }
}

/// One command of every kind the core has, as Mina could send it. Those that
/// go on while frozen are real; the others need not be, as nothing of them is
/// looked at.
fn every_command(team: &mut Team) -> Vec<Command> {
    let general = || conversation("general");
    let id = |name: &str| ClientId::new(name).expect("an id");
    let bot = || principal("prn-bot");
    let entry = some_entry(team);
    let answer_zed = team.answering("mina", "zed");
    let commands = vec![
        Command::CreateChannel {
            name: "plans".to_string(),
            visibility: Visibility::Open,
            client_id: id("c-plans"),
        },
        Command::OpenDm {
            with: team.id("theo"),
            via: Some(general()),
        },
        Command::Join {
            conversation: general(),
        },
        Command::Leave {
            conversation: general(),
        },
        Command::AddMember {
            conversation: general(),
            person: team.id("theo"),
        },
        Command::Seal {
            certificate: entry.clone(),
            device_certificate: Box::new(team.device_certificate("theo")),
        },
        Command::Unfreeze { freeze: 1 },
        Command::Invite {
            statement: team.invitation("mina", "invite frozen", "organization.member", &[]),
        },
        Command::CancelInvite {
            key: team.root_key(),
        },
        answer_zed,
        Command::RevealJoin { random: random(9) },
        Command::ConfirmMember {
            certificate: entry.clone(),
        },
        Command::RefuseJoin {
            principal: team.id("zed"),
        },
        team.removal("mina", "theo"),
        team.leaving("sam"),
        Command::ExtendLog {
            entry: entry.clone(),
            device_certificate: None,
        },
        Command::KeepSuperseded { entry },
        Command::RegisterAgent {
            agent: AgentRef::new("bot").expect("a name"),
            managers: Vec::new(),
        },
        Command::SetManagers {
            agent: bot(),
            managers: Vec::new(),
        },
        Command::SeatAgent {
            conversation: general(),
            agent: bot(),
            with_managers: false,
        },
        Command::UnseatAgent {
            conversation: general(),
            agent: bot(),
        },
        Command::Post {
            conversation: general(),
            thread: None,
            body: "while frozen".to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: id("c-post"),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        },
        Command::Upload {
            conversation: general(),
            name: "notes.txt".to_string(),
            received: Received {
                media_type: "text/plain".to_string(),
                bytes: 1,
                sha256: "00".repeat(32),
            },
            client_id: id("c-upload"),
        },
        Command::Edit {
            conversation: general(),
            seq: 1,
            body: "edited".to_string(),
            signed: None,
        },
        Command::Delete {
            conversation: general(),
            seq: 1,
            signed: None,
        },
        take_down(&team.host, &general(), 1),
        Command::SetAsk {
            conversation: general(),
            seq: 1,
            to: AskTo::Withdrawn,
        },
        Command::React {
            conversation: general(),
            seq: 1,
            emoji: "👍".to_string(),
            on: true,
        },
        Command::Settle {
            delivery: DeliveryId::new("dlv-1").expect("an id"),
            settlement: Settlement::Taken,
        },
        Command::MarkRead {
            conversation: general(),
            seq: 1,
        },
        Command::SetNotifications {
            conversation: None,
            to: None,
        },
        Command::MutePerson {
            person: team.id("theo"),
            on: true,
        },
        Command::FollowThread {
            conversation: general(),
            seq: 1,
            on: true,
        },
        Command::SetLimit {
            limit: LimitKind::new("member.writes").expect("a limit"),
            place: LimitPlace::Organization,
            to: None,
        },
        Command::SetRetention {
            conversation: None,
            to: None,
        },
        Command::KeepDecision {
            conversation: general(),
            seq: 1,
        },
        Command::RemoveDecision { number: 1 },
        Command::Quote {
            conversation: general(),
            seq: 1,
        },
        Command::Unsupported,
    ];
    let kinds: BTreeSet<usize> = commands.iter().map(kind).collect();
    assert_eq!(kinds, (0..KINDS).collect(), "one command of every kind");
    commands
}

const KINDS: usize = 39;

/// Which kind of command it is, by a match with nothing caught by default: a
/// command the core gains does not compile here until [`every_command`]
/// sends one, and is then refused while frozen unless [`goes_on_frozen`]
/// names it.
fn kind(command: &Command) -> usize {
    match command {
        Command::CreateChannel { .. } => 0,
        Command::OpenDm { .. } => 1,
        Command::Join { .. } => 2,
        Command::Leave { .. } => 3,
        Command::AddMember { .. } => 4,
        Command::Seal { .. } => 5,
        Command::Unfreeze { .. } => 6,
        Command::Invite { .. } => 7,
        Command::CancelInvite { .. } => 8,
        Command::AnswerJoin { .. } => 9,
        Command::RevealJoin { .. } => 10,
        Command::ConfirmMember { .. } => 11,
        Command::RefuseJoin { .. } => 12,
        Command::RemoveMember { .. } => 13,
        Command::LeaveOrganization { .. } => 14,
        Command::ExtendLog { .. } => 15,
        Command::KeepSuperseded { .. } => 16,
        Command::RegisterAgent { .. } => 17,
        Command::SetManagers { .. } => 18,
        Command::SeatAgent { .. } => 19,
        Command::UnseatAgent { .. } => 20,
        Command::Post { .. } => 21,
        Command::Upload { .. } => 22,
        Command::Edit { .. } => 23,
        Command::Delete { .. } => 24,
        Command::Moderate { .. } => 25,
        Command::React { .. } => 26,
        Command::Settle { .. } => 27,
        Command::MarkRead { .. } => 28,
        Command::SetNotifications { .. } => 29,
        Command::MutePerson { .. } => 30,
        Command::FollowThread { .. } => 31,
        Command::SetLimit { .. } => 32,
        Command::SetRetention { .. } => 33,
        Command::Unsupported => 34,
        Command::SetAsk { .. } => 35,
        Command::KeepDecision { .. } => 36,
        Command::RemoveDecision { .. } => 37,
        Command::Quote { .. } => 38,
    }
}

/// What a member asks, of every kind but those that need a resource named
/// by its scope.
fn queries() -> Vec<Query> {
    let general = || conversation("general");
    vec![
        Query::Conversations {
            after: None,
            limit: 20,
        },
        Query::Members {
            after: 0,
            superseded_after: 0,
            limit: 20,
        },
        Query::PendingJoins {
            after: None,
            limit: 20,
        },
        Query::Timeline {
            conversation: general(),
            range: Range::Latest,
            limit: 20,
        },
        Query::ChannelMembers {
            conversation: general(),
            after: None,
            limit: 20,
        },
        Query::Thread {
            conversation: general(),
            root: 1,
            range: Range::Latest,
            limit: 20,
        },
        Query::Messages {
            conversation: general(),
            range: Range::Latest,
            limit: 20,
        },
        Query::Search {
            text: "spam".to_string(),
            kinds: Vec::new(),
            conversation: None,
            before: None,
            limit: 20,
        },
        Query::Notifications,
        Query::Watch {
            cursor: None,
            limit: 20,
        },
        Query::Audit {
            after: 0,
            limit: 20,
        },
        Query::Quote {
            id: dure_team::id::QuoteId::new("quo-00000000000000000000000000000001").expect("id"),
        },
        Query::Unsupported,
    ]
}

/// Read-only: what anyone asks is answered as it was, and `hello` says that
/// the host froze it, and only then.
#[test]
fn every_query_is_answered_while_frozen() {
    let Harbor { mut team, .. } = harbor();
    let asked = |team: &Team| -> Vec<_> {
        ["mina", "theo"]
            .into_iter()
            .flat_map(|name| queries().into_iter().map(move |query| (name, query)))
            .map(|(name, query)| team.ask(name, &query))
            .collect()
    };
    let before = asked(&team);
    let hello = team.hello("theo").expect("greeted");
    assert!(!hello.organization.frozen);
    let written = serde_json::to_value(&hello.organization).expect("written");
    assert!(written.get("frozen").is_none(), "{written}");
    assert!(written.get("freeze").is_none(), "{written}");

    freeze(&mut team);
    assert_eq!(asked(&team), before);
    for name in ["mina", "theo", "zed"] {
        let hello = team.hello(name).expect("greeted");
        assert!(hello.organization.frozen, "{name}");
        let written = serde_json::to_value(&hello.organization).expect("written");
        assert_eq!(written["frozen"], true);
        assert_eq!(written["freeze"], 1, "the freeze an unfreeze answers");
    }
}

/// Every command but four is refused `frozen`, for the owner as for a member,
/// whatever it says, and nothing is written.
#[test]
fn every_other_command_is_refused_while_frozen() {
    let Harbor { mut team, .. } = harbor();
    let commands = every_command(&mut team);
    freeze(&mut team);
    let written = team.host.written();
    let mut went_on = BTreeSet::new();
    for command in &commands {
        if goes_on_frozen(command) {
            went_on.insert(kind(command));
            continue;
        }
        for name in ["mina", "theo"] {
            let refused = team.run(name, command);
            assert_eq!(refused, Err(Refusal::Frozen), "{name}: {command:?}");
        }
    }
    assert_eq!(team.host.written(), written, "nothing is written");
    let six = [6, 13, 14, 15, 16, 25];
    assert_eq!(
        went_on,
        BTreeSet::from(six),
        "unfreeze, remove, leave, give back, keep beside, take down"
    );
}

/// What an incident needs goes on, each under its own policy: an owner takes
/// a message down and takes a member out, anyone leaves, and only an owner,
/// present at their device, opens it again. Then everything goes on.
#[test]
fn owners_act_and_anyone_leaves_while_frozen() {
    let Harbor { mut team, .. } = harbor();
    team.add("ada", "organization.member");
    freeze(&mut team);
    let take_down = take_down(&team.host, &conversation("general"), 1);
    let removal = team.removal("mina", "theo");

    // A member does neither: refused as ever, not because it is frozen.
    for command in [&take_down, &removal] {
        let refused = team.run("sam", command);
        assert!(matches!(refused, Err(Refusal::Denied(_))), "{refused:?}");
    }
    assert_eq!(team.run("mina", &take_down), Ok(Reply::Done));
    assert_eq!(team.run("mina", &removal), Ok(Reply::Done));
    assert_eq!(team.run("sam", &team.leaving("sam")), Ok(Reply::Done));

    // Signed, without her there, it stays frozen; nor does anyone else open it.
    let unfreeze = Command::Unfreeze { freeze: 1 };
    let unsigned = team.run_attested("mina", Attested::Signed, &unfreeze);
    assert_eq!(unsigned, Err(Refusal::Denied(DenyReason::NeedsPresence)));
    let refused = team.run("ada", &unfreeze);
    assert!(matches!(refused, Err(Refusal::Denied(_))), "{refused:?}");
    assert!(team.hello("mina").expect("greeted").organization.frozen);

    assert_eq!(team.run("mina", &unfreeze), Ok(Reply::Done));
    assert!(!team.hello("mina").expect("greeted").organization.frozen);
    assert!(team.post("mina", "general", "back").is_ok());
    // Opened already, it stays as it is.
    let written = team.host.written();
    assert_eq!(team.run("mina", &unfreeze), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
    let policy = team.policy.clone();
    assert!(team.host.freeze(&policy));
    assert!(!team.host.freeze(&policy), "frozen once");
    let hello = team.hello("mina").expect("greeted");
    assert_eq!(
        hello.organization.freeze,
        Some(2),
        "the freeze after the last"
    );
}

/// Someone who is gone is told that first, with the proof. Someone who waits
/// is told they wait for what a member does, is refused `frozen` for what a
/// join still needs, and is greeted.
#[test]
fn revoked_comes_before_frozen() {
    let Harbor { mut team, .. } = harbor();
    team.remove("mina", "theo");
    freeze(&mut team);
    let post = Command::Post {
        conversation: conversation("general"),
        thread: None,
        body: "still here?".to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new("c-late").expect("an id"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let sent = team.run("theo", &post);
    assert!(matches!(sent, Err(Refusal::Revoked { .. })), "{sent:?}");
    let leave = team.leaving("theo");
    let left = team.run("theo", &leave);
    assert!(matches!(left, Err(Refusal::Revoked { .. })), "{left:?}");
    let asked = team.ask(
        "theo",
        &Query::Conversations {
            after: None,
            limit: 20,
        },
    );
    assert!(matches!(asked, Err(Refusal::Revoked { .. })), "{asked:?}");

    let waits = team.run("zed", &post);
    assert_eq!(waits, Err(Refusal::Denied(DenyReason::Standing)));
    let reveal = Command::RevealJoin { random: random(9) };
    assert_eq!(team.run("zed", &reveal), Err(Refusal::Frozen));
    assert!(team.hello("zed").expect("greeted").organization.frozen);
}

/// Nobody joins a frozen organization, and an invite is not spent there:
/// once it is opened again, the same invite lets its holder in.
#[test]
fn nobody_joins_while_frozen() {
    let Harbor { mut team, kai } = harbor();
    freeze(&mut team);
    let policy = team.policy.clone();
    let opened = team.host.opened(&policy, &kai.invite, support::world::NOW);
    assert_eq!(opened, Err(Refusal::Frozen));
    assert_eq!(team.send(&kai, &kai.commit()), Err(Refusal::Frozen));
    let invite = team.invitation("mina", "invite frozen", "organization.member", &[]);
    let invited = team.run("mina", &Command::Invite { statement: invite });
    assert_eq!(invited, Err(Refusal::Frozen));

    let unfreeze = Command::Unfreeze { freeze: 1 };
    assert_eq!(team.run("mina", &unfreeze), Ok(Reply::Done));
    assert!(
        team.host
            .opened(&policy, &kai.invite, support::world::NOW)
            .is_ok()
    );
    team.ask_to_join(&kai);
}

/// A watch goes on while frozen, and tells of the take-down and the removal
/// the owner made there: the removal as more in the membership log, which
/// the watcher reads and checks. The member she took out is told so by his
/// own watch, with the proof (D0 9.3).
#[test]
fn a_watch_keeps_going_while_frozen() {
    let Harbor { mut team, .. } = harbor();
    let watch =
        |team: &Team, name: &str, cursor| team.ask(name, &Query::Watch { cursor, limit: 20 });
    let watched = |answer| match answer {
        Ok(Answer::Watched(watched)) => watched,
        other => panic!("a watch is answered: {other:?}"),
    };
    let Watched { cursor, .. } = watched(watch(&team, "sam", None));
    let Watched { cursor: his, .. } = watched(watch(&team, "theo", None));
    freeze(&mut team);
    let take_down = take_down(&team.host, &conversation("general"), 1);
    assert_eq!(team.run("mina", &take_down), Ok(Reply::Done));
    assert_eq!(
        team.run("mina", &team.removal("mina", "theo")),
        Ok(Reply::Done)
    );

    let told = watched(watch(&team, "sam", Some(cursor)));
    assert!(!told.gap, "{told:?}");
    let deleted = told.events.iter().any(|event| {
        matches!(event, Event::Deleted(message) if message.seq == 1 && message.body.is_empty())
    });
    assert!(deleted, "the take-down: {:?}", told.events);
    let members = told
        .events
        .iter()
        .any(|event| matches!(event, Event::Members));
    assert!(members, "the removal: {:?}", told.events);
    let again = watched(watch(&team, "sam", Some(told.cursor)));
    assert!(again.events.is_empty() && !again.gap, "{again:?}");
    let ended = watch(&team, "theo", Some(his));
    assert!(matches!(ended, Err(Refusal::Revoked { .. })), "{ended:?}");
}

/// Unfreezing is written as D0 6 says: the command names the freeze it
/// answers, and one that names none does not read.
#[test]
fn unfreeze_is_written_as_d0_says() {
    let unfreeze = Command::Unfreeze { freeze: 3 };
    let written = serde_json::to_value(&unfreeze).expect("written");
    assert_eq!(
        written,
        serde_json::json!({ "do": "unfreeze", "freeze": 3 })
    );
    let read: Command = serde_json::from_value(written).expect("read");
    assert_eq!(read, unfreeze);
    let unnamed = serde_json::json!({ "do": "unfreeze" });
    assert!(serde_json::from_value::<Command>(unnamed).is_err());
}

/// An unfreeze answers one freeze. Sent again after a later freeze, the
/// same command, signed with Mina there, opens nothing: Harbor stays frozen,
/// and she is told the newest freeze. An unfreeze of a freeze to come is
/// refused too, and one only an owner may send tells nobody else anything.
#[test]
fn an_unfreeze_opens_only_the_freeze_it_answers() {
    let Harbor { mut team, .. } = harbor();
    freeze(&mut team);
    let first = Command::Unfreeze { freeze: 1 };
    assert_eq!(team.run("mina", &first), Ok(Reply::Done));
    freeze(&mut team);
    assert_eq!(
        team.hello("mina").expect("greeted").organization.freeze,
        Some(2)
    );

    let written = team.host.written();
    let replayed = team.run("mina", &first);
    assert_eq!(replayed, Err(Refusal::FreezeMismatch { freeze: 2 }));
    let ahead = team.run("mina", &Command::Unfreeze { freeze: 3 });
    assert_eq!(ahead, Err(Refusal::FreezeMismatch { freeze: 2 }));
    // A member is told nothing of freezes: the policy is asked before the
    // number, whichever number they send.
    for freeze in [1, 2, 3] {
        let member = team.run("theo", &Command::Unfreeze { freeze });
        assert!(
            matches!(member, Err(Refusal::Denied(_))),
            "{freeze}: {member:?}"
        );
    }
    assert_eq!(team.host.written(), written, "nothing is written");
    assert!(team.hello("mina").expect("greeted").organization.frozen);

    assert_eq!(
        team.run("mina", &Command::Unfreeze { freeze: 2 }),
        Ok(Reply::Done)
    );
    assert!(!team.hello("mina").expect("greeted").organization.frozen);
}

/// A host restored from an older copy lost Vera's removal, and is frozen for
/// the incident. Queries go on, so it would answer her as a member; any
/// member's app gives it the removal back, which is no new act but what an
/// owner signed, and from then on she is told she is gone.
#[test]
fn a_frozen_host_takes_back_a_removal_it_lost() {
    let mut team = Team::founded("mina");
    team.add("vera", "organization.member");
    team.add("sam", "organization.member");
    let older = team.host.clone();
    team.remove("mina", "vera");
    let log = |team: &Team| match team.ask(
        "mina",
        &Query::Members {
            after: 0,
            superseded_after: 0,
            limit: 50,
        },
    ) {
        Ok(Answer::Members(page)) => page.entries,
        other => panic!("the log is read: {other:?}"),
    };
    let kept: Vec<Logged> = log(&team);
    let removal = kept.last().expect("the removal").clone();

    team.host = older;
    freeze(&mut team);
    let members = Query::Members {
        after: 0,
        superseded_after: 0,
        limit: 50,
    };
    assert!(team.ask("vera", &members).is_ok(), "the host lost it");
    let give_back = Command::ExtendLog {
        entry: Box::new(removal.entry.clone()),
        device_certificate: removal.device.clone().map(Box::new),
    };
    assert_eq!(team.run("sam", &give_back), Ok(Reply::Done));
    assert_eq!(log(&team), kept);
    let asked = team.ask("vera", &members);
    assert!(matches!(asked, Err(Refusal::Revoked { .. })), "{asked:?}");
    assert!(team.hello("sam").expect("greeted").organization.frozen);
    // Kept beside the log as well, for the same reason.
    let beside = Command::KeepSuperseded {
        entry: Box::new(removal.entry),
    };
    assert_ne!(team.run("sam", &beside), Err(Refusal::Frozen));
}
