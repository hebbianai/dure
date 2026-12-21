//! A source runs on a conversation another session holds: it continued into
//! it (Claude's `/clear`) after that session took it, so Hmux refuses any
//! other create of it while that session runs. The switch looks again before
//! its source stops (hebbianai/dure#2880).
use super::*;
use sha2::{Digest, Sha256};

/// The conversation the source continues into after another session took it.
const CONTINUED: &str = "019f0000-0000-7000-8000-000000002880";

/// A confirmed holder keeps the running source as it is: nothing stops,
/// nothing launches, and the refusal says why.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_switch_keeps_a_source_whose_conversation_another_session_holds() {
    let (hmux, state, agent_id, source, other) = beside_another_writer("held").await;
    let before = hmux.session(&source);

    let refused = agent_runtime_transition_apply::apply(&state, "held", switch(&agent_id))
        .await
        .unwrap_err();
    let after = hmux.session(&source);
    let observed = inspect(&state, &agent_id).await;
    let other_after = hmux.session(&other).lifecycle;
    hmux.stop(&other);
    hmux.stop(&source);

    assert_eq!(refused.code, "agent_runtime_source_retained", "{refused:?}");
    assert_eq!(
        refused.details,
        Some(json!({ "reasonCode": "hmux_managed_conversation_writer_conflict" }))
    );
    assert!(after.same_generation(&before));
    assert_eq!(after.lifecycle, hmux_client::SessionLifecycle::Ready);
    assert_eq!(other_after, hmux_client::SessionLifecycle::Ready);
    assert_eq!(hmux.requests().len(), 2, "no target was launched");
    assert!(pending(&hmux).is_empty());
    assert_eq!(observed["state"], "stable");
    assert_eq!(observed["receipt"]["selectionRevision"], 1);
    // Admitting the switch recorded the conversation the source's Host
    // follows, so a client that reads the runtime again looks for the session
    // that holds the conversation the switch resumed (#2880).
    assert_eq!(observed["receipt"]["providerConversationRef"], CONTINUED);
}

/// The other session exited after the switch was admitted: its claim holds
/// nothing, so the switch goes on and its target takes the conversation.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_switch_goes_on_once_the_other_session_exited() {
    let (hmux, state, agent_id, source, other) = beside_another_writer("exited").await;
    hmux.stop(&other);

    let receipt = agent_runtime_transition_apply::apply(&state, "exited", switch(&agent_id))
        .await
        .expect("a holder that exited holds nothing");
    let projection = serde_json::to_value(&receipt).unwrap();
    let stopped = hmux.session(&source).lifecycle;
    close(&state, &agent_id).await;

    assert_eq!(projection["selectionRevision"], 2);
    assert_eq!(projection["providerConversationRef"], CONTINUED);
    assert_eq!(stopped, hmux_client::SessionLifecycle::Exited);
    assert_eq!(hmux.requests().len(), 3, "one target was launched");
}

/// Looking again fails, so nothing shows that the other session exited: the
/// source is kept, with a reason other than a confirmed holder's.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_switch_keeps_its_source_when_looking_again_fails() {
    let (hmux, state, agent_id, source, other) = beside_another_writer("unknown").await;
    let before = hmux.session(&source);
    // The ledger shard that records the other session's create, which only
    // the look again reads.
    let key = format!(
        "managed-create-ledger-v2\0{}\0{}",
        other.workspace_id, other.session_id
    );
    let shard = hmux.discovery.join(".managed-create-v2").join(format!(
        "shard_{}.json",
        &format!("{:x}", Sha256::digest(key.as_bytes()))[..2]
    ));
    let recorded = fs::read(&shard).unwrap();
    fs::write(&shard, b"{").unwrap();

    let refused = agent_runtime_transition_apply::apply(&state, "unknown", switch(&agent_id))
        .await
        .unwrap_err();
    fs::write(&shard, &recorded).unwrap();
    let after = hmux.session(&source);
    hmux.stop(&other);
    hmux.stop(&source);

    assert_eq!(refused.code, "agent_runtime_source_retained", "{refused:?}");
    assert_eq!(
        refused.details,
        Some(json!({ "reasonCode": "hmux_managed_conversation_writer_conflict" }))
    );
    assert!(after.same_generation(&before));
    assert_eq!(after.lifecycle, hmux_client::SessionLifecycle::Ready);
    assert_eq!(hmux.requests().len(), 2, "no target was launched");
}

/// An admitted switch of a source launched on `CONVERSATION`. Then another
/// session takes `CONTINUED`, and the source continues into it and ends its
/// turn, idle: its Host accepts the continuation and the claim stays with
/// the other session.
async fn beside_another_writer(
    name: &str,
) -> (
    RealHmux,
    ServiceState,
    AgentIdV1,
    WorkflowSessionGenerationV1,
    WorkflowSessionGenerationV1,
) {
    let (hmux, state, agent_id, source) = admitted_switch(name, Some(CONTINUED)).await;
    let other = launch_conversation(&state, &hmux, &format!("{name}-other"), Some(CONTINUED)).await;
    state_reporter::report_continued(&hmux, &source, CONVERSATION, CONTINUED);
    (hmux, state, agent_id, source, other)
}
