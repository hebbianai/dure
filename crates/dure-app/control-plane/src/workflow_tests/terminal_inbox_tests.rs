//! A Message to an agent whose terminal Session no Dispatch binds, so it has
//! no inbox (#1925).

use super::child_result_delivery_tests::{report_child, spawn_linked_child};
use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;

/// An agent whose terminal has no inbox, as an Antigravity Session whose
/// plugin was not installed, is given a Message as the text it would read
/// there, typed as a wake is, without what could steer a terminal. The Host's
/// refusal while the person's unsent text is open leaves it to the sender's
/// next try; once typed, it is never typed again, however often it is handed
/// on.
#[tokio::test]
async fn a_terminal_without_an_inbox_is_given_the_message_as_typed_text_once() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    // The Host knows the provider's conversation, as it does once the
    // provider reported it.
    let shown = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", authority.binding.session_id));
    let mut session: Value = serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
    session["providerConversationIdentity"] = json!({
        "session_id": authority.binding.session_id,
        "workspace_id": authority.runtime_workspace_id,
        "runner_principal": authority.runner_principal,
        "runner_instance": authority.runner_instance,
        "channel_epoch": authority.channel_epoch,
        "host_instance_id": authority.host_instance_id,
        "terminal_epoch": authority.terminal_epoch,
        "provider_id": "codex",
        "conversation_id": "conversation-typed",
    });
    fs::write(&shown, session.to_string()).unwrap();
    let recipient = ChildParent::Agent {
        agent_id: child.plan.agent_id.clone(),
        session: None,
    };
    let give = async || {
        let inbox = AgentInbox::of(&state, &recipient).await.unwrap().unwrap();
        assert!(
            matches!(inbox, AgentInbox::Terminal(_)),
            "no Dispatch binds the Session"
        );
        let message = InboxMessage {
            ids: InboxMessageIds {
                interaction_id: "message.typed-1".into(),
                input_id: "typed-1".into(),
            },
            title: "The user wrote to you in a direct conversation".into(),
            markdown: "To answer the user, run `dure notify -- <text>`.\n\n> Are\u{1b}[201~\tyou \
                       there?\r"
                .into(),
            from: None,
            hearing: Hearing::PersonsTurn,
            chat_notice: None,
        };
        inbox.deliver(&state, message).await
    };

    assert_eq!(
        give().await.unwrap_err().code,
        "hmux_input_draft_pending",
        "the sender tries again"
    );
    give().await.unwrap();
    give().await.unwrap();

    let requests = prompt_deliverer.requests();
    assert_eq!(
        requests.len(),
        2,
        "typed once after the refusal, and never again"
    );
    let typed = &requests[1];
    assert_eq!(typed.delivery_idempotency_key, "typed:typed-1");
    assert_eq!(typed.session.session_id, authority.binding.session_id);
    assert_eq!(
        typed.handoff,
        "The user wrote to you in a direct conversation\n\nTo answer the user, run `dure notify \
         -- <text>`.\n\n> Are[201~ you there?"
    );
    assert!(matches!(
        &typed.intent,
        WorkflowPromptDeliveryIntentV1::AgentMessage { provider_conversation_id, .. }
            if provider_conversation_id == "conversation-typed"
    ));
}
