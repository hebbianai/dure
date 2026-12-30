//! A move to another provider that waits until the Agent's turn ends (#2857).

use std::sync::atomic::Ordering;

use dure_app::{
    AgentExecutionProfileV1, AgentQueuedTurnStore as _, AgentRuntimeAtRestChangeV1,
    AgentRuntimeAtRestPutV1, AgentRuntimeAtRestRowV1, AgentRuntimeAtRestStore as _,
    AgentRuntimeTransitionStore as _, AgentTimelineStore as _, ProviderIdV1,
    ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
};
use serde_json::{Value, json};

use super::{AgentRuntimeTransitionApplyBodyV1, Look, Tried, apply, try_at_rest_locked};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::service_fixture::make_fixture_mutation_authority;
use crate::workflow_tests::provider_move_tests::{
    Fixture, agent, answer, fixture, folder_questions, go_on_with_codex, personal,
    selected_provider, stopped_at_a_limit_with_codex_allowed, the_person_asked, try_answer,
};
use crate::{BackendDispatchError, ServiceState, now_ms};

/// A Claude Chat in the middle of a turn, with a Codex login beside it.
async fn working() -> Fixture {
    let fixture = started().await;
    the_person_asked(&fixture.state, "Export as CSV.").await;
    fixture
}

/// The same before Claude told what its person asked.
async fn started() -> Fixture {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    turn(&fixture, true);
    fixture
}

/// The Agent's turn runs, or has ended with nothing left.
fn turn(fixture: &Fixture, working: bool) {
    *fixture.claude.activity.lock().unwrap() = Some(AgentActivityEvidence {
        working,
        background_work: Some(false),
        ..Default::default()
    });
}

async fn ask(
    state: &ServiceState,
    key: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    at_rest: Value,
) -> Result<Value, BackendDispatchError> {
    let mut raw = serde_json::to_value(body).unwrap();
    raw["atRest"] = at_rest;
    super::ask_at_rest(state, key, &raw).await
}

/// The move is asked for the end of the turn, and waits.
async fn asked(fixture: &Fixture) {
    let body = go_on_with_codex(&fixture.codex_login);
    let answer = ask(&fixture.state, "when-idle", body, json!({}))
        .await
        .unwrap();
    assert_eq!(answer["reasonCode"], "agent_working", "{answer}");
    assert_eq!(
        answer["atRest"]["choice"],
        json!({ "moveTo": { "providerId": "codex", "account": { "id": "codex-work" } } })
    );
}

async fn held(state: &ServiceState) -> Option<AgentRuntimeAtRestChangeV1> {
    let row = state.store.agent_runtime_at_rest_row(&agent()).await;
    row.unwrap().and_then(AgentRuntimeAtRestRowV1::into_change)
}

async fn look(state: &ServiceState) -> Tried {
    let _guard = state.agent_operations.acquire(&agent()).await;
    try_at_rest_locked(state, &agent(), Look::AtRest).await
}

fn untouched(fixture: &Fixture) {
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
    assert!(fixture.codex.opens.lock().unwrap().is_empty());
}

/// A message its person sent while the Agent worked.
async fn person_sends(state: &ServiceState, id: &str) {
    let chat = state.store.agent_interaction_for_agent(&agent()).await;
    let chat = chat.unwrap().unwrap();
    let sent: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "interactionSessionId": chat.interaction_session_id,
        "runtime": chat.runtime,
        "turnId": format!("turn-{id}"),
        "clientMessageId": id,
        "input": format!("What {id} wrote."),
        "requestedAtMs": now_ms().unwrap(),
    }))
    .unwrap();
    let person = Some(dure_app::AgentInputOriginV1::Person);
    let queued = state.store.enqueue_agent_turn(&sent, person).await;
    queued.unwrap();
}

/// What waits in the Chat, in its order: the handover, or a message's ID.
async fn waiting(state: &ServiceState) -> Vec<String> {
    let chat = state.store.agent_interaction_for_agent(&agent()).await;
    let session = chat.unwrap().unwrap().interaction_session_id;
    let queued = state.store.read_queued_agent_turns(&session, 0).await;
    let inputs = queued.unwrap().inputs.into_iter();
    inputs
        .map(|input| match input.notice {
            Some(_) => "handover".to_owned(),
            None => input.client_message_id.to_string(),
        })
        .collect()
}

