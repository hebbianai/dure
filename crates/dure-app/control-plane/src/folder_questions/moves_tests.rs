//! A move to another provider that waits for the folder question.

use std::path::Path;
use std::sync::{Arc, atomic::Ordering};

use dure_app::{AgentTimelineItemBodyV1, ProviderIdV1};
use serde_json::json;

use crate::service_fixture::make_fixture_mutation_authority;
use crate::workflow_tests::provider_move_tests::{
    agent, answer, fixture, folder_questions, go_on_with_codex, personal, record_in_claude,
    selected_provider, sql, stopped_at_a_limit_with_codex_allowed, try_answer,
};
use crate::{agent_runtime_close_apply, agent_runtime_transition_apply, now_ms};

/// Trust in the folder given to Claude is none for Codex: the move asks what a
/// new Codex agent there would ask, before it stops anything, and goes on by
/// itself with the answer.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_asks_whether_the_other_provider_may_trust_the_folder() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    let state = &fixture.state;
    let unmoved = async || {
        assert_eq!(selected_provider(state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
        assert!(fixture.codex.opens.lock().unwrap().is_empty());
    };
    let ask = async |key: &str| {
        let body = go_on_with_codex(&fixture.codex_login);
        agent_runtime_transition_apply::apply(state, key, body).await
    };
    fixture.trust.given.store(false, Ordering::SeqCst);

    // Where no answer can be written there is nothing to ask.
    fixture.trust.kept.store(false, Ordering::SeqCst);
    let refused = ask("move-unread").await.unwrap_err();
    assert_eq!(
        refused.code, "agent_runtime_transition_request_invalid",
        "{refused:?}"
    );
    assert!(folder_questions(state).await.is_empty());
    unmoved().await;
    fixture.trust.kept.store(true, Ordering::SeqCst);

    for declined in [true, false] {
        let refused = ask("move-to-codex").await.unwrap_err();
        assert_eq!(refused.code, crate::folder_questions::WAITING);
        // Asked again, it is the same question.
        ask("move-again").await.unwrap_err();
        unmoved().await;
        let asked = folder_questions(state).await;
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0]["providerId"], "codex");
        assert_eq!(asked[0]["account"], "codex-work");
        assert_eq!(asked[0]["agentId"], "coordinator-1");
        assert_eq!(asked[0]["moves"], true);
        assert!(Path::new(asked[0]["folder"].as_str().unwrap()).is_dir());
        // A backend that starts anew still asks it.
        crate::folder_questions::forget_ended(state).await.unwrap();
        assert_eq!(folder_questions(state).await, asked);
        // It stays awake meanwhile, where Trust moves it from.
        let rest = agent_runtime_transition_apply::deferred::idle::lock_restable_source;
        let held = rest(state, &agent()).await.map(|_| ());
        assert_eq!(held, Err("runtime_idle_waits_for_answer".to_owned()));
        if declined {
            assert_eq!(answer(state, &asked[0], "end").await, "ended");
            unmoved().await;
        } else {
            // Going on reads the record, whoever says that it is trusted.
            assert_eq!(answer(state, &asked[0], "go_on").await, "starting");
            unmoved().await;
            assert_eq!(folder_questions(state).await.len(), 1);
            fixture.trust.given.store(true, Ordering::SeqCst);
            assert_eq!(answer(state, &asked[0], "go_on").await, "completed");
            assert_eq!(selected_provider(state).await, "codex");
            assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 1);
        }
        assert!(folder_questions(state).await.is_empty());
    }
}

/// A move that recovery makes asks the same, once, and the agent waits for its
/// own reset meanwhile. The question goes with the stop it was asked for.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn at_a_limit_an_untrusted_folder_is_asked_about_and_the_agent_waits() {
    let reset = now_ms().unwrap() + 3_600_000;
    for (answered, resets_at_ms) in [
        (true, Some(reset)),
        (false, Some(reset)),
        // Without a reset to wait for, the question is all that is left.
        (true, None),
    ] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        fixture.trust.given.store(false, Ordering::SeqCst);
        stopped_at_a_limit_with_codex_allowed(&fixture, resets_at_ms, Vec::new()).await;
        let state = Arc::new(fixture.state);
        for _ in 0..3 {
            let held = crate::agent_recovery::advance(&state, &agent()).await;
            let waits = matches!(held, Ok(crate::agent_recovery::AgentRecoveryHoldV1::WaitsUntil(at)) if at >= reset);
            assert_eq!(waits, resets_at_ms.is_some(), "{held:?}");
            assert_eq!(folder_questions(&state).await.len(), 1, "{held:?}");
        }
        assert_eq!(selected_provider(&state).await, "claude");
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0);
        let asked = folder_questions(&state).await;
        // An answer that changed nothing leaves it recovery's question.
        assert_eq!(answer(&state, &asked[0], "go_on").await, "starting");
        assert_eq!(folder_questions(&state).await, asked);
        fixture.trust.given.store(true, Ordering::SeqCst);
        if answered {
            assert_eq!(answer(&state, &asked[0], "go_on").await, "completed");
            assert_eq!(selected_provider(&state).await, "codex");
            let _ = crate::agent_recovery::advance(&state, &agent()).await;
            assert_eq!(fixture.codex.opens.lock().unwrap().len(), 1);
        } else {
            // The attempt is over: an answer given now moves nothing.
            sql(
                &state,
                "UPDATE agent_recoveries SET attempt_id = 'later', \
                 record_json = json_set(record_json, '$.attemptId', 'later')",
            )
            .await;
            let late = try_answer(&state, &asked[0], "go_on").await;
            assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
            assert_eq!(selected_provider(&state).await, "claude");
        }
        assert!(folder_questions(&state).await.is_empty());
    }
}

