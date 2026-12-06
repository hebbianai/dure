//! The contract as documents: what a peer of another version sends is read
//! safely, and what this build sends keeps its shape.

mod support;

use dure_team::conversation::{ConversationKind, DeliveryState, Range, Visibility};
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
        client_id: ClientId::new("c-1").expect("valid"),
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

    let create =
        json!({"do": "create_channel", "id": "plans", "name": "plans", "visibility": "private"});
    assert_eq!(
        serde_json::from_value::<Command>(create).expect("decodes"),
        Command::CreateChannel {
            id: conversation("plans"),
            name: "plans".to_string(),
            visibility: Visibility::Private,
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
            client_id: ClientId::new("c-1").expect("valid"),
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
    assert_eq!(
        serde_json::to_value(Reply::Posted { seq: 7 }).expect("encodes"),
        json!({"reply": "posted", "seq": 7})
    );
    assert_eq!(
        serde_json::to_value(Reply::Done).expect("encodes"),
        json!({"reply": "done"})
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
    // nobody: a name it sends for whom the agent works is not read.
    let named: Acting =
        serde_json::from_value(json!({"agent": "prn-bot", "onBehalfOf": "prn-mina"}))
            .expect("decodes");
    assert_eq!(
        named,
        Acting {
            agent: principal("prn-bot"),
            for_delivery: None
        }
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
