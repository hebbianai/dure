//! A person who moves an Agent its account's limit stopped to another
//! account gets it back at work there, unasked (#2790): the new session's
//! first prompt tells it to continue. Only such a move does. A move that
//! automatic recovery makes is continued by recovery's own prompt, and a
//! person who replaces such a move that could not start tells its session.
use super::*;
use crate::agent_runtime_transition_apply::left_work::NOT_KNOWN;
use dure_app::{
    AgentNativeTurnFailureV1, AgentRecoveryStore as _, AgentTurnFailureReasonV1,
    ProviderCredentialProfileV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryStore as _,
};

/// What a Host reports once the provider's turn settled on `reason`.
fn settled_on(reason: &str) -> Value {
    json!({"attention": "error", "attention_id": "error-1", "turn_failure": reason})
}

/// The same account with another model.
fn model_change() -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("fixture-model").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        ..switch_to(AgentInteractionProfileV1::NativeCli)
    }
}

/// Commits the change `attempt` admitted and returns what the new session was
/// sent and the change's answer, asked again.
async fn commit(
    state: &ServiceState,
    deliverer: &FakePromptDeliverer,
    attempt: &str,
    switch: agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
) -> (Vec<WorkflowPromptDeliveryRequestV1>, Value) {
    let started = start_a_terminal(state, &active_switch(state).await.unwrap()).await;
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(state, started, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    let receipt = agent_runtime_transition_apply::apply(state, attempt, switch)
        .await
        .unwrap();
    (
        deliverer.requests(),
        serde_json::to_value(&receipt).unwrap(),
    )
}

#[tokio::test]
async fn a_move_to_another_account_tells_the_new_session_to_continue_the_turn_its_limit_stopped() {
    for (reason, failure) in [
        ("rate_limit", AgentTurnFailureReasonV1::RateLimit),
        ("usage_limit", AgentTurnFailureReasonV1::UsageLimit),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        // The Host holds the prompt until the provider can take it.
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", settled_on(reason), false, None);
        let agent_id = AgentIdV1::new("coordinator-1").unwrap();
        state.store.keep_agent_awake(&agent_id, true).await.unwrap();
        let switch = switch_to(AgentInteractionProfileV1::NativeCli);
        let _ = agent_runtime_transition_apply::apply(&state, "limit-move", switch.clone()).await;
        let admitted = active_switch(&state).await.unwrap();
        assert!(admitted.intent.moves_account(), "{reason}");
        assert_eq!(
            admitted.intent.continues_turn_stopped_by,
            Some(failure),
            "{reason}"
        );

        let (told, receipt) = commit(&state, &deliverer, "limit-move", switch).await;
        assert_eq!(receipt["continuesTurnStoppedBy"], reason, "{receipt}");
        // Kept awake is the Agent's, not its account's (#3928).
        assert!(state.store.agent_kept_awake(&agent_id).await.unwrap());
        assert_eq!(told.len(), 1, "{reason}: one prompt");
        assert_eq!(
            told[0].intent,
            dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
        );
        let expected_prefix = format!(
            "Your previous turn stopped at a usage limit. Dure moved this conversation to \
             another account, as requested; continue where you left off. {} \
             The restart was asked for at ",
            agent_recovery::ACCOUNT_MOVE_ENDED
        );
        assert!(
            told[0].handoff.starts_with(&expected_prefix),
            "{}",
            told[0].handoff
        );
        assert!(
            told[0].handoff.ends_with(&format!(
                " later: a cron job due in between may not have fired.{NOT_KNOWN}"
            )),
            "{}",
            told[0].handoff
        );
    }
}

/// Word to continue that reached nobody shows on the agent, and is sent again
/// once to its own terminal, about the stopped turn and no schedule (#4621).
#[tokio::test]
async fn missed_word_to_continue_shows_and_can_be_sent_again() {
    for (outcome, expected) in [
        (
            DeliveryOutcome::Fail("hmux_agent_prompt_refused", false),
            "failed",
        ),
        (
            DeliveryOutcome::Fail("hmux_agent_prompt_uncertain", true),
            "uncertain",
        ),
    ] {
        let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
        make_fixture_mutation_authority(&mut state);
        record_wakeup(root.path(), 12 * 60_000);
        let deliverer = FakePromptDeliverer::new([outcome, DeliveryOutcome::Succeed]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", settled_on("usage_limit"), false, None);
        let switch = switch_to(AgentInteractionProfileV1::NativeCli);
        let _ = agent_runtime_transition_apply::apply(&state, "limit-missed", switch.clone()).await;
        let (told, receipt) = commit(&state, &deliverer, "limit-missed", switch.clone()).await;
        assert_eq!(told.len(), 1, "{expected}");
        assert_eq!(receipt["turnNotice"]["state"], expected, "{receipt}");
        assert!(receipt.get("scheduleNotice").is_none(), "{receipt}");

        // Only a caller that asks for the notice is answered it.
        for (operation, body) in [
            (
                "agent_runtime.transition",
                serde_json::to_value(&switch).unwrap(),
            ),
            (
                "agent_runtime.projection.inspect",
                json!({"schemaVersion": 1, "agentId": "coordinator-1"}),
            ),
        ] {
            let mut ask = orchestration_backend_request(&state, "limit-missed", "", Value::Null);
            ask.operation = operation.into();
            ask.body = body;
            for asks in [true, false] {
                ask.expected.required_capabilities = asks
                    .then(|| "agent_runtime.turn_notice.v1".into())
                    .into_iter()
                    .collect();
                let answer = dispatch(&state, &ask).await.unwrap();
                assert_eq!(
                    answer["receipt"]["selectionRevision"], 2,
                    "{operation} {answer}"
                );
                assert_eq!(
                    answer["receipt"].get("turnNotice"),
                    asks.then_some(&receipt["turnNotice"]),
                    "{operation}"
                );
            }
        }

        let mut retry = orchestration_backend_request(&state, "retry-turn", "", Value::Null);
        retry.operation = "agent_runtime.native.input".into();
        retry.expected.required_capabilities.clear();
        retry.body = json!({"schemaVersion": 1, "agentId": "coordinator-1",
            "expectedSelectionRevision": 2, "expectedTerminalEpoch": "switched-terminal",
            "retryScheduleNoticeRevision": receipt["turnNotice"]["revision"]});
        dispatch(&state, &retry).await.unwrap();
        assert_eq!(
            dispatch(&state, &retry).await.unwrap_err().code,
            "agent_runtime_native_changed"
        );
        let told = deliverer.requests();
        assert_eq!(told.len(), 2, "{expected}");
        // The wakeup the move dropped is named again; its minutes may differ.
        for told in &told {
            let handoff = &told.handoff;
            assert!(
                handoff.starts_with("Your previous turn stopped at a usage limit."),
                "{handoff}"
            );
            assert!(
                handoff.contains(r#""prompt":"Check the deploy""#),
                "{handoff}"
            );
        }
        let value = serde_json::to_value(
            agent_runtime_transition_apply::inspect(
                &state,
                agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
                    schema_version: 1,
                    agent_id: AgentIdV1::new("coordinator-1").unwrap(),
                },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert!(value["receipt"].get("turnNotice").is_none(), "{value}");
    }
}

/// A switch at the limit goes at once, so Claude Code drops the wakeup the
/// session had set as it resumes on the new account: the same first prompt
/// names the restart gap, any cut-off workflows, and the wakeup to be set
/// again. Its cron jobs come back, so it names none, and with no wakeup
/// pending it adds none (#2662, #4645).
#[tokio::test]
async fn a_move_at_the_limit_names_the_wakeup_it_dropped_and_never_a_cron_job() {
    for wakeup in [true, false] {
        let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        record_cron_job(root.path(), "job-1");
        if wakeup {
            record_wakeup(root.path(), 12 * 60_000);
        }
        // Unsent text beside the limit doesn't hold the switch either.
        write_restart_inspection(&mut state, "claude", settled_on("usage_limit"), true, None);
        let switch = switch_to(AgentInteractionProfileV1::NativeCli);
        let _ = agent_runtime_transition_apply::apply(&state, "limit-wakeup", switch.clone()).await;
        let (told, _) = commit(&state, &deliverer, "limit-wakeup", switch).await;
        assert_eq!(told.len(), 1, "wakeup {wakeup}: one prompt");
        let continued = format!(
            "Your previous turn stopped at a usage limit. Dure moved this conversation to \
             another account, as requested; continue where you left off. {} \
             The restart was asked for at ",
            agent_recovery::ACCOUNT_MOVE_ENDED
        );
        let handoff = &told[0].handoff;
        assert!(handoff.starts_with(&continued), "{handoff}");
        assert!(!handoff.contains("Check the inbox"), "{handoff}");
        let gap_end = " later: a cron job due in between may not have fired.";
        let after_gap = handoff
            .split_once(gap_end)
            .map(|(_, rest)| rest)
            .expect("gap sentence present");
        if wakeup {
            assert!(
                after_gap.starts_with(
                    " The wakeup you had set with ScheduleWakeup did not carry over. \
                     It is due in 12 minutes, at "
                ),
                "{handoff}"
            );
            assert!(
                after_gap.contains(r#""prompt":"Check the deploy""#),
                "{handoff}"
            );
            assert_eq!(handoff.matches("did not carry over").count(), 1);
        } else {
            assert_eq!(after_gap, NOT_KNOWN, "{handoff}");
        }
    }
}

/// The new session is told by name which process of the old one still runs
/// (#4681): one in a process session of its own that outlived the provider,
/// neither one that ended nor a helper that shares the provider's session.
/// Its arguments are told nowhere.
// The process it leaves behind is told apart by its Unix process session.
#[cfg(unix)]
#[tokio::test]
async fn a_move_at_the_limit_names_the_process_that_outlived_the_old_session() {
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let mut old = LeavingProvider::start(root.path()).await;
    write_restart_inspection_of(
        &mut state,
        "claude",
        settled_on("usage_limit"),
        false,
        None,
        CONVERSATION,
        Some(old.provider.id()),
    );
    let switch = switch_to(AgentInteractionProfileV1::NativeCli);
    let _ = agent_runtime_transition_apply::apply(&state, "left-work", switch.clone()).await;
    assert!(active_switch(&state).await.is_some());
    // What the Host's stop does: the provider ends, and what runs in a
    // session of its own goes on. One of them then ends by itself.
    old.end_provider();
    old.end_second().await;

    let (told, _) = commit(&state, &deliverer, "left-work", switch).await;
    assert_eq!(told.len(), 1);
    let handoff = &told[0].handoff;
    assert!(
        handoff.contains(&format!("stopped none of them: sleep ({}). ", old.survives)),
        "{handoff}"
    );
    assert!(!handoff.contains("621"), "{handoff}");
    assert!(!stored(root.path(), "sleep 621"));
}

/// Restarting a signed-out session on the same account after a renewed sign-in
/// (new credential generation) continues the turn, names the restart gap, and
/// still reads cut-off workflows even after the old generation is stale (#4645).
/// An unchanged-login edit on the same signed-out generation does not continue.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_after_sign_out_names_the_gap_and_cut_off_workflows() {
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
        workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
        true,
    )]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_ms().unwrap() - 30_000)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    append_records(
        root.path(),
        &[
            json!({
                "type": "assistant",
                "timestamp": at,
                "message": {
                    "id": "m-wf",
                    "role": "assistant",
                    "content": [{ "type": "tool_use", "id": "tu-wf", "name": "Workflow", "input": { "script": "x" } }]
                }
            }),
            json!({
                "type": "user",
                "timestamp": at,
                "message": {
                    "role": "user",
                    "content": [{ "type": "tool_result", "tool_use_id": "tu-wf", "content": "ok" }]
                },
                "toolUseResult": {
                    "status": "async_launched",
                    "taskId": "task-wf",
                    "runId": "wf_cut-1",
                    "workflowName": "review-batch"
                }
            }),
        ],
    );
    write_restart_inspection(
        &mut state,
        "claude",
        settled_on("authentication_failed"),
        false,
        None,
    );
    // Rotate the profile directory in place so the same reference_id gets a
    // new credential_generation, matching a renewed sign-in.
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation: Some(old_generation),
    } = selection.execution_profile.clone()
    else {
        panic!("the fixture runs on a registered account");
    };
    let profile_dir = root.path().join("accounts/claude-move");
    let retired_dir = root.path().join("accounts/claude-move-retired");
    fs::rename(&profile_dir, &retired_dir).unwrap();
    dure_private_files::create_private_directory(&profile_dir).unwrap();
    link_directory(
        dunce::canonicalize(root.path().join(".claude/projects")).unwrap(),
        profile_dir.join("projects"),
    )
    .unwrap();
    let renewed = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: reference_id.clone(),
                profile_directory_name: "claude-move".into(),
            },
        )
        .await
        .unwrap();
    assert_ne!(renewed.credential_generation, old_generation);

    let restart = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        target_execution_profile: Some(AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation: Some(renewed.credential_generation),
        }),
        ..switch_to(AgentInteractionProfileV1::NativeCli)
    };
    let _ = agent_runtime_transition_apply::apply(&state, "relogin-restart", restart.clone()).await;
    let admitted = active_switch(&state).await.unwrap();
    assert!(!admitted.intent.moves_account());
    assert!(!admitted.intent.keeps_source_login());
    assert_eq!(
        admitted.intent.continues_turn_stopped_by,
        Some(AgentTurnFailureReasonV1::AuthenticationFailed)
    );
    let (told, _) = commit(&state, &deliverer, "relogin-restart", restart).await;
    assert_eq!(told.len(), 1);
    let handoff = &told[0].handoff;
    assert!(
        handoff.starts_with(&format!(
            "Your previous turn stopped because this account's sign-in expired. \
             Dure restarted this conversation in a new session, as requested; continue where you \
             left off. {} The restart was asked for at ",
            agent_recovery::SESSION_RESTART_ENDED
        )),
        "{handoff}"
    );
    assert!(
        handoff.contains(" later: a cron job due in between may not have fired."),
        "{handoff}"
    );
    assert!(
        handoff.ends_with(&format!(
            " These workflows were cut off: wf_cut-1 (review-batch). Their journals are kept; \
             check what is done before you run them again.{NOT_KNOWN}"
        )),
        "{handoff}"
    );
}