/// Trust given after the person ended the agent doesn't start it again, whoever
/// asked for the move.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn an_agent_ended_meanwhile_takes_its_question_with_it() {
    let left = crate::agent_conversation_outcome::LEFT_ENDED;
    for (by_itself, exits) in [
        (false, None),
        (true, None),
        (false, Some("claude_exited")),
        (false, Some(left)),
    ] {
        let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        make_fixture_mutation_authority(&mut fixture.state);
        fixture.trust.given.store(false, Ordering::SeqCst);
        if by_itself {
            let reset = now_ms().unwrap() + 3_600_000;
            stopped_at_a_limit_with_codex_allowed(&fixture, Some(reset), Vec::new()).await;
        }
        let state = Arc::new(fixture.state);
        if by_itself {
            let _ = crate::agent_recovery::advance(&state, &agent()).await;
        } else {
            let ask = go_on_with_codex(&fixture.codex_login);
            agent_runtime_transition_apply::apply(&state, "move-to-codex", ask)
                .await
                .unwrap_err();
        }
        let asked = folder_questions(&state).await;
        assert_eq!(asked.len(), 1, "{by_itself}");
        if let Some(why) = exits {
            let exited = AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(json!({ "reason": why }).to_string()),
            };
            record_in_claude(&state, 1, "exited", exited).await;
            // It rests, as it did before that backend stopped.
            if why == left {
                assert_eq!(folder_questions(&state).await, asked);
                continue;
            }
        } else {
            let stop = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: agent(),
            };
            agent_runtime_close_apply::apply(&state, "end", stop)
                .await
                .unwrap();
        }
        fixture.trust.given.store(true, Ordering::SeqCst);
        let late = try_answer(&state, &asked[0], "go_on").await;
        assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
        assert!(folder_questions(&state).await.is_empty(), "{by_itself}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty());
    }
}

/// The question about an account that is gone goes with it, and no longer keeps
/// the agent from resting.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_forgotten_account_takes_its_question_with_it() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    fixture.trust.given.store(false, Ordering::SeqCst);
    let state = &fixture.state;
    let ask = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", ask)
        .await
        .unwrap_err();
    assert_eq!(folder_questions(state).await.len(), 1);
    let rests = || async {
        let rest = agent_runtime_transition_apply::deferred::idle::lock_restable_source;
        rest(state, &agent()).await.map(|_| ())
    };
    let waits = Err("runtime_idle_waits_for_answer".to_owned());
    assert_eq!(rests().await, waits);
    let codex = ProviderIdV1::new("codex").unwrap();
    let folder =
        dure_app::ProviderCredentialProfileDirectoryNameV1::new(&codex, "codex-work").unwrap();
    let forgotten =
        dure_app::ProviderCredentialProfileStore::unregister_provider_credential_profile_directory(
            state.store.as_ref(),
            &codex,
            &folder,
        )
        .await;
    assert_eq!(forgotten.unwrap(), 1);
    assert_ne!(rests().await, waits);
    assert!(folder_questions(state).await.is_empty());
    assert_eq!(selected_provider(state).await, "claude");
}

/// An agent that was ended when its person asked can be asked about, until it
/// is removed.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_removed_agent_takes_its_question_with_it() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    make_fixture_mutation_authority(&mut fixture.state);
    fixture.trust.given.store(false, Ordering::SeqCst);
    let state = &fixture.state;
    let stop = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent(),
    };
    agent_runtime_close_apply::apply(state, "end", stop.clone())
        .await
        .unwrap();
    let ask = go_on_with_codex(&fixture.codex_login);
    let refused = agent_runtime_transition_apply::apply(state, "move-to-codex", ask).await;
    assert_eq!(refused.unwrap_err().code, crate::folder_questions::WAITING);
    let asked = folder_questions(state).await;
    assert_eq!(asked.len(), 1);
    crate::agent_runtime_remove_apply::apply(state, "remove", stop)
        .await
        .unwrap();
    assert!(folder_questions(state).await.is_empty());
    let late = try_answer(state, &asked[0], "go_on").await;
    assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
}
