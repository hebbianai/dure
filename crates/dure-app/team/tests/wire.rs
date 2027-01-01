//! The contract as documents: what a peer of another version sends is read
//! safely, and what this build sends keeps its shape.

mod support;

use dure_team::conversation::{ConversationKind, DeliveryState, Range, Visibility};
use dure_team::frame::Cursor;
use dure_team::home::{HomeRefusal, MentionPolicy, Origin};
use dure_team::host::{Acting, Command, Query, Refusal, Reply, Settlement};
use dure_team::id::{ClientId, DeliveryId};
use serde_json::json;
use support::world::{World, agent, conversation, principal};

#[test]
fn a_command_keeps_its_shape() {
    let post = Command::Post {
        conversation: conversation("general"),
        thread: Some(4),
        body: "hello".to_string(),
        mentions: vec![principal("prn-theo")],
        attachments: Vec::new(),
        client_id: ClientId::new("c-1").expect("valid"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let document = json!({
        "do": "post",
        "conversation": "general",
        "thread": 4,
        "body": "hello",
        "mentions": ["prn-theo"],
        "clientId": "c-1",
    });
    assert_eq!(serde_json::to_value(&post).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Command>(document).expect("decodes"),
        post
    );

    // A channel is asked for by name, under the client's own name for the
    // request. Its id is the host's to give: one a document names is not
    // read.
    let create = json!({
        "do": "create_channel", "id": "chosen", "name": "plans", "visibility": "private",
        "clientId": "c-9",
    });
    assert_eq!(
        serde_json::from_value::<Command>(create).expect("decodes"),
        Command::CreateChannel {
            name: "plans".to_string(),
            visibility: Visibility::Private,
            client_id: ClientId::new("c-9").expect("valid"),
        }
    );
    // A visibility a newer client names reads as unknown, and is no kind
    // of channel this build makes.
    let newer = json!({
        "do": "create_channel", "name": "plans", "visibility": "by_invite", "clientId": "c-9",
    });
    assert_eq!(
        serde_json::from_value::<Command>(newer).expect("decodes"),
        Command::CreateChannel {
            name: "plans".to_string(),
            visibility: Visibility::Unknown,
            client_id: ClientId::new("c-9").expect("valid"),
        }
    );
    let open = json!({"do": "open_dm", "with": "prn-theo", "via": "general"});
    assert_eq!(
        serde_json::from_value::<Command>(open).expect("decodes"),
        Command::OpenDm {
            with: principal("prn-theo"),
            via: Some(conversation("general")),
        }
    );
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: vec![principal("prn-chief")],
    };
    let document = json!({"do": "register_agent", "agent": "lead", "managers": ["prn-chief"]});
    assert_eq!(serde_json::to_value(&register).expect("encodes"), document);
    // An agent is never known without its chain: a document that leaves the
    // chain out is no registration.
    let chainless = json!({"do": "register_agent", "agent": "lead"});
    assert!(serde_json::from_value::<Command>(chainless).is_err());
    let settle = Command::Settle {
        delivery: DeliveryId::new("dlv-1").expect("valid"),
        settlement: Settlement::Refused,
    };
    assert_eq!(
        serde_json::to_value(&settle).expect("encodes"),
        json!({"do": "settle", "delivery": "dlv-1", "settlement": "refused"})
    );
}

#[test]
fn a_command_this_build_does_not_know_is_refused_and_not_guessed_at() {
    let mut world = World::harbor();
    let unknown: Command =
        serde_json::from_value(json!({"do": "summon_everyone", "conversation": "general"}))
            .expect("an unknown command decodes");
    assert_eq!(unknown, Command::Unsupported);
    assert_eq!(world.run("prn-mina", unknown), Err(Refusal::Unsupported));

    let unknown: Query = serde_json::from_value(json!({"read": "everything"})).expect("decodes");
    assert_eq!(unknown, Query::Unsupported);
    assert_eq!(world.ask("prn-mina", unknown), Err(Refusal::Unsupported));
}

#[test]
fn a_field_a_newer_peer_adds_is_ignored_and_one_it_omits_takes_its_default() {
    let command: Command = serde_json::from_value(json!({
        "do": "post",
        "conversation": "general",
        "body": "hello",
        "clientId": "c-1",
        "priority": "high",
    }))
    .expect("decodes");
    assert_eq!(
        command,
        Command::Post {
            conversation: conversation("general"),
            thread: None,
            body: "hello".to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new("c-1").expect("valid"),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        }
    );
    // An id is checked where it is decoded, whatever else the document says.
    let hostile = json!({"do": "join", "conversation": "../../etc"});
    assert!(serde_json::from_value::<Command>(hostile).is_err());
}

#[test]
fn a_query_and_a_reply_keep_their_shape() {
    let timeline = Query::Timeline {
        conversation: conversation("general"),
        range: Range::Before(9),
        limit: 50,
    };
    assert_eq!(
        serde_json::to_value(&timeline).expect("encodes"),
        json!({"read": "timeline", "conversation": "general", "range": {"before": 9}, "limit": 50})
    );
    let latest: Query = serde_json::from_value(
        json!({"read": "thread", "conversation": "general", "root": 2, "range": "latest", "limit": 10}),
    )
    .expect("decodes");
    assert_eq!(
        latest,
        Query::Thread {
            conversation: conversation("general"),
            root: 2,
            range: Range::Latest,
            limit: 10
        }
    );
    let every = Query::Messages {
        conversation: conversation("general"),
        range: Range::After(4),
        limit: 50,
    };
    assert_eq!(
        serde_json::to_value(&every).expect("encodes"),
        json!({"read": "messages", "conversation": "general", "range": {"after": 4}, "limit": 50})
    );
    assert_eq!(every.requires(), Some("messages.read.v1"));
    assert_eq!(
        serde_json::to_value(Reply::Posted {
            seq: 7,
            not_delivered: Vec::new(),
        })
        .expect("encodes"),
        json!({"reply": "posted", "seq": 7})
    );
    assert_eq!(
        serde_json::to_value(Reply::Done).expect("encodes"),
        json!({"reply": "done"})
    );
}

/// What a request relies on is checked by name against what its host offers,
/// and the first thing that is missing is said: also what the build knows,
/// where this host does not offer it.
#[test]
fn a_request_that_relies_on_what_is_missing_is_refused_by_its_name() {
    use dure_team::host::FEATURES;

    let world = World::harbor();
    let speaks = |requires: &[&str]| {
        let requires: Vec<String> = requires.iter().map(ToString::to_string).collect();
        world.host.speaks(&world.policy, &requires)
    };
    let missing = |feature: &str| {
        Err(Refusal::FeatureMissing {
            feature: feature.to_string(),
        })
    };
    assert_eq!(speaks(&[]), Ok(()));
    assert_eq!(speaks(FEATURES), Ok(()));
    assert_eq!(
        speaks(&["members.v1", "polls.v1", "watch.v9"]),
        missing("polls.v1")
    );
    assert_eq!(speaks(&["members.v"]), missing("members.v"));

    let fewer = world.host.clone().with_features(&["members.v1"]);
    let threads = ["members.v1".to_string(), "threads.v1".to_string()];
    assert_eq!(fewer.speaks(&world.policy, &threads), missing("threads.v1"));
}

/// Only what makes something has an id of its sender's.
#[test]
fn a_command_that_makes_something_names_its_client_id() {
    let made = [
        json!({"do": "create_channel", "name": "x", "visibility": "open", "clientId": "c-7"}),
        json!({"do": "post", "conversation": "general", "body": "x", "clientId": "c-7"}),
    ];
    let given = ClientId::new("c-7").expect("valid");
    for document in made {
        let command: Command = serde_json::from_value(document).expect("decodes");
        assert_eq!(command.client_id(), Some(&given));
    }
    let upload = Command::Upload {
        conversation: conversation("general"),
        name: "plan.txt".to_string(),
        received: dure_team::file::Received {
            media_type: "text/plain".to_string(),
            bytes: 1,
            sha256: "0".repeat(64),
        },
        client_id: given.clone(),
    };
    assert_eq!(upload.client_id(), Some(&given));
    let join: Command =
        serde_json::from_value(json!({"do": "join", "conversation": "general", "clientId": "c-7"}))
            .expect("decodes");
    assert_eq!(join.client_id(), None);
}

/// One name in a document that this build does not know does not cost the
/// document.
#[test]
fn a_name_a_newer_peer_puts_within_a_request_reads_as_unknown() {
    use dure_team::admission::LimitPlace;

    let ask = |range: serde_json::Value| {
        let document = json!({
            "read": "timeline", "conversation": "general", "range": range, "limit": 5,
        });
        serde_json::from_value::<Query>(document).map(|query| match query {
            Query::Timeline { range, .. } => range,
            other => panic!("a timeline: {other:?}"),
        })
    };
    for (range, document) in [
        (Range::Latest, json!("latest")),
        (Range::Before(5), json!({"before": 5})),
        (Range::After(0), json!({"after": 0})),
    ] {
        assert_eq!(serde_json::to_value(range).expect("encodes"), document);
        assert_eq!(ask(document).expect("decodes"), range);
    }
    for newer in [json!({"around": 5}), json!("unread"), json!({"since": "x"})] {
        assert_eq!(ask(newer).expect("decodes"), Range::Unknown);
    }
    for wrong in [
        json!({"before": "x"}),
        json!("before"),
        json!({"latest": 5}),
        json!({}),
        json!({"before": 5, "after": 1}),
        json!(5),
    ] {
        assert!(ask(wrong.clone()).is_err(), "{wrong}");
    }
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let query = Query::Timeline {
        conversation: conversation("general"),
        range: Range::Unknown,
        limit: 5,
    };
    assert_eq!(world.ask("prn-mina", query), Err(Refusal::Unsupported));

    let newer = json!({
        "do": "set_limit", "limit": "agent.posts", "place": {"for": "team", "id": "x"}, "to": null,
    });
    let command: Command = serde_json::from_value(newer).expect("decodes");
    let Command::SetLimit { place, .. } = &command else {
        panic!("a limit: {command:?}");
    };
    assert_eq!(place, &LimitPlace::Unknown);
    assert_eq!(world.run("prn-mina", command), Err(Refusal::Unsupported));
    assert_eq!(
        serde_json::from_value::<HomeRefusal>(json!("out_of_office")).expect("decodes"),
        HomeRefusal::Unknown
    );
}

#[test]
fn a_state_a_newer_peer_names_reads_as_unknown() {
    let state: DeliveryState = serde_json::from_value(json!("snoozed")).expect("decodes");
    assert_eq!(state, DeliveryState::Unknown);
    let kind: ConversationKind = serde_json::from_value(json!("forum")).expect("decodes");
    assert_eq!(kind, ConversationKind::Unknown);
}

#[test]
fn what_a_home_sends_and_keeps_has_a_shape_too() {
    let acting = Acting {
        agent: principal("prn-lead"),
        for_delivery: Some(DeliveryId::new("dlv-7").expect("valid")),
    };
    assert_eq!(
        serde_json::to_value(&acting).expect("encodes"),
        json!({"agent": "prn-lead", "forDelivery": "dlv-7"})
    );
    // A backend names the delivery its agent's turn started with, and
    // nobody. That the agent works under its owner alone is something it
    // says, not something a document means by leaving the field out: one
    // that does, or that names for whom instead, is not read.
    let alone = Acting {
        agent: principal("prn-bot"),
        for_delivery: None,
    };
    let said = json!({"agent": "prn-bot", "forDelivery": null});
    assert_eq!(serde_json::to_value(&alone).expect("encodes"), said);
    assert_eq!(
        serde_json::from_value::<Acting>(said).expect("decodes"),
        alone
    );
    for unsaid in [
        json!({"agent": "prn-bot"}),
        json!({"agent": "prn-bot", "onBehalfOf": "prn-mina"}),
    ] {
        assert!(serde_json::from_value::<Acting>(unsaid).is_err());
    }
    // The same holds for whom a message was written for and whose agents
    // a request passed through: none is said, never assumed.
    let message = json!({
        "id": "msg-1", "conversation": "general", "seq": 1, "author": "prn-lead",
        "body": "hello", "mentions": [], "clientId": "c-1", "createdAtMs": 1000,
    });
    assert!(serde_json::from_value::<dure_team::conversation::Message>(message).is_err());
    let sender = json!({"author": "prn-lead", "kind": "agent", "requester": "prn-mina"});
    assert!(serde_json::from_value::<dure_team::conversation::Sender>(sender).is_err());
    let person = dure_team::conversation::Sender::person(
        principal("prn-mina"),
        dure_team::id::PrincipalKind::new("person").expect("valid"),
    );
    assert_eq!(
        serde_json::to_value(&person).expect("encodes"),
        json!({"author": "prn-mina", "kind": "person", "requester": "prn-mina", "through": []})
    );
    assert_eq!(
        serde_json::to_value(Origin::Direct).expect("encodes"),
        json!({"from": "direct"})
    );
    assert_eq!(
        serde_json::to_value(MentionPolicy::OwnerOnly).expect("encodes"),
        json!("owner_only")
    );
    assert_eq!(
        serde_json::to_value(HomeRefusal::StartNeedsOwner).expect("encodes"),
        json!("start_needs_owner")
    );
}

#[test]
fn what_admission_the_log_and_read_marks_add_keeps_its_shape() {
    use dure_team::admission::{Counter, CounterKey, Limit, LimitPlace};
    use dure_team::conversation::{Message, NotDelivered};
    use dure_team::host::{Happened, LogEntry};
    use dure_team::id::LimitKind;

    let posts = LimitKind::new("agent.posts").expect("valid");
    let set = json!({
        "do": "set_limit",
        "limit": "agent.posts",
        "place": {"for": "conversation", "id": "general"},
        "to": {"max": 5, "windowMs": 60000},
    });
    let decoded = Command::SetLimit {
        limit: posts.clone(),
        place: LimitPlace::Conversation {
            id: conversation("general"),
        },
        to: Some(Limit {
            max: 5,
            window_ms: Some(60_000),
        }),
    };
    assert_eq!(serde_json::to_value(&decoded).expect("encodes"), set);
    assert_eq!(
        serde_json::from_value::<Command>(set).expect("decodes"),
        decoded
    );
    // With no `to` the limit set there is removed, and a document says so:
    // one that leaves it out is not read as taking a limit away.
    let remove = Command::SetLimit {
        limit: LimitKind::new("agent.queued").expect("valid"),
        place: LimitPlace::Organization,
        to: None,
    };
    let document = json!({
        "do": "set_limit", "limit": "agent.queued", "place": {"for": "organization"}, "to": null,
    });
    assert_eq!(serde_json::to_value(&remove).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Command>(document).expect("decodes"),
        remove
    );
    let silent =
        json!({"do": "set_limit", "limit": "agent.queued", "place": {"for": "organization"}});
    assert!(serde_json::from_value::<Command>(silent).is_err());
    assert_eq!(
        serde_json::to_value(Limit {
            max: 2,
            window_ms: None
        })
        .expect("encodes"),
        json!({"max": 2})
    );
    let principal_place = json!({"for": "principal", "id": "prn-theo"});
    assert_eq!(
        serde_json::from_value::<LimitPlace>(principal_place).expect("decodes"),
        LimitPlace::Principal {
            id: principal("prn-theo")
        }
    );

    let mark = json!({"do": "mark_read", "conversation": "general", "seq": 3});
    assert_eq!(
        serde_json::from_value::<Command>(mark).expect("decodes"),
        Command::MarkRead {
            conversation: conversation("general"),
            seq: 3,
        }
    );
    let first = json!({"read": "watch", "limit": 50});
    let goes_on = json!({"read": "watch", "cursor": "c-1", "limit": 50});
    for (watch, cursor) in [(first, None), (goes_on, Cursor::new("c-1").ok())] {
        let query = Query::Watch { cursor, limit: 50 };
        assert_eq!(serde_json::to_value(&query).expect("encodes"), watch);
        assert_eq!(
            serde_json::from_value::<Query>(watch).expect("decodes"),
            query
        );
    }

    // A message, and the reply to posting it, say which agents it did not
    // reach. Neither names the field when it reached them all, and a
    // message written before the field existed reads as one that did.
    let stopped = NotDelivered {
        agent: principal("prn-lead"),
        limit: LimitKind::new("conversation.agent_run").expect("valid"),
        until_ms: None,
    };
    assert_eq!(
        serde_json::to_value(Reply::Posted {
            seq: 7,
            not_delivered: vec![stopped.clone()],
        })
        .expect("encodes"),
        json!({
            "reply": "posted",
            "seq": 7,
            "notDelivered": [{"agent": "prn-lead", "limit": "conversation.agent_run"}],
        })
    );
    let earlier = json!({
        "id": "msg-1", "conversation": "general", "seq": 1, "author": "prn-mina",
        "onBehalfOf": [], "body": "hello", "mentions": [], "clientId": "c-1",
        "createdAtMs": 1000,
    });
    let message: Message = serde_json::from_value(earlier).expect("decodes");
    assert!(message.not_delivered.is_empty());
    let windowed = json!({"agent": "prn-lead", "limit": "agent.incoming", "untilMs": 60000});
    assert_eq!(
        serde_json::from_value::<NotDelivered>(windowed).expect("decodes"),
        NotDelivered {
            limit: LimitKind::new("agent.incoming").expect("valid"),
            until_ms: Some(60_000),
            ..stopped
        }
    );

    // A counter and its key, as a store keeps them.
    let key = CounterKey {
        limit: posts,
        principal: Some(principal("prn-lead")),
        conversation: None,
    };
    assert_eq!(
        serde_json::to_value(&key).expect("encodes"),
        json!({"limit": "agent.posts", "principal": "prn-lead"})
    );
    assert_eq!(
        serde_json::to_value(Counter {
            window_start_ms: 600_000,
            count: 4
        })
        .expect("encodes"),
        json!({"windowStartMs": 600000, "count": 4})
    );

    // A log entry names a record. One a newer host wrote of something this
    // build does not know reads as unknown, and is passed over.
    let entry = LogEntry {
        seq: 9,
        at_ms: 1_000,
        happened: Happened::Posted {
            conversation: conversation("general"),
            seq: 4,
        },
    };
    let document = json!({
        "seq": 9,
        "atMs": 1000,
        "happened": {"what": "posted", "conversation": "general", "seq": 4},
    });
    assert_eq!(serde_json::to_value(&entry).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<LogEntry>(document).expect("decodes"),
        entry
    );
    let left = json!({"what": "left", "conversation": "general", "principal": "prn-theo"});
    assert_eq!(
        serde_json::from_value::<Happened>(left).expect("decodes"),
        Happened::Left {
            conversation: conversation("general"),
            principal: principal("prn-theo"),
        }
    );
    // The membership log has more: it names nobody, and no conversation.
    let members = serde_json::from_value::<Happened>(json!({"what": "members"}));
    assert_eq!(members.expect("decodes"), Happened::Members);
    assert_eq!(Happened::Members.conversation(), None);
    let newer = json!({"what": "pinned", "conversation": "general", "seq": 4});
    let unknown: Happened = serde_json::from_value(newer).expect("decodes");
    assert_eq!(unknown, Happened::Unknown);
    assert_eq!(unknown.conversation(), None);
    // A limit this build does not ask is a name like any other on the
    // wire, and a name that is none is refused when decoded.
    assert!(serde_json::from_value::<LimitKind>(json!("agent.naps")).is_ok());
    assert!(serde_json::from_value::<LimitKind>(json!("Agent Posts")).is_err());
}

#[test]
fn what_reactions_add_keeps_its_shape() {
    use dure_team::conversation::{Message, Reaction};
    use dure_team::host::Happened;

    let react = json!({
        "do": "react", "conversation": "general", "seq": 4, "emoji": "👍", "on": true,
    });
    let decoded = Command::React {
        conversation: conversation("general"),
        seq: 4,
        emoji: "👍".to_string(),
        on: true,
    };
    assert_eq!(serde_json::to_value(&decoded).expect("encodes"), react);
    assert_eq!(
        serde_json::from_value::<Command>(react).expect("decodes"),
        decoded
    );
    // Whether it is given or taken back is always said.
    let unsaid = json!({"do": "react", "conversation": "general", "seq": 4, "emoji": "👍"});
    assert!(serde_json::from_value::<Command>(unsaid).is_err());

    // A message names its reactions only when it has some, and one written
    // before they existed reads as one with none.
    let earlier = json!({
        "id": "msg-1", "conversation": "general", "seq": 1, "author": "prn-mina",
        "onBehalfOf": [], "body": "hello", "mentions": [], "clientId": "c-1",
        "createdAtMs": 1000,
    });
    let mut message: Message = serde_json::from_value(earlier.clone()).expect("decodes");
    assert!(message.reactions.is_empty());
    assert_eq!(
        serde_json::to_value(&message).expect("encodes")["reactions"],
        serde_json::Value::Null
    );
    message.reactions = vec![Reaction {
        emoji: "👍".to_string(),
        by: vec![principal("prn-theo"), principal("prn-mina")],
    }];
    assert_eq!(
        serde_json::to_value(&message).expect("encodes")["reactions"],
        json!([{"emoji": "👍", "by": ["prn-theo", "prn-mina"]}])
    );

    let entry = json!({"what": "reacted", "conversation": "general", "seq": 4});
    assert_eq!(
        serde_json::from_value::<Happened>(entry).expect("decodes"),
        Happened::Reacted {
            conversation: conversation("general"),
            seq: 4,
        }
    );
}

#[test]
fn what_files_add_keeps_its_shape_and_no_document_is_an_upload() {
    use dure_team::conversation::Message;
    use dure_team::file::{Attachment, Received, Upload};
    use dure_team::id::AttachmentId;

    let file = AttachmentId::new("att-1").expect("valid");
    // Only the adapter that received a file's bytes says how many there
    // are and what their hash is: a document that claims to be an upload
    // is a command this build does not know, and the command is never
    // written as a document.
    let claimed = json!({
        "do": "upload", "conversation": "general", "name": "plan.png",
        "received": {"mediaType": "image/png", "bytes": 1, "sha256": "ab"},
        "clientId": "u-1",
    });
    assert_eq!(
        serde_json::from_value::<Command>(claimed).expect("decodes"),
        Command::Unsupported
    );
    let built = Command::Upload {
        conversation: conversation("general"),
        name: "plan.png".to_string(),
        received: Received {
            media_type: "image/png".to_string(),
            bytes: 1,
            sha256: "ab".repeat(32),
        },
        client_id: ClientId::new("u-1").expect("valid"),
    };
    assert!(serde_json::to_value(&built).is_err());

    // A post names the files it carries, and only when it carries some.
    let post = Command::Post {
        conversation: conversation("general"),
        thread: None,
        body: "the plan".to_string(),
        mentions: Vec::new(),
        attachments: vec![file.clone()],
        client_id: ClientId::new("c-1").expect("valid"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let document = json!({
        "do": "post", "conversation": "general", "body": "the plan", "mentions": [],
        "attachments": ["att-1"], "clientId": "c-1",
    });
    assert_eq!(serde_json::to_value(&post).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Command>(document).expect("decodes"),
        post
    );
    let earlier = json!({
        "do": "post", "conversation": "general", "body": "hello", "clientId": "c-2",
    });
    let Command::Post { attachments, .. } =
        serde_json::from_value::<Command>(earlier.clone()).expect("decodes")
    else {
        panic!("a post");
    };
    assert!(attachments.is_empty());

    let fetch = json!({
        "read": "attachment", "conversation": "general", "seq": 2, "attachment": "att-1",
    });
    assert_eq!(
        serde_json::from_value::<Query>(fetch).expect("decodes"),
        Query::Attachment {
            conversation: conversation("general"),
            seq: 2,
            attachment: file.clone(),
        }
    );
    assert_eq!(
        serde_json::to_value(Reply::Uploaded {
            attachment: file.clone()
        })
        .expect("encodes"),
        json!({"reply": "uploaded", "attachment": "att-1"})
    );

    // What a message carries of a file, and what a store keeps of one.
    let carried = Attachment {
        id: file,
        name: "plan.png".to_string(),
        media_type: "image/png".to_string(),
        bytes: 2048,
        sha256: "ab".repeat(32),
    };
    let carried_document = json!({
        "id": "att-1", "name": "plan.png", "mediaType": "image/png", "bytes": 2048,
        "sha256": "ab".repeat(32),
    });
    assert_eq!(
        serde_json::to_value(&carried).expect("encodes"),
        carried_document
    );
    let plain = json!({
        "id": "msg-1", "conversation": "general", "seq": 1, "author": "prn-mina",
        "onBehalfOf": [], "body": "hello", "mentions": [], "clientId": "c-1",
        "createdAtMs": 1000,
    });
    let mut message: Message = serde_json::from_value(plain).expect("decodes");
    assert!(message.attachments.is_empty());
    assert_eq!(
        serde_json::to_value(&message).expect("encodes")["attachments"],
        serde_json::Value::Null
    );
    message.attachments = vec![carried.clone()];
    assert_eq!(
        serde_json::to_value(&message).expect("encodes")["attachments"],
        json!([carried_document.clone()])
    );
    let kept = Upload {
        file: carried,
        conversation: conversation("general"),
        uploader: principal("prn-bot"),
        member: principal("prn-theo"),
        client_id: ClientId::new("u-1").expect("valid"),
        created_at_ms: 1_000,
        attached_to: None,
    };
    let kept_document = json!({
        "file": carried_document, "conversation": "general", "uploader": "prn-bot",
        "member": "prn-theo", "clientId": "u-1", "createdAtMs": 1000,
    });
    assert_eq!(serde_json::to_value(&kept).expect("encodes"), kept_document);
    assert_eq!(
        serde_json::from_value::<Upload>(kept_document).expect("decodes"),
        kept
    );
}

#[test]
fn what_notifications_add_keeps_its_shape() {
    use dure_team::notify::{Alert, AlertReason, Level, NotificationPref};

    let muted = NotificationPref {
        level: Level::Mentions,
        muted_until_ms: Some(60_000),
    };
    let choose = json!({
        "do": "set_notifications", "conversation": "general",
        "to": {"level": "mentions", "mutedUntilMs": 60000},
    });
    let decoded = Command::SetNotifications {
        conversation: Some(conversation("general")),
        to: Some(muted),
    };
    assert_eq!(serde_json::to_value(&decoded).expect("encodes"), choose);
    assert_eq!(
        serde_json::from_value::<Command>(choose).expect("decodes"),
        decoded
    );
    // With no conversation it is for every conversation, and with nothing
    // chosen, what was chosen is forgotten. A document says both: one that
    // leaves either out is not read.
    let forget = Command::SetNotifications {
        conversation: None,
        to: None,
    };
    let document = json!({"do": "set_notifications", "conversation": null, "to": null});
    assert_eq!(serde_json::to_value(&forget).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Command>(document).expect("decodes"),
        forget
    );
    for silent in [
        json!({"do": "set_notifications"}),
        json!({"do": "set_notifications", "to": {"level": "none", "mutedUntilMs": null}}),
        // A choice says whether it mutes until a time: left out, that
        // would lift a mute.
        json!({"do": "set_notifications", "conversation": null, "to": {"level": "none"}}),
        json!({"do": "set_notifications", "conversation": "general"}),
    ] {
        assert!(
            serde_json::from_value::<Command>(silent.clone()).is_err(),
            "{silent}"
        );
    }
    for (level, name) in [
        (Level::All, "all"),
        (Level::Mentions, "mentions"),
        (Level::None, "none"),
    ] {
        let pref = NotificationPref {
            level,
            muted_until_ms: None,
        };
        assert_eq!(
            serde_json::to_value(pref).expect("encodes"),
            json!({"level": name, "mutedUntilMs": null})
        );
    }
    // A level this build does not know reads as unknown, so one choice a
    // newer host lists does not cost the list it came in. No host stores
    // it: asking for it is refused.
    assert_eq!(
        serde_json::from_value::<NotificationPref>(json!({"level": "loud", "mutedUntilMs": null}))
            .expect("decodes"),
        NotificationPref {
            level: Level::Unknown,
            muted_until_ms: None,
        }
    );

    let mute = json!({"do": "mute_person", "person": "prn-theo", "on": true});
    assert_eq!(
        serde_json::from_value::<Command>(mute).expect("decodes"),
        Command::MutePerson {
            person: principal("prn-theo"),
            on: true,
        }
    );
    let follow = json!({"do": "follow_thread", "conversation": "general", "seq": 4, "on": false});
    assert_eq!(
        serde_json::from_value::<Command>(follow).expect("decodes"),
        Command::FollowThread {
            conversation: conversation("general"),
            seq: 4,
            on: false,
        }
    );
    assert_eq!(
        serde_json::from_value::<Query>(json!({"read": "notifications"})).expect("decodes"),
        Query::Notifications
    );

    // An alert, as it waits to be sent. A reason a newer host gave reads
    // as unknown.
    let alert = Alert {
        principal: principal("prn-theo"),
        conversation: conversation("general"),
        seq: 4,
        why: AlertReason::Thread,
        at_ms: 1_000,
    };
    let document = json!({
        "principal": "prn-theo", "conversation": "general", "seq": 4, "why": "thread",
        "atMs": 1000,
    });
    assert_eq!(serde_json::to_value(&alert).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Alert>(document).expect("decodes"),
        alert
    );
    assert_eq!(
        serde_json::from_value::<AlertReason>(json!("milestone")).expect("decodes"),
        AlertReason::Unknown
    );
}

#[test]
fn a_search_keeps_its_shape() {
    use dure_team::host::SearchCursor;

    let cursor = SearchCursor {
        at_ms: 1_000,
        conversation: conversation("general"),
        seq: 4,
    };
    let search = Query::Search {
        text: "plan".to_string(),
        kinds: Vec::new(),
        conversation: Some(conversation("general")),
        before: Some(cursor),
        limit: 20,
    };
    let document = json!({
        "read": "search", "text": "plan", "conversation": "general",
        "before": {"atMs": 1000, "conversation": "general", "seq": 4},
        "limit": 20,
    });
    assert_eq!(serde_json::to_value(&search).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Query>(document).expect("decodes"),
        search
    );
    // Everywhere the asker reads, from the newest.
    assert_eq!(
        serde_json::from_value::<Query>(json!({"read": "search", "text": "plan", "limit": 20}))
            .expect("decodes"),
        Query::Search {
            text: "plan".to_string(),
            kinds: Vec::new(),
            conversation: None,
            before: None,
            limit: 20,
        }
    );
    // In direct conversations alone.
    let direct = json!({"read": "search", "text": "plan", "kinds": ["dm"], "limit": 20});
    let asked: Query = serde_json::from_value(direct.clone()).expect("decodes");
    assert_eq!(serde_json::to_value(&asked).expect("encodes"), direct);
}

#[test]
fn adding_a_member_keeps_its_shape() {
    let document = json!({"do": "add_member", "conversation": "plans", "person": "prn-zoe"});
    let add = Command::AddMember {
        conversation: conversation("plans"),
        person: principal("prn-zoe"),
    };
    assert_eq!(serde_json::to_value(&add).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Command>(document).expect("decodes"),
        add
    );
}

#[test]
fn what_retention_adds_keeps_its_shape() {
    use dure_team::conversation::Conversation;
    use dure_team::host::Happened;
    use dure_team::retention::Retention;

    let set = json!({
        "do": "set_retention", "conversation": "general",
        "to": {"maxAgeMs": 86400000, "maxCount": 500, "hold": false},
    });
    let decoded = Command::SetRetention {
        conversation: Some(conversation("general")),
        to: Some(Retention {
            max_age_ms: Some(86_400_000),
            max_count: Some(500),
            hold: false,
        }),
    };
    assert_eq!(serde_json::to_value(&decoded).expect("encodes"), set);
    assert_eq!(
        serde_json::from_value::<Command>(set).expect("decodes"),
        decoded
    );
    // For the organization, and removing what was set there: a document
    // says both.
    let remove = Command::SetRetention {
        conversation: None,
        to: None,
    };
    let document = json!({"do": "set_retention", "conversation": null, "to": null});
    assert_eq!(serde_json::to_value(&remove).expect("encodes"), document);
    assert_eq!(
        serde_json::from_value::<Command>(document).expect("decodes"),
        remove
    );
    // One that leaves either out is not read. Left out, the conversation
    // would mean every conversation: a client that named it in a field
    // this build does not know would have every one of them swept. And
    // `to` would mean keeping everything again.
    let keep_one = json!({"maxCount": 1, "hold": false});
    for silent in [
        json!({"do": "set_retention"}),
        json!({"do": "set_retention", "to": keep_one, "channel": "general"}),
        json!({"do": "set_retention", "conversation": "general"}),
    ] {
        assert!(
            serde_json::from_value::<Command>(silent.clone()).is_err(),
            "{silent}"
        );
    }
    // A retention that says nothing else keeps everything. It always says
    // whether it holds: left out, that would lift a hold.
    assert_eq!(
        serde_json::to_value(Retention::default()).expect("encodes"),
        json!({"hold": false})
    );
    assert_eq!(
        serde_json::from_value::<Retention>(json!({"hold": true})).expect("decodes"),
        Retention {
            hold: true,
            ..Retention::default()
        }
    );
    for silent in [json!({}), json!({"maxAgeMs": 86400000})] {
        assert!(
            serde_json::from_value::<Retention>(silent.clone()).is_err(),
            "{silent}"
        );
    }

    // A conversation written before retention existed has lost nothing.
    let earlier = json!({
        "id": "general", "kind": "channel", "visibility": "open", "name": "general",
        "lastSeq": 7,
    });
    let found: Conversation = serde_json::from_value(earlier).expect("decodes");
    assert_eq!(found.purged_through, 0);
    assert_eq!(
        serde_json::to_value(&found).expect("encodes")["purgedThrough"],
        json!(0)
    );
    let entry = json!({"what": "purged", "conversation": "general", "through": 40});
    assert_eq!(
        serde_json::from_value::<Happened>(entry).expect("decodes"),
        Happened::Purged {
            conversation: conversation("general"),
            through: 40,
        }
    );
}

#[test]
fn the_audit_keeps_its_shape() {
    use dure_team::audit::{AuditEntry, Denial, GENESIS};
    use dure_team::policy::DenyReason;

    assert_eq!(
        serde_json::from_value::<Query>(json!({"read": "audit", "after": 40, "limit": 100}))
            .expect("decodes"),
        Query::Audit {
            after: 40,
            limit: 100
        }
    );
    // An entry is one flat document: its place, the two hashes, and what
    // it records. What does not apply is left out.
    let document = json!({
        "seq": 1,
        "previousHash": GENESIS,
        "hash": "ab".repeat(32),
        "atMs": 1000,
        "principal": "prn-zoe",
        "caller": "prn-zoe",
        "action": "conversation.read",
        "resource": {
            "scope": {"in": "organization", "id": "org-harbor"},
            "kind": "conversation",
            "id": "plans",
        },
        "denied": "no_grant",
    });
    let entry: AuditEntry = serde_json::from_value(document.clone()).expect("decodes");
    let reason = |entry: &AuditEntry| entry.record.denied.as_ref().map(Denial::reason);
    assert_eq!(reason(&entry), Some(DenyReason::NoGrant));
    assert_eq!(
        (
            &entry.record.device,
            &entry.record.home,
            entry.record.for_whom.len()
        ),
        (&None, &None, 0)
    );
    assert_eq!(serde_json::to_value(&entry).expect("encodes"), document);

    // A reason a newer host wrote is kept by the name it was written
    // with: this build reads it as one it does not know, and writes it
    // back as it came.
    let mut newer = document.clone();
    newer["denied"] = json!("not_in_office_hours");
    let entry: AuditEntry = serde_json::from_value(newer.clone()).expect("decodes");
    assert_eq!(reason(&entry), Some(DenyReason::Unknown));
    assert_eq!(serde_json::to_value(&entry).expect("encodes"), newer);
    // A reason's name is a name: nothing else is read as one.
    for name in ["", "No Grant", "no_grant\n-", &"a".repeat(65)] {
        let mut malformed = document.clone();
        malformed["denied"] = json!(name);
        assert!(
            serde_json::from_value::<AuditEntry>(malformed).is_err(),
            "{name:?}"
        );
    }
}

#[test]
fn what_became_of_a_delivery_that_waited_keeps_its_shape() {
    for (settlement, name) in [
        (Settlement::Taken, "taken"),
        (Settlement::Refused, "refused"),
        (Settlement::Held, "held"),
        (Settlement::Dropped, "dropped"),
    ] {
        let settle = Command::Settle {
            delivery: DeliveryId::new("dlv-7").expect("valid"),
            settlement,
        };
        let document = json!({"do": "settle", "delivery": "dlv-7", "settlement": name});
        assert_eq!(serde_json::to_value(&settle).expect("encodes"), document);
        assert_eq!(
            serde_json::from_value::<Command>(document).expect("decodes"),
            settle
        );
    }
    for (state, name) in [
        (DeliveryState::Held, "held"),
        (DeliveryState::Dropped, "dropped"),
    ] {
        assert_eq!(serde_json::to_value(state).expect("encodes"), json!(name));
    }
}

#[derive(serde::Deserialize)]
struct Golden {
    documents: Vec<GoldenDocument>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GoldenDocument {
    name: String,
    kind: String,
    document: serde_json::Value,
}

/// Decodes `document` as `T` and encodes it again.
fn through<T>(document: &serde_json::Value, name: &str) -> serde_json::Value
where
    T: serde::de::DeserializeOwned + serde::Serialize,
{
    let decoded: T = serde_json::from_value(document.clone())
        .unwrap_or_else(|error| panic!("{name} decodes: {error}"));
    serde_json::to_value(&decoded).expect("encodes")
}

#[test]
fn the_golden_documents_decode_and_encode_to_themselves() {
    use dure_team::host::{Answer, MessagePage};

    let golden: Golden = serde_json::from_str(include_str!("../testdata/wire-v1.json"))
        .expect("the documents parse");
    let mut kinds = std::collections::BTreeMap::new();
    for golden in &golden.documents {
        let again = match golden.kind.as_str() {
            "refusal" => through::<Refusal>(&golden.document, &golden.name),
            "answer" => through::<Answer>(&golden.document, &golden.name),
            "messagePage" => through::<MessagePage>(&golden.document, &golden.name),
            other => panic!("{}: unknown kind {other}", golden.name),
        };
        assert_eq!(again, golden.document, "{}", golden.name);
        *kinds.entry(golden.kind.as_str()).or_insert(0) += 1;
    }
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        [("answer", 12), ("messagePage", 1), ("refusal", 7)]
    );
    // None of them read as something this build does not know.
    for golden in &golden.documents {
        match golden.kind.as_str() {
            "refusal" => assert_ne!(
                serde_json::from_value::<Refusal>(golden.document.clone()).expect("decodes"),
                Refusal::Unknown,
                "{}",
                golden.name
            ),
            "answer" => assert_ne!(
                serde_json::from_value::<Answer>(golden.document.clone()).expect("decodes"),
                Answer::Unknown,
                "{}",
                golden.name
            ),
            _ => {}
        }
    }
}

#[test]
fn a_refusal_and_an_answer_say_what_they_are() {
    use dure_team::host::{Answer, Event, MessagePage};
    use dure_team::id::LimitKind;
    use dure_team::policy::{DenyReason, RowError};

    // What this build refuses with reads as what it was.
    for (refusal, document) in [
        (
            Refusal::Denied(DenyReason::NeedsAttestation),
            json!({"refused": "denied", "why": "needs_attestation"}),
        ),
        (
            Refusal::Row(RowError::RequiresRole),
            json!({"refused": "row", "why": "requires_role"}),
        ),
        (
            Refusal::InvalidFile("too_large".into()),
            json!({"refused": "invalid_file", "why": "too_large"}),
        ),
        (
            Refusal::Limited {
                limit: LimitKind::new("agent.reactions").expect("valid"),
                digest: false,
                until_ms: Some(60_000),
            },
            json!({
                "refused": "limited",
                "why": {"limit": "agent.reactions", "digest": false, "untilMs": 60000},
            }),
        ),
        (Refusal::PersonOnly, json!({"refused": "person_only"})),
        (Refusal::DiskLow, json!({"refused": "disk_low"})),
    ] {
        assert_eq!(serde_json::to_value(&refusal).expect("encodes"), document);
        assert_eq!(
            serde_json::from_value::<Refusal>(document).expect("decodes"),
            refusal
        );
    }
    // What a newer host refuses with, or says a text is, is not guessed
    // at: the refusal is one this build does not know, the reason is kept
    // as it came, and a reason for a denial or a row reads as unknown.
    let newer = json!({"refused": "quota_exceeded", "why": {"quota": "seats", "max": 5}});
    assert_eq!(
        serde_json::from_value::<Refusal>(newer).expect("decodes"),
        Refusal::Unknown
    );
    assert_eq!(
        serde_json::from_value::<Refusal>(json!({"refused": "new_and_bare"})).expect("decodes"),
        Refusal::Unknown
    );
    // A refusal this build knows as saying nothing more is still what it
    // says when a newer host puts something beside it.
    let with_more = json!({"refused": "unknown_message", "why": {"seq": 9}});
    assert_eq!(
        serde_json::from_value::<Refusal>(with_more).expect("decodes"),
        Refusal::UnknownMessage
    );
    // One that must say more, and says it wrongly or not at all, is not
    // read: nothing is made up for it.
    for malformed in [
        json!({"refused": "limited", "why": "soon"}),
        json!({"refused": "limited"}),
        json!({"refused": "invalid_body"}),
        json!({"why": "no_grant"}),
        json!("denied"),
    ] {
        assert!(
            serde_json::from_value::<Refusal>(malformed.clone()).is_err(),
            "{malformed}"
        );
    }
    assert_eq!(
        serde_json::from_value::<Refusal>(json!({"refused": "invalid_body", "why": "too_poetic"}))
            .expect("decodes"),
        Refusal::InvalidBody("too_poetic".into())
    );
    assert_eq!(
        serde_json::from_value::<Refusal>(json!({"refused": "denied", "why": "bad_moon"}))
            .expect("decodes"),
        Refusal::Denied(DenyReason::Unknown)
    );
    assert_eq!(
        serde_json::from_value::<Refusal>(json!({"refused": "row", "why": "bad_moon"}))
            .expect("decodes"),
        Refusal::Row(RowError::Unknown)
    );

    // An answer this build does not know reads as unknown, and so does one
    // event among others: the rest of the page is read.
    let newer = json!({"answer": "poll_results", "with": {"votes": [1, 2, 3]}});
    assert_eq!(
        serde_json::from_value::<Answer>(newer).expect("decodes"),
        Answer::Unknown
    );
    let page = json!({
        "answer": "watched",
        "with": {
            "gap": false,
            "events": [
                {"event": "pinned", "conversation": "cnv-1", "seq": 3},
                {"event": "left", "conversation": "cnv-1", "principal": "prn-zoe"},
            ],
            "cursor": "c-2",
            "more": false,
        },
    });
    let Answer::Watched(watched) = serde_json::from_value::<Answer>(page).expect("decodes") else {
        panic!("a page of events");
    };
    assert_eq!(watched.events[0], Event::Unknown);
    assert_eq!(
        watched.events[1],
        Event::Left {
            conversation: conversation("cnv-1"),
            principal: principal("prn-zoe"),
        }
    );
    // A reply this build does not know reads as unknown, whatever it
    // carries: the command was carried out all the same.
    assert_eq!(
        serde_json::from_value::<Reply>(json!({"reply": "pinned", "seq": 3})).expect("decodes"),
        Reply::Unknown
    );
    // What a newer backend says became of a delivery reads as unknown too,
    // so the command it is in is read, and refused as one this build does
    // not know.
    let settle = json!({"do": "settle", "delivery": "dlv-7", "settlement": "forwarded"});
    assert_eq!(
        serde_json::from_value::<Command>(settle).expect("decodes"),
        Command::Settle {
            delivery: DeliveryId::new("dlv-7").expect("valid"),
            settlement: Settlement::Unknown,
        }
    );
    // A timeline's page does not say whether a thread is followed.
    let timeline = MessagePage {
        messages: Vec::new(),
        receipts: Vec::new(),
        agent_deliveries: Vec::new(),
        progress: None,
        more: false,
        following: None,
    };
    assert_eq!(
        serde_json::to_value(Answer::Messages(timeline)).expect("encodes"),
        json!({"answer": "messages", "with": {"messages": [], "more": false}})
    );
    let with_progress = MessagePage {
        messages: Vec::new(),
        receipts: Vec::new(),
        agent_deliveries: Vec::new(),
        progress: Some(dure_team::host::ConversationProgress {
            explicit: true,
            summary: Some("Found the root cause in retry loop.".into()),
            updated_at_ms: Some(1_700_000_120_000),
            activity_at_ms: Some(1_700_000_180_000),
        }),
        more: false,
        following: None,
    };
    let encoded = serde_json::to_value(Answer::Messages(with_progress.clone())).expect("encodes");
    assert_eq!(
        encoded,
        json!({
            "answer": "messages",
            "with": {
                "messages": [],
                "progress": {
                    "explicit": true,
                    "summary": "Found the root cause in retry loop.",
                    "updatedAtMs": 1_700_000_120_000_i64,
                    "activityAtMs": 1_700_000_180_000_i64,
                },
                "more": false,
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<Answer>(encoded).expect("decodes"),
        Answer::Messages(with_progress)
    );
}
