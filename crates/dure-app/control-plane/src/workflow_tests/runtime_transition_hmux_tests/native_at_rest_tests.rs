//! A model, effort or account change asked of a busy terminal Agent is kept
//! and applied when the Agent rests (#3902), instead of being refused. These
//! run the request, the wait and the apply against a real Host. Its move into
//! Chat, kept the same way, is in `native_at_rest_chat_tests`: those need
//! the Chat runtime's programs too.

use super::native_account_recovery_tests::{
    Adopted, NativeRecovery, claude_at_a_limit, continue_after_reset_only, host, iso_now,
    latest_session, native_recovery_adopted, record_full_window, recovery_rows,
};
use super::*;
use crate::agent_runtime_transition_apply::{Look, Tried, try_at_rest_locked};
use dure_app::{
    AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestRowV1, AgentRuntimeAtRestStore,
    AgentRuntimeLaunchSelectionV1,
};
use hmux_client::{AgentCompaction, AgentRuntimeActivity, AgentRuntimeAttention, AgentTurnFailure};

pub(super) const SLEEPS: &str = "#!/bin/sh\nexec sleep 300\n";
pub(super) const MODEL: &str = "gpt-6-astra";
const CLAUDE_MODEL: &str = "claude-sonnet-5-5";

pub(super) struct Terminal {
    pub(super) hmux: RealHmux,
    pub(super) state: ServiceState,
    pub(super) agent_id: AgentIdV1,
    pub(super) source: WorkflowSessionGenerationV1,
}

/// A terminal Agent in the middle of a turn.
async fn working_terminal(key: &str, provider: &str) -> Terminal {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(root.path().join("codex-fixture"), provider);
    make_fixture_mutation_authority(&mut state);
    let hmux = RealHmux::install(root, &mut state);
    let agent_id = AgentIdV1::new(format!("{key}-agent")).unwrap();
    let source = launch(&state, &hmux, &format!("{key}-source")).await;
    bind_source(&state, &agent_id, &source).await;
    works(&hmux, &source);
    Terminal {
        hmux,
        state,
        agent_id,
        source,
    }
}

pub(super) fn works(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    state_reporter::report(
        hmux,
        source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
}

pub(super) fn rests(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    state_reporter::report(
        hmux,
        source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
}

pub(super) fn model(name: &str) -> AgentRuntimeLaunchSelectionV1 {
    AgentRuntimeLaunchSelectionV1 {
        model: Some(dure_app::AgentSpawnModelSelectionV1::parse(name).unwrap()),
        effort: None,
        permission_mode: None,
    }
}

fn effort(name: &str) -> AgentRuntimeLaunchSelectionV1 {
    AgentRuntimeLaunchSelectionV1 {
        model: None,
        effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse(name).unwrap()),
        permission_mode: None,
    }
}

/// A person's change of what `agent_id`, at selection revision 1, runs on.
pub(super) fn change(
    agent_id: &AgentIdV1,
    launch: Option<AgentRuntimeLaunchSelectionV1>,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: launch,
        target_provider_id: None,
    }
}

async fn transition(
    state: &ServiceState,
    attempt: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, attempt, "", Value::Null);
    request.operation = "agent_runtime.transition".into();
    request.expected.required_capabilities.clear();
    request.body = body;
    dispatch(state, &request).await
}

/// The request as a client sends it: the same body, and `atRest`.
pub(super) async fn ask(
    state: &ServiceState,
    attempt: &str,
    body: &agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
    at_rest: Value,
) -> Result<Value, BackendDispatchError> {
    let mut body = serde_json::to_value(body).unwrap();
    body["atRest"] = at_rest;
    transition(state, attempt, body).await
}

/// The same request without the field, as every client sends it today.
async fn plain(
    state: &ServiceState,
    attempt: &str,
    body: &agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
) -> Result<Value, BackendDispatchError> {
    transition(state, attempt, serde_json::to_value(body).unwrap()).await
}

/// What the loop does once a Host reading shows the Agent at rest.
pub(super) async fn look(state: &ServiceState, agent_id: &AgentIdV1) -> Tried {
    let _agent_guard = state.agent_operations.acquire(agent_id).await;
    try_at_rest_locked(state, agent_id, Look::AtRest).await
}

