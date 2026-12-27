//! Redaction: what looks like a secret is taken out of what an agent
//! writes, on its backend first and on the host again.
//!
//! `testdata/redaction-v1.json` is the contract of the redactor itself.

mod support;

use dure_team::conversation::{MAX_BODY_BYTES, Visibility};
use dure_team::home::{HomeRefusal, outgoing};
use dure_team::host::{Acting, Answer, Caller, Command, HostFacts, Query, Refusal, Reply};
use dure_team::memory::LinkRefusal;
use dure_team::redact::{REDACTED, redact};
use serde::Deserialize;
use support::world::{NOW, World, caller_at, conversation};

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    text: String,
    redacted: Option<String>,
    found: Vec<String>,
}

#[test]
fn the_redactor_does_what_the_vectors_say() {
    let vectors: Vectors = serde_json::from_str(include_str!("../testdata/redaction-v1.json"))
        .expect("the vectors parse");
    assert!(vectors.cases.len() >= 100);
    for case in vectors.cases {
        let expected = case.redacted.as_ref().unwrap_or(&case.text);
        // A case that names what was found changes the text, and one that
        // names nothing leaves it.
        assert_eq!(
            case.redacted.is_some(),
            !case.found.is_empty(),
            "{}",
            case.name
        );
        let done = redact(&case.text);
        assert_eq!(&done.text, expected, "{}", case.name);
        assert_eq!(done.found, case.found, "{}", case.name);
        // Redacting what was redacted changes nothing more and finds
        // nothing more.
        let again = redact(&done.text);
        assert_eq!(again.text, done.text, "{}", case.name);
        assert!(again.found.is_empty(), "{}: {:?}", case.name, again.found);
    }
}

const SECRET: &str = "the key is sk-a1B2c3D4e5F6g7H8i9J0k1L2, keep it";
const HIDDEN: &str = "the key is [redacted], keep it";

/// An open channel with Theo's `bot` and Mina's `lead` seated in it.
fn seated() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let bot = world.register("prn-theo", "bot", None);
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    world.seat("prn-mina", "general", &lead).expect("seated");
    world
}

fn body(world: &World, seq: u64) -> String {
    world
        .host
        .message(&conversation("general"), seq)
        .expect("the message")
        .body
}

/// Theo's bot as its backend would send for it, with nothing done to what
/// it wrote on the way: what reaches the host from a backend that did not
/// redact.
fn bot_unredacted(world: &World) -> Caller {
    Caller {
        acting: Some(Acting {
            agent: world.theo_principal("bot"),
            for_delivery: None,
        }),
        ..caller_at("prn-theo", "home-theo")
    }
}

#[test]
fn what_an_agent_writes_is_kept_and_passed_on_without_its_secrets() {
    let mut world = seated();
    let lead = world.mina_home_principal("lead");
    // Straight to the host, as from a backend that took nothing out: the
    // host does it again on its own.
    let post = world.message("general", None, SECRET, &[&lead]);
    let as_bot = bot_unredacted(&world);
    let posted = world.host.run(&world.policy, &as_bot, &post);
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    assert_eq!(body(&world, 1), HIDDEN);
    // What is delivered to another agent is the text as it is kept.
    let delivered: Vec<&str> = world
        .host
        .deliveries()
        .map(|delivery| delivery.body.as_str())
        .collect();
    assert_eq!(delivered, [HIDDEN]);
    // And nobody finds the secret by searching for it.
    let search = Query::Search {
        text: "sk-a1B2c3D4e5F6g7H8i9J0k1L2".to_string(),
        kinds: Vec::new(),
        conversation: None,
        before: None,
        limit: 10,
    };
    match world.ask("prn-mina", search) {
        Ok(Answer::Found(hits)) => assert!(hits.hits.is_empty()),
        other => panic!("found: {other:?}"),
    }

    // An edit is what the agent writes too.
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq: 1,
        body: format!("corrected: {SECRET}"),
        signed: None,
    };
    assert_eq!(
        world.host.run(&world.policy, &as_bot, &edit),
        Ok(Reply::Done)
    );
    assert_eq!(body(&world, 1), format!("corrected: {HIDDEN}"));
}

#[test]
fn a_person_s_own_words_are_not_rewritten() {
    let mut world = seated();
    let seq = world.post("prn-theo", "general", None, SECRET, &[]);
    assert_eq!(body(&world, seq), SECRET);
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq,
        body: format!("again: {SECRET}"),
        signed: None,
    };
    assert_eq!(world.run("prn-theo", edit), Ok(Reply::Done));
    assert_eq!(body(&world, seq), format!("again: {SECRET}"));
}