/// A move that would stop the same way, a failure another account does not
/// fix, and a source that did not stop continue nothing, and their new
/// session is sent nothing.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn only_a_move_to_an_account_that_can_go_on_continues_a_turn() {
    for (case, runtime, attempt) in [
        ("same account", settled_on("rate_limit"), "model-change"),
        ("provider error", settled_on("provider_error"), "error-move"),
        ("an idle source", json!({}), "idle-move"),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        let deliverer = FakePromptDeliverer::new([]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", runtime, false, None);
        let switch = if case == "same account" {
            model_change()
        } else {
            switch_to(AgentInteractionProfileV1::NativeCli)
        };
        let _ = agent_runtime_transition_apply::apply(&state, attempt, switch.clone()).await;
        let admitted = active_switch(&state).await.unwrap();
        assert_eq!(admitted.intent.continues_turn_stopped_by, None, "{case}");
        if case == "same account" {
            continue;
        }
        let (told, receipt) = commit(&state, &deliverer, attempt, switch).await;
        assert_eq!(
            receipt.get("continuesTurnStoppedBy"),
            None,
            "{case}: {receipt}"
        );
        assert!(told.is_empty(), "{case}");
    }
}

/// Automatic recovery's own move continues the turn through recovery's
/// prompt, so its commit sends none; a move whose attempt stopped before it
/// committed gets nothing more from recovery, so its commit tells the
/// session. When recovery's move could not start and a person replaces it
/// with a move to another account, the person's move tells its new session,
/// with the wakeup the first move dropped.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn recovery_continues_its_own_move_and_a_person_who_replaces_it_tells_the_session() {
    for (case, attempt_stops, tells) in [
        ("recovery still runs", false, 0),
        ("recovery stopped before the commit", true, 1),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", settled_on("rate_limit"), false, None);
        let recovery = recovery_attempt(&state).await;
        let attempt = recovery.runtime_attempt_id();
        let switch = switch_to(AgentInteractionProfileV1::NativeCli);
        let _ = agent_runtime_transition_apply::apply(&state, &attempt, switch.clone()).await;
        let admitted = active_switch(&state).await.unwrap();
        assert_eq!(
            admitted.intent.continues_turn_stopped_by,
            Some(AgentTurnFailureReasonV1::RateLimit),
            "{case}"
        );
        if attempt_stops {
            state
                .store
                .stop_agent_recovery(
                    recovery.attempt_id(),
                    &dure_app::AgentRecoveryStopV1::Failed {
                        code: "fixture_drive_failed".into(),
                    },
                )
                .await
                .unwrap();
        }
        let (told, receipt) = commit(&state, &deliverer, &attempt, switch).await;
        assert_eq!(
            receipt["continuesTurnStoppedBy"], "rate_limit",
            "{case}: {receipt}"
        );
        assert_eq!(told.len(), tells, "{case}");
    }

    let (root, _destination, mut state, launcher) = setup_provider(
        vec![
            LaunchOutcome::Reject("fixture_target_rejected"),
            LaunchOutcome::Succeed,
        ],
        "claude",
    )
    .await;
    let switch = to_another_account(root.path(), &mut state).await;
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
        workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
        true,
    )]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    write_restart_inspection(&mut state, "claude", settled_on("rate_limit"), false, None);
    let attempt = recovery_attempt(&state).await.runtime_attempt_id();
    let _ = agent_runtime_transition_apply::apply(&state, &attempt, switch.clone()).await;
    let admitted = active_switch(&state).await.unwrap();
    assert!(admitted.intent.continues_turn_stopped_by.is_some());
    record_wakeup_pending_only_as_of(root.path(), admitted.intent.requested_at_ms);
    let stopped = state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: admitted.updated_at_ms,
        })
        .await
        .unwrap();
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, stopped, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::RepairRequired
    ));
    assert!(deliverer.requests().is_empty());

    // The person replaces it more than a second after it was asked for.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    let (replaced, _) = dure_app::agent_runtime_transition_identity("person-replaces").unwrap();
    write_restart_inspection(
        &mut state,
        "claude",
        settled_on("rate_limit"),
        false,
        Some(&replaced),
    );
    let receipt = agent_runtime_transition_apply::apply(
        &state,
        "person-replaces",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            expected_operation_id: Some(admitted.intent.operation_id.clone()),
            expected_journal_revision: None,
            ..switch
        },
    )
    .await
    .unwrap();
    let receipt = serde_json::to_value(&receipt).unwrap();
    assert_eq!(receipt["continuesTurnStoppedBy"], "rate_limit", "{receipt}");
    let launches = launcher.requests();
    assert_eq!(launches.len(), 2);
    let told = deliverer.requests();
    assert_eq!(told.len(), 1, "the person's move tells its session once");
    assert_eq!(told[0].session.session_id, launches[1].session_id);
    assert!(
        told[0]
            .handoff
            .starts_with("Your previous turn stopped at a usage limit."),
        "{}",
        told[0].handoff
    );
    // The wakeup the first move dropped is read as of that move's request,
    // not the replacement's, so the session still hears of it (#2954).
    let replacement = state
        .store
        .agent_runtime_transition(&replaced)
        .await
        .unwrap()
        .unwrap();
    assert!(replacement.intent.requested_at_ms >= admitted.intent.requested_at_ms + 1_000);
    assert!(
        told[0].handoff.contains("has passed, so it is due now"),
        "{}",
        told[0].handoff
    );
}

