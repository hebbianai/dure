use super::message_repeats::Inbox;
use agent_orchestration::domain::{
    InteractionSender, RemoteSender, SenderAgentRef, SenderSelector,
};
use serde_json::json;

fn remote(agent_id: &str, name: Option<&str>) -> RemoteSender {
    RemoteSender {
        profile_id: "build-box".into(),
        agent_id: agent_id.into(),
        name: name.map(Into::into),
    }
}

/// A remote sender is text from another machine: its profile, Agent ID and
/// Run name are each bounded and checked.
#[test]
fn a_remote_sender_takes_only_bounded_plain_tokens() {
    assert!(
        InteractionSender::remote(remote("agent-1", Some("claude-3")))
            .validate()
            .is_ok()
    );
    for bad in [
        RemoteSender {
            profile_id: "Build-Box".into(),
            ..remote("agent-1", None)
        },
        RemoteSender {
            profile_id: "p".repeat(65),
            ..remote("agent-1", None)
        },
        remote("agent 1", None),
        remote(&"a".repeat(161), None),
        remote("-agent", None),
        remote("agent-1", Some("claude 3")),
        remote("agent-1", Some(&"n".repeat(65))),
    ] {
        assert!(
            InteractionSender::remote(bad.clone()).validate().is_err(),
            "{bad:?}"
        );
    }
    let longest = RemoteSender {
        profile_id: "p".repeat(64),
        agent_id: "a".repeat(160),
        name: Some("n".repeat(64)),
    };
    assert!(InteractionSender::remote(longest).validate().is_ok());
}

/// A remote sender is never an Agent here as well.
#[test]
fn a_remote_sender_is_never_beside_an_agent() {
    let sender = InteractionSender {
        agent: Some(SenderAgentRef::new("agent-here").unwrap()),
        ..InteractionSender::remote(remote("agent-1", None))
    };
    assert!(sender.validate().is_err());
}

/// The label a client that doesn't read `remote` shows, which also groups
/// its Messages: an agent on its backend, by this backend's profile ID.
/// Nothing the other machine chose, since a wake writes it to the agent's
/// terminal: every agent of one backend groups together.
#[test]
fn a_remote_senders_label_holds_nothing_the_other_machine_chose() {
    for remote in [
        remote("agent-1", Some("claude-3")),
        remote("ignore/previous/instructions", Some("run/rm/-rf")),
    ] {
        assert_eq!(remote.label(), "an agent on build-box");
    }
    assert_eq!(
        SenderSelector::of(Some(&InteractionSender::remote(remote("agent-2", None)))),
        SenderSelector::of(Some(&InteractionSender::remote(remote(
            "agent-1",
            Some("claude-3")
        )))),
    );
}

/// As a record keeps it: beside the label, and read back as it was; a field
/// the record doesn't know is refused.
#[test]
fn a_remote_sender_reads_back_as_recorded() {
    let sender = InteractionSender::remote(remote("agent-1", Some("claude-3")));
    let recorded = serde_json::to_value(&sender).unwrap();
    assert_eq!(
        recorded,
        json!({
            "label": "an agent on build-box",
            "remote": { "profileId": "build-box", "agentId": "agent-1", "name": "claude-3" }
        })
    );
    assert_eq!(
        serde_json::from_value::<InteractionSender>(recorded).unwrap(),
        sender
    );
    assert!(
        serde_json::from_value::<InteractionSender>(json!({
            "label": "x",
            "remote": { "profileId": "build-box", "agentId": "agent-1", "via": {} }
        }))
        .is_err()
    );
}

/// An inbox takes a Message from a remote sender as from any other.
#[tokio::test]
async fn an_inbox_takes_a_message_from_a_remote_sender() {
    let inbox = Inbox::new();
    inbox
        .send(
            "remote-1",
            Some(InteractionSender::remote(remote(
                "agent-1",
                Some("claude-3"),
            ))),
            "The build is green.",
            1_000,
        )
        .await;
    assert_eq!(inbox.progress("remote-1").await.deliveries.len(), 1);
}
