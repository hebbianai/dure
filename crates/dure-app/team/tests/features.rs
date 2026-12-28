//! What a host does not offer cannot be used, also by someone who does not ask
//! what it offers (contract D0, 10).

mod support;

use dure_team::admission::{LIMITS, Limit, LimitPlace};
use dure_team::conversation::{Range, Visibility};
use dure_team::host::feature::EVERY;
use dure_team::host::{Acting, Caller, Command, FEATURES, HostFacts, Query, Refusal, Reply};
use dure_team::id::{AgentRef, AttachmentId, LimitKind, PrincipalId};
use dure_team::policy::{Attested, DenyReason};
use support::member::Team;
use support::world::{conversation, home, principal, take_down};

fn missing(feature: &str) -> Refusal {
    Refusal::FeatureMissing {
        feature: feature.to_string(),
    }
}

fn harbor() -> Team {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("theo", &join), Ok(Reply::Done));
    team
}

/// A member's backend, as it reaches a host that takes agents.
fn backend(team: &Team, name: &str) -> Caller {
    Caller {
        home: Some(home("home-theo")),
        ..team.caller(name, Attested::Signed)
    }
}

/// Nothing signs for an agent yet, and nobody could tell whose it is. So no
/// backend brings one into a team, and nobody speaks as one.
#[test]
fn no_agent_comes_into_a_team() {
    let mut team = harbor();
    let theo = backend(&team, "theo");
    let policy = team.policy.clone();
    let bot = || principal("prn-bot");
    let commands = [
        Command::RegisterAgent {
            agent: AgentRef::new("bot").expect("a name"),
            managers: Vec::new(),
        },
        Command::SetManagers {
            agent: bot(),
            managers: Vec::new(),
        },
        Command::SeatAgent {
            conversation: conversation("general"),
            agent: bot(),
            with_managers: false,
        },
        Command::UnseatAgent {
            conversation: conversation("general"),
            agent: bot(),
        },
    ];
    let written = team.host.written();
    for command in &commands {
        let refused = team.host.run(&policy, &theo, command);
        assert_eq!(refused, Err(missing("agents.v1")), "{command:?}");
    }
    // Whatever it says in an agent's name, and whatever it asks.
    let as_agent = Caller {
        acting: Some(Acting {
            agent: bot(),
            for_delivery: None,
        }),
        ..theo.clone()
    };
    let post = Command::Post {
        conversation: conversation("general"),
        thread: None,
        body: "I am here".to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: team.client_id(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let refused = team.host.run(&policy, &as_agent, &post);
    assert_eq!(refused, Err(missing("agents.v1")));
    for query in [Query::Hello, timeline("general")] {
        let refused = team.host.ask(&policy, &as_agent, &query);
        assert_eq!(refused, Err(missing("agents.v1")), "{query:?}");
    }
    assert_eq!(team.host.written(), written);

    // Where a host offers them, it goes on to the rules.
    let mut offers = team.host.clone().with_features(EVERY);
    let registered = offers.run(&policy, &theo, &commands[0]);
    assert!(
        matches!(registered, Ok(Reply::Agent { .. })),
        "{registered:?}"
    );
}

fn timeline(id: &str) -> Query {
    Query::Timeline {
        conversation: conversation(id),
        range: Range::Latest,
        limit: 5,
    }
}

/// Each of them would work in a store that keeps it, and a host that does not
/// say that it offers it does none of it.
#[test]
fn what_a_host_does_not_offer_is_refused_by_its_name() {
    let mut team = harbor();
    let file = AttachmentId::new("att-1").expect("an id");
    let mut post = |attachments: Vec<AttachmentId>| Command::Post {
        conversation: conversation("general"),
        thread: None,
        body: "see the file".to_string(),
        mentions: Vec::new(),
        attachments,
        client_id: team.client_id(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let commands = [
        (post(vec![file.clone()]), "files.v1"),
        (
            Command::SetRetention {
                conversation: None,
                to: None,
            },
            "retention.v1",
        ),
        (
            Command::MutePerson {
                person: PrincipalId::new("prn-1").expect("an id"),
                on: true,
            },
            "notifications.v1",
        ),
    ];
    for (command, feature) in commands {
        let refused = team.run("mina", &command);
        assert_eq!(refused, Err(missing(feature)), "{command:?}");
    }
    let queries = [
        (
            Query::Search {
                text: "x".to_string(),
                kinds: Vec::new(),
                conversation: None,
                before: None,
                limit: 1,
            },
            "search.v1",
        ),
        (Query::Notifications, "notifications.v1"),
        (Query::Audit { after: 0, limit: 1 }, "audit.v1"),
        (
            // Whether or not there is such a message.
            Query::Attachment {
                conversation: conversation("nowhere"),
                seq: 9,
                attachment: file,
            },
            "files.v1",
        ),
    ];
    for (query, feature) in queries {
        let refused = team.ask("mina", &query);
        assert_eq!(refused, Err(missing(feature)), "{query:?}");
    }
}

/// What is signed relies on a host that checks signatures (D0 8.2). One that
/// does not is sent no signature to keep: what an app signs is refused there by
/// that name, and the same unsigned relies on nothing more.
#[test]
fn what_is_signed_relies_on_a_host_that_checks_it() {
    let mut team = harbor();
    let general = conversation("general");
    let post = |team: &mut Team, body: &str| Command::Post {
        conversation: general.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: team.client_id(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let before = post(&mut team, "before");
    assert!(matches!(
        team.run("theo", &before),
        Ok(Reply::Posted { .. })
    ));
    let unchecked = FEATURES
        .iter()
        .filter(|feature| **feature != "signatures.v1");
    let unchecked: Vec<&'static str> = unchecked.copied().collect();
    #[allow(clippy::disallowed_methods)] // A fixture takes fixed texts only.
    let features = unchecked.leak();
    team.host = team.host.clone().with_features(features);
    let written = team.host.written();
    let commands = [
        post(&mut team, "again"),
        Command::Edit {
            conversation: general.clone(),
            seq: 1,
            body: "after".to_string(),
            signed: None,
        },
        Command::Delete {
            conversation: general.clone(),
            seq: 1,
            signed: None,
        },
    ];
    for command in commands {
        assert!(
            !command.requires().contains(&"signatures.v1"),
            "{command:?}"
        );
        let refused = team.run("theo", &command);
        assert_eq!(refused, Err(missing("signatures.v1")), "{command:?}");
    }
    assert_eq!(team.host.written(), written);
}

/// Owners need both against someone who writes too much.
#[test]
fn a_team_s_owner_sets_limits_and_takes_messages_down() {
    let mut team = harbor();
    assert!(team.post("theo", "general", "spam").is_ok());
    let limit = Command::SetLimit {
        limit: LimitKind::new("member.writes").expect("a limit"),
        place: LimitPlace::Principal {
            id: team.id("theo"),
        },
        to: None,
    };
    assert_eq!(team.run("mina", &limit), Ok(Reply::Done));
    let moderate = take_down(&team.host, &conversation("general"), 1);
    assert_eq!(team.run("mina", &moderate), Ok(Reply::Done));
    let gone = team.host.message(&conversation("general"), 1);
    assert_eq!(gone.map(|message| message.body), Some(String::new()));
}

/// A host says exactly what it does, and where someone stands comes first: who
/// is gone learns that, and who waits nothing else.
#[test]
fn a_host_says_what_it_offers_and_first_where_someone_stands() {
    let mut team = harbor();
    let hello = team.hello("theo").expect("greeted");
    assert_eq!(hello.features, FEATURES);
    let mut more = harbor();
    more.host = more.host.clone().with_features(EVERY);
    assert_eq!(more.hello("theo").expect("greeted").features, EVERY);
    assert!(FEATURES.iter().all(|feature| EVERY.contains(feature)));

    let waits = team.invite("eve", "organization.member", &[]);
    team.ask_to_join(&waits);
    let audit = Query::Audit { after: 0, limit: 1 };
    let retention = Command::SetRetention {
        conversation: None,
        to: None,
    };
    let standing = Refusal::Denied(DenyReason::Standing);
    assert_eq!(team.ask("eve", &audit), Err(standing.clone()));
    assert_eq!(team.run("eve", &retention), Err(standing));
    team.remove("mina", "theo");
    let asked = team.ask("theo", &audit).map(|_| ());
    let sent = team.run("theo", &retention).map(|_| ());
    for gone in [asked, sent] {
        assert!(matches!(gone, Err(Refusal::Revoked { .. })), "{gone:?}");
    }
}

/// What a host offers only grows from build to build. A limit that was set, or
/// anything else that was made, could otherwise not be taken back.
#[test]
fn what_was_offered_once_is_offered_for_good() {
    let file: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/offered-v1.json")).expect("a document");
    let offered: Vec<&str> = file["offered"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|name| name.as_str().expect("a name"))
        .collect();
    assert_eq!(FEATURES, offered, "one that is new is added to the file");
}

/// An owner who is not in a private channel does not learn from a limit whether
/// it is there. What is counted in one conversation counts agents, and a team has
/// none. What is not is refused before the conversation is looked for.
#[test]
fn a_limit_tells_nobody_which_conversations_there_are() {
    let mut team = harbor();
    team.add("ada", "organization.owner");
    team.channel("ada", "plans", Visibility::Private);
    let set = |kind: &str, place: LimitPlace, to: Option<Limit>| Command::SetLimit {
        limit: LimitKind::new(kind).expect("a limit"),
        place,
        to,
    };
    let a_minute = Limit {
        max: 5,
        window_ms: Some(60_000),
    };
    let not_there = Refusal::InvalidLimit("not_counted_there".into());
    for spec in LIMITS {
        let expected = match spec.kind {
            "member.alerts" => missing("notifications.v1"),
            "member.storage" => missing("files.v1"),
            "member.mentions" | "member.relays" | "member.relay_alerts" | "member.agent_writes" => {
                missing("agents.v1")
            }
            kind if kind.contains("agent") => missing("agents.v1"),
            _ => not_there.clone(),
        };
        for to in [Some(a_minute), None] {
            let told = ["plans", "nowhere"].map(|id| {
                let id = conversation(id);
                let place = LimitPlace::Conversation { id };
                team.run("mina", &set(spec.kind, place, to))
            });
            let same = Err(expected.clone());
            assert_eq!(told, [same.clone(), same], "{}", spec.kind);
        }
    }
    // Nor which people there are, from what is everyone's together.
    let told = [team.id("theo"), principal("prn-nobody")].map(|id| {
        let place = LimitPlace::Principal { id };
        team.run("mina", &set("organization.events", place, None))
    });
    assert_eq!(told, [Err(not_there.clone()), Err(not_there)]);
}
