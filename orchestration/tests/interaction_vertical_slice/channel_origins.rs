use super::message_repeats::Inbox;
use agent_orchestration::domain::{
    ChannelOrigin, InteractionSender, RemoteSender, SenderAgentRef, SenderOrigin,
};
use serde_json::json;

fn mention(seq: u64, thread: u64, delivery: &str) -> SenderOrigin {
    SenderOrigin::Channel(ChannelOrigin {
        organization: "org-0123456789abcdef0123456789abcdef".into(),
        conversation: "res-notes".into(),
        seq,
        thread,
        delivery: delivery.into(),
        by_owner: true,
    })
}

fn from(origin: SenderOrigin) -> InteractionSender {
    InteractionSender::from_origin(origin)
}

/// A channel origin names its message by the team store's IDs: each a
/// bounded token, and a place in the channel no earlier than its thread's.
#[test]
fn a_channel_origin_takes_only_bounded_ids_and_a_place_in_its_thread() {
    for good in [
        mention(1, 1, "dlv-1"),
        mention(7, 3, "dlv-7"),
        mention(2, 2, &"d".repeat(128)),
    ] {
        assert!(from(good.clone()).validate().is_ok(), "{good:?}");
    }
    let changed = |change: fn(&mut ChannelOrigin)| {
        let SenderOrigin::Channel(mut channel) = mention(2, 1, "dlv-2");
        change(&mut channel);
        SenderOrigin::Channel(channel)
    };
    for bad in [
        mention(0, 0, "dlv-0"),
        mention(2, 0, "dlv-2"),
        mention(1, 2, "dlv-1"),
        mention(2, 1, ""),
        mention(2, 1, "dlv 2"),
        mention(2, 1, "-dlv-2"),
        mention(2, 1, &"d".repeat(129)),
        changed(|channel| channel.organization = "org/one".into()),
        changed(|channel| channel.conversation = String::new()),
    ] {
        assert!(from(bad.clone()).validate().is_err(), "{bad:?}");
    }
}

/// Where a Message came from on this backend is the sender's whole account:
/// never beside an Agent, a remote sender or a replace key, and under its
/// own label, of this backend's words alone.
#[test]
fn a_channel_origin_is_the_senders_whole_account() {
    let beside_agent = InteractionSender {
        agent: Some(SenderAgentRef::new("agent-lead").unwrap()),
        ..from(mention(1, 1, "dlv-1"))
    };
    assert!(beside_agent.validate().is_err());
    let beside_remote = InteractionSender {
        remote: Some(RemoteSender {
            profile_id: "build-box".into(),
            agent_id: "agent-1".into(),
            name: None,
        }),
        ..from(mention(1, 1, "dlv-1"))
    };
    assert!(beside_remote.validate().is_err());
    let replacing = InteractionSender {
        replace_key: Some("mentions".into()),
        ..from(mention(1, 1, "dlv-1"))
    };
    assert!(replacing.validate().is_err());
    for label in [None, Some("#notes".to_owned())] {
        let relabelled = InteractionSender {
            label,
            ..from(mention(1, 1, "dlv-1"))
        };
        assert!(relabelled.validate().is_err(), "{relabelled:?}");
    }
    assert_eq!(
        from(mention(1, 1, "dlv-1")).label.as_deref(),
        Some("a channel mention")
    );
}

/// As a record keeps it: beside the label, by its kind, and read back as it
/// was; a field or a kind the record doesn't know is refused.
#[test]
fn a_channel_origin_reads_back_as_recorded() {
    let sender = from(mention(7, 3, "dlv-7"));
    let recorded = serde_json::to_value(&sender).unwrap();
    assert_eq!(
        recorded,
        json!({
            "label": "a channel mention",
            "origin": {
                "kind": "channel",
                "organization": "org-0123456789abcdef0123456789abcdef",
                "conversation": "res-notes",
                "seq": 7,
                "thread": 3,
                "delivery": "dlv-7",
                "byOwner": true
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<InteractionSender>(recorded.clone()).unwrap(),
        sender
    );
    let mut unknown_field = recorded.clone();
    unknown_field["origin"]["via"] = json!("elsewhere");
    let mut unknown_kind = recorded;
    unknown_kind["origin"]["kind"] = json!("phone");
    for refused in [unknown_field, unknown_kind] {
        assert!(
            serde_json::from_value::<InteractionSender>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}

/// Two Messages from one origin, alike in every word, are two: with no
/// Agent resolved for their sender, the second never takes over the first's
/// held wake as a repeat would.
#[tokio::test]
async fn a_message_from_an_origin_is_never_a_repeat() {
    let inbox = Inbox::new();
    let first = inbox
        .send(
            "mention-1",
            Some(from(mention(1, 1, "dlv-1"))),
            "@lead look at the build",
            1_000,
        )
        .await;
    inbox.hold(&first, 1_010).await;
    inbox
        .send(
            "mention-1-again",
            Some(from(mention(1, 1, "dlv-1"))),
            "@lead look at the build",
            2_000,
        )
        .await;
    assert_eq!(
        inbox.wake_reason("mention-1").await.as_deref(),
        Some("hmux_input_draft_pending"),
        "the first keeps its own wake"
    );
    for id in ["mention-1", "mention-1-again"] {
        assert_eq!(inbox.progress(id).await.deliveries.len(), 1, "{id}");
    }
}