#[test]
fn an_agent_s_text_leaves_its_backend_without_its_secrets() {
    let mut world = seated();
    let post = world.message("general", None, SECRET, &[]);
    let Ok(Command::Post { body: sent, .. }) = outgoing(&post) else {
        panic!("a post stays a post");
    };
    assert_eq!(sent, HIDDEN);
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq: 1,
        body: SECRET.to_string(),
        signed: None,
    };
    assert_eq!(
        outgoing(&edit),
        Ok(Command::Edit {
            conversation: conversation("general"),
            seq: 1,
            body: HIDDEN.to_string(),
            signed: None,
        })
    );
    // Nothing else of a command is text an agent wrote into a message.
    let react = Command::React {
        conversation: conversation("general"),
        seq: 1,
        emoji: "password=abcdefgh1".to_string(),
        on: true,
    };
    assert_eq!(outgoing(&react), Ok(react));
    // A text longer than a message may be is not sent at all, and nothing
    // reads through it: the host would refuse it whatever it held.
    let long = world.message("general", None, &"x".repeat(MAX_BODY_BYTES + 1), &[]);
    assert_eq!(outgoing(&long), Err(HomeRefusal::TooLong));
    let written = world.host.written();
    assert_eq!(
        world.as_agent("prn-theo", "bot", NOW, long),
        Err(LinkRefusal::Home(HomeRefusal::TooLong))
    );
    assert_eq!(world.host.written(), written);

    // Through its backend's link, that is what arrives.
    let posted = world.as_agent("prn-theo", "bot", NOW, post);
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    assert_eq!(body(&world, 1), HIDDEN);
}

#[test]
fn a_text_is_measured_as_it_is_kept() {
    let mut world = seated();
    // Each of these grows when its password is taken out. Together they
    // fit a message as written, and not as kept.
    let one = "a://u:p@h ";
    let grown = one.replace(":p@", &format!(":{REDACTED}@"));
    let count = MAX_BODY_BYTES / one.len();
    assert!(count * grown.len() > MAX_BODY_BYTES);
    let long = one.repeat(count);
    let from_agent = world.message("general", None, long.trim_end(), &[]);
    assert_eq!(
        world.as_agent("prn-theo", "bot", NOW, from_agent),
        Err(LinkRefusal::Host(Refusal::InvalidBody("too_long".into())))
    );
    // A backend that takes nothing out sends it as written. The host takes
    // out what it keeps, and measures that too.
    let from_agent = world.message("general", None, long.trim_end(), &[]);
    assert_eq!(
        world
            .host
            .run(&world.policy, &bot_unredacted(&world), &from_agent),
        Err(Refusal::InvalidBody("too_long".into()))
    );
    // A person's is kept as written, so it is measured as written.
    world.post("prn-theo", "general", None, long.trim_end(), &[]);

    // And as it came, before anything reads through it: a text too long
    // as written is refused though it would fit once its secret is out.
    let key = format!("sk-{}", "a1".repeat(200));
    let padded = format!("{} {key}", "x".repeat(MAX_BODY_BYTES - 200));
    assert!(padded.len() > MAX_BODY_BYTES);
    assert!(redact(&padded).text.len() < MAX_BODY_BYTES);
    let from_agent = world.message("general", None, &padded, &[]);
    assert_eq!(
        world
            .host
            .run(&world.policy, &bot_unredacted(&world), &from_agent),
        Err(Refusal::InvalidBody("too_long".into()))
    );
}

#[test]
fn an_agent_s_reaction_or_file_name_that_holds_a_secret_is_refused() {
    use dure_team::file::Received;
    use dure_team::id::ClientId;

    let mut world = seated();
    world.post("prn-theo", "general", None, "hello", &[]);
    let bot = world.theo_principal("bot");
    world.host.policy_facts().add_row(support::world::row_on(
        "r-bot-uploads",
        &bot,
        "agent.uploader",
        "general",
    ));
    let token = "ghp_x1Y2x3Y4x5Y6x7Y8x9Y0x1Y2";
    let react = |emoji: &str| Command::React {
        conversation: conversation("general"),
        seq: 1,
        emoji: emoji.to_string(),
        on: true,
    };
    let upload = |name: &str, client: &str| Command::Upload {
        conversation: conversation("general"),
        name: name.to_string(),
        received: Received {
            media_type: "text/plain".to_string(),
            bytes: 1024,
            sha256: "ab".repeat(32),
        },
        client_id: ClientId::new(client).expect("valid"),
    };

    // A reaction and a name are one token each: there is no rest to keep
    // once a secret is out, so the agent's is refused whole.
    let written = world.host.written();
    assert_eq!(
        world
            .host
            .run(&world.policy, &bot_unredacted(&world), &react(token)),
        Err(Refusal::InvalidReaction("secret".into()))
    );
    let named = format!("{token}.txt");
    assert_eq!(
        world.host.run(
            &world.policy,
            &bot_unredacted(&world),
            &upload(&named, "u-1")
        ),
        Err(Refusal::InvalidFile("secret".into()))
    );
    assert_eq!(world.host.written(), written);
    // What holds none is taken from it, and a person's are their own.
    for command in [react(":shipit:"), upload("log.txt", "u-2")] {
        let taken = world
            .host
            .run(&world.policy, &bot_unredacted(&world), &command);
        assert!(taken.is_ok(), "{command:?}: {taken:?}");
    }
    for command in [react(token), upload(&named, "u-3")] {
        let taken = world.run("prn-theo", command.clone());
        assert!(taken.is_ok(), "{command:?}: {taken:?}");
    }
}