/// The turn goes on, and at its end the Agent moves once: its handover goes
/// first, then what its person sent meanwhile.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_waits_until_the_turn_ends() {
    let fixture = working().await;
    let state = &fixture.state;
    asked(&fixture).await;
    person_sends(state, "person-1").await;
    assert_eq!(look(state).await, Tried::Waits);
    assert_eq!(selected_provider(state).await, "claude");
    untouched(&fixture);

    turn(&fixture, false);
    assert_eq!(look(state).await, Tried::Applied);
    assert_eq!(selected_provider(state).await, "codex");
    assert_eq!(held(state).await, None);
    assert_eq!(waiting(state).await, ["handover", "person-1"]);
    assert_eq!(look(state).await, Tried::Nothing);
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
}

/// It picks a login alone: the row holds nothing else beside it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_that_waits_picks_no_model() {
    let fixture = working().await;
    let body = AgentRuntimeTransitionApplyBodyV1 {
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-6-astra").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        ..go_on_with_codex(&fixture.codex_login)
    };
    let refused = ask(&fixture.state, "with-a-model", body, json!({})).await;
    assert_eq!(
        refused.unwrap_err().code,
        "agent_runtime_transition_request_invalid"
    );
    assert_eq!(held(&fixture.state).await, None);
}

/// What says no when the turn ends is about the target: the change ends with
/// that reason instead of trying again for a day, and the Agent stays.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_refused_when_the_turn_ends_is_over_and_says_why() {
    for (case, cause) in [
        ("group", "agent_runtime_transition_request_invalid"),
        ("limit", "agent_runtime_wake_at_limit"),
        ("folder", crate::folder_questions::WAITING),
        ("login", "provider_credential_profile_unavailable"),
    ] {
        let fixture = working().await;
        let state = &fixture.state;
        asked(&fixture).await;
        let AgentExecutionProfileV1::CredentialReference { reference_id, .. } =
            &fixture.codex_login
        else {
            panic!("a login of its own");
        };
        match case {
            "group" => {
                let policy = ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: ProviderIdV1::new("codex").unwrap(),
                    expected_revision: 0,
                    idempotency_key: "group".into(),
                    enabled: true,
                    accounts: Vec::new(),
                    continue_after_reset: false,
                    groups: vec![ProviderRecoveryGroupV1 {
                        name: "Client X".into(),
                        accounts: vec![reference_id.clone(), "codex-backup".into()],
                    }],
                    go_on_with: None,
                    terminals_go_on_with: None,
                };
                let put = state.store.put_provider_recovery_policy(&policy, 10).await;
                put.unwrap();
            }
            "limit" => {
                let now_s = now_ms().unwrap() / 1000;
                let read = json!({ "schemaVersion": 1, "snapshots": [{
                    "credentialId": "codex-work", "capturedAt": now_s, "attemptedAt": now_s,
                    "error": null, "rateLimits": [{ "limitId": "codex", "usedPercent": 100.0,
                        "resetsAt": now_s + 3_600, "usedPercentWeekly": 40.0,
                        "weeklyResetsAt": now_s + 72 * 3_600 }] }] });
                let snapshots = fixture.root.path().join("codex-usage-snapshots.json");
                std::fs::write(snapshots, read.to_string()).unwrap();
            }
            "folder" => fixture.trust.given.store(false, Ordering::SeqCst),
            _ => {
                let forgotten =
                    crate::provider_credential_profile::ForgetProviderCredentialProfileBodyV1 {
                        schema_version: 1,
                        provider_id: "codex".into(),
                        reference_id: reference_id.clone(),
                    };
                state.credential_profiles.forget(forgotten).await.unwrap();
            }
        }
        turn(&fixture, false);
        assert_eq!(look(state).await, Tried::Ended, "{case}");
        let ended = held(state).await.unwrap();
        assert_eq!(ended.cause.as_deref(), Some(cause), "{case}");
        // Its person was asked at the press: nobody is asked now.
        assert!(folder_questions(state).await.is_empty(), "{case}");
        assert_eq!(selected_provider(state).await, "claude", "{case}");
        untouched(&fixture);
        assert_eq!(look(state).await, Tried::Nothing, "{case}");
    }
}