/// A move to an account registered beside the fixture's, whose folder holds
/// the same conversations. Its target launches with the settings a moved
/// conversation adds, beside the managed settings file.
async fn to_another_account(
    root: &std::path::Path,
    state: &mut ServiceState,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    let settings = root.join("managed-claude-settings.json");
    fs::write(&settings, "{}\n").unwrap();
    state.agent_providers = Arc::new(provider_extension::test_installed_provider_registry(
        "claude",
        root.join("codex-fixture").to_str().unwrap(),
        dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
            path: settings.to_str().unwrap().into(),
        },
    ));
    let profile = root.join("accounts/claude-person");
    dure_private_files::create_private_directory(&profile).unwrap();
    link_directory(
        dunce::canonicalize(root.join(".claude/projects")).unwrap(),
        profile.join("projects"),
    )
    .unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "person-account".into(),
                profile_directory_name: "claude-person".into(),
            },
        )
        .await
        .unwrap();
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        target_execution_profile: Some(AgentExecutionProfileV1::CredentialReference {
            reference_id: registered.reference_id,
            credential_generation: Some(registered.credential_generation),
        }),
        ..switch_to(AgentInteractionProfileV1::NativeCli)
    }
}

/// The attempt recovery prepares for the source's limit, with recovery on
/// for its two accounts.
async fn recovery_attempt(state: &ServiceState) -> dure_app::AgentRecoveryAttemptV1 {
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation: Some(credential_generation),
    } = selection.execution_profile
    else {
        panic!("the fixture runs on a registered account");
    };
    let provider_id = ProviderIdV1::new("claude").unwrap();
    let source = ProviderCredentialProfileV1 {
        schema_version: 1,
        provider_id: provider_id.clone(),
        reference_id,
        credential_generation,
    };
    let other = ProviderCredentialProfileV1 {
        reference_id: "other-account".into(),
        credential_generation: "other-generation".into(),
        ..source.clone()
    };
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id,
                expected_revision: 0,
                idempotency_key: "claude-policy".into(),
                enabled: true,
                accounts: [source, other]
                    .into_iter()
                    .map(|profile| ProviderRecoveryAccountV1 {
                        name: profile.reference_id.clone(),
                        profile,
                    })
                    .collect(),
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            100,
        )
        .await
        .unwrap();
    let observed_at_ms = now_ms().unwrap();
    state
        .store
        .prepare_agent_recovery(
            &agent_id,
            observed_at_ms,
            Some(
                (&AgentNativeTurnFailureV1 {
                    terminal_epoch: "coordinator-terminal".into(),
                    attention_id: "error-1".into(),
                    reason: AgentTurnFailureReasonV1::RateLimit,
                    observed_at_ms,
                    turn_completed_count: Some(1),
                    limit_resets_at_ms: None,
                    source_credential_generation: None,
                    go_on_window: None,
                })
                    .into(),
            ),
        )
        .await
        .unwrap()
        .expect("recovery prepares a move")
}