pub(super) async fn held(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Option<AgentRuntimeAtRestChangeV1> {
    state
        .store
        .agent_runtime_at_rest_row(agent_id)
        .await
        .unwrap()
        .and_then(AgentRuntimeAtRestRowV1::into_change)
}

pub(super) async fn projection(state: &ServiceState, agent_id: &AgentIdV1) -> Value {
    serde_json::to_value(
        agent_runtime_transition_apply::inspect_projection(
            state,
            agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap()
}

pub(super) async fn selection(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> AgentRuntimeSelectionV1 {
    state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap()
}

pub(super) async fn stop(state: &ServiceState, agent_id: &AgentIdV1, attempt: &str) {
    agent_runtime_close_apply::apply(
        state,
        attempt,
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_busy_agent_keeps_the_change_and_takes_it_once_at_rest() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-kept", SLEEPS).await;
    let original = hmux.session(&source);
    let body = change(&agent_id, Some(model(MODEL)));

    let waits = ask(&state, "kept", &body, json!({})).await.unwrap();
    assert_eq!(waits["reasonCode"], "agent_working", "{waits}");
    assert!(waits.get("receipt").is_none(), "{waits}");
    assert_eq!(waits["atRest"]["askedRevision"], 1);
    assert_eq!(waits["atRest"]["choice"], json!({"model": {"id": MODEL}}));
    // Nothing was stopped, and every client reads the same change.
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(
        projection(&state, &agent_id).await["atRest"],
        waits["atRest"]
    );
    // A lost answer is asked for again, and is the same answer.
    assert_eq!(ask(&state, "kept", &body, json!({})).await.unwrap(), waits);
    // The turn still runs: the change waits on.
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    assert_eq!(hmux.requests().len(), 1);

    rests(&hmux, &source);
    // A manual /compact between turns still holds off --when-idle.
    state_reporter::compaction(&hmux, &source, AgentCompaction::Started);
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    assert!(hmux.session(&source).same_generation(&original));
    state_reporter::compaction(&hmux, &source, AgentCompaction::Ended);
    assert_eq!(look(&state, &agent_id).await, Tried::Applied);
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert!(current.get("atRest").is_none(), "{current}");
    assert_eq!(current["receipt"]["selectionRevision"], 2);
    assert_eq!(current["receipt"]["providerConversationRef"], CONVERSATION);
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    RealHmux::assert_exited(&original).await;
    // Once: nothing waits any more, and nothing more starts.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "kept-close").await;
}

/// Starting an ended session again (#4047) is no use of a running one's rest:
/// the waiting change would restart it.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_start_of_an_ended_session_applies_no_waiting_change_to_one_that_runs() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-ended", SLEEPS).await;
    let wanted = change(&agent_id, Some(model(MODEL)));
    ask(&state, "ended-kept", &wanted, json!({})).await.unwrap();
    rests(&hmux, &source);
    let original = hmux.session(&source);
    let mut request = orchestration_backend_request(&state, "ended-asks", "", Value::Null);
    request.operation = "agent_runtime.hibernate".into();
    request.expected.required_capabilities.clear();
    request.body = json!({ "schemaVersion": 1, "agentId": agent_id,
        "expectedSourceRevision": 1, "wakeAfterStop": true,
        "endedConversation": { "id": CONVERSATION } });
    let refused = dispatch(&state, &request).await.unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_not_ended");
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(hmux.requests().len(), 1);
    assert!(
        held(&state, &agent_id).await.is_some(),
        "it goes on waiting"
    );
    stop(&state, &agent_id, "ended-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_request_without_the_field_is_refused_as_before_and_one_that_commits_ends_the_wait() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-plain", SLEEPS).await;
    let wanted = change(&agent_id, Some(model(MODEL)));
    // Today's answer, and nothing is kept for it.
    let refused = plain(&state, "plain-busy", &wanted).await.unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_busy", "{refused:?}");
    assert_eq!(held(&state, &agent_id).await, None);

    let waits = ask(&state, "plain-kept", &wanted, json!({})).await.unwrap();
    // A refused change leaves the waiting one as it is.
    let other = change(&agent_id, Some(effort("high")));
    let refused = plain(&state, "plain-still-busy", &other).await.unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_busy", "{refused:?}");
    assert_eq!(
        held(&state, &agent_id).await.unwrap().change_id,
        waits["atRest"]["changeId"]
    );

    // A person's change that commits is the newer word: the wait ends with
    // its commit, and its own values are the ones the Agent runs on.
    rests(&hmux, &source);
    let committed = plain(&state, "plain-commits", &other).await.unwrap();
    assert_eq!(committed["receipt"]["selectionRevision"], 2, "{committed}");
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    let current = selection(&state, &agent_id).await;
    assert_eq!(
        (current.model, current.effort),
        (None, effort("high").effort)
    );
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "plain-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn one_request_replaces_the_change_it_was_built_on_and_an_equal_target_removes_it() {
    let Terminal {
        hmux,
        state,
        agent_id,
        ..
    } = working_terminal("at-rest-replace", SLEEPS).await;
    let first = change(&agent_id, Some(model(MODEL)));
    let second = change(&agent_id, Some(effort("high")));
    let kept = ask(&state, "replace-first", &first, json!({}))
        .await
        .unwrap();
    let kept_id = kept["atRest"]["changeId"].clone();

    // Built on nothing, or on another change: someone else's is not
    // overwritten unseen.
    for built_on in [json!({}), json!({"replaces": "at-rest-0000"})] {
        let refused = ask(&state, "replace-unseen", &second, built_on)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "agent_runtime_transition_conflict");
    }
    assert_eq!(
        projection(&state, &agent_id).await["atRest"],
        kept["atRest"]
    );

    let replaced = ask(
        &state,
        "replace-second",
        &second,
        json!({"replaces": kept_id}),
    )
    .await
    .unwrap();
    assert_ne!(replaced["atRest"]["changeId"], kept_id);
    assert_eq!(
        replaced["atRest"]["choice"],
        json!({"effort": {"id": "high"}})
    );
    assert_eq!(
        projection(&state, &agent_id).await["atRest"],
        replaced["atRest"]
    );
    // The first request asked again reads the answer it got, and changes
    // nothing.
    assert_eq!(
        ask(&state, "replace-first", &first, json!({}))
            .await
            .unwrap(),
        kept
    );
    assert_eq!(
        projection(&state, &agent_id).await["atRest"],
        replaced["atRest"]
    );

    // What the Agent already runs on is the way to cancel.
    let same = change(&agent_id, None);
    let removed = ask(
        &state,
        "replace-remove",
        &same,
        json!({"replaces": replaced["atRest"]["changeId"]}),
    )
    .await
    .unwrap();
    assert_eq!(removed["receipt"]["selectionRevision"], 1, "{removed}");
    assert!(removed.get("atRest").is_none(), "{removed}");
    assert_eq!(held(&state, &agent_id).await, None);
    assert!(projection(&state, &agent_id).await.get("atRest").is_none());
    // Asked again, the request reads the answer it got.
    let again = ask(
        &state,
        "replace-remove",
        &same,
        json!({"replaces": replaced["atRest"]["changeId"]}),
    )
    .await
    .unwrap();
    assert_eq!(again["receipt"]["selectionRevision"], 1, "{again}");
    assert!(again.get("atRest").is_none(), "{again}");
    // The same request ID with another `atRest` is another request,
    // whether its first answer was that it waits or that nothing changed.
    for (attempt, body, other) in [
        ("replace-first", &first, json!({"withinMs": 1000})),
        ("replace-remove", &same, json!({})),
    ] {
        let reused = ask(&state, attempt, body, other).await.unwrap_err();
        assert_eq!(
            reused.code, "agent_runtime_transition_idempotency_conflict",
            "{attempt}: {reused:?}"
        );
    }
    assert_eq!(hmux.requests().len(), 1);
    stop(&state, &agent_id, "replace-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_stop_deletes_the_change_and_nothing_starts() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-stopped", SLEEPS).await;
    let original = hmux.session(&source);
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "stopped-kept", &body, json!({})).await.unwrap();

    // The Agent comes to rest, and its person stops it between the reading
    // that showed the rest and the look that would apply the change.
    rests(&hmux, &source);
    stop(&state, &agent_id, "stopped-close").await;
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    crate::agent_runtime_at_rest::round(&state, true).await;
    RealHmux::assert_exited(&original).await;
    assert_eq!(hmux.requests().len(), 1);
    assert_eq!(selection(&state, &agent_id).await.revision, 1);

    // A person who asks again starts the stopped Agent, as with any request,
    // and the same request sent again reads the answer it got.
    let started = ask(&state, "stopped-asked", &body, json!({}))
        .await
        .unwrap();
    assert_eq!(started["receipt"]["selectionRevision"], 2, "{started}");
    assert!(started.get("atRest").is_none(), "{started}");
    assert_eq!(hmux.requests().len(), 2);
    let again = ask(&state, "stopped-asked", &body, json!({}))
        .await
        .unwrap();
    assert_eq!(again["receipt"]["selectionRevision"], 2, "{again}");
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "stopped-close-again").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_removal_deletes_the_change() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-removed", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "removed-kept", &body, json!({})).await.unwrap();

    rests(&hmux, &source);
    crate::agent_runtime_remove_apply::apply(
        &state,
        "removed-remove",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    assert_eq!(hmux.requests().len(), 1);
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn an_agent_whose_provider_exited_is_not_started() {
    // A provider that exits by itself once it reads a line.
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-exited", "#!/bin/sh\nread -r _line\nexit 0\n").await;
    let body = change(&agent_id, Some(model(MODEL)));
    let waits = ask(&state, "exited-kept", &body, json!({})).await.unwrap();

    hmux_client::LocalSessionCatalog::new(&hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &source.session_id,
            Some(source.workspace_id.clone()),
        ))
        .unwrap()
        .send_input(b"\r".to_vec())
        .unwrap();
    for _ in 0..200 {
        if hmux.session(&source).lifecycle == hmux_client::SessionLifecycle::Exited {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        hmux.session(&source).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );

    // Nobody asked just now, so nothing starts it. The change stays to be
    // read, replaced or removed, until its deadline.
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    assert_eq!(hmux.requests().len(), 1);
    assert_eq!(
        projection(&state, &agent_id).await["atRest"],
        waits["atRest"]
    );
    assert_eq!(selection(&state, &agent_id).await.revision, 1);

    // The command that waits for it asks in its place, which is a person
    // asking now: that starts the Agent, and nothing waits any more (#2961).
    let replaces = json!({"replaces": waits["atRest"]["changeId"]});
    let started = ask(&state, "exited-asked", &body, replaces).await.unwrap();
    assert_eq!(started["receipt"]["selectionRevision"], 2, "{started}");
    assert_eq!(hmux.requests().len(), 2);
    assert_eq!(held(&state, &agent_id).await, None);
    stop(&state, &agent_id, "exited-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn prompts_scheduled_for_later_do_not_hold_the_change() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-scheduled", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "scheduled-kept", &body, json!({}))
        .await
        .unwrap();

    // The turn ended and only prompts the provider will submit later are
    // pending: an Agent that loops would otherwise never rest.
    state_reporter::report_only_scheduled_work(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Applied);
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(hmux.requests().len(), 2);
    // Its journal says the prompts ended with the session, which is what
    // the new session is told.
    let (_, key) = dure_app::agent_runtime_transition_identity(&format!(
        "{}:0",
        dure_app::agent_runtime_at_rest_change_id("scheduled-kept")
    ))
    .unwrap();
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(&key)
        .await
        .unwrap()
        .expect("the try's own journal");
    assert_eq!(journal.state, AgentRuntimeTransitionStateV1::Committed);
    assert!(journal.intent.pending_scheduled_prompts.is_some());
    stop(&state, &agent_id, "scheduled-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn only_a_model_an_effort_or_an_account_waits_and_its_target_is_checked_first() {
    let Terminal {
        hmux,
        state,
        agent_id,
        ..
    } = working_terminal("at-rest-refused", SLEEPS).await;
    // A wider permission mode never waits for the next rest.
    let wider = change(
        &agent_id,
        Some(AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: Some(dure_app::AgentSpawnPermissionModeV1::SkipPermissions),
        }),
    );
    let refused = ask(&state, "refused-mode", &wider, json!({}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_busy", "{refused:?}");

    // A change that could never apply is refused now, not at rest.
    let mut nobody = change(&agent_id, Some(model(MODEL)));
    nobody.target_execution_profile = Some(AgentExecutionProfileV1::CredentialReference {
        reference_id: "nobody".into(),
        credential_generation: Some("generation-1".into()),
    });
    let refused = ask(&state, "refused-account", &nobody, json!({}))
        .await
        .unwrap_err();
    assert_ne!(refused.code, "agent_runtime_source_busy", "{refused:?}");

    // It never ends work, it is built on what its person saw, and it waits
    // a day at most.
    let wanted = change(&agent_id, Some(model(MODEL)));
    let mut discards = wanted.clone();
    discards.source_stop_policy = dure_app::AgentRuntimeSourceStopPolicyV1::Discard;
    let mut unseen = wanted.clone();
    unseen.expected_source_revision = None;
    for (attempt, body, at_rest) in [
        ("refused-discard", &discards, json!({})),
        ("refused-unseen", &unseen, json!({})),
        ("refused-now", &wanted, json!({"withinMs": 0})),
        ("refused-long", &wanted, json!({"withinMs": 86_400_001})),
        ("refused-field", &wanted, json!({"keep": true})),
    ] {
        let refused = ask(&state, attempt, body, at_rest).await.unwrap_err();
        assert_eq!(
            refused.code, "agent_runtime_transition_request_invalid",
            "{attempt}: {refused:?}"
        );
    }
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(hmux.requests().len(), 1);
    stop(&state, &agent_id, "refused-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_change_whose_deadline_passed_does_not_apply() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-deadline", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    let waits = ask(&state, "deadline-kept", &body, json!({"withinMs": 1}))
        .await
        .unwrap();
    assert_eq!(
        waits["atRest"]["deadlineMs"].as_i64().unwrap(),
        waits["atRest"]["askedAtMs"].as_i64().unwrap() + 1
    );
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    rests(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    crate::agent_runtime_at_rest::round(&state, true).await;
    // It ended with its cause, and stays to be read.
    assert_eq!(
        projection(&state, &agent_id).await["atRest"]["cause"],
        "deadline_passed"
    );
    assert_eq!(selection(&state, &agent_id).await.revision, 1);
    assert_eq!(hmux.requests().len(), 1);
    stop(&state, &agent_id, "deadline-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_target_that_does_not_start_sends_the_agent_back_to_what_it_ran_on() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-back", SLEEPS).await;
    let original = hmux.session(&source);
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "back-kept", &body, json!({})).await.unwrap();

    rests(&hmux, &source);
    hmux.refuse_next_launch("qa_target_rejected");
    assert_eq!(look(&state, &agent_id).await, Tried::Ended);
    RealHmux::assert_exited(&original).await;
    // Nobody watched, so the Agent is not left stopped: it runs again on
    // what it ran on, and the change says why it ended.
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert!(current["atRest"]["cause"].is_string(), "{current}");
    let back = selection(&state, &agent_id).await;
    assert_eq!((back.model, back.effort), (None, None));
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(authority.binding.session_id, source.session_id);
    // The ended change is not tried again.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    let launches = hmux.requests().len();
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(hmux.requests().len(), launches);
    stop(&state, &agent_id, "back-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_backend_that_quit_before_the_way_back_still_sends_the_agent_back() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-back-late", SLEEPS).await;
    let original = hmux.session(&source);
    let body = change(&agent_id, Some(model(MODEL)));
    let waits = ask(&state, "late-kept", &body, json!({})).await.unwrap();

    // The source stops, the target's start is left open, and runtime
    // recovery then finds it refused: nothing looked at the change since.
    rests(&hmux, &source);
    hmux.defer_next_launch("qa_target_launch_deferred");
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    RealHmux::assert_exited(&original).await;
    hmux.refuse_next_launch("qa_target_rejected");
    let state = Arc::new(state);
    let (_, try_key) = held_try("late-kept");
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    let failed = eventually(async || {
        state
            .store
            .agent_runtime_transition_by_idempotency_key(&try_key)
            .await
            .unwrap()
            .is_some_and(|journal| journal.state == AgentRuntimeTransitionStateV1::RepairRequired)
    })
    .await;
    failed.expect("the target the try stopped its source for does not start");
    // That backend goes away. What it had written first: why the change
    // ended.
    recovery.abort();
    let _ = recovery.await;
    state
        .store
        .end_agent_runtime_at_rest_change(
            &agent_id,
            waits["atRest"]["changeId"].as_str().unwrap(),
            "qa_target_rejected",
        )
        .await
        .unwrap();

    // An ended change is not tried, but its Agent is not left stopped: the
    // next backend's first tick asks for the way back. That is a change like
    // any other, and runtime recovery finishes a start its Host was slow to
    // answer.
    crate::agent_runtime_at_rest::round(&state, true).await;
    let (_, back_key) = dure_app::agent_runtime_transition_identity(&format!(
        "{}:0:back",
        dure_app::agent_runtime_at_rest_change_id("late-kept")
    ))
    .unwrap();
    let asked = state
        .store
        .agent_runtime_transition_by_idempotency_key(&back_key)
        .await
        .unwrap();
    let current = projection(&state, &agent_id).await;
    assert!(asked.is_some(), "the way back is not asked for: {current}");
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    let runs = async || projection(&state, &agent_id).await["state"] == "stable";
    let back = eventually(runs).await;
    recovery.abort();
    let _ = recovery.await;
    let current = projection(&state, &agent_id).await;
    assert!(back.is_ok(), "the Agent does not run again: {current}");
    assert_eq!(current["atRest"]["cause"], "qa_target_rejected");
    let back = selection(&state, &agent_id).await;
    assert_eq!((back.model, back.effort), (None, None));
    // Once: the way back took the failed try's place.
    let launches = hmux.requests().len();
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    assert_eq!(hmux.requests().len(), launches);
    stop(&state, &agent_id, "late-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_try_a_backend_left_under_way_applies_once() {
    let Terminal {
        hmux,
        mut state,
        agent_id,
        source,
    } = working_terminal("at-rest-restart", SLEEPS).await;
    let original = hmux.session(&source);
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "restart-kept", &body, json!({})).await.unwrap();

    // The source stops, and the backend goes away before the target runs.
    rests(&hmux, &source);
    hmux.defer_next_launch("qa_target_launch_deferred");
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    RealHmux::assert_exited(&original).await;
    let launches = hmux.requests().len();

    // Another backend opens the same store. Its watch starts empty.
    state.store = Arc::new(
        SqliteDomainStore::open(hmux.root.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    state.at_rest = Default::default();
    // The try is under way: no look starts a second one.
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    assert_eq!(hmux.requests().len(), launches);

    // Runtime recovery finishes it, and its commit removes the change.
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    let committed = eventually(async || selection(&state, &agent_id).await.revision == 2).await;
    recovery.abort();
    let _ = recovery.await;
    committed.expect("recovery starts the target the try stopped its source for");
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(held(&state, &agent_id).await, None);
    // Not twice, and not as a change someone else made.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(hmux.requests().len(), launches + 1);
    assert!(projection(&state, &agent_id).await.get("atRest").is_none());
    stop(&state, &agent_id, "restart-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_restart_over_background_work_leaves_the_change_to_the_session_it_starts() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-over-work", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "over-work-kept", &body, json!({}))
        .await
        .unwrap();
    let restart = async |attempt: &str| {
        let mut request = orchestration_backend_request(&state, attempt, "", Value::Null);
        request.operation = "agent_runtime.hibernate".into();
        request.expected.required_capabilities.clear();
        request.body = json!({ "schemaVersion": 1, "agentId": agent_id,
            "expectedSourceRevision": 1, "wakeAfterStop": true, "stopBackgroundWork": true });
        dispatch(&state, &request).await
    };
    // It ends no running turn.
    let refused = restart("over-work-turn").await.unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_busy", "{refused:?}");
    assert_eq!(hmux.requests().len(), 1);

    // The turn ended and left work running, which holds the change.
    state_reporter::report_background_work(&hmux, &source, AgentRuntimeActivity::Waiting);
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    // The person agrees to end it: the change waits on through the restart,
    // and the session that starts takes it once it shows its rest (#2961).
    let restarted = restart("over-work-ended").await.unwrap();
    assert_eq!(restarted["state"], "stable", "{restarted}");
    assert_eq!(hmux.requests().len(), 2);
    assert!(held(&state, &agent_id).await.is_some());
    rests(&hmux, &latest_session(&hmux));
    assert_eq!(look(&state, &agent_id).await, Tried::Applied);
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(held(&state, &agent_id).await, None);
    stop(&state, &agent_id, "over-work-close").await;
}

/// A provider that keeps two servers and a stubborn one running in process
/// sessions of their own, as scripts started in the background. A later start
/// finds them started.
#[cfg(unix)]
const PROVIDER_WITH_SERVERS: &str = r#"#!/bin/sh
folder="${0%/*}"
if [ ! -f "$folder/servers.ready" ]; then
    own() { exec perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' "$@"; }
    own sleep 641 &
    echo "$!" > "$folder/named.pid"
    own sleep 642 &
    echo "$!" > "$folder/unnamed.pid"
    perl -MPOSIX -e 'POSIX::setsid(); $SIG{TERM} = "IGNORE"; exec @ARGV' sleep 643 &
    echo "$!" > "$folder/stubborn.pid"
    : > "$folder/servers.ready"
fi
exec sleep 300
"#;

/// The person reads the names, agrees to two of the three, and the real stop
/// of a real Host ends exactly those: one asked to end, one that ignores
/// that. An app that sends no list stops nothing, as before (#4681).
// It ends its provider's servers with Unix signals.
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_restart_stops_the_processes_it_named_and_no_other() {
    /// Ends the servers this test's provider started, also when it fails.
    struct Ends(Vec<hmux_client::ProcessDescriptor>);
    impl Drop for Ends {
        fn drop(&mut self) {
            for process in self.0.iter().filter(|one| runs(one)) {
                let pid = libc::pid_t::try_from(process.process_id).unwrap();
                // SAFETY: `kill` takes no pointers, and this test recorded the
                // server its own provider started, which still runs.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
    fn runs(process: &hmux_client::ProcessDescriptor) -> bool {
        matches!(
            hmux_client::probe_local_process_generation(process),
            Ok(hmux_client::LocalProcessGenerationStatus::Live)
        ) && !hebbian_process_sampler::process_has_ended(process.process_id)
    }

    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-named", PROVIDER_WITH_SERVERS).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !hmux.root.join("servers.ready").exists() {
        assert!(std::time::Instant::now() < deadline, "no servers");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let servers = Ends(
        ["named", "unnamed", "stubborn"]
            .map(|name| {
                let pid = std::fs::read_to_string(hmux.root.join(format!("{name}.pid"))).unwrap();
                hmux_client::exact_local_process_generation(pid.trim().parse().unwrap()).unwrap()
            })
            .into(),
    );
    let [named, unnamed, stubborn] = &servers.0[..] else {
        panic!("three servers")
    };
    let ask = async |operation: &str, attempt: &str, body: Value| {
        let mut request = orchestration_backend_request(&state, attempt, "", Value::Null);
        request.operation = operation.into();
        request.expected.required_capabilities.clear();
        request.body = body;
        dispatch(&state, &request).await.unwrap()
    };
    state_reporter::report_background_work(&hmux, &source, AgentRuntimeActivity::Waiting);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let list = loop {
        let answer = ask(
            "agent_runtime.at_rest.inspect",
            "named-read",
            json!({ "schemaVersion": 1, "agentId": agent_id }),
        )
        .await;
        // Until Perl runs what it was given, the program is Perl.
        let list = answer["backgroundProcesses"].as_array().cloned();
        if let Some(list) = list
            && list.len() == 3
            && list.iter().all(|one| one["program"] == "sleep")
        {
            break list;
        }
        assert!(std::time::Instant::now() < deadline, "{answer}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    let agreed: Vec<Value> = list
        .iter()
        .filter(|one| one["processId"] != unnamed.process_id)
        .map(|one| json!({ "processId": one["processId"], "startTime": one["startTime"] }))
        .collect();
    let original = hmux.session(&source);
    let restart = |revision: i64, list: Value| {
        let mut body = json!({ "schemaVersion": 1, "agentId": agent_id,
            "expectedSourceRevision": revision, "wakeAfterStop": true, "stopBackgroundWork": true });
        if !list.is_null() {
            body["stopProcesses"] = list;
        }
        body
    };
    let answer = ask(
        "agent_runtime.hibernate",
        "named-restart",
        restart(1, json!(agreed)),
    )
    .await;
    RealHmux::assert_exited(&original).await;
    assert_eq!(answer["state"], "stable", "{answer}");
    assert!(!runs(named) && !runs(stubborn), "{answer}");
    assert!(runs(unnamed), "it was not named: {answer}");
    let told = &answer["agreedProcesses"];
    let mut stopped: Vec<_> = told["stopped"].as_array().unwrap().clone();
    stopped.sort_by_key(|one| one["processId"].as_u64());
    let mut both = [named, stubborn].map(|one| one.process_id);
    both.sort_unstable();
    assert_eq!(
        stopped,
        both.map(|pid| json!({ "processId": pid, "program": "sleep" }))
    );
    assert_eq!(told["stillRunning"], json!([]), "{answer}");
    let notice = told["notice"].as_str().unwrap();
    let lives = format!("stopped none of them: sleep ({}). ", unnamed.process_id);
    assert!(notice.contains(&lives), "{notice}");

    // The request's replay stops nothing again and says the same.
    let replayed = ask(
        "agent_runtime.hibernate",
        "named-restart",
        restart(1, json!(agreed)),
    )
    .await;
    assert_eq!(replayed["agreedProcesses"]["stopped"], told["stopped"]);
    assert!(runs(unnamed));

    stop(&state, &agent_id, "named-close").await;
}

/// An app from before the list sends none, and the restart stops nothing.
// It ends its provider's server with a Unix signal.
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_restart_without_a_list_stops_no_process() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal(
        "at-rest-unnamed",
        "#!/bin/sh\nfolder=\"${0%/*}\"\nif [ ! -f \"$folder/server.pid\" ]; then\n    \
        perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' sleep 644 &\n    \
        echo \"$!\" > \"$folder/server.next\"\n    \
        mv \"$folder/server.next\" \"$folder/server.pid\"\nfi\nexec sleep 300\n",
    )
    .await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !hmux.root.join("server.pid").exists() {
        assert!(std::time::Instant::now() < deadline, "no server");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let server = std::fs::read_to_string(hmux.root.join("server.pid")).unwrap();
    let server: u32 = server.trim().parse().unwrap();
    state_reporter::report_background_work(&hmux, &source, AgentRuntimeActivity::Waiting);
    let original = hmux.session(&source);
    let mut request = orchestration_backend_request(&state, "unnamed-restart", "", Value::Null);
    request.operation = "agent_runtime.hibernate".into();
    request.expected.required_capabilities.clear();
    request.body = json!({ "schemaVersion": 1, "agentId": agent_id,
        "expectedSourceRevision": 1, "wakeAfterStop": true, "stopBackgroundWork": true });
    let answer = dispatch(&state, &request).await;
    RealHmux::assert_exited(&original).await;
    let ran = !hebbian_process_sampler::process_has_ended(server);
    if ran {
        // SAFETY: the server this test's provider started, which still runs.
        unsafe { libc::kill(libc::pid_t::try_from(server).unwrap(), libc::SIGKILL) };
    }
    assert!(ran, "nothing stops the server");
    let answer = answer.unwrap();
    assert_eq!(answer.get("agreedProcesses"), None, "{answer}");
    stop(&state, &agent_id, "unnamed-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn an_update_restart_lets_the_waiting_change_go_first() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-update", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "update-kept", &body, json!({})).await.unwrap();

    rests(&hmux, &source);
    let mut request = orchestration_backend_request(&state, "update-restart", "", Value::Null);
    request.operation = "agent_runtime.hibernate".into();
    request.expected.required_capabilities.clear();
    request.body = json!({ "schemaVersion": 1, "agentId": agent_id,
        "expectedSourceRevision": 1, "wakeAfterStop": true });
    let restarted = dispatch(&state, &request).await.unwrap();
    // One restart, not two: the Agent runs on the change, in one new
    // session, and that is the restart's answer.
    assert_eq!(restarted["state"], "stable", "{restarted}");
    assert_eq!(restarted["receipt"]["selectionRevision"], 2, "{restarted}");
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "update-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_held_prompt_waits_for_the_change_its_agent_keeps() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal("at-rest-prompt", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "prompt-kept", &body, json!({})).await.unwrap();
    // The Host pass lists the Agent with the session it runs in.
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    crate::host_pass::HostReader::wants(
        &mut state.at_rest.reader(),
        &state,
        &dure_app_sqlite::NativeTerminalAgentV1 {
            agent_id: agent_id.clone(),
            provider_id: selection(&state, &agent_id).await.provider_id,
            recovery_candidate: false,
            unfinished_attempt: false,
            reads_quota_groups: false,
        },
        Some(&authority),
    );

    // While the turn runs, the prompt's own checks decide.
    assert!(crate::agent_runtime_at_rest::before_prompt(&state, &source).await);
    assert_eq!(hmux.requests().len(), 1);
    // At rest the change goes first, and the prompt is not typed into the
    // session that just ended.
    rests(&hmux, &source);
    assert!(!crate::agent_runtime_at_rest::before_prompt(&state, &source).await);
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(hmux.requests().len(), 2);
    // Nothing waits any more: prompts go as before.
    assert!(crate::agent_runtime_at_rest::before_prompt(&state, &source).await);
    stop(&state, &agent_id, "prompt-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_row_that_cannot_be_read_does_not_stop_another_agents_change() {
    let Terminal {
        hmux,
        mut state,
        agent_id,
        source,
    } = working_terminal("at-rest-bad-row", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "bad-row-kept", &body, json!({})).await.unwrap();
    // Another Agent's row is one this build can't read: its change ID is
    // not one.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(hmux.root.join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_at_rest_changes (agent_id, change_id, asked_revision, \
         changes_account, changes_model, model, changes_effort, shares_conversations, \
         asked_at_ms, deadline_ms) \
         VALUES ('agent-unreadable', 'not a change ID', 1, 0, 1, 'sonnet', 0, 0, 1000, 61000)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let rows = state.store.agent_runtime_at_rest_changes().await.unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(
        rows.iter().filter(|row| row.is_err()).count(),
        1,
        "{rows:?}"
    );

    // Another backend opens the store. Its watch starts empty, and its
    // first tick finds the change that waits beside the unreadable row.
    state.at_rest = Default::default();
    crate::agent_runtime_at_rest::round(&state, true).await;
    // The Agent comes to rest, a Host pass reads that, and the loop's next
    // round applies its change.
    rests(&hmux, &source);
    let mut reader = state.at_rest.reader();
    crate::host_pass::HostPass::default()
        .read(
            &state,
            &mut [&mut reader as &mut dyn crate::host_pass::HostReader],
        )
        .await
        .expect("the Host pass reads the Agent's Host");
    crate::agent_runtime_at_rest::round(&state, false).await;
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "bad-row-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn at_its_limit_a_change_on_the_same_account_ends_no_work() {
    let claude = claude_at_a_limit("at-rest-limit", 60 * 60 * 1000).await;
    let (state, agent_id) = (&claude.state, &claude.agent_id);
    let original = claude.hmux.session(&claude.source);
    // The turn ended on its account's limit, which tells the Host nothing of
    // what it left: the session reads as stopped there whatever runs beside
    // it. The records name a shell the turn started that has not ended.
    claude.prepare_account().await;
    claude.write_records(&[
        json!({"type": "assistant", "sessionId": CONVERSATION, "timestamp": iso_now(),
            "message": {"id": "message-qa-1", "role": "assistant", "content": [{
                "type": "tool_use", "id": "tool-qa-1", "name": "Bash",
                "input": {"command": "sleep 600", "description": "Run the release checks",
                    "run_in_background": true}}]}}),
        json!({"type": "user", "sessionId": CONVERSATION, "timestamp": iso_now(),
            "message": {"role": "user", "content": [{"type": "tool_result",
                "tool_use_id": "tool-qa-1", "content": "ok"}]},
            "toolUseResult": {"backgroundTaskId": "shell-qa-1", "stdout": "", "stderr": "",
                "interrupted": false}}),
    ]);

    // Another model on the same account waits for the shell, as it would
    // away from the limit, and the try that finds it running starts nothing.
    let same_account = change(agent_id, Some(model(CLAUDE_MODEL)));
    let waits = ask(state, "limit-model", &same_account, json!({}))
        .await
        .unwrap();
    assert_eq!(waits["reasonCode"], "agent_background_work", "{waits}");
    assert!(waits.get("receipt").is_none(), "{waits}");
    assert!(waits["atRest"].get("goesOnFrom").is_none(), "{waits}");
    // Asked to go on from this limit, it keeps that too, and says so (#4621).
    let goes_on = ask(
        state,
        "limit-model-goes-on",
        &same_account,
        json!({"goesOn": true, "replaces": waits["atRest"]["changeId"]}),
    )
    .await
    .unwrap();
    let stop_id = stands_at(state, &claude.source).await;
    assert_eq!(goes_on["atRest"]["goesOnFrom"], stop_id, "{goes_on}");
    assert_eq!(
        held(state, agent_id).await.unwrap().goes_on_from,
        Some(stop_id.clone())
    );
    assert_eq!(look(state, agent_id).await, Tried::Waits);
    // Its person writes to it, it stops at the limit again, and then they edit
    // the change. The wish stays with the stop it was made at.
    works(&claude.hmux, &claude.source);
    state_reporter::report_turn_failure(
        &claude.hmux,
        &claude.source,
        Some(AgentTurnFailure::RateLimit),
    );
    assert_ne!(stands_at(state, &claude.source).await, stop_id);
    let edited = ask(
        state,
        "limit-model-edited",
        &same_account,
        json!({"replaces": goes_on["atRest"]["changeId"]}),
    )
    .await
    .unwrap();
    assert_eq!(edited["atRest"]["goesOnFrom"], stop_id, "{edited}");
    assert!(
        claude
            .hmux
            .session(&claude.source)
            .same_generation(&original)
    );
    assert_eq!(claude.hmux.requests().len(), 1);

    // The test ends at the wait. A launch on this fixture's account is
    // refused (`claude_settings_unavailable`), so the apply once the shell
    // ended is the subject of the Codex terminals above, and what the records
    // say of an ended shell is that of their own unit test.
    claude.remove_records();
    claude.close("at-rest-limit").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_try_that_found_its_agent_on_the_choice_ends_the_change_after_a_backend_quit() {
    let Terminal {
        hmux,
        state,
        agent_id,
        ..
    } = working_terminal("at-rest-chosen", SLEEPS).await;
    let body = change(&agent_id, Some(model(MODEL)));
    ask(&state, "chosen-kept", &body, json!({})).await.unwrap();

    // What a try that finds its Agent on the choice already writes: its
    // answer, and no journal. The backend quit before the row went.
    let (_, try_key) = held_try("chosen-kept");
    let source = selection(&state, &agent_id).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .record_agent_runtime_unchanged_request(
            &try_key,
            "the-fingerprint-of-the-try",
            &source,
            &dure_app::AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            None,
        )
        .await
        .unwrap();

    // The next look reads that answer: the change is over, and nothing
    // restarts.
    assert_eq!(look(&state, &agent_id).await, Tried::InPlace);
    assert_eq!(held(&state, &agent_id).await, None);
    assert!(projection(&state, &agent_id).await.get("atRest").is_none());
    assert_eq!(hmux.requests().len(), 1);
    stop(&state, &agent_id, "chosen-close").await;
}

/// The stop `source` stands at, by the ID a waiting change keeps of it.
async fn stands_at(state: &ServiceState, source: &WorkflowSessionGenerationV1) -> String {
    let shown = host(state, source).await;
    format!("{}:{}", shown.terminal_epoch, shown.attention_id().unwrap())
}

/// A terminal that stopped at its limit, with a change of its model that waits
/// and tells it to go on from that stop. What it is told is in the deliverer.
async fn keeps_going_on(key: &str) -> (Terminal, FakePromptDeliverer) {
    let mut terminal = working_terminal(key, SLEEPS).await;
    let prompts = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed]);
    terminal.state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let (state, agent_id) = (&terminal.state, &terminal.agent_id);
    let body = change(agent_id, Some(model(MODEL)));
    let waits = ask(state, "goes-on", &body, json!({"goesOn": true}))
        .await
        .unwrap();
    // It works: there is no stop to go on from yet.
    assert!(waits["atRest"].get("goesOnFrom").is_none(), "{waits}");
    let kept = held(state, agent_id).await.unwrap();
    state_reporter::report_turn_failure(
        &terminal.hmux,
        &terminal.source,
        Some(AgentTurnFailure::RateLimit),
    );
    let stop = stands_at(state, &terminal.source).await;
    state
        .store
        .put_agent_runtime_at_rest_change(&dure_app::AgentRuntimeAtRestPutV1 {
            replaces: Some(kept.change_id.clone()),
            change: AgentRuntimeAtRestChangeV1 {
                change_id: dure_app::agent_runtime_at_rest_change_id("goes-on-from"),
                goes_on_from: Some(stop),
                ..kept
            },
            fingerprint: "goes-on-from".into(),
            reason_code: "agent_background_work".into(),
        })
        .await
        .unwrap();
    (terminal, prompts)
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn an_agent_that_still_stands_at_its_limit_is_told_once_to_go_on_with_the_model() {
    let (terminal, prompts) = keeps_going_on("at-rest-goes-on").await;
    let (state, agent_id) = (&terminal.state, &terminal.agent_id);
    assert_eq!(look(state, agent_id).await, Tried::Applied);
    assert_eq!(selection(state, agent_id).await.model, model(MODEL).model);
    let told = prompts.requests();
    assert_eq!(told.len(), 1);
    assert_ne!(told[0].session, terminal.source);
    assert!(
        told[0].handoff.contains(
            "Dure restarted this conversation with another model, as requested; \
             continue where you left off."
        ),
        "{}",
        told[0].handoff
    );
    assert_eq!(look(state, agent_id).await, Tried::Nothing);
    assert_eq!(prompts.requests().len(), 1);
    stop(state, agent_id, "goes-on-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_change_its_person_applies_at_once_still_tells_the_agent_to_go_on() {
    // With the model it was asked with, also over the work that held it.
    let (terminal, prompts) = keeps_going_on("at-rest-applied-now").await;
    let (state, agent_id) = (&terminal.state, &terminal.agent_id);
    let mut now = change(agent_id, Some(model(MODEL)));
    now.source_stop_policy = dure_app::AgentRuntimeSourceStopPolicyV1::Discard;
    plain(state, "applied-now", &now).await.unwrap();
    assert_eq!(held(state, agent_id).await, None);
    assert_eq!(selection(state, agent_id).await.model, model(MODEL).model);
    assert_eq!(prompts.requests().len(), 1);
    stop(state, agent_id, "applied-now-close").await;

    // Another model is another choice.
    let (terminal, prompts) = keeps_going_on("at-rest-another-model").await;
    let (state, agent_id) = (&terminal.state, &terminal.agent_id);
    plain(
        state,
        "another-model",
        &change(agent_id, Some(effort("low"))),
    )
    .await
    .unwrap();
    assert_eq!(held(state, agent_id).await, None);
    assert_eq!(prompts.requests().len(), 0);
    stop(state, agent_id, "another-model-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn an_agent_that_worked_since_or_whose_change_was_taken_back_is_not_told_to_go_on() {
    // Its person wrote to it, and it stopped at the limit again.
    let (terminal, prompts) = keeps_going_on("at-rest-worked-since").await;
    let (state, agent_id) = (&terminal.state, &terminal.agent_id);
    works(&terminal.hmux, &terminal.source);
    state_reporter::report_turn_failure(
        &terminal.hmux,
        &terminal.source,
        Some(AgentTurnFailure::RateLimit),
    );
    assert_eq!(look(state, agent_id).await, Tried::Applied);
    assert_eq!(selection(state, agent_id).await.model, model(MODEL).model);
    assert_eq!(prompts.requests().len(), 0);
    stop(state, agent_id, "worked-since-close").await;

    let (terminal, prompts) = keeps_going_on("at-rest-taken-back").await;
    let (state, agent_id) = (&terminal.state, &terminal.agent_id);
    let kept = held(state, agent_id).await.unwrap().change_id;
    let source = selection(state, agent_id).await;
    let same = AgentRuntimeLaunchSelectionV1 {
        model: source.model.clone(),
        effort: source.effort.clone(),
        permission_mode: None,
    };
    ask(
        state,
        "taken-back",
        &change(agent_id, Some(same)),
        json!({"replaces": kept}),
    )
    .await
    .unwrap();
    assert_eq!(held(state, agent_id).await, None);
    assert_eq!(look(state, agent_id).await, Tried::Nothing);
    assert_eq!(selection(state, agent_id).await.model, source.model);
    assert_eq!(prompts.requests().len(), 0);
    assert_eq!(terminal.hmux.requests().len(), 1);
    stop(state, agent_id, "taken-back-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn at_its_limit_another_account_goes_at_once_and_replaces_the_change() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        ..
    } = native_recovery_adopted("at-rest-limit-account", Adopted::WithItsLogin).await;
    works(&hmux, &source);
    let mut same_account = change(&agent_id, Some(model(MODEL)));
    same_account.target_execution_profile = Some(accounts[0].execution_profile());
    let waits = ask(&state, "limit-model", &same_account, json!({}))
        .await
        .unwrap();
    assert_eq!(waits["reasonCode"], "agent_working", "{waits}");

    // The turn ends on the account's limit. Another account is the way past
    // it, as it always was (#2662): it goes over at once, and replaces the
    // change that waited.
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
    let mut other_account = change(&agent_id, None);
    other_account.target_execution_profile = Some(accounts[1].execution_profile());
    other_account.share_conversations = true;
    let moved = ask(
        &state,
        "limit-account",
        &other_account,
        json!({"replaces": waits["atRest"]["changeId"]}),
    )
    .await
    .unwrap();
    assert_eq!(moved["receipt"]["selectionRevision"], 2, "{moved}");
    assert_eq!(
        selection(&state, &agent_id).await.execution_profile,
        accounts[1].execution_profile()
    );
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "limit-close").await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_persons_account_choice_goes_before_recovery() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        ..
    } = native_recovery_adopted("at-rest-recovery", Adopted::WithItsLogin).await;
    works(&hmux, &source);
    let mut chosen = change(&agent_id, Some(model(MODEL)));
    chosen.target_execution_profile = Some(accounts[1].execution_profile());
    chosen.share_conversations = true;
    let waits = ask(&state, "recovery-kept", &chosen, json!({}))
        .await
        .unwrap();
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"account": {"id": "account-b"}, "model": {"id": MODEL}})
    );

    // The turn ends on the account's limit. Recovery would move the Agent
    // by itself; what the person chose goes first, in one restart.
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
    let hold = agent_recovery::advance(&state, &agent_id).await.unwrap();
    let current = selection(&state, &agent_id).await;
    let shown = projection(&state, &agent_id).await;
    let (try_operation, _) = held_try("recovery-kept");
    assert_eq!(
        current.selected_by_operation_id,
        Some(try_operation),
        "{hold:?}: {shown}"
    );
    assert_eq!(current.revision, 2);
    assert_eq!(current.execution_profile, accounts[1].execution_profile());
    assert_eq!(current.model, model(MODEL).model);
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(hmux.requests().len(), 2);
    // Recovery finds the Agent moved by its person, and moves it no further.
    assert!(!hold.owns(), "{hold:?}: {shown}");
    stop(&state, &agent_id, "recovery-close").await;
}

/// Recovery waits for the limit's reset; its person changes the model now.
/// The wait ends with the terminal it was for, so nothing tells the Agent to
/// go on a second time at the reset (#4621).
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_change_of_model_ends_the_wait_for_the_reset() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        prompts,
        ..
    } = native_recovery_adopted("at-rest-reset-wait", Adopted::WithItsLogin).await;
    continue_after_reset_only(&state, "at-rest-reset-wait").await;
    record_full_window(&state, (now_ms().unwrap() / 1000 + 60 * 60) * 1000);
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    let hold = agent_recovery::advance(&state, &agent_id).await.unwrap();
    assert!(
        matches!(hold, agent_recovery::AgentRecoveryHoldV1::WaitsUntil(_)),
        "{hold:?}"
    );
    assert_eq!(recovery_rows(&state, &agent_id).await, 1);

    let changed = ask(
        &state,
        "reset-wait-model",
        &change(&agent_id, Some(model(MODEL))),
        json!({"goesOn": true}),
    )
    .await
    .unwrap();
    assert!(changed.get("receipt").is_some(), "{changed}");
    assert_eq!(selection(&state, &agent_id).await.model, model(MODEL).model);
    assert_eq!(hmux.requests().len(), 2);

    let hold = agent_recovery::advance(&state, &agent_id).await.unwrap();
    assert!(!hold.owns(), "{hold:?}");
    assert_eq!(recovery_rows(&state, &agent_id).await, 0);
    assert!(prompts.requests().is_empty());
    stop(&state, &agent_id, "reset-wait-close").await;
}

/// After a resume a runtime's login is known by its account alone, and
/// every request for its Agent names that account again, to claim the
/// login. Nothing waits for that: the change keeps what its person chose,
/// and the request without it removes the change.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn naming_the_login_an_agent_runs_on_keeps_only_what_its_person_chose() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        ..
    } = native_recovery_adopted("at-rest-own-login", Adopted::ByItsIdAlone).await;
    works(&hmux, &source);
    let original = hmux.session(&source);
    let mut wanted = change(&agent_id, Some(model(MODEL)));
    wanted.target_execution_profile = Some(accounts[0].execution_profile());
    let waits = ask(&state, "own-login-kept", &wanted, json!({}))
        .await
        .unwrap();
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"model": {"id": MODEL}}),
        "{waits}"
    );

    // The model is taken out again: the request names the login alone,
    // which leaves nothing to wait for and restarts nothing.
    let mut nothing = change(&agent_id, None);
    nothing.target_execution_profile = Some(accounts[0].execution_profile());
    let removed = ask(
        &state,
        "own-login-removed",
        &nothing,
        json!({"replaces": waits["atRest"]["changeId"]}),
    )
    .await
    .unwrap();
    assert!(removed.get("atRest").is_none(), "{removed}");
    assert_eq!(removed["receipt"]["selectionRevision"], 1, "{removed}");
    assert_eq!(held(&state, &agent_id).await, None);
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(hmux.requests().len(), 1);

    // What was chosen applies at rest, on the login the Agent runs on. The
    // request that applies it claims that login, as a person's would.
    ask(&state, "own-login-again", &wanted, json!({}))
        .await
        .unwrap();
    rests(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Applied);
    let current = selection(&state, &agent_id).await;
    assert_eq!(current.revision, 2);
    assert_eq!(current.execution_profile, accounts[0].execution_profile());
    assert_eq!(current.model, model(MODEL).model);
    assert_eq!(held(&state, &agent_id).await, None);
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "own-login-close").await;
}

/// An Agent adopted by its login's ID alone goes back too (#3902). The way
/// back names that login with the generation it has now, as the request
/// that applied the change did: no successor starts on a login nobody
/// claimed.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_target_that_does_not_start_sends_an_agent_on_an_unclaimed_login_back() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        ..
    } = native_recovery_adopted("at-rest-back-unclaimed", Adopted::ByItsIdAlone).await;
    works(&hmux, &source);
    let original = hmux.session(&source);
    let mut wanted = change(&agent_id, Some(model(MODEL)));
    wanted.target_execution_profile = Some(accounts[0].execution_profile());
    ask(&state, "unclaimed-back-kept", &wanted, json!({}))
        .await
        .unwrap();

    rests(&hmux, &source);
    hmux.refuse_next_launch("qa_target_rejected");
    assert_eq!(look(&state, &agent_id).await, Tried::Ended);
    RealHmux::assert_exited(&original).await;
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert!(current["atRest"]["cause"].is_string(), "{current}");
    let back = selection(&state, &agent_id).await;
    assert_eq!(back.execution_profile, accounts[0].execution_profile());
    assert_eq!((back.model, back.effort), (None, None));
    // The ended change is not tried again.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    stop(&state, &agent_id, "unclaimed-back-close").await;
}

/// A change that chose no account runs on the login its Agent has. For an
/// Agent known by that login's ID alone the account must still be registered
/// to start again (#3902): once its person forgot it the change can never
/// apply, so it ends at the Agent's rest with that cause instead of waiting
/// out its day. Nothing is stopped for it.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_change_on_a_login_its_person_forgot_ends_with_that_cause() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        ..
    } = native_recovery_adopted("at-rest-forgotten-login", Adopted::ByItsIdAlone).await;
    works(&hmux, &source);
    let original = hmux.session(&source);
    let waits = ask(
        &state,
        "forgotten-login-kept",
        &change(&agent_id, Some(model(MODEL))),
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"model": {"id": MODEL}}),
        "{waits}"
    );
    let forgotten = state
        .credential_profiles
        .forget(
            crate::provider_credential_profile::ForgetProviderCredentialProfileBodyV1 {
                schema_version: dure_app::PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: accounts[0].profile.provider_id.as_str().into(),
                reference_id: accounts[0].profile.reference_id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(forgotten.registered);

    rests(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Ended);
    let current = projection(&state, &agent_id).await;
    assert_eq!(
        current["atRest"]["cause"], "provider_credential_profile_unavailable",
        "{current}"
    );
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(hmux.requests().len(), 1);
    // The ended change is not tried again.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    stop(&state, &agent_id, "forgotten-login-close").await;
}

/// The identity of the first try of the change `attempt` asked for.
fn held_try(attempt: &str) -> (OperationIdV1, String) {
    dure_app::agent_runtime_transition_identity(&format!(
        "{}:0",
        dure_app::agent_runtime_at_rest_change_id(attempt)
    ))
    .unwrap()
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-at-rest"]
async fn a_real_host_nudges_the_pass_on_attach_and_when_a_turn_finishes() {
    use crate::host_pass::{HostPass, HostReader, HostReading, Nudges};
    struct Turns(tokio::sync::mpsc::UnboundedSender<bool>);
    impl HostReader for Turns {
        fn widens(&mut self, _: &ServiceState) -> bool {
            true
        }
        fn wants(
            &mut self,
            _: &ServiceState,
            _: &dure_app_sqlite::NativeTerminalAgentV1,
            _: Option<&dure_app::AgentCheckpointBindingAuthorityV1>,
        ) -> bool {
            true
        }
        fn read(&mut self, _: &ServiceState, reading: &HostReading) {
            self.0.send(reading.runtime.is_turn_running()).unwrap();
        }
        fn finish(&mut self, _: bool) {}
        fn reads_between(&mut self, _: &ServiceState, between: crate::host_pass::Between) -> bool {
            between == crate::host_pass::Between::Nudged
        }
    }
    let Terminal {
        hmux,
        state,
        source,
        ..
    } = working_terminal("host-pass", SLEEPS).await;
    let (sent, mut reads) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = Turns(sent);
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let mut readers = [&mut reader as &mut dyn HostReader];
    tokio::select! {
        () = pass.keep_reading(&state, &mut readers, &nudges) => unreachable!(),
        result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            assert_eq!(reads.recv().await, Some(true)); // Listing.
            assert_eq!(reads.recv().await, Some(true)); // Subscription seed.
            rests(&hmux, &source);
            while reads.recv().await.expect("turn state") {}
        }) => result.expect("a turn should not wait for the next pass"),
    }
}