/// The folder question comes at the press, while its person is there, and
/// holds the move alone until it is answered.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_that_waits_asks_about_the_folder_at_the_press() {
    let fixture = working().await;
    let state = &fixture.state;
    fixture.trust.given.store(false, Ordering::SeqCst);
    let body = go_on_with_codex(&fixture.codex_login);
    let refused = ask(state, "when-idle", body, json!({})).await.unwrap_err();
    assert_eq!(refused.code, crate::folder_questions::WAITING);
    let question = folder_questions(state).await.remove(0);
    assert_eq!(held(state).await, None);
    untouched(&fixture);

    // Trusted while the turn still runs, the move waits for its end.
    fixture.trust.given.store(true, Ordering::SeqCst);
    assert_eq!(answer(state, &question, "go_on").await, "completed");
    assert!(folder_questions(state).await.is_empty());
    let kept = held(state).await.unwrap();
    assert_eq!(kept.choice.move_to.unwrap().provider_id.as_str(), "codex");
    untouched(&fixture);
    turn(&fixture, false);
    assert_eq!(look(state).await, Tried::Applied);
    assert_eq!(selected_provider(state).await, "codex");
}

/// While the question about a move stands, the change it is to replace doesn't
/// apply. Without the move it does.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_that_asks_holds_the_choice_it_replaces() {
    for now in [false, true] {
        let fixture = working().await;
        let state = &fixture.state;
        asked(&fixture).await;
        let first = held(state).await.unwrap().change_id;
        fixture.trust.given.store(false, Ordering::SeqCst);
        let body = go_on_with_codex(&fixture.codex_login);
        let again = if now {
            turn(&fixture, false);
            apply(state, "again", body).await.map(|_| ())
        } else {
            let again = ask(state, "again", body, json!({ "replaces": first })).await;
            turn(&fixture, false);
            again.map(|_| ())
        };
        assert_eq!(again.unwrap_err().code, crate::folder_questions::WAITING);
        let question = folder_questions(state).await.remove(0);

        fixture.trust.given.store(true, Ordering::SeqCst);
        assert_eq!(look(state).await, Tried::Waits, "now: {now}");
        untouched(&fixture);
        assert_eq!(folder_questions(state).await.len(), 1);

        assert_eq!(answer(state, &question, "end").await, "ended");
        assert_eq!(look(state).await, Tried::Applied, "now: {now}");
        assert_eq!(selected_provider(state).await, "codex");
    }
}

/// What can't be read when the turn ends says nothing of the target: the move
/// waits for the next look.
#[tokio::test]
#[cfg(unix)]
async fn a_move_waits_on_while_the_projects_accounts_cannot_be_read() {
    let fixture = working().await;
    let state = &fixture.state;
    asked(&fixture).await;
    turn(&fixture, false);
    let accounts = dure_provider_profile::project_accounts_dir(&state.home);
    std::fs::write(&accounts, "not a folder").unwrap();
    assert_eq!(look(state).await, Tried::Waits);
    assert!(held(state).await.unwrap().cause.is_none());
    untouched(&fixture);
    std::fs::remove_file(&accounts).unwrap();
    assert_eq!(look(state).await, Tried::Applied);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_waits_on_while_its_login_cannot_be_read() {
    let fixture = working().await;
    let state = &fixture.state;
    asked(&fixture).await;
    turn(&fixture, false);
    crate::service_fixture::sql(
        &state.store,
        "ALTER TABLE provider_credential_profiles RENAME TO unreadable_profiles",
    )
    .await;
    assert_eq!(look(state).await, Tried::Waits);
    assert!(held(state).await.unwrap().cause.is_none());
    untouched(&fixture);
    crate::service_fixture::sql(
        &state.store,
        "ALTER TABLE unreadable_profiles RENAME TO provider_credential_profiles",
    )
    .await;
    assert_eq!(look(state).await, Tried::Applied);
}

/// Its person chose something else, or took that back, while the question
/// stood: an answer given then moves nothing.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn an_answer_after_another_choice_moves_nothing() {
    let fixture = working().await;
    let state = &fixture.state;
    fixture.trust.given.store(false, Ordering::SeqCst);
    let body = go_on_with_codex(&fixture.codex_login);
    ask(state, "when-idle", body, json!({})).await.unwrap_err();
    let question = folder_questions(state).await.remove(0);
    let another = AgentRuntimeTransitionApplyBodyV1 {
        target_provider_id: None,
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("claude-sonnet-5-5").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        ..go_on_with_codex(&fixture.codex_login)
    };
    ask(state, "another-model", another, json!({}))
        .await
        .unwrap();
    assert!(folder_questions(state).await.is_empty());
    fixture.trust.given.store(true, Ordering::SeqCst);
    let late = try_answer(state, &question, "go_on").await.unwrap_err();
    assert_eq!(late.code, "agent_spawn_operation_not_found");
    assert!(held(state).await.unwrap().choice.move_to.is_none());
    untouched(&fixture);
}

