//! A switch admitted while its source was idle, whose source starts a turn
//! before the stop. The stop keeps the source and names the work its Host
//! reports, as admission would, so a command that waits for idle waits on
//! and renews the request (hebbianai/dure#2881).
use super::*;
use hmux_client::{AgentRuntimeActivity, AgentRuntimeAttention};

/// Work that starts after admission keeps the source as it was and says why.
/// A request renewed while that turn runs is refused before admission for the
/// same reason, and one renewed after it ended switches.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_switch_keeps_a_source_that_started_work_after_admission_and_says_why() {
    let (hmux, state, agent_id, source) =
        admitted_switch("work-after-admission", Some(CONVERSATION)).await;
    let before = hmux.session(&source);
    working(&hmux, &source);

    let refused =
        agent_runtime_transition_apply::apply(&state, "work-after-admission", switch(&agent_id))
            .await
            .unwrap_err();
    let renewed = agent_runtime_transition_apply::apply(
        &state,
        "work-after-admission-while-working",
        switch(&agent_id),
    )
    .await
    .unwrap_err();
    let after = hmux.session(&source);

    assert_eq!(refused.code, "agent_runtime_source_retained", "{refused:?}");
    assert_eq!(
        refused.details,
        Some(json!({ "reasonCode": "agent_working" }))
    );
    assert_eq!(renewed.code, "agent_runtime_source_busy", "{renewed:?}");
    assert_eq!(
        renewed
            .details
            .as_ref()
            .map(|details| &details["reasonCode"]),
        Some(&json!("agent_working"))
    );
    assert!(after.same_generation(&before));
    assert_eq!(after.lifecycle, SessionLifecycle::Ready);
    assert_eq!(hmux.requests().len(), 1, "no target was launched");
    assert_eq!(
        inspect(&state, &agent_id).await["receipt"]["selectionRevision"],
        1
    );

    turn_ended(&hmux, &source);
    let receipt = agent_runtime_transition_apply::apply(
        &state,
        "work-after-admission-after-the-turn",
        switch(&agent_id),
    )
    .await
    .unwrap();
    let projection = serde_json::to_value(&receipt).unwrap();
    assert_eq!(projection["selectionRevision"], 2);
    assert_eq!(projection["providerConversationRef"], CONVERSATION);
    assert_eq!(hmux.session(&source).lifecycle, SessionLifecycle::Exited);
    assert_eq!(hmux.requests().len(), 2);
    close(&state, &agent_id).await;
}

/// While a command waits on a kept source, another change switches the
/// Agent. The waiting command's renewed request still names the revision it
/// saw, so it can't stop the session that change started.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_renewed_request_cannot_stop_the_session_another_change_started() {
    let (hmux, state, agent_id, source) =
        admitted_switch("changed-meanwhile", Some(CONVERSATION)).await;
    working(&hmux, &source);
    let refused =
        agent_runtime_transition_apply::apply(&state, "changed-meanwhile", switch(&agent_id))
            .await
            .unwrap_err();
    assert_eq!(
        refused.details,
        Some(json!({ "reasonCode": "agent_working" })),
        "{refused:?}"
    );
    turn_ended(&hmux, &source);
    let other = agent_runtime_transition_apply::apply(
        &state,
        "changed-meanwhile-by-another",
        switch(&agent_id),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&other).unwrap()["selectionRevision"],
        2
    );
    let launched = hmux.requests().last().unwrap().clone();
    let started = || {
        hmux_client::LocalSessionCatalog::new(&hmux.discovery)
            .find(&hmux_client::SessionSelector::new(
                &launched.session_id,
                Some(launched.workspace_id.clone()),
            ))
            .unwrap()
    };
    let before = started();

    let renewed = agent_runtime_transition_apply::apply(
        &state,
        "changed-meanwhile-renewed",
        switch(&agent_id),
    )
    .await
    .unwrap_err();
    let after = started();

    assert_eq!(
        renewed.code, "agent_runtime_transition_conflict",
        "{renewed:?}"
    );
    assert!(after.same_generation(&before));
    assert_eq!(after.lifecycle, SessionLifecycle::Ready);
    assert_eq!(hmux.requests().len(), 2, "nothing more was launched");
    assert_eq!(
        inspect(&state, &agent_id).await["receipt"]["selectionRevision"],
        2
    );
    close(&state, &agent_id).await;
}

fn working(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    state_reporter::report(
        hmux,
        source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
}

fn turn_ended(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    state_reporter::report(
        hmux,
        source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
}
