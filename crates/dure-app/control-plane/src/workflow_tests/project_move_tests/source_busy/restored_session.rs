//! A Claude terminal conversation Dure brought back after its session had
//! ended is told what its own records say it may have missed, once for one
//! time without a session (#2954).
use super::*;

/// The Agent's selection and binding, as a restore's commit leaves them.
async fn restored(
    state: &ServiceState,
) -> (AgentRuntimeSelectionV1, AgentCheckpointBindingAuthorityV1) {
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    let selection = state.store.agent_runtime_selection(&agent).await.unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap();
    (selection.unwrap(), authority.unwrap())
}

/// A person's message in the conversation's records, at `at_ms`.
fn message(at_ms: i64) -> Value {
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    json!({"type": "user", "timestamp": at, "message": {"role": "user", "content": "Go on"}})
}

#[tokio::test]
async fn a_restored_session_is_told_once_what_its_records_say_it_may_have_missed() {
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    let deliverer = FakePromptDeliverer::new([
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
        DeliveryOutcome::Succeed,
    ]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let (selection, authority) = restored(&state).await;
    let tell = |started_ms: i64| {
        agent_runtime_transition_apply::tell_restored_session(
            &state,
            &selection,
            &authority,
            u64::try_from(started_ms).unwrap(),
        )
    };

    // Records that name neither a cron job nor a wakeup: no prompt, so no
    // turn.
    append_records(root.path(), &[message(now_ms().unwrap() - 120_000)]);
    tell(now_ms().unwrap()).await;
    assert!(deliverer.requests().is_empty());

    record_cron_job(root.path(), "job-1");
    record_wakeup(root.path(), 600_000);
    let started = now_ms().unwrap();
    tell(started).await;
    let told = deliverer.requests();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].session.session_id, authority.binding.session_id);
    assert_eq!(
        told[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    // The restore's own request waits for the provider's start only briefly.
    assert_eq!(told[0].start_wait, Some(std::time::Duration::from_secs(2)));
    let handoff = &told[0].handoff;
    assert!(
        handoff.starts_with(
            "Dure brought this conversation back in a new session after the one before had \
            ended. The last record here is from "
        ),
        "{handoff}"
    );
    assert!(
        handoff.contains(
            " later: a cron job due in between may not have fired. These cron jobs you had \
            scheduled carried over: job-1 (*/5 * * * *, recurring). If one came due in that \
            time, check whether its work still needs doing. Do not create one again unless \
            CronList shows that it is missing. The wakeup you had set with ScheduleWakeup did \
            not carry over. It is due in 10 minutes, at "
        ),
        "{handoff}"
    );
    assert!(dure_app::agent_provider_launch_prompt_is_valid(handoff));
    // Dure saw neither what the last session ran nor how it ended (#4681).
    assert!(
        handoff.ends_with(agent_runtime_transition_apply::left_work::NOT_KNOWN),
        "{handoff}"
    );

    // Restored again before a session took it: the session that replaced
    // the one holding it is sent the same notice, which its Host holds.
    tell(started + 1_000).await;
    let told = deliverer.requests();
    assert_eq!(told.len(), 2);
    assert_eq!(
        told[1].delivery_idempotency_key,
        told[0].delivery_idempotency_key
    );

    // Once the conversation has gone on, a later time without a session is
    // told as its own.
    append_records(root.path(), &[message(started + 2_000)]);
    tell(started + 3_000).await;
    let told = deliverer.requests();
    assert_eq!(told.len(), 3);
    assert_ne!(
        told[2].delivery_idempotency_key,
        told[0].delivery_idempotency_key
    );
}

/// A notice the Host could not take waits in the Agent's inbox, which goes
/// with the Agent to the session a second restore starts: that restore adds
/// none.
#[tokio::test]
async fn a_second_restore_adds_no_notice_while_the_first_waits_in_the_inbox() {
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new([
        DeliveryOutcome::Fail("hmux_agent_prompt_refused", false),
        DeliveryOutcome::Succeed,
    ]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    record_cron_job(root.path(), "job-1");
    // The Agent has an inbox on its session, which its Host shows ready.
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let mut run = existing_session_run_body();
    run["session"]["providerId"] = json!("claude");
    invoke_orchestration(&state, "restore-notice-inbox", "run.create", run).await;
    let (selection, authority) = restored(&state).await;
    let started = u64::try_from(now_ms().unwrap()).unwrap();

    agent_runtime_transition_apply::tell_restored_session(&state, &selection, &authority, started)
        .await;
    let sent = deliverer.requests();
    assert_eq!(
        sent.len(),
        2,
        "the Host refused, and the session is woken to read it"
    );
    assert_eq!(
        sent[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    assert_ne!(
        sent[1].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );

    // No outcome is left: a prompt sent now would fail the test.
    agent_runtime_transition_apply::tell_restored_session(
        &state,
        &selection,
        &authority,
        started + 60_000,
    )
    .await;
    assert_eq!(deliverer.requests().len(), 2);
}

/// A restored session with cut-off workflows (and no cron jobs or wakeup) is
/// still told the gap and each cut-off workflow's run ID (#4645).
#[tokio::test]
async fn a_restored_session_with_cut_off_workflows_alone_is_told_their_run_ids() {
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let (selection, authority) = restored(&state).await;
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_ms().unwrap() - 60_000)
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
                    "runId": "wf_restore-1",
                    "workflowName": "nightly-audit"
                }
            }),
        ],
    );
    let started = u64::try_from(now_ms().unwrap()).unwrap();
    agent_runtime_transition_apply::tell_restored_session(&state, &selection, &authority, started)
        .await;
    let told = deliverer.requests();
    assert_eq!(told.len(), 1);
    assert!(
        told[0]
            .handoff
            .contains(" later: a cron job due in between may not have fired."),
        "{}",
        told[0].handoff
    );
    assert!(
        told[0].handoff.ends_with(&format!(
            " These workflows were cut off: wf_restore-1 (nightly-audit). Their journals are \
             kept; check what is done before you run them again.{}",
            agent_runtime_transition_apply::left_work::NOT_KNOWN
        )),
        "{}",
        told[0].handoff
    );
}