/// The turn ends at a limit while the move waits: the Agent moves once, as
/// its person chose, and recovery makes no move of its own.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn at_a_limit_the_move_that_waits_goes_before_recovery() {
    let fixture = started().await;
    asked(&fixture).await;
    stopped_at_a_limit_with_codex_allowed(&fixture, None, Vec::new()).await;
    turn(&fixture, false);
    let state = &fixture.state;
    for _ in 0..2 {
        crate::agent_recovery::advance(state, &agent())
            .await
            .unwrap();
    }
    assert_eq!(selected_provider(state).await, "codex");
    assert_eq!(held(state).await, None);
    let moves = crate::agent_recovery::agent_recovery_moves(state, &agent()).await;
    assert!(moves.unwrap().is_empty());
    assert_eq!(waiting(state).await, ["handover"]);
    assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
    // The handover says what stopped the work, as after a press at the limit.
    let selection = state.store.agent_runtime_selection(&agent()).await;
    let moved_by = selection
        .unwrap()
        .unwrap()
        .selected_by_operation_id
        .unwrap();
    let last = state.store.agent_runtime_transition(&moved_by).await;
    assert_eq!(
        last.unwrap().unwrap().intent.continues_turn_stopped_by,
        Some(dure_app::AgentTurnFailureReasonV1::UsageLimit)
    );
}

/// The Agent is on that provider already: the change is over, and nothing
/// starts again.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_to_where_the_agent_is_already_is_over() {
    let fixture = working().await;
    let state = &fixture.state;
    asked(&fixture).await;
    let change = held(state).await.unwrap();
    turn(&fixture, false);
    apply(state, "now", go_on_with_codex(&fixture.codex_login))
        .await
        .unwrap();
    assert_eq!(held(state).await, None);
    // As a backend that quit between the two leaves it.
    let selection = state.store.agent_runtime_selection(&agent()).await;
    let left = AgentRuntimeAtRestPutV1 {
        change: AgentRuntimeAtRestChangeV1 {
            change_id: dure_app::agent_runtime_at_rest_change_id("left"),
            asked_revision: selection.unwrap().unwrap().revision,
            ..change
        },
        fingerprint: "a".repeat(64),
        reason_code: "agent_working".into(),
        replaces: None,
    };
    let put = state.store.put_agent_runtime_at_rest_change(&left).await;
    put.unwrap();
    assert_eq!(look(state).await, Tried::InPlace);
    assert_eq!(held(state).await, None);
    assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
    assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 0);
}

/// The other provider doesn't start: the Agent goes back by itself, and what
/// waited is still there in its order.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_target_that_does_not_start_sends_the_chat_back() {
    let fixture = working().await;
    let state = &fixture.state;
    asked(&fixture).await;
    person_sends(state, "person-1").await;
    person_sends(state, "person-2").await;
    let codex = &fixture.codex;
    codex.fail_once_published.store(true, Ordering::SeqCst);
    codex.fails_with_proof.store(true, Ordering::SeqCst);
    turn(&fixture, false);
    assert_eq!(look(state).await, Tried::Ended);
    assert_eq!(selected_provider(state).await, "claude");
    let chat = state.store.agent_interaction_for_agent(&agent()).await;
    assert_eq!(chat.unwrap().unwrap().provider_id.as_str(), "claude");
    assert_eq!(waiting(state).await, ["person-1", "person-2"]);
    assert!(held(state).await.unwrap().cause.is_some());
    assert_eq!(look(state).await, Tried::Nothing);
    assert_eq!(codex.opens.lock().unwrap().len(), 1);
}
