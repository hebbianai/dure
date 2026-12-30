//! A busy refusal must say which Host evidence kept the source, so a caller
//! can wait for, finish or answer that work instead of guessing. These cases
//! reuse the project-move fixture's exact fake Host descriptor.
use super::*;

fn write_runtime_inspection(state: &mut ServiceState, runtime: Value, pending: bool) {
    write_restart_inspection(state, "codex", runtime, pending, None);
}

/// The fake Host shows the `provider`'s source as `runtime` says and, once
/// `target` names the operation that starts it, that operation's Terminal
/// session, ready on the same conversation.
pub(super) fn write_restart_inspection(
    state: &mut ServiceState,
    provider: &str,
    runtime: Value,
    pending: bool,
    target: Option<&OperationIdV1>,
) {
    write_restart_inspection_for(state, provider, runtime, pending, target, CONVERSATION);
}

pub(in crate::workflow_tests) fn write_restart_inspection_for(
    state: &mut ServiceState,
    provider: &str,
    runtime: Value,
    pending: bool,
    target: Option<&OperationIdV1>,
    conversation: &str,
) {
    write_restart_inspection_of(
        state,
        provider,
        runtime,
        pending,
        target,
        conversation,
        None,
    );
}

/// As `write_restart_inspection_for`, with the process the Host shows the
/// provider running in.
fn write_restart_inspection_of(
    state: &mut ServiceState,
    provider: &str,
    runtime: Value,
    pending: bool,
    target: Option<&OperationIdV1>,
    conversation: &str,
    process: Option<u32>,
) {
    let mut runtime = runtime;
    let target_state = runtime.as_object_mut().unwrap().remove("target");
    let mut agent_state = json!({"terminal_epoch": "coordinator-terminal", "revision": "3",
        "observed_through_output_seq": "9", "lifecycle": "running", "activity": "waiting",
        "attention": "none", "attention_id": null, "source": "provider_event", "turn_completed_count": "1"});
    agent_state
        .as_object_mut()
        .unwrap()
        .extend(runtime.as_object().unwrap().clone());
    let source = source_inspection(
        provider,
        "ready",
        Some(json!({
            "output_seq": "9",
            "created_unix_ms": "1",
            "provider_process": process.map(|process_id| json!({"process_id": process_id})),
            "semanticIdleMs": "120000",
            "capabilities": [hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY,
                hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY],
            "controllerInputPending": pending,
            "agentRuntimeState": agent_state,
            "providerConversationIdentity": {"session_id": "coordinator-session", "workspace_id": "coordinator-workspace",
                "runner_principal": "coordinator-runner", "runner_instance": "coordinator-instance", "channel_epoch": "1",
                "host_instance_id": "coordinator-host", "terminal_epoch": "coordinator-terminal", "revision": "1",
                "observed_through_output_seq": "9", "provider_id": provider, "conversation_id": conversation, "source": "provider_event"}
        })),
    );
    let target = target.map_or(Value::Null, |operation| {
        let identity = dure_app::agent_runtime_native_launch_identity_v1(operation);
        let generation = json!({"session_id": identity.session_id, "workspace_id": "workspace-1",
            "runner_principal": "worker-runner", "runner_instance": "worker-instance", "channel_epoch": "2",
            "host_instance_id": "worker-host", "terminal_epoch": "worker-terminal", "provider_id": provider,
            "conversation_id": conversation});
        let mut target = generation.clone();
        target.as_object_mut().unwrap().extend(
            json!({"schema_version": 1, "session_class": "managed", "lifecycle": "ready", "health": "healthy",
                "output_seq": "0", "providerConversationIdentity": generation})
            .as_object()
            .unwrap()
            .clone(),
        );
        if let Some(extra) = target_state {
            target.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        }
        target
    });
    write_session_inspections(state, &source, &target);
    state.stop_patience = UNKNOWN_STOP_PATIENCE;
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}

fn busy_cases() -> Vec<(Value, bool, &'static str)> {
    vec![
        (json!({"activity": "working"}), false, "agent_working"),
        // A Host that negotiated the background-work fact keeps `working` and
        // adds the fact; the refusal names it instead of a running turn.
        (
            json!({"activity": "working", "background_work": true}),
            false,
            "agent_background_work",
        ),
        (
            json!({"attention": "approval_required", "attention_id": "approval-1"}),
            false,
            "agent_attention_required",
        ),
        (
            json!({"activity": "working", "attention": "input_required", "attention_id": "question-1"}),
            false,
            "agent_attention_required",
        ),
        // The Host raises this wait itself for unsent input that holds the
        // agent's messages: the input blocks the switch, not a question.
        (
            json!({"attention": "input_required", "attention_id": "held-1", "input_reason": "held_prompts"}),
            true,
            "controller_input_pending",
        ),
        // Unsent text beside an idle prompt: a stop would lose it, so the
        // switch says so instead of retaining the source unsaid (#2694).
        (json!({}), true, "controller_input_pending"),
        (json!({"lifecycle": "starting"}), false, "agent_starting"),
    ]
}

fn reason(error: &BackendDispatchError) -> Option<&str> {
    error
        .details
        .as_ref()
        .and_then(|details| details["reasonCode"].as_str())
}

/// A person's switch to another account, to a session of this kind.
fn switch_to(
    target: AgentInteractionProfileV1,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        target_interaction_profile: target,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        target_launch_selection: None,
        target_provider_id: None,
    }
}

/// What a Host reports while only prompts scheduled to run later are pending.
pub(super) fn only_scheduled() -> Value {
    json!({"activity": "working", "background_work": true, "scheduled_only": true})
}

pub(super) async fn active_switch(state: &ServiceState) -> Option<AgentRuntimeTransitionRecordV1> {
    state
        .store
        .active_agent_runtime_transition(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
}

/// An account switch and a hibernation refuse a busy source up front, each
/// with the reason the Host shows, and stop nothing.
#[tokio::test]
async fn switch_and_hibernate_busy_refusals_name_the_host_evidence_and_change_nothing() {
    for (runtime, pending, expected) in busy_cases() {
        let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        write_runtime_inspection(&mut state, runtime.clone(), pending);
        let error = agent_runtime_transition_apply::apply(
            &state,
            &format!("busy-switch-{expected}"),
            switch_to(AgentInteractionProfileV1::NativeCli),
        )
        .await
        .unwrap_err();
        let mut hibernate = orchestration_backend_request(
            &state,
            &format!("busy-hibernate-{expected}"),
            "",
            Value::Null,
        );
        hibernate.operation = "agent_runtime.hibernate".into();
        hibernate.expected.required_capabilities.clear();
        hibernate.body =
            json!({ "schemaVersion": 1, "agentId": "coordinator-1", "expectedSourceRevision": 1 });
        let hibernated = dispatch(&state, &hibernate).await.unwrap_err();
        assert_eq!(hibernated.code, "agent_runtime_source_busy", "{runtime}");
        assert_eq!(
            reason(&hibernated),
            Some(expected),
            "{runtime}: {hibernated:?}"
        );
        assert!(active_switch(&state).await.is_none(), "{runtime}");
        assert_eq!(error.code, "agent_runtime_source_busy", "{runtime}");
        assert_eq!(reason(&error), Some(expected), "{runtime}: {error:?}");
        assert_eq!(
            error.disposition,
            BackendFailureDispositionV1::RetrySame,
            "the same request may be retried once the source is idle"
        );
        assert!(launcher.requests().is_empty());
        let selection = state
            .store
            .agent_runtime_selection(&AgentIdV1::new("coordinator-1").unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selection.revision, 1, "a refusal never changes the account");
    }
}

#[tokio::test]
async fn project_move_preview_names_why_a_live_source_is_not_idle() {
    let mut cases = busy_cases();
    cases.push((only_scheduled(), false, "agent_background_work"));
    for (runtime, pending, expected) in cases {
        let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
        write_runtime_inspection(&mut state, runtime.clone(), pending);
        let error = preview(&state, &format!("busy-move-{expected}"))
            .await
            .unwrap_err();
        assert_eq!(error.code, "agent_runtime_source_busy", "{runtime}");
        assert_eq!(reason(&error), Some(expected), "{runtime}: {error:?}");
        assert!(launcher.requests().is_empty());
    }
}

/// Scheduled prompts alone hold everything but a restart someone asked for
/// into a Terminal session, which can be told about them.
#[tokio::test]
async fn only_a_requested_terminal_restart_goes_ahead_over_scheduled_prompts() {
    let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let to_chat = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-to-chat",
        switch_to(AgentInteractionProfileV1::StructuredProtocol),
    )
    .await
    .unwrap_err();
    let mut hibernate =
        orchestration_backend_request(&state, "scheduled-hibernate", "", Value::Null);
    hibernate.operation = "agent_runtime.hibernate".into();
    hibernate.expected.required_capabilities.clear();
    hibernate.body =
        json!({ "schemaVersion": 1, "agentId": "coordinator-1", "expectedSourceRevision": 1 });
    let hibernated = dispatch(&state, &hibernate).await.unwrap_err();
    for refused in [to_chat, hibernated] {
        assert_eq!(refused.code, "agent_runtime_source_busy", "{refused:?}");
        assert_eq!(reason(&refused), Some("agent_background_work"));
    }
    // Unsent text beside the schedule is what holds the restart.
    write_runtime_inspection(&mut state, only_scheduled(), true);
    let typed = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-with-draft",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await
    .unwrap_err();
    assert_eq!(reason(&typed), Some("controller_input_pending"));
    assert_eq!(active_switch(&state).await, None);

    // Admitted, with what its provider held recorded; the fake Host stops
    // nothing, so this switch goes no further.
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let _ = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-switch",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let admitted = active_switch(&state).await.unwrap();
    assert_eq!(admitted.intent.pending_scheduled_prompts, Some(Vec::new()));
    assert!(launcher.requests().is_empty());
}

/// A hibernation that wakes after its stop is a restart someone asked for,
/// such as an update: it goes ahead over scheduled prompts, which a plain
/// hibernation refuses, and records them for the new session's notice.
#[tokio::test]
async fn a_hibernation_that_wakes_after_its_stop_goes_ahead_over_scheduled_prompts() {
    let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let mut update = orchestration_backend_request(&state, "scheduled-update", "", Value::Null);
    update.operation = "agent_runtime.hibernate".into();
    update.expected.required_capabilities.clear();
    update.body = json!({ "schemaVersion": 1, "agentId": "coordinator-1",
        "expectedSourceRevision": 1, "wakeAfterStop": true });
    // The fake Host stops nothing, so the update goes no further than this.
    let _ = dispatch(&state, &update).await;
    let admitted = active_switch(&state).await.unwrap();
    assert_eq!(
        admitted.deferred_target,
        Some(dure_app::AgentRuntimeDeferredTargetV1::WakeAfterStop)
    );
    assert_eq!(admitted.intent.pending_scheduled_prompts, Some(Vec::new()));
    assert!(launcher.requests().is_empty());
}

/// At its account's limit a session's provider answers nothing until the
/// limit resets, so a switch goes at once, whatever else the Host reports
/// beside the limit: work, unsent input or cron jobs in its records, and it
/// continues the turn the limit stopped (#2662). An update's restart no
/// longer waits for the limit itself, but it and a plain hibernation still
/// wait for work beside it, which runs without the provider, and for unsent
/// input. Busy anywhere else, each keeps its rule (the tests above).
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn at_the_limit_a_switch_goes_at_once_and_a_restart_waits_only_for_work_beside_it() {
    let at_limit = |failure: &str, background_work: bool| {
        json!({"attention": "error", "attention_id": "attention-3", "turn_failure": failure,
            "background_work": background_work})
    };
    let hibernate = |state: &ServiceState, key: &str, wake_after_stop: bool| {
        let mut request = orchestration_backend_request(state, key, "", Value::Null);
        request.operation = "agent_runtime.hibernate".into();
        request.expected.required_capabilities.clear();
        request.body = json!({ "schemaVersion": 1, "agentId": "coordinator-1",
            "expectedSourceRevision": 1, "wakeAfterStop": wake_after_stop });
        request
    };
    use dure_app::AgentRuntimeDeferredTargetV1::{Waiting, WakeAfterStop};
    for (failure, background_work, pending) in [
        ("usage_limit", false, false),
        ("rate_limit", true, false),
        ("rate_limit", false, true),
    ] {
        for (change, expected) in [
            ("switch", None),
            ("update", Some(WakeAfterStop)),
            ("hibernate", Some(Waiting)),
        ] {
            let label = format!("{failure}, work {background_work}, typed {pending}: {change}");
            let (root, _destination, mut state, launcher) =
                setup_provider(Vec::new(), "claude").await;
            make_fixture_mutation_authority(&mut state);
            write_restart_inspection(
                &mut state,
                "claude",
                at_limit(failure, background_work),
                pending,
                None,
            );
            record_cron_job(root.path(), "job-1");
            // The fake Host stops nothing, so each goes no further than this.
            let answer = match change {
                "switch" => agent_runtime_transition_apply::apply(
                    &state,
                    "limit-switch",
                    switch_to(AgentInteractionProfileV1::NativeCli),
                )
                .await
                .map(|_| ())
                .map_err(|error| error.code),
                _ => dispatch(&state, &hibernate(&state, change, change == "update"))
                    .await
                    .map(|_| ())
                    .map_err(|error| error.code),
            };
            // A hibernation keeps its rule: it takes the limit only with
            // nothing beside it, where it is a stop boundary.
            if change != "switch" && (background_work || pending) {
                assert_eq!(
                    answer,
                    Err("agent_runtime_source_busy".to_owned()),
                    "{label}"
                );
                assert_eq!(active_switch(&state).await, None, "{label}");
                assert!(launcher.requests().is_empty(), "{label}");
                continue;
            }
            let admitted = active_switch(&state)
                .await
                .unwrap_or_else(|| panic!("{label}: {answer:?}"));
            assert_eq!(admitted.deferred_target, expected, "{label}");
            if change == "switch" {
                assert_eq!(
                    admitted.intent.continues_turn_stopped_by,
                    Some(match failure {
                        "usage_limit" => dure_app::AgentTurnFailureReasonV1::UsageLimit,
                        _ => dure_app::AgentTurnFailureReasonV1::RateLimit,
                    }),
                    "{label}"
                );
            }
            assert_eq!(admitted.intent.pending_scheduled_prompts, None, "{label}");
            assert!(launcher.requests().is_empty(), "{label}");
        }
    }
}

/// This host's latest reading of the source's login, as the app's usage
/// check records it: weekly `windows` that reset in an hour.
pub(super) fn read_login(state: &ServiceState, windows: &[(&str, Option<&str>, f64)]) {
    read_login_of(state, "move-account", 3_600, windows);
}

/// A reading of `credential` whose `windows` reset `resets_in_s` from now.
fn read_login_of(
    state: &ServiceState,
    credential: &str,
    resets_in_s: i64,
    windows: &[(&str, Option<&str>, f64)],
) {
    let now_s = now_ms().unwrap() / 1_000;
    let windows = windows
        .iter()
        .map(|(kind, model, used)| {
            json!({"id": "w", "kind": kind, "model": model, "usedPercent": used,
                "resetsAt": now_s + resets_in_s})
        })
        .collect::<Vec<_>>();
    fs::write(
        state.home.join("claude-usage-snapshots.json"),
        json!({"schemaVersion": 1, "snapshots": [{"credentialId": credential,
            "capturedAt": now_s - 60, "attemptedAt": now_s - 60, "error": null,
            "windows": windows}]})
        .to_string(),
    )
    .unwrap();
}

/// A Host types no limit for a session at Claude's own limit dialog, nor
/// when only a subagent's turn failed, and shells the session left keep it
/// working. This host's reading of its login says the account is used up
/// all the same, and then a switch goes at once: when the window that keeps
/// the agent's model waiting is full, that model's own or the one over every
/// model, never another model's, nor once it has reset, nor another login's.
/// What ran stopped on the limit, so the new session goes on with it, as
/// after a typed limit. Prompts scheduled for later carry over as at any
/// switch, and a hibernation keeps its rule (#2662).
#[tokio::test]
async fn a_switch_goes_at_once_when_the_reading_says_its_model_is_used_up() {
    let dialog = json!({"attention": "input_required", "attention_id": "dialog-1",
        "input_reason": "terminal_dialog"});
    let shells = json!({"activity": "working", "background_work": true});
    let running = json!({"activity": "working"});
    let every_model_full = [("weekly", None, 100.0)];
    let fable_full = [
        ("weekly", None, 72.0),
        ("modelWeekly", Some("Fable 5.1"), 100.0),
    ];
    let room_left = [("weekly", None, 72.0)];
    let busy = |runtime: &Value| match runtime["attention"].as_str() {
        Some(_) => "agent_attention_required",
        None if runtime["background_work"] == true => "agent_background_work",
        None => "agent_working",
    };
    for (label, model, windows, runtime, goes) in [
        (
            "every model, dialog",
            None,
            &every_model_full[..],
            &dialog,
            true,
        ),
        (
            "every model, shells",
            None,
            &every_model_full[..],
            &shells,
            true,
        ),
        (
            "its model",
            Some("claude-fable-5-2"),
            &fable_full[..],
            &dialog,
            true,
        ),
        (
            "its model, shells",
            Some("fable"),
            &fable_full[..],
            &shells,
            true,
        ),
        (
            "its model, a running turn",
            Some("fable"),
            &fable_full[..],
            &running,
            true,
        ),
        (
            "another model",
            Some("claude-opus-5-6"),
            &fable_full[..],
            &dialog,
            false,
        ),
        ("no model selected", None, &fable_full[..], &dialog, false),
        ("room left", Some("fable"), &room_left[..], &dialog, false),
    ] {
        let (_root, _destination, mut state, launcher) = setup_provider_running(
            Vec::new(),
            "claude",
            AgentInteractionProfileV1::NativeCli,
            model,
            CONVERSATION,
        )
        .await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", runtime.clone(), false, None);
        read_login(&state, windows);
        let answer = agent_runtime_transition_apply::apply(
            &state,
            "used-up-switch",
            switch_to(AgentInteractionProfileV1::NativeCli),
        )
        .await;
        assert!(launcher.requests().is_empty(), "{label}");
        if !goes {
            let error = answer.unwrap_err();
            assert_eq!(error.code, "agent_runtime_source_busy", "{label}");
            assert_eq!(reason(&error), Some(busy(runtime)), "{label}");
            assert_eq!(active_switch(&state).await, None, "{label}");
            continue;
        }
        // The fake Host stops nothing, so the switch goes no further.
        let admitted = active_switch(&state)
            .await
            .unwrap_or_else(|| panic!("{label}: {answer:?}"));
        assert_eq!(admitted.deferred_target, None, "{label}");
        assert_eq!(
            admitted.intent.continues_turn_stopped_by,
            Some(dure_app::AgentTurnFailureReasonV1::UsageLimit),
            "{label}"
        );
        assert_eq!(admitted.intent.pending_scheduled_prompts, None, "{label}");
    }

    for (label, credential, resets_in_s) in [
        ("a window that has reset", "move-account", -60),
        ("another login's reading", "other-account", 3_600),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", dialog.clone(), false, None);
        read_login_of(&state, credential, resets_in_s, &every_model_full);
        let error = agent_runtime_transition_apply::apply(
            &state,
            "used-up-switch",
            switch_to(AgentInteractionProfileV1::NativeCli),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "agent_runtime_source_busy", "{label}");
        assert_eq!(reason(&error), Some("agent_attention_required"), "{label}");
    }

    // Prompts it scheduled for later carry over, as at any switch, and
    // nothing ran to go on with.
    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", only_scheduled(), false, None);
    read_login(&state, &every_model_full);
    let _ = agent_runtime_transition_apply::apply(
        &state,
        "used-up-scheduled",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let admitted = active_switch(&state).await.unwrap();
    assert_eq!(admitted.intent.pending_scheduled_prompts, Some(Vec::new()));
    assert_eq!(admitted.intent.continues_turn_stopped_by, None);

    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", dialog.clone(), false, None);
    read_login(&state, &every_model_full);
    let mut hibernate = orchestration_backend_request(&state, "used-up-rest", "", Value::Null);
    hibernate.operation = "agent_runtime.hibernate".into();
    hibernate.expected.required_capabilities.clear();
    hibernate.body = json!({ "schemaVersion": 1, "agentId": "coordinator-1",
        "expectedSourceRevision": 1, "wakeAfterStop": false });
    let error = dispatch(&state, &hibernate).await.unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy");
    assert_eq!(reason(&error), Some("agent_attention_required"));
    assert_eq!(active_switch(&state).await, None);
}

/// An agent runs the model its conversation's latest turn records, as its
/// successor would launch with it, else the one its selection names: a full
/// window of that model counts, and the switch goes at once, its stop too.
/// Claude's limit message since names the model whose window the turn ran
/// out of, also after a `/model`; one over every model names none, and the
/// turn's model counts. A name no window of the account reports, such as
/// "Extra usage", is no model: the model is unknown, not the turn's. A model
/// the agent moved off, a `/model` since its latest turn, or no model at all,
/// keep the switch waiting, as another model's full window does (#2662).
#[tokio::test]
async fn a_switch_counts_the_model_its_conversation_runs() {
    let dialog = json!({"attention": "input_required", "attention_id": "dialog-1",
        "input_reason": "terminal_dialog"});
    let fable_full = [
        ("weekly", None, 72.0),
        ("modelWeekly", Some("Fable 5.1"), 100.0),
    ];
    let fable = Turn::Reply("claude-fable-5-2");
    let opus = Turn::Reply("claude-opus-5-6");
    for (label, selected, turns, goes) in [
        ("its turns ran Fable", None, &[fable][..], true),
        (
            "Claude's limit message since",
            None,
            &[fable, Turn::Limit("Fable")][..],
            true,
        ),
        (
            "Fable's own limit message after a /model to it",
            None,
            &[opus, Turn::ModelCommand, Turn::Limit("Fable")][..],
            true,
        ),
        (
            "its turns ran Fable, its selection names Opus",
            Some("opus"),
            &[fable][..],
            true,
        ),
        ("its selection names Fable", Some("fable"), &[][..], true),
        ("its turns ran Opus", None, &[opus][..], false),
        (
            "a weekly limit message after turns on Fable",
            None,
            &[fable, Turn::Limit("weekly")][..],
            true,
        ),
        (
            "a limit named after no window the account reports",
            None,
            &[fable, Turn::Limit("Extra usage")][..],
            false,
        ),
        ("it moved to Opus since", None, &[fable, opus][..], false),
        (
            "a /model since its latest turn",
            Some("fable"),
            &[fable, Turn::ModelCommand][..],
            false,
        ),
        ("no turn and no selection", None, &[][..], false),
    ] {
        let (root, _destination, mut state, launcher) = setup_provider_running(
            Vec::new(),
            "claude",
            AgentInteractionProfileV1::NativeCli,
            selected,
            CONVERSATION,
        )
        .await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", dialog.clone(), false, None);
        read_login(&state, &fable_full);
        record_turns(root.path(), turns);
        let answer = agent_runtime_transition_apply::apply(
            &state,
            "running-model-switch",
            switch_to(AgentInteractionProfileV1::NativeCli),
        )
        .await;
        assert!(launcher.requests().is_empty(), "{label}");
        if !goes {
            let error = answer.unwrap_err();
            assert_eq!(error.code, "agent_runtime_source_busy", "{label}");
            assert_eq!(reason(&error), Some("agent_attention_required"), "{label}");
            assert_eq!(active_switch(&state).await, None, "{label}");
            continue;
        }
        let admitted = active_switch(&state)
            .await
            .unwrap_or_else(|| panic!("{label}: {answer:?}"));
        assert_eq!(
            admitted.intent.continues_turn_stopped_by,
            Some(dure_app::AgentTurnFailureReasonV1::UsageLimit),
            "{label}"
        );
        assert!(
            agent_runtime_transition_apply::native::stop_reads_limit(&state, &admitted).await,
            "{label}: the stop reads the same conversation"
        );
        // It reads it again: a turn on another model since keeps the source.
        record_turns(root.path(), &[opus]);
        assert!(
            !agent_runtime_transition_apply::native::stop_reads_limit(&state, &admitted).await,
            "{label}: the stop reads the turns since"
        );
    }
}

/// What Claude records of the conversation, in order.
#[derive(Clone, Copy)]
enum Turn {
    /// A reply of the model it ran.
    Reply(&'static str),
    /// Its own message that a turn ran out of the named limit, which no
    /// model wrote.
    Limit(&'static str),
    /// The person running `/model`.
    ModelCommand,
}

/// Claude's records of `turns`, a second apart, the last a minute ago.
fn record_turns(root: &std::path::Path, turns: &[Turn]) {
    record_turns_ending(root, turns, now_ms().unwrap() - 60_000);
}

/// Claude's records of `turns`, a second apart, the last at `last_ms`.
fn record_turns_ending(root: &std::path::Path, turns: &[Turn], last_ms: i64) {
    let iso = |ms: i64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let count = i64::try_from(turns.len()).unwrap();
    let lines = (0..count)
        .zip(turns)
        .map(|(index, turn)| {
            let at = iso(last_ms - (count - 1 - index) * 1_000);
            match turn {
                Turn::Reply(model) => json!({"type": "assistant", "timestamp": at,
                    "requestedModel": model, "message": {"role": "assistant", "model": model,
                        "content": [{"type": "text", "text": "Done"}]}}),
                Turn::Limit(name) => json!({"type": "assistant", "timestamp": at,
                    "isApiErrorMessage": true, "error": "rate_limit", "isSidechain": false,
                    "message": {"role": "assistant", "model": "<synthetic>",
                        "content": [{"type": "text", "text": format!(
                            "You've hit your {name} limit · resets Dec 28 at 4pm (Asia/Seoul)")}]}}),
                Turn::ModelCommand => json!({"type": "user", "timestamp": at,
                    "message": {"role": "user", "content": "<command-name>/model</command-name>\n\
                        <command-message>model</command-message>\n<command-args></command-args>"}}),
            }
        })
        .collect::<Vec<_>>();
    append_records(root, &lines);
}

/// After Dure relaunched the Agent with a model of its own, as a person picked
/// it, that model runs: the turns before ran the one it left, and say nothing
/// of the limit, also after a later change that carried the model over. A
/// turn written since counts again, and so do the turns before a change that
/// carried their model over (#2662).
#[tokio::test]
async fn a_switch_counts_the_model_dure_relaunched_the_agent_with() {
    let dialog = json!({"attention": "input_required", "attention_id": "dialog-1",
        "input_reason": "terminal_dialog"});
    let fable_full = [
        ("weekly", None, 72.0),
        ("modelWeekly", Some("Fable 5.1"), 100.0),
    ];
    let fable = Turn::Reply("claude-fable-5-2");
    let opus = Turn::Reply("claude-opus-5-6");
    let pick_opus = Relaunch::Picked("claude-opus-5-6");
    for (label, relaunches, before, since, goes) in [
        (
            "a pick of Opus after turns on Fable",
            &[pick_opus][..],
            &[fable][..],
            &[][..],
            false,
        ),
        (
            "a pick of Fable after turns on Opus",
            &[Relaunch::Picked("claude-fable-5-2")][..],
            &[opus][..],
            &[][..],
            true,
        ),
        (
            "a pick of Opus after turns on Fable, then a switch that carried it over",
            &[pick_opus, Relaunch::Carried][..],
            &[fable][..],
            &[][..],
            false,
        ),
        (
            "a turn on Fable since a pick of Opus",
            &[pick_opus][..],
            &[opus][..],
            &[fable][..],
            true,
        ),
        (
            "a change that carried its model over from turns on Fable",
            &[Relaunch::Carried][..],
            &[fable][..],
            &[][..],
            true,
        ),
        (
            "a change of permission mode only, after turns on Fable",
            &[Relaunch::PermissionOnly][..],
            &[fable][..],
            &[][..],
            true,
        ),
    ] {
        let (root, _destination, mut state, launcher) = setup_provider_running(
            Vec::new(),
            "claude",
            AgentInteractionProfileV1::NativeCli,
            None,
            CONVERSATION,
        )
        .await;
        let now = now_ms().unwrap();
        record_turns_ending(root.path(), before, now - 60_000);
        for (at_ms, relaunch) in (now - 30_000..).step_by(1_000).zip(relaunches) {
            relaunched_with(&state, *relaunch, at_ms).await;
        }
        record_turns_ending(root.path(), since, now - 10_000);
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", dialog.clone(), false, None);
        read_login(&state, &fable_full);
        let mut body = switch_to(AgentInteractionProfileV1::NativeCli);
        body.expected_source_revision = Some(1 + i64::try_from(relaunches.len()).unwrap());
        let answer =
            agent_runtime_transition_apply::apply(&state, "relaunched-model-switch", body).await;
        assert!(launcher.requests().is_empty(), "{label}");
        if !goes {
            let error = answer.unwrap_err();
            assert_eq!(error.code, "agent_runtime_source_busy", "{label}");
            assert_eq!(reason(&error), Some("agent_attention_required"), "{label}");
            assert_eq!(active_switch(&state).await, None, "{label}");
            continue;
        }
        let admitted = active_switch(&state)
            .await
            .unwrap_or_else(|| panic!("{label}: {answer:?}"));
        assert_eq!(
            admitted.intent.continues_turn_stopped_by,
            Some(dure_app::AgentTurnFailureReasonV1::UsageLimit),
            "{label}"
        );
        assert!(
            agent_runtime_transition_apply::native::stop_reads_limit(&state, &admitted).await,
            "{label}: the stop reads the same records"
        );
    }
}

/// A move after Dure relaunched the Agent with a model of its own launches
/// with that model, not with the one its turns before ran (#2662).
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_move_after_a_relaunch_launches_with_its_model() {
    let (root, _destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
    let now = now_ms().unwrap();
    record_turns_ending(
        root.path(),
        &[Turn::Reply("claude-fable-5-2")],
        now - 60_000,
    );
    relaunched_with(&state, Relaunch::Picked("claude-opus-5-6"), now - 30_000).await;
    let plan = preview(&state, "move-after-relaunch").await.unwrap()["plan"].clone();
    write_provider_inspection(&state, "claude", CONVERSATION, "exited", Some(&plan), None);
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    apply(&state, plan).await.unwrap();
    let requests = launcher.requests();
    assert_eq!(requests.len(), 1);
    let arguments = &requests[0].provider_arguments;
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["--model", "claude-opus-5-6"]),
        "{arguments:?}"
    );
}

/// A change that relaunched the Agent, as [`relaunched_with`] stores it.
#[derive(Clone, Copy)]
enum Relaunch {
    /// With this model of its own, as a person's pick of it does.
    Picked(&'static str),
    /// With none of its own, as a move to another project does.
    Carried,
    /// With another permission mode only, which carries its model over too.
    PermissionOnly,
}

/// Stores the committed change that relaunched the Agent at `at_ms`, and the
/// selection it made.
async fn relaunched_with(state: &ServiceState, relaunch: Relaunch, at_ms: i64) {
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    let source = state
        .store
        .agent_runtime_selection(&agent)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    let target_launch_selection = match relaunch {
        Relaunch::Picked(model) => Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort: None,
            permission_mode: None,
        }),
        Relaunch::PermissionOnly => Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: source.model.clone(),
            effort: source.effort.clone(),
            permission_mode: Some(
                if source.permission_mode == ProviderPermissionModeV1::AutoEdit {
                    ProviderPermissionModeV1::Default
                } else {
                    ProviderPermissionModeV1::AutoEdit
                },
            ),
        }),
        Relaunch::Carried => None,
    };
    let intent = match target_launch_selection {
        Some(target_launch_selection) => {
            let operation = format!("relaunch-{}", source.revision);
            dure_app::AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id: OperationIdV1::new(&operation).unwrap(),
                idempotency_key: operation,
                source: source.clone(),
                source_authority: dure_app::AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: authority.clone(),
                },
                source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
                    Some(CONVERSATION.into()),
                )
                .unwrap(),
                target_interaction_profile: source.interaction_profile,
                target_execution_profile: source.execution_profile.clone(),
                target_launch_selection: Some(target_launch_selection),
                workspace_move: None,
                requested_at_ms: at_ms,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
            }
        }
        None => {
            let key = format!("carried-{}", source.revision);
            let mut plan = preview(state, &key).await.unwrap()["plan"].clone();
            plan["requestedAtMs"] = json!(at_ms);
            serde_json::from_value(plan).unwrap()
        }
    };
    let operation = intent.operation_id.as_str().to_owned();
    let selection = intent.target_selection_at(at_ms).unwrap();
    let target = dure_app::AgentRuntimeBindingAuthorityV1::NativeCli { authority };
    let committed = json!({"schemaVersion": 1, "intent": intent, "state": "committed",
        "targetAuthority": target, "targetLaunchIdempotencyKey": format!("{operation}-launch"),
        "journalRevision": 4, "createdAtMs": at_ms, "updatedAtMs": at_ms});
    let record: AgentRuntimeTransitionRecordV1 = serde_json::from_value(committed.clone()).unwrap();
    record.validate().unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, 'coordinator-1', 'committed', 4, ?3, ?4, ?4)",
    )
    .bind(&operation)
    .bind(&record.intent.idempotency_key)
    .bind(committed.to_string())
    .bind(at_ms)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE agent_runtime_selections SET revision = ?1, selected_by_operation_id = ?2, \
         selection_json = ?3, updated_at_ms = ?4 WHERE agent_id = 'coordinator-1'",
    )
    .bind(selection.revision)
    .bind(&operation)
    .bind(serde_json::to_string(&selection).unwrap())
    .bind(at_ms)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let stored = state
        .store
        .agent_runtime_transition(&OperationIdV1::new(&operation).unwrap())
        .await;
    assert!(matches!(stored, Ok(Some(_))), "{stored:?}");
}

/// A change asked to wait for rest ends no work (#3902). Another model on
/// the account the Agent runs on is no way past that account's limit, so it
/// waits at the dialog whatever the reading says. A change to another
/// account goes at once, as a person's switch does (#2662).
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_change_that_waits_for_rest_goes_over_a_used_up_reading_only_to_another_account() {
    use dure_app::AgentRuntimeAtRestStore;

    let dialog = json!({"attention": "input_required", "attention_id": "dialog-1",
        "input_reason": "terminal_dialog"});
    let every_model_full: [(&str, Option<&str>, f64); 1] = [("weekly", None, 100.0)];
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    for (label, to_another_account) in [("its own account", false), ("another account", true)] {
        let (_root, _destination, mut state, launcher) = setup_provider(Vec::new(), "claude").await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", dialog.clone(), false, None);
        read_login(&state, &every_model_full);
        let mut body = switch_to(AgentInteractionProfileV1::NativeCli);
        if !to_another_account {
            body.target_execution_profile = None;
            body.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(
                    dure_app::AgentSpawnModelSelectionV1::parse("claude-sonnet-5-5").unwrap(),
                ),
                effort: None,
                permission_mode: None,
            });
        }
        let mut request = orchestration_backend_request(&state, "used-up-at-rest", "", Value::Null);
        request.operation = "agent_runtime.transition".into();
        request.expected.required_capabilities.clear();
        request.body = serde_json::to_value(&body).unwrap();
        request.body["atRest"] = json!({});
        let answer = dispatch(&state, &request).await;
        assert!(launcher.requests().is_empty(), "{label}");
        let waits = state.store.agent_runtime_at_rest_row(&agent).await.unwrap();
        if to_another_account {
            // The fake Host stops nothing, so the switch goes no further.
            let admitted = active_switch(&state)
                .await
                .unwrap_or_else(|| panic!("{label}: {answer:?}"));
            assert_eq!(
                admitted.intent.continues_turn_stopped_by,
                Some(dure_app::AgentTurnFailureReasonV1::UsageLimit),
                "{label}"
            );
            assert_eq!(waits, None, "{label}");
            continue;
        }
        let answer = answer.unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(
            answer["reasonCode"], "agent_attention_required",
            "{label}: {answer}"
        );
        assert!(answer.get("receipt").is_none(), "{label}: {answer}");
        assert!(waits.is_some(), "{label}");
        assert_eq!(active_switch(&state).await, None, "{label}");
    }
}

/// An update's restart, asked to wait for scheduled tasks or not.
fn update_request(
    state: &ServiceState,
    attempt: &str,
    scheduled_work_holds: bool,
) -> BackendRequest {
    let mut request = orchestration_backend_request(state, attempt, "", Value::Null);
    request.operation = "agent_runtime.hibernate".into();
    request.expected.required_capabilities.clear();
    request.body = json!({ "schemaVersion": 1, "agentId": "coordinator-1",
        "expectedSourceRevision": 1, "wakeAfterStop": true });
    if scheduled_work_holds {
        request.body["scheduledWorkHolds"] = json!(true);
    }
    request
}

/// Appends `lines` to the account's copy of the conversation.
fn append_records(root: &std::path::Path, lines: &[Value]) {
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(root.join(format!(
            ".claude/projects/original-project/{CONVERSATION}.jsonl"
        )))
        .unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
}

/// Claude's own record of a background shell that still runs.
fn record_shell(root: &std::path::Path) {
    let now = now_ms().unwrap();
    let at = |seconds_ago: i64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now - seconds_ago * 1_000)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    append_records(
        root,
        &[
            json!({"type": "assistant", "timestamp": at(40), "message": {
                "id": "message-shell", "role": "assistant", "content": [{
                    "type": "tool_use", "id": "tool-shell", "name": "Bash",
                    "input": {"command": "sleep 600", "description": "Run the release checks",
                        "run_in_background": true}}]}}),
            json!({"type": "user", "timestamp": at(39), "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "tool-shell", "content": "ok"}]},
                "toolUseResult": {"backgroundTaskId": "shell-1", "stdout": "", "stderr": "",
                    "interrupted": false}}),
        ],
    );
}

/// Claude's own record of a recurring cron job the conversation scheduled,
/// as Claude Code writes it, in the account's copy of the conversation.
pub(super) fn record_cron_job(root: &std::path::Path, job: &str) {
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let iso = |ms: u64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).unwrap())
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let call = format!("tool-{job}");
    let lines = [
        json!({"type": "assistant", "timestamp": iso(now - 60_000), "message": {
            "id": format!("message-{job}"), "role": "assistant", "content": [{
                "type": "tool_use", "id": call, "name": "CronCreate",
                "input": {"cron": "*/5 * * * *", "prompt": "Check the inbox", "recurring": true}}]}}),
        json!({"type": "user", "timestamp": iso(now - 59_000), "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": call, "content": "ok"}]},
            "toolUseResult": {"id": job, "humanSchedule": "*/5 * * * *", "recurring": true,
                "durable": false, "nextFireAt": now + 60_000}}),
    ];
    append_records(root, &lines);
}

/// Claude's own record that the conversation removed the cron job `job`.
pub(super) fn record_cron_delete(root: &std::path::Path, job: &str) {
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_ms().unwrap())
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    append_records(
        root,
        &[json!({"type": "assistant", "timestamp": at, "message": {
            "id": format!("message-delete-{job}"), "role": "assistant", "content": [{
                "type": "tool_use", "id": format!("tool-delete-{job}"), "name": "CronDelete",
                "input": {"id": job}}]}})],
    );
}

/// Claude's own record of a `ScheduleWakeup` call, as Claude Code (2.1.353)
/// writes it, due `due_in_ms` from now.
pub(super) fn record_wakeup(root: &std::path::Path, due_in_ms: i64) {
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let iso = |ms: i64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let lines = [
        json!({"type": "assistant", "timestamp": iso(now - 30_000), "message": {
            "id": "message-wakeup", "role": "assistant", "content": [{
                "type": "tool_use", "id": "tool-wakeup", "name": "ScheduleWakeup",
                "input": {"delaySeconds": 900, "reason": "Watch the deploy",
                    "prompt": "Check the deploy"}}]}}),
        json!({"type": "user", "timestamp": iso(now - 29_000), "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "tool-wakeup", "content": "ok"}]},
            "toolUseResult": {"scheduledFor": now + due_in_ms, "clampedDelaySeconds": 900,
                "wasClamped": false, "endsTurnWhenAlone": false}}),
    ];
    append_records(root, &lines);
}

/// Claude's own record of a wakeup due 100 ms inside the three minutes a live
/// session has to fire one before `asked_at_ms`: pending as of then, and
/// taken as fired as of a second later.
fn record_wakeup_pending_only_as_of(root: &std::path::Path, asked_at_ms: i64) {
    use dure_provider_profile::background_work::read_claude_pending_wakeup;
    record_wakeup(root, asked_at_ms - 179_900 - now_ms().unwrap());
    // The reader's own answer, should that room ever change.
    let records = root.join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    ));
    let asked = u64::try_from(asked_at_ms).unwrap();
    assert!(read_claude_pending_wakeup(&records, asked).is_some());
    assert!(read_claude_pending_wakeup(&records, asked + 1_000).is_none());
}

/// The automatic update's restart waits for an agent's scheduled tasks
/// (#2694). The Host reports them only after a turn that ended normally, so
/// the restart also waits at a turn that settled on an error, whether or not
/// the records name a task, and where only the records name one, as after a
/// resume with no turn since. Each is refused and nothing stops; a limit is
/// such an error. Without the field, each answers as before, and a limit
/// alone no longer holds it (#2662).
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_that_waits_for_scheduled_tasks_takes_no_agent_that_may_hold_them() {
    let provider_error = json!({"attention": "error", "attention_id": "attention-3", "turn_failure": "provider_error"});
    let usage_limit =
        json!({"attention": "error", "attention_id": "attention-4", "turn_failure": "usage_limit"});
    let cases = [
        (
            "scheduled-only",
            only_scheduled(),
            true,
            "agent_background_work",
            None,
        ),
        (
            "provider-error",
            provider_error,
            false,
            "agent_attention_required",
            None,
        ),
        // The Host reports plain waiting and no turn, as after a resume.
        (
            "resumed",
            json!({"turn_completed_count": "0"}),
            true,
            "agent_background_work",
            None,
        ),
        (
            "usage-limit",
            usage_limit,
            false,
            "agent_attention_required",
            None,
        ),
    ];
    for (case, runtime, recorded, held, without) in cases {
        for scheduled_work_holds in [true, false] {
            let (root, _destination, mut state, launcher) =
                setup_provider(Vec::new(), "claude").await;
            make_fixture_mutation_authority(&mut state);
            write_restart_inspection(&mut state, "claude", runtime.clone(), false, None);
            if recorded {
                record_cron_job(root.path(), "job-1");
            }
            let answer =
                dispatch(&state, &update_request(&state, case, scheduled_work_holds)).await;
            let expected = if scheduled_work_holds {
                Some(held)
            } else {
                without
            };
            let label = format!("{case}, holds {scheduled_work_holds}");
            match expected {
                Some(expected) => {
                    let refused = answer.unwrap_err();
                    assert_eq!(refused.code, "agent_runtime_source_busy", "{label}");
                    assert_eq!(reason(&refused), Some(expected), "{label}: {refused:?}");
                    assert_eq!(refused.disposition, BackendFailureDispositionV1::RetrySame);
                    if expected == "agent_background_work" {
                        let work = &refused.details.as_ref().unwrap()["backgroundWork"];
                        assert_eq!(work["scheduledOnly"], true, "{label}: {work}");
                        assert_eq!(work["scheduled"][0]["id"], "job-1", "{label}: {work}");
                        assert_eq!(work["items"], json!([]), "{label}: {work}");
                    }
                    assert_eq!(active_switch(&state).await, None, "{label}");
                }
                // Admitted; the fake Host stops nothing, so it goes no further.
                None => {
                    let admitted = active_switch(&state)
                        .await
                        .unwrap_or_else(|| panic!("{label}: {answer:?}"));
                    assert_eq!(
                        admitted.deferred_target,
                        Some(dure_app::AgentRuntimeDeferredTargetV1::WakeAfterStop),
                        "{label}"
                    );
                }
            }
            assert!(launcher.requests().is_empty(), "{label}");
        }
    }
}

/// A turn that the person interrupts at an approval has no end that names
/// the work it started, so its Host reports plain waiting (#1714). An idle
/// hibernation, which nobody asked for, then takes no agent whose records
/// name work still pending; one a person asks for goes ahead.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_idle_hibernation_takes_no_agent_whose_records_name_pending_work() {
    use agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    type Record = fn(&std::path::Path);
    let cases: [(&str, Option<Record>); 4] = [
        ("nothing", None),
        ("cron job", Some(|root| record_cron_job(root, "job-1"))),
        ("wakeup", Some(|root| record_wakeup(root, 600_000))),
        ("shell", Some(record_shell)),
    ];
    for (case, record) in cases {
        for asked in [false, true] {
            let label = format!("{case}, asked {asked}");
            let (root, _destination, mut state, launcher) =
                setup_provider(Vec::new(), "claude").await;
            make_fixture_mutation_authority(&mut state);
            write_restart_inspection(&mut state, "claude", json!({}), false, None);
            if let Some(record) = record {
                record(root.path());
            }
            // The fake Host stops nothing, so an admitted one goes no further.
            let refused = if asked {
                let mut request = update_request(&state, "asked", false);
                request.body["wakeAfterStop"] = json!(false);
                dispatch(&state, &request)
                    .await
                    .err()
                    .map(|error| error.code)
            } else {
                let agent_id = AgentIdV1::new("coordinator-1").unwrap();
                let idle_after = std::time::Duration::from_secs(60);
                hibernate_if_host_idle(&state, &agent_id, 1, idle_after)
                    .await
                    .err()
            };
            let admitted = active_switch(&state).await;
            if record.is_some() && !asked {
                assert_eq!(refused.as_deref(), Some("agent_background_work"), "{label}");
                assert_eq!(admitted, None, "{label}");
            } else {
                assert!(admitted.is_some(), "{label}: {refused:?}");
            }
            assert!(launcher.requests().is_empty(), "{label}");
        }
    }
}

/// #3928: an agent whose last turn failed rests too, and its rest keeps why.
/// Its idle time is counted from when this backend saw the failure: a Host
/// counts none after one, so nothing it says about that is used.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_idle_hibernation_after_a_failed_turn_keeps_the_failure() {
    use agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    use std::time::Duration;
    for (attention, failure) in [
        (json!({}), None),
        (
            json!({"attention": "error", "attention_id": "attention-3", "turn_failure": "provider_error"}),
            Some(dure_app::AgentRestAfterFailureV1 {
                reason: Some(dure_app::AgentTurnFailureReasonV1::ProviderError),
            }),
        ),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", attention, false, None);
        let agent_id = AgentIdV1::new("coordinator-1").unwrap();
        // Its Host says two minutes, which count for no failed turn.
        let _ = hibernate_if_host_idle(&state, &agent_id, 1, Duration::from_secs(60)).await;
        if failure.is_some() {
            assert_eq!(active_switch(&state).await, None);
            // A newer Host says when the failure began.
            let error = |since: i64| {
                json!({"attention": "error", "attention_id": "attention-3", "turn_failure": "provider_error",
                    "attention_since_unix_ms": since})
            };
            let now = now_ms().unwrap();
            write_restart_inspection(&mut state, "claude", error(now - 30_000), false, None);
            let _ = hibernate_if_host_idle(&state, &agent_id, 1, Duration::from_secs(60)).await;
            assert_eq!(active_switch(&state).await, None);
            write_restart_inspection(&mut state, "claude", error(now - 90_000), false, None);
            let _ = hibernate_if_host_idle(&state, &agent_id, 1, Duration::from_secs(60)).await;
        }
        let admitted = active_switch(&state).await.unwrap();
        assert_eq!(admitted.rests_after_failure, failure);
    }
}

/// An agent somebody keeps awake (#3928) is not even asked to rest, however
/// long its Host has seen it idle.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_idle_hibernation_takes_no_agent_kept_awake() {
    use agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let idle_after = std::time::Duration::from_secs(60);
    state.store.keep_agent_awake(&agent_id, true).await.unwrap();
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("runtime_idle_kept_awake".to_owned())
    );
    assert_eq!(active_switch(&state).await, None);

    state
        .store
        .keep_agent_awake(&agent_id, false)
        .await
        .unwrap();
    let _ = hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await;
    assert!(active_switch(&state).await.is_some());
}

/// Only the records name a wake that a Claude agent scheduled for itself
/// (#3928): while they can't be read, no idle rule takes it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_idle_hibernation_takes_no_agent_whose_records_cannot_be_read() {
    use agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let idle_after = std::time::Duration::from_secs(60);
    let records = root.path().join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    ));
    let away = root.path().join("records-away.jsonl");
    fs::rename(&records, &away).unwrap();
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("runtime_idle_records_unreadable".to_owned())
    );
    assert_eq!(active_switch(&state).await, None);

    fs::rename(&away, &records).unwrap();
    let _ = hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await;
    assert!(active_switch(&state).await.is_some());
}

/// A repeated `source_retained` idle rest backs off exponentially, does not
/// append another `source_retained` row or duplicate `source_kept` log entry
/// when retried for the same reason, and starts fresh after a new turn.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn repeated_idle_source_retained_backs_off_without_storing_duplicate_rows() {
    use agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    use std::time::Duration;

    let (_root, _destination, mut state, _launcher) =
        setup_provider(Vec::new(), "antigravity").await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let idle_after = Duration::from_secs(1);

    let write_flaky_hmux = |state: &mut ServiceState,
                            revision: &str,
                            output_seq: &str,
                            turns: &str,
                            counter_name: &str| {
        let make_source = |conversation: &str| {
            source_inspection(
                "antigravity",
                "ready",
                Some(json!({
                    "output_seq": output_seq,
                    "created_unix_ms": "1",
                    "semanticIdleMs": "120000",
                    "capabilities": [hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY],
                    "controllerInputPending": false,
                    "agentRuntimeState": {
                        "terminal_epoch": "coordinator-terminal",
                        "revision": revision,
                        "observed_through_output_seq": output_seq,
                        "lifecycle": "running",
                        "activity": "waiting",
                        "attention": "none",
                        "attention_id": null,
                        "source": "provider_event",
                        "turn_completed_count": turns
                    },
                    "providerConversationIdentity": {
                        "session_id": "coordinator-session",
                        "workspace_id": "coordinator-workspace",
                        "runner_principal": "coordinator-runner",
                        "runner_instance": "coordinator-instance",
                        "channel_epoch": "1",
                        "host_instance_id": "coordinator-host",
                        "terminal_epoch": "coordinator-terminal",
                        "revision": "1",
                        "observed_through_output_seq": output_seq,
                        "provider_id": "antigravity",
                        "conversation_id": conversation,
                        "source": "provider_event"
                    }
                })),
            )
        };
        let capture_source = make_source(CONVERSATION);
        let mismatch_source = make_source("other-conversation");
        let counter = state.hmux_identity.discovery_root.join(counter_name);
        let _ = fs::remove_file(&counter);
        // Calls 1 (capture) and 2 (admission) observe the matching conversation;
        // call 3 (inside stop_source) sees a mismatched conversation and keeps
        // the source with KeptCause::NotAsPlanned (`session_not_as_planned`).
        write_fixture_executable(
            &state.hmux_identity.executable_path,
            format!(
                "#!/bin/sh\n\
                 n=0\n\
                 if [ -f \"{counter}\" ]; then n=$(cat \"{counter}\"); fi\n\
                 n=$((n + 1))\n\
                 printf '%s' \"$n\" > \"{counter}\"\n\
                 if [ \"$n\" -ge 3 ]; then printf '%s' '{mismatch_source}'; else printf '%s' '{capture_source}'; fi\n",
                counter = counter.display(),
            ),
        );
        state.stop_patience = UNKNOWN_STOP_PATIENCE;
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &state.hmux_identity.executable_path,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
    };

    let retained_rows = |state: &ServiceState| {
        let store = state.store.clone();
        async move {
            let (rows, _) = store.recent_agent_runtime_transitions().await.unwrap();
            rows.into_iter()
                .filter(|row| row.state == AgentRuntimeTransitionStateV1::SourceRetained)
                .count()
        }
    };

    let _ = crate::backend_log::take_recorded();
    write_flaky_hmux(&mut state, "3", "9", "1", "count-1");
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("agent_runtime_source_retained".to_owned())
    );
    assert_eq!(retained_rows(&state).await, 1);
    let kept_logs = crate::backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "source_kept")
        .count();
    assert_eq!(kept_logs, 1, "first refusal logs source_kept once");

    // Immediate retry within the 1s backoff is skipped without touching SQLite.
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("agent_runtime_source_retained".to_owned())
    );
    assert_eq!(retained_rows(&state).await, 1);

    // Wait out the 1s backoff and bump output_seq so the retry forms a brand-new
    // attempt ID while keeping the same observed terminal stamp.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    write_flaky_hmux(&mut state, "3", "10", "1", "count-2");
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("agent_runtime_source_retained".to_owned())
    );
    assert_eq!(
        retained_rows(&state).await,
        1,
        "a repeated identical refusal must discard its admitted row instead of storing another"
    );
    let duplicate_kept_logs = crate::backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "source_kept")
        .count();
    assert_eq!(
        duplicate_kept_logs, 0,
        "a repeated identical refusal must not log source_kept again"
    );

    // Backoff doubled to 2s: another 1.1s wait is still held back (no 3rd call).
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    write_flaky_hmux(&mut state, "3", "11", "1", "count-3");
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("agent_runtime_source_retained".to_owned())
    );
    assert_eq!(
        fs::read_to_string(state.hmux_identity.discovery_root.join("count-3")).unwrap(),
        "1",
        "only capture inspected the session while backed off; stop_source was not called"
    );

    // A new turn (revision 4, turn_completed_count 2) resets backoff and starts
    // fresh immediately without waiting out the 2s hold.
    write_flaky_hmux(&mut state, "4", "12", "2", "count-4");
    assert_eq!(
        hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await,
        Err("agent_runtime_source_retained".to_owned())
    );
    assert_eq!(
        retained_rows(&state).await,
        2,
        "after a new turn, a fresh refusal records a new row"
    );
}

/// No message can wake a Cursor terminal, so one that a person started stays
/// awake (#3928). An Antigravity terminal rests.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_idle_terminal_that_no_message_wakes_stays_awake() {
    use agent_runtime_transition_apply::deferred::idle::{IdleRule, Look, look_at_terminal};
    for provider in ["cursor", "antigravity"] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), provider).await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, provider, json!({}), false, None);
        let agent_id = AgentIdV1::new("coordinator-1").unwrap();
        let rule = IdleRule {
            after: std::time::Duration::from_secs(60),
            revision: 1,
            scheduled: false,
        };
        let look = look_at_terminal(&state, &agent_id, rule).await;
        let stopped = active_switch(&state).await;
        if provider == "cursor" {
            assert!(
                matches!(&look, Ok(Look::Held(_, reason)) if reason == "runtime_idle_not_woken_by_message"),
                "{look:?}"
            );
            assert_eq!(stopped, None);
        } else {
            // The fixture's Host never confirms the stop the rest asked for.
            assert!(stopped.is_some(), "it goes to rest: {look:?}");
        }
    }
}

/// A resumed Antigravity terminal reports `process_lifecycle` with `idle` (or a
/// freed `Approve plan` open review) and `semanticIdleMs: null` until its first
/// turn in the new process (#5377). The idle coordinator tracks its quiet time
/// on that state and rests it once `after` elapses, while output changes,
/// unsent text, background/scheduled work, active turns, unfreed reviews, plain
/// `done`, or a held first prompt keep it awake.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_resumed_antigravity_agent_rests_before_its_first_report_unless_busy_or_drafting() {
    use agent_runtime_transition_apply::deferred::idle::{IdleRule, Look, look_at_terminal};
    use std::time::Duration;

    let write_before_first_report = |state: &mut ServiceState,
                                     output_seq: &str,
                                     pending: bool,
                                     runtime_overrides: Value| {
        let mut agent_state = json!({
            "terminal_epoch": "coordinator-terminal",
            "revision": "2",
            "observed_through_output_seq": output_seq,
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "source": "process_lifecycle",
            "turn_completed_count": "0",
            "program_status": { "state": "idle", "app": "antigravity" },
        });
        agent_state
            .as_object_mut()
            .unwrap()
            .extend(runtime_overrides.as_object().unwrap().clone());
        let source = source_inspection(
            "antigravity",
            "ready",
            Some(json!({
                "output_seq": output_seq,
                "created_unix_ms": "1",
                "semanticIdleMs": null,
                "capabilities": [hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY],
                "controllerInputPending": pending,
                "agentRuntimeState": agent_state,
                "providerConversationIdentity": {
                    "session_id": "coordinator-session",
                    "workspace_id": "coordinator-workspace",
                    "runner_principal": "coordinator-runner",
                    "runner_instance": "coordinator-instance",
                    "channel_epoch": "1",
                    "host_instance_id": "coordinator-host",
                    "terminal_epoch": "coordinator-terminal",
                    "revision": "1",
                    "observed_through_output_seq": output_seq,
                    "provider_id": "antigravity",
                    "conversation_id": CONVERSATION,
                    "source": "launch_request"
                }
            })),
        );
        write_session_inspections(state, &source, &Value::Null);
        state.stop_patience = UNKNOWN_STOP_PATIENCE;
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &state.hmux_identity.executable_path,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
    };

    let rule = IdleRule {
        after: Duration::from_millis(120),
        revision: 1,
        scheduled: false,
    };

    for (label, status) in [
        ("idle", json!({ "state": "idle", "app": "antigravity" })),
        (
            "freed open review",
            json!({ "state": "done", "app": "antigravity", "message": "Approve plan" }),
        ),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "antigravity").await;
        make_fixture_mutation_authority(&mut state);
        let agent_id = AgentIdV1::new("coordinator-1").unwrap();

        write_before_first_report(&mut state, "5", false, json!({ "program_status": status }));
        let first = look_at_terminal(&state, &agent_id, rule).await;
        assert!(
            matches!(first, Ok(Look::Idle(_))),
            "{label}: first observation must start the clock without resting early: {first:?}"
        );
        assert_eq!(active_switch(&state).await, None);

        // Output advancing before `after` elapses resets the quiet clock:
        // sleeping 70ms before and 70ms after (140ms total > 120ms `after`)
        // must still not rest because only 70ms elapsed on `output_seq = "6"`.
        tokio::time::sleep(Duration::from_millis(70)).await;
        write_before_first_report(&mut state, "6", false, json!({ "program_status": status }));
        let reset = look_at_terminal(&state, &agent_id, rule).await;
        assert!(
            matches!(reset, Ok(Look::Idle(elapsed)) if elapsed < Duration::from_millis(50)),
            "{label}: output change must reset the before-first-report clock: {reset:?}"
        );
        assert_eq!(active_switch(&state).await, None);

        tokio::time::sleep(Duration::from_millis(70)).await;
        let still_waiting = look_at_terminal(&state, &agent_id, rule).await;
        assert!(
            matches!(still_waiting, Ok(Look::Idle(_))),
            "{label}: total elapsed exceeds after, but reset clock must keep waiting: {still_waiting:?}"
        );
        assert_eq!(active_switch(&state).await, None);

        // Staying quiet past `after` on `output_seq = "6"` admits the rest.
        tokio::time::sleep(Duration::from_millis(90)).await;
        let _ = look_at_terminal(&state, &agent_id, rule).await;
        assert!(
            active_switch(&state).await.is_some(),
            "{label}: resumed Antigravity agent must go to rest after staying quiet"
        );
    }

    // Invariant: unsent text, active work, background/scheduled prompts, plain
    // `done`, unfreed reviews, or held first prompts are never put to rest.
    for (label, pending, overrides, expected_err) in [
        (
            "unsent draft",
            true,
            json!({}),
            "hmux_controller_input_pending",
        ),
        (
            "working turn",
            false,
            json!({ "activity": "working" }),
            "hmux_agent_runtime_not_quiescent",
        ),
        (
            "background work",
            false,
            json!({ "background_work": true }),
            "hmux_agent_runtime_not_quiescent",
        ),
        (
            "scheduled prompts",
            false,
            json!({ "background_work": true, "scheduled_only": true }),
            "hmux_agent_runtime_not_quiescent",
        ),
        (
            "plain done",
            false,
            json!({ "program_status": { "state": "done", "app": "antigravity" } }),
            "hmux_semantic_idle_observation_unavailable",
        ),
        (
            "unfreed review",
            false,
            json!({
                "program_status": {
                    "state": "blocked",
                    "blocked_kind": "permission",
                    "app": "antigravity",
                    "message": "Approve plan"
                }
            }),
            "hmux_semantic_idle_observation_unavailable",
        ),
        (
            "held first prompt",
            false,
            json!({ "fresh_prompt": { "state": "held" } }),
            "hmux_semantic_idle_observation_unavailable",
        ),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "antigravity").await;
        make_fixture_mutation_authority(&mut state);
        let agent_id = AgentIdV1::new("coordinator-1").unwrap();
        write_before_first_report(&mut state, "5", pending, overrides);
        let look = look_at_terminal(&state, &agent_id, rule).await;
        assert_eq!(look, Err(expected_err.to_owned()), "{label}");
        assert_eq!(active_switch(&state).await, None, "{label}");
    }
}

/// An adopted session's account can lack its generation (#3928). Its records
/// are those of the folder registered for that account.
#[tokio::test]
async fn the_records_of_an_account_without_a_generation_can_be_read() {
    use agent_runtime_transition_apply::source_background_work::work_records_readable;
    let (root, _destination, state, _launcher) = setup_provider(Vec::new(), "claude").await;
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let mut source = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let accounts = root.path().join("accounts");
    let folder = accounts.join("claude-adopted");
    dure_private_files::create_private_folders(&folder).unwrap();
    let registration = provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
        schema_version: 1,
        provider_id: "claude".into(),
        reference_id: "adopted".into(),
        profile_directory_name: "claude-adopted".into(),
    };
    state
        .credential_profiles
        .register(registration)
        .await
        .unwrap();
    source.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "adopted".into(),
        credential_generation: None,
    };
    assert!(!work_records_readable(&state, &source, CONVERSATION).await);
    fs::rename(
        root.path().join(".claude/projects"),
        folder.join("projects"),
    )
    .unwrap();
    assert!(work_records_readable(&state, &source, CONVERSATION).await);
}

/// A child's result wakes only an agent that has an inbox (#3928), so one
/// without stays awake while a child of its may still report.
#[tokio::test]
async fn an_idle_hibernation_takes_no_agent_that_would_miss_its_childs_result() {
    use super::super::child_result_delivery_tests::spawn_child_linked_to;
    use agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    let idle_after = std::time::Duration::from_secs(60);
    for (inbox, child_ended, told) in [
        (false, false, false),
        (false, true, false),
        (false, false, true),
        (true, false, false),
    ] {
        let label = format!("inbox {inbox}, child ended {child_ended}, told {told}");
        let (_root, _destination, mut state, _launcher) =
            setup_provider(vec![LaunchOutcome::Succeed], "codex").await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "codex", json!({}), false, None);
        if inbox {
            let mut run = existing_session_run_body();
            run["session"]["providerId"] = json!("codex");
            invoke_orchestration(&state, "lead-inbox", "run.create", run).await;
        }
        let lead = json!({ "parentAgent": { "agentId": "coordinator-1" } });
        let (child, _repository) = spawn_child_linked_to(&state, lead).await;
        if child_ended {
            let child = &child.plan.agent_id;
            let authority = state.store.agent_checkpoint_binding_authority(child).await;
            state.host_absences.record(&authority.unwrap().unwrap());
        }
        if told {
            let settled = [child.operation_id.clone()].into();
            state.run_links.record_settled(settled);
        }
        let agent_id = AgentIdV1::new("coordinator-1").unwrap();
        let refused = hibernate_if_host_idle(&state, &agent_id, 1, idle_after).await;
        if inbox || told {
            assert!(
                active_switch(&state).await.is_some(),
                "{label}: {refused:?}"
            );
        } else {
            assert_eq!(
                refused,
                Err("runtime_idle_waits_for_child".into()),
                "{label}"
            );
            assert_eq!(active_switch(&state).await, None, "{label}");
        }
    }
}

/// Waiting for scheduled tasks is part of a restart's identity: the same
/// attempt asked the other way is a conflict, never a replay of what it did
/// not ask for, and asked the same way again it replays. A restart admitted
/// that way records no scheduled prompts, so its stop ends none. Only a
/// restart may wait for them.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_asked_both_ways_under_one_attempt_is_a_conflict() {
    for first in [false, true] {
        let (_root, _destination, mut state, launcher) = setup_provider(Vec::new(), "claude").await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", json!({}), false, None);
        let _ = dispatch(&state, &update_request(&state, "update-both-ways", first)).await;
        let admitted = active_switch(&state)
            .await
            .expect("the first way is admitted");
        assert_eq!(
            admitted.intent.pending_scheduled_prompts, None,
            "first {first}"
        );
        let replayed = dispatch(&state, &update_request(&state, "update-both-ways", first)).await;
        assert!(
            replayed.as_ref().err().map(|error| error.code.as_str())
                != Some("agent_runtime_transition_idempotency_conflict"),
            "first {first}: {replayed:?}"
        );
        assert_eq!(
            active_switch(&state).await.as_ref(),
            Some(&admitted),
            "first {first}"
        );
        let conflict = dispatch(&state, &update_request(&state, "update-both-ways", !first))
            .await
            .unwrap_err();
        assert_eq!(
            conflict.code, "agent_runtime_transition_idempotency_conflict",
            "first {first}: {conflict:?}"
        );
        assert_eq!(active_switch(&state).await, Some(admitted), "first {first}");
        assert!(launcher.requests().is_empty());
    }

    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let mut plain = update_request(&state, "holds-without-restart", true);
    plain.body.as_object_mut().unwrap().remove("wakeAfterStop");
    assert_eq!(
        dispatch(&state, &plain).await.unwrap_err().code,
        "agent_runtime_hibernate_request_invalid"
    );
    assert_eq!(active_switch(&state).await, None);
}

fn stop_background_update_request(state: &ServiceState, attempt: &str) -> BackendRequest {
    let mut request = update_request(state, attempt, false);
    request.body["stopBackgroundWork"] = json!(true);
    request
}

/// An explicit restart over background work (`stopBackgroundWork: true`)
/// admits a session whose foreground turn is over and only background work
/// remains, while still refusing an active foreground turn, open attention,
/// unsent typed text, or starting state.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_stopping_background_work_admits_only_when_foreground_turn_settled() {
    let background_running = json!({
        "activity": "working",
        "background_work": true,
        "scheduled_only": false
    });
    let foreground_turn = json!({
        "activity": "working",
        "background_work": false
    });
    let approval_open = json!({
        "activity": "working",
        "background_work": true,
        "attention": "approval_required",
        "attention_id": "approval-1"
    });
    let starting = json!({
        "lifecycle": "starting",
        "activity": "working",
        "background_work": false
    });
    let cases: [(&str, Value, bool, Option<&str>); 5] = [
        ("background-only", background_running.clone(), false, None),
        ("idle", json!({}), false, None),
        (
            "foreground-turn",
            foreground_turn,
            false,
            Some("agent_working"),
        ),
        (
            "approval-beside-background",
            approval_open,
            false,
            Some("agent_attention_required"),
        ),
        (
            "unsent-text-beside-background",
            background_running,
            true,
            Some("controller_input_pending"),
        ),
    ];
    for (case, runtime, input_pending, expected_refusal) in cases {
        let (_root, _destination, mut state, launcher) = setup_provider(Vec::new(), "claude").await;
        make_fixture_mutation_authority(&mut state);
        write_restart_inspection(&mut state, "claude", runtime, input_pending, None);
        let answer = dispatch(&state, &stop_background_update_request(&state, case)).await;
        match expected_refusal {
            Some(expected) => {
                let refused = answer.unwrap_err();
                assert_eq!(refused.code, "agent_runtime_source_busy", "{case}");
                assert_eq!(reason(&refused), Some(expected), "{case}: {refused:?}");
                assert_eq!(active_switch(&state).await, None, "{case}");
            }
            None => {
                let admitted = active_switch(&state)
                    .await
                    .unwrap_or_else(|| panic!("{case}: {answer:?}"));
                assert_eq!(
                    admitted.deferred_target,
                    Some(dure_app::AgentRuntimeDeferredTargetV1::WakeAfterStop),
                    "{case}"
                );
                assert_eq!(
                    admitted.intent.source_stop_policy,
                    dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
                    "{case}"
                );
                // Advancing through SourceStopped grants WakeAfterStop -> Requested.
                let stopped = state
                    .store
                    .advance_agent_runtime_transition(
                        &dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
                            schema_version: 1,
                            operation_id: admitted.intent.operation_id.clone(),
                            expected_journal_revision: admitted.journal_revision,
                            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                            advanced_at_ms: admitted.updated_at_ms,
                        },
                    )
                    .await
                    .unwrap();
                assert!(
                    matches!(
                        stopped.deferred_target,
                        Some(dure_app::AgentRuntimeDeferredTargetV1::Requested { .. })
                    ),
                    "{case}: {:?}",
                    stopped.deferred_target
                );
            }
        }
        assert!(launcher.requests().is_empty(), "{case}");
    }

    // Starting state is still refused.
    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", starting, false, None);
    let refused = dispatch(&state, &stop_background_update_request(&state, "starting"))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_busy");
    assert_eq!(reason(&refused), Some("agent_starting"));
    assert_eq!(active_switch(&state).await, None);
}

/// `stopBackgroundWork` is part of the request's identity and is valid only
/// with `wakeAfterStop: true` and without `scheduledWorkHolds: true`.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_stopping_background_work_rejects_invalid_and_conflicting_attempts() {
    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);

    let mut without_wake = stop_background_update_request(&state, "no-wake");
    without_wake
        .body
        .as_object_mut()
        .unwrap()
        .remove("wakeAfterStop");
    assert_eq!(
        dispatch(&state, &without_wake).await.unwrap_err().code,
        "agent_runtime_hibernate_request_invalid"
    );

    let mut with_scheduled_holds = stop_background_update_request(&state, "both-flags");
    with_scheduled_holds.body["scheduledWorkHolds"] = json!(true);
    assert_eq!(
        dispatch(&state, &with_scheduled_holds)
            .await
            .unwrap_err()
            .code,
        "agent_runtime_hibernate_request_invalid"
    );
    assert_eq!(active_switch(&state).await, None);

    // Same attempt ID with and without stopBackgroundWork is a conflict.
    let _ = dispatch(
        &state,
        &stop_background_update_request(&state, "bg-conflict"),
    )
    .await;
    let admitted = active_switch(&state).await.expect("first attempt admitted");
    let conflict = dispatch(&state, &update_request(&state, "bg-conflict", false))
        .await
        .unwrap_err();
    assert_eq!(
        conflict.code,
        "agent_runtime_transition_idempotency_conflict"
    );
    assert_eq!(active_switch(&state).await, Some(admitted));
}

/// A person's list goes with the restart that ends background work alone, and
/// holds process IDs with their start times as text and nothing else (#4681).
#[tokio::test]
async fn a_list_of_processes_goes_only_with_the_restart_that_ends_background_work() {
    let (_root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let named = json!([{ "processId": 4242, "startTime": "17" }]);
    let mut plain = update_request(&state, "plain", false);
    plain.body["stopProcesses"] = named;
    let mut invalid = vec![plain];
    for (attempt, list) in [
        ("number", json!([{ "processId": 4242, "startTime": 17 }])),
        ("no-start", json!([{ "processId": 4242 }])),
        (
            "name",
            json!([{ "processId": 4242, "startTime": "17", "program": "node" }]),
        ),
        (
            "too-many",
            (1..=17)
                .map(|pid| json!({ "processId": pid, "startTime": "17" }))
                .collect(),
        ),
    ] {
        let mut request = stop_background_update_request(&state, attempt);
        request.body["stopProcesses"] = list;
        invalid.push(request);
    }
    for request in invalid {
        assert_eq!(
            dispatch(&state, &request).await.unwrap_err().code,
            "agent_runtime_hibernate_request_invalid",
            "{}",
            request.body
        );
    }
    assert_eq!(active_switch(&state).await, None);
}

/// Before the restart a person reads which processes it would stop: their
/// IDs, start times and programs, never their arguments, and only while such a
/// restart would be admitted (#4681).
// The process it leaves behind is told apart by its Unix process session.
#[cfg(unix)]
#[tokio::test]
async fn the_processes_a_restart_would_stop_are_named_without_their_arguments() {
    let (root, _destination, mut state, _launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    let old = LeavingProvider::start(root.path()).await;
    let background = json!({ "activity": "working", "background_work": true });
    for (case, runtime, names) in [
        ("background", background, true),
        ("turn", json!({ "activity": "working" }), false),
    ] {
        write_restart_inspection_of(
            &mut state,
            "claude",
            runtime,
            false,
            None,
            CONVERSATION,
            Some(old.provider.id()),
        );
        let mut request = update_request(&state, case, false);
        request.operation = "agent_runtime.at_rest.inspect".into();
        request.body = json!({ "schemaVersion": 1, "agentId": "coordinator-1" });
        let answer = dispatch(&state, &request).await.unwrap();
        if !names {
            assert_eq!(answer, json!({ "schemaVersion": 1 }), "{case}");
            continue;
        }
        let mut expected = [old.survives, old.second].map(|pid| {
            let pid = u32::try_from(pid).unwrap();
            let started = hebbian_process_sampler::process_start_time(pid).unwrap();
            json!({ "processId": pid, "startTime": started.to_string(), "program": "sleep" })
        });
        expected.sort_by_key(|one| one["processId"].as_u64());
        let mut named = answer["backgroundProcesses"].as_array().unwrap().clone();
        named.sort_by_key(|one| one["processId"].as_u64());
        assert_eq!(named, expected, "{case}");
        assert_eq!(answer.get("reasonCode"), None, "no change waits: {answer}");
    }
}

/// `endedConversation` goes with `wakeAfterStop` alone, and always says
/// whether there is a conversation. A session that runs is refused.
#[tokio::test]
async fn a_start_of_an_ended_session_rejects_other_options_and_a_missing_answer() {
    let (_root, _destination, mut state, launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let ask = |attempt: &str, ended: Value| {
        let mut request = update_request(&state, attempt, false);
        request.body["endedConversation"] = ended;
        request
    };
    let mut without_wake = ask("no-wake", json!({ "id": null }));
    without_wake
        .body
        .as_object_mut()
        .unwrap()
        .remove("wakeAfterStop");
    let mut invalid = vec![
        without_wake,
        ask("no-id", json!({})),
        ask("empty-id", json!({ "id": "" })),
        ask("unknown", json!({ "id": null, "force": true })),
    ];
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let mut observed_idle = ask("expectedIdle", json!({ "id": null }));
    observed_idle.body["expectedIdle"] = json!({
        "sourceAuthority": AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        "runtimeRevision": 1, "observedThroughOutputSeq": 1,
    });
    invalid.push(observed_idle);
    for option in ["scheduledWorkHolds", "stopBackgroundWork"] {
        let mut request = ask(option, json!({ "id": null }));
        request.body[option] = json!(true);
        invalid.push(request);
    }
    for request in invalid {
        assert_eq!(
            dispatch(&state, &request).await.unwrap_err().code,
            "agent_runtime_hibernate_request_invalid",
            "{}",
            request.body
        );
    }
    let running = dispatch(&state, &ask("running", json!({ "id": null })))
        .await
        .unwrap_err();
    assert_eq!(running.code, "agent_runtime_source_not_ended");
    assert_eq!(active_switch(&state).await, None);
    assert!(launcher.requests().is_empty());
}

/// Even after admission with `stopBackgroundWork: true`, if a foreground turn
/// starts before the stop runs, `admit_stop` retains the source rather than
/// stopping an active turn.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_stopping_background_work_retains_source_if_turn_starts_before_stop() {
    let (_root, _destination, mut state, launcher) = setup_provider(Vec::new(), "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(
        &mut state,
        "claude",
        json!({ "activity": "working", "background_work": true, "scheduled_only": false }),
        false,
        None,
    );
    let _ = dispatch(
        &state,
        &stop_background_update_request(&state, "turn-started-mid-stop"),
    )
    .await;
    let admitted = active_switch(&state).await.expect("admitted");

    // Foreground turn starts before drive stops the session.
    write_restart_inspection(
        &mut state,
        "claude",
        json!({ "activity": "working", "background_work": false }),
        false,
        Some(&admitted.intent.operation_id),
    );
    let outcome = agent_runtime_transition_apply::drive_locked(&state, admitted, None)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(
                crate::agent_runtime_stop_boundary::RetainedReason {
                    code: Some(ref code),
                    login: None,
                }
            ) if code == "agent_working"
        ),
        "unexpected outcome: {outcome:?}"
    );
    assert!(launcher.requests().is_empty());
}

/// The stop ends a provider that still holds exactly what the switch was
/// admitted over: a job that fired or was deleted since is not named to the
/// next session as scheduled.
#[tokio::test]
async fn a_switch_admitted_over_other_scheduled_prompts_stops_nothing() {
    let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let _ = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-changed",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let mut admitted = active_switch(&state).await.unwrap();
    admitted.intent.pending_scheduled_prompts = Some(vec![scheduled_prompt()]);
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, admitted, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_)
    ));
    assert!(launcher.requests().is_empty());
}

fn scheduled_prompt() -> dure_app::AgentRuntimeScheduledPromptV1 {
    dure_app::AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
        .unwrap()
}

/// A restart over scheduled prompts never puts its notice on the new
/// session's command line, which Claude refuses (#2431): the Host types it as
/// the session's first prompt once the provider can take it, and here holds
/// it. A target that did not start was told nothing, and the Resume that
/// restarts the Agent as it was carries the same notice the same way.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_is_told_what_carried_over_through_the_host_never_its_command_line() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, launcher) = setup_provider(
            vec![
                LaunchOutcome::Reject("fixture_target_rejected"),
                LaunchOutcome::Succeed,
            ],
            provider,
        )
        .await;
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, provider, only_scheduled(), false, None);
        // A restart on the same account, with another model.
        let switch = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            target_execution_profile: None,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("fixture-model").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            ..switch_to(AgentInteractionProfileV1::NativeCli)
        };
        let _ =
            agent_runtime_transition_apply::apply(&state, "scheduled-told", switch.clone()).await;
        let admitted = active_switch(&state).await.unwrap();
        assert_eq!(admitted.intent.pending_scheduled_prompts, Some(Vec::new()));
        if provider == "claude" {
            record_wakeup_pending_only_as_of(root.path(), admitted.intent.requested_at_ms);
        }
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
        let parked = active_switch(&state).await.unwrap();
        state.left_work.keep_empty(&admitted.intent.operation_id);
        let launches = launcher.requests();
        assert_eq!(launches.len(), 1, "{provider}: {:?}", parked.target_failure);
        assert_eq!(launches[0].initial_prompt, None, "{provider}");
        assert!(deliverer.requests().is_empty(), "{provider}");

        // `dure runs resume` replaces the failed change with its source,
        // here more than a second after that change stopped it.
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let (resumed, _) = dure_app::agent_runtime_transition_identity("scheduled-resume").unwrap();
        write_restart_inspection(
            &mut state,
            provider,
            only_scheduled(),
            false,
            Some(&resumed),
        );
        let receipt = agent_runtime_transition_apply::apply(
            &state,
            "scheduled-resume",
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                expected_operation_id: Some(admitted.intent.operation_id.clone()),
                expected_journal_revision: None,
                target_launch_selection: None,
                ..switch
            },
        )
        .await
        .unwrap();
        let receipt = serde_json::to_value(&receipt).unwrap();
        assert_eq!(
            receipt["providerConversationRef"], CONVERSATION,
            "{receipt}"
        );
        assert_eq!(receipt["scheduledBeforeRestart"], json!([]), "{receipt}");
        let launches = launcher.requests();
        assert_eq!(launches.len(), 2, "{provider}");
        assert_eq!(launches[1].initial_prompt, None, "{provider}");
        let told = deliverer.requests();
        assert_eq!(told.len(), 1, "{provider}");
        assert_eq!(
            told[0].intent,
            dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
        );
        assert_eq!(told[0].session.session_id, launches[1].session_id);
        assert!(
            told[0]
                .handoff
                .contains("Any cron job you had scheduled carried over."),
            "{}",
            told[0].handoff
        );
        // The resumed session hears how long its restart took: since the
        // change that stopped its source was asked for, not since the
        // Resume (#2954). The wakeup that change dropped is read as of then
        // too, so it is handed over as due.
        let resumed = state
            .store
            .agent_runtime_transition(&resumed)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            resumed.predecessor_operation_id.as_ref(),
            Some(&admitted.intent.operation_id)
        );
        assert!(resumed.intent.requested_at_ms >= admitted.intent.requested_at_ms + 1_000);
        // That change's note of what its source left running is found too.
        assert!(
            told[0]
                .handoff
                .ends_with(agent_runtime_transition_apply::left_work::NONE_RUNS),
            "{}",
            told[0].handoff
        );
        let at = |unix_ms| {
            chrono::DateTime::from_timestamp_millis(unix_ms)
                .unwrap()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        assert!(
            told[0].handoff.contains(&format!(
                "The restart was asked for at {} and this session started at {}, ",
                at(admitted.intent.requested_at_ms),
                at(resumed.updated_at_ms)
            )),
            "{}",
            told[0].handoff
        );
        assert_eq!(
            told[0].handoff.contains("has passed, so it is due now"),
            provider == "claude",
            "{}",
            told[0].handoff
        );
    }
}

async fn restart_over_schedules(state: &mut ServiceState) -> AgentRuntimeTransitionRecordV1 {
    let _ = agent_runtime_transition_apply::apply(state, "scheduled-inbox", another_model()).await;
    let admitted = active_switch(state).await.unwrap();
    write_restart_inspection(
        state,
        admitted.intent.source.provider_id.as_str(),
        only_scheduled(),
        false,
        Some(&admitted.intent.operation_id),
    );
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
        agent_runtime_transition_apply::drive_locked(state, stopped, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    admitted
}

/// Claude deletes old transcripts by itself. A session started again after
/// that begins empty, and hears that instead of what carried over (#4047).
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_that_finds_no_transcript_is_told_that_its_messages_are_gone() {
    let (root, _destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    delete_transcript(root.path());
    write_restart_inspection(&mut state, "claude", only_scheduled(), false, None);
    restart_over_schedules(&mut state).await;
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    assert_starts_empty(&launches[0]);
    let told = deliverer.requests();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].session.session_id, launches[0].session_id);
    assert_told_gone(&told[0].handoff);
}

/// An agent whose session ended is told so by what the record of that end
/// says: nothing where its Host wrote the exit and had heard of no
/// conversation, for then nothing was said in it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_ended_session_is_told_of_gone_messages_unless_nothing_was_said() {
    for (case, named, exit, told) in [
        ("never written", false, "provider_exit", false),
        ("Host found dead", false, "abandoned_ready_generation", true),
        ("named", true, "provider_exit", true),
    ] {
        let (root, _destination, mut state, launcher) =
            setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
        make_fixture_mutation_authority(&mut state);
        let deliverer = FakePromptDeliverer::new(told.then_some(DeliveryOutcome::Succeed));
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        delete_transcript(root.path());
        let (operation, _) = dure_app::agent_runtime_transition_identity("ended-gone").unwrap();
        write_restart_inspection(&mut state, "claude", json!({}), false, Some(&operation));
        let mut record = json!({ "exitReason": exit });
        if named {
            record["providerConversationIdentity"] = json!({"session_id": "coordinator-session", "workspace_id": "coordinator-workspace",
                "runner_principal": "coordinator-runner", "runner_instance": "coordinator-instance", "channel_epoch": "1",
                "host_instance_id": "coordinator-host", "terminal_epoch": "coordinator-terminal", "revision": "1",
                "observed_through_output_seq": "9", "provider_id": "claude", "conversation_id": CONVERSATION, "source": "launch_request"});
        }
        fs::write(
            state
                .hmux_identity
                .discovery_root
                .join("session-coordinator-session.json"),
            source_inspection("claude", "exited", Some(record)).to_string(),
        )
        .unwrap();
        agent_runtime_transition_apply::apply(&state, "ended-gone", another_model())
            .await
            .unwrap();
        let launches = launcher.requests();
        assert_eq!(launches.len(), 1, "{case}");
        assert_starts_empty(&launches[0]);
        let sent = deliverer.requests();
        assert_eq!(sent.len(), usize::from(told), "{case}");
        if let Some(sent) = sent.first() {
            assert_told_gone(&sent.handoff);
        }
    }
}

/// A restart on the same account, with another model.
fn another_model() -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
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

fn assert_told_gone(handoff: &str) {
    assert!(
        handoff.contains("the earlier conversation is gone"),
        "{handoff}"
    );
    assert!(!handoff.contains("carried over"), "{handoff}");
}

fn delete_transcript(root: &std::path::Path) {
    fs::remove_file(root.join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    )))
    .unwrap();
}

fn assert_starts_empty(launch: &dure_app::WorkflowSessionLaunchRequestV1) {
    let arguments = &launch.provider_arguments;
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["--session-id", CONVERSATION]),
        "{arguments:?}"
    );
}

async fn schedule_notice(state: &ServiceState, admitted: &AgentRuntimeTransitionRecordV1) -> Value {
    let observation = agent_runtime_transition_apply::inspect(
        state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id: admitted.intent.source.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    let value = serde_json::to_value(observation).unwrap();
    assert_eq!(value["state"], "stable");
    assert_eq!(value["receipt"]["scheduledBeforeRestart"], json!([]));
    value["receipt"]["scheduleNotice"].clone()
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn only_a_missed_schedule_notice_can_be_sent_again_once_to_its_own_terminal() {
    for (outcome, expected) in [
        (DeliveryOutcome::Succeed, None),
        (
            DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
            None,
        ),
        (
            DeliveryOutcome::Fail("hmux_agent_prompt_refused", false),
            Some("failed"),
        ),
        (
            DeliveryOutcome::Fail("hmux_agent_prompt_uncertain", true),
            Some("uncertain"),
        ),
    ] {
        let (root, _destination, mut state, launcher) =
            setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
        make_fixture_mutation_authority(&mut state);
        let deliverer = FakePromptDeliverer::new([
            outcome,
            DeliveryOutcome::Fail("hmux_agent_prompt_refused", false),
            DeliveryOutcome::Fail("hmux_agent_prompt_uncertain", true),
            DeliveryOutcome::Succeed,
        ]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", only_scheduled(), false, None);
        let admitted = restart_over_schedules(&mut state).await;
        let mut notice = schedule_notice(&state, &admitted).await;
        assert_eq!(deliverer.requests().len(), 1);
        let Some(expected) = expected else {
            assert!(notice.is_null());
            continue;
        };
        assert_eq!(notice["state"], expected);
        // A wakeup set after the move does not belong to this handoff.
        record_wakeup(root.path(), 600_000);
        let mut retry = orchestration_backend_request(&state, "retry-schedule", "", Value::Null);
        retry.operation = "agent_runtime.native.input".into();
        retry.expected.required_capabilities.clear();
        retry.body = json!({"schemaVersion":1,"agentId": "coordinator-1", "expectedSelectionRevision":2,
            "expectedTerminalEpoch":"wrong-terminal", "retryScheduleNoticeRevision":notice["revision"]});
        assert_eq!(
            dispatch(&state, &retry).await.unwrap_err().code,
            "agent_runtime_native_changed"
        );
        retry.body["expectedTerminalEpoch"] = json!("worker-terminal");
        retry.body["text"] = json!("not a schedule");
        assert_eq!(
            dispatch(&state, &retry).await.unwrap_err().code,
            "agent_runtime_native_request_invalid"
        );
        retry.body.as_object_mut().unwrap().remove("text");
        for next in [Some(expected), Some("uncertain"), None] {
            retry.body["retryScheduleNoticeRevision"] = notice["revision"].clone();
            let result = dispatch(&state, &retry).await;
            assert_eq!(result.is_ok(), next.is_none(), "{result:?}");
            assert_eq!(
                dispatch(&state, &retry).await.unwrap_err().code,
                "agent_runtime_native_changed"
            );
            notice = schedule_notice(&state, &admitted).await;
            assert_eq!(notice["state"].as_str(), next);
        }
        assert!(notice.is_null());
        assert_eq!(launcher.requests().len(), 1);
        let sent = deliverer.requests();
        assert_eq!(sent.len(), 4);
        for retry in &sent[1..] {
            assert_eq!(retry.session, sent[0].session);
            assert_eq!(retry.handoff, sent[0].handoff);
            assert_eq!(
                retry.intent,
                dure_app::WorkflowPromptDeliveryIntentV1::ExistingConversation {
                    provider_conversation_id: CONVERSATION.into()
                }
            );
        }
    }
}

#[tokio::test]
async fn schedule_notice_stays_quiet_if_the_inbox_commits_before_a_wake_error() {
    let (root, _destination, mut state, _launcher) = setup(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let deliverer =
        FakePromptDeliverer::new([DeliveryOutcome::Fail("hmux_agent_prompt_refused", false)]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    write_runtime_inspection(&mut state, only_scheduled(), false);
    prepare_exact_session_run(&state).await;
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    // The insert succeeds. Only the later wake update fails.
    sqlx::query(
        "CREATE TRIGGER refuse_wake BEFORE UPDATE ON workflow_interaction_deliveries
        WHEN json_extract(NEW.delivery_json, '$.receipt.wake') IS NOT NULL
        BEGIN SELECT RAISE(ABORT, 'wake unavailable'); END",
    )
    .execute(&db)
    .await
    .unwrap();
    let admitted = restart_over_schedules(&mut state).await;
    let deliveries: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workflow_interaction_deliveries")
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(deliveries > 0);
    assert_eq!(deliverer.requests().len(), 1);
    assert!(schedule_notice(&state, &admitted).await.is_null());
}

/// A notice the Host neither wrote nor holds is left as a Message in the
/// inbox the commit moved to the new session, which wakes it to read it.
#[tokio::test]
async fn a_notice_the_host_could_not_take_is_left_in_the_new_sessions_inbox() {
    let (_root, _destination, mut state, launcher) = setup(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new([
        DeliveryOutcome::Fail("hmux_agent_prompt_refused", false),
        DeliveryOutcome::Succeed,
    ]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    write_runtime_inspection(&mut state, only_scheduled(), false);
    // The Agent has an inbox on its source session.
    prepare_exact_session_run(&state).await;
    let admitted = restart_over_schedules(&mut state).await;
    assert!(schedule_notice(&state, &admitted).await.is_null());
    let target = json!({"sessionId": launcher.requests()[0].session_id, "workspaceId": "workspace-1",
        "providerId": "codex", "runnerPrincipal": "worker-runner", "runnerInstance": "worker-instance",
        "channelEpoch": "2", "hostInstanceId": "worker-host", "terminalEpoch": "worker-terminal"});
    let sent = deliverer.requests();
    assert_eq!(
        sent.len(),
        2,
        "the Host refused, and the session is woken to read it"
    );
    for request in &sent {
        assert_eq!(request.session.session_id, target["sessionId"]);
    }
    assert_eq!(
        sent[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    assert_ne!(
        sent[1].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    let context = invoke_orchestration(
        &state,
        "scheduled-inbox-context",
        "dispatch.context.get.exact-session",
        json!({"schemaVersion": 1, "session": target}),
    )
    .await["receipt"]
        .clone();
    let ids = agent_runtime_transition_apply::inbox_message_ids(&admitted.intent.operation_id);
    let message = super::super::child_result_delivery_tests::parent_message(
        &state,
        &context,
        &ids.interaction_id,
    )
    .await;
    assert_eq!(message["kind"], "message", "{message}");
    assert_eq!(
        message["common"]["title"],
        "Your cron jobs carried over to this session"
    );
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.contains("Any cron job you had scheduled carried over."),
        "{body}"
    );
}

/// What the old session left running is named without its arguments, which
/// can hold a secret: the inbox is stored, and so is the terminal's
/// conversation once it is opened as a Chat (#4681).
// The process it leaves behind is told apart by its Unix process session.
#[cfg(unix)]
#[tokio::test]
async fn a_notice_names_a_left_process_without_its_arguments() {
    let (root, _destination, mut state, _launcher) = setup(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new([
        DeliveryOutcome::Fail("hmux_agent_prompt_refused", false),
        DeliveryOutcome::Succeed,
    ]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let mut old = LeavingProvider::start(root.path()).await;
    write_restart_inspection_of(
        &mut state,
        "codex",
        only_scheduled(),
        false,
        None,
        CONVERSATION,
        Some(old.provider.id()),
    );
    prepare_exact_session_run(&state).await;
    old.end_second().await;
    restart_over_schedules(&mut state).await;
    old.end_provider();
    let typed = &deliverer.requests()[0].handoff;
    assert!(
        typed.contains(&format!("stopped none of them: sleep ({}). ", old.survives)),
        "{typed}"
    );
    assert!(!typed.contains("621"), "{typed}");
    assert!(stored(
        root.path(),
        &format!("`ps -o pid,command -p {}`", old.survives)
    ));
    assert!(!stored(root.path(), "sleep 621"));
}

/// Whether the store under `root` holds `text` anywhere.
#[cfg(unix)]
fn stored(root: &std::path::Path, text: &str) -> bool {
    let text = text.as_bytes();
    fs::read_dir(root).unwrap().any(|entry| {
        let entry = entry.unwrap();
        entry
            .file_name()
            .to_string_lossy()
            .starts_with("domain.sqlite")
            && fs::read(entry.path())
                .unwrap()
                .windows(text.len())
                .any(|window| window == text)
    })
}

/// A real process as an agent's provider, with two commands in process
/// sessions of their own and a helper in its own. It ends all of them by the
/// process IDs it recorded, also when a test fails.
#[cfg(unix)]
struct LeavingProvider {
    provider: std::process::Child,
    survives: i32,
    second: i32,
    running: Vec<i32>,
}

#[cfg(unix)]
impl LeavingProvider {
    async fn start(root: &std::path::Path) -> Self {
        let folder = root.join("left-work");
        fs::create_dir(&folder).unwrap();
        let provider = std::process::Command::new("sh")
            .args([
                "-c",
                // Perl, as macOS has no `setsid` command.
                "own() { exec perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' \"$@\"; }; \
                own sleep 621 & echo $! > survives; own sleep 622 & echo $! > second; \
                sleep 623 & echo $! > helper; : > ready; wait",
            ])
            .current_dir(&folder)
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        Self::until("the provider started its processes", || {
            folder.join("ready").exists()
        })
        .await;
        let pid = |name: &str| -> i32 {
            let read = fs::read_to_string(folder.join(name)).unwrap();
            read.trim().parse().unwrap()
        };
        let (survives, second) = (pid("survives"), pid("second"));
        let started = Self {
            provider,
            survives,
            second,
            running: vec![survives, second, pid("helper")],
        };
        for own in [survives, second] {
            let runs = || {
                let shown = std::process::Command::new("ps")
                    .args(["-o", "command=", "-p", &own.to_string()])
                    .output()
                    .unwrap();
                // SAFETY: getsid takes no pointers.
                shown.stdout.starts_with(b"sleep") && unsafe { libc::getsid(own) } == own
            };
            Self::until("it runs in a session of its own", runs).await;
        }
        started
    }

    fn end_provider(&mut self) {
        self.provider.kill().unwrap();
        self.provider.wait().unwrap();
    }

    async fn end_second(&mut self) {
        let second = self.second;
        self.running.retain(|pid| *pid != second);
        // SAFETY: a process this fixture started and has not ended yet.
        unsafe { libc::kill(second, libc::SIGKILL) };
        let second = u32::try_from(second).unwrap();
        Self::until("the second command ended", || {
            hebbian_process_sampler::process_has_ended(second)
        })
        .await;
    }

    async fn until(what: &str, holds: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !holds() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
}

#[cfg(unix)]
impl Drop for LeavingProvider {
    fn drop(&mut self) {
        // One that a test ended already refuses this, as it was waited for.
        let _ = self.provider.kill();
        let _ = self.provider.wait();
        for pid in &self.running {
            // SAFETY: processes this fixture started and has not ended yet.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
    }
}

/// A notice the new session's Host held and let go was never given, so it is
/// left in the inbox too. One that was typed is not repeated, and one nobody
/// can say of is not either: the pane says that it may have been missed.
#[tokio::test]
async fn a_held_notice_the_new_session_never_got_is_left_in_its_inbox() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    use hmux_session_protocol::FreshPromptLetGoReason::{AgentExited, PersonPrompt, WriteFailed};

    for (answer, inbox, missed) in [
        (FirstPrompt::LetGo(PersonPrompt), true, None),
        (FirstPrompt::LetGo(AgentExited), true, None),
        (FirstPrompt::LetGo(WriteFailed), true, None),
        (FirstPrompt::Written, false, None),
        (FirstPrompt::NotSaid, false, None),
        (FirstPrompt::Unknown, false, Some("uncertain")),
    ] {
        let (_root, _destination, mut state, launcher) = setup(vec![LaunchOutcome::Succeed]).await;
        make_fixture_mutation_authority(&mut state);
        let deliverer = FakePromptDeliverer::new([
            DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
            DeliveryOutcome::Succeed,
        ]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_runtime_inspection(&mut state, only_scheduled(), false);
        prepare_exact_session_run(&state).await;
        let admitted = restart_over_schedules(&mut state).await;
        assert!(schedule_notice(&state, &admitted).await.is_null());
        assert_eq!(deliverer.requests().len(), 1);

        assert_eq!(settle_all(&state, answer).await, 1);
        let sent = deliverer.requests();
        assert_eq!(sent.len(), 1 + usize::from(inbox), "{answer:?}");
        assert_eq!(
            sent.last().unwrap().session.session_id,
            launcher.requests()[0].session_id
        );
        let notice = schedule_notice(&state, &admitted).await;
        assert_eq!(notice["state"].as_str(), missed, "{answer:?}");
    }
}

/// Claude Code brings a restarted conversation's cron jobs back and drops
/// the wakeup it had set (2.1.353). The new session is told that the job
/// carried over, once, and handed the call that sets the wakeup again, with
/// the time left; one whose time came during the restart is due now.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_hands_the_wakeup_it_drops_to_the_new_session() {
    for (due_in_ms, when) in [
        (1_680_000, "It is due in 28 minutes, at "),
        (
            -60_000,
            "has passed, so it is due now: if you still need it, set it again with the shortest \
            delay with ScheduleWakeup {\"delaySeconds\":60,",
        ),
    ] {
        let (root, _destination, mut state, launcher) =
            setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
        make_fixture_mutation_authority(&mut state);
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", only_scheduled(), false, None);
        record_cron_job(root.path(), "job-1");
        record_wakeup(root.path(), due_in_ms);
        let _ = agent_runtime_transition_apply::apply(
            &state,
            "wakeup-handed-over",
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                target_execution_profile: None,
                target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                    model: Some(
                        dure_app::AgentSpawnModelSelectionV1::parse("fixture-model").unwrap(),
                    ),
                    effort: None,
                    permission_mode: None,
                }),
                ..switch_to(AgentInteractionProfileV1::NativeCli)
            },
        )
        .await;
        let admitted = active_switch(&state).await.unwrap();
        // The journal names the cron job, never the wakeup or its prompt.
        let recorded = admitted.intent.pending_scheduled_prompts.clone().unwrap();
        assert_eq!(
            recorded
                .iter()
                .map(|job| job.id.as_str())
                .collect::<Vec<_>>(),
            ["job-1"]
        );
        write_restart_inspection(
            &mut state,
            "claude",
            only_scheduled(),
            false,
            Some(&admitted.intent.operation_id),
        );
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
            agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
        ));
        let told = deliverer.requests();
        assert_eq!(told.len(), 1, "{due_in_ms}");
        assert_eq!(
            told[0].session.session_id,
            launcher.requests()[0].session_id
        );
        let handoff = &told[0].handoff;
        assert_eq!(handoff.matches("job-1").count(), 1, "{handoff}");
        assert!(
            handoff.contains("carried over: job-1 (*/5 * * * *, recurring)."),
            "{handoff}"
        );
        assert!(handoff.contains(when), "{handoff}");
        assert!(
            handoff.ends_with(&format!(
                ",\"prompt\":\"Check the deploy\",\"reason\":\"Watch the deploy\"}}.{}",
                agent_runtime_transition_apply::left_work::NOT_KNOWN
            )),
            "{handoff}"
        );
        assert!(!handoff.contains("does not carry over"), "{handoff}");
        // It also hears when the restart was asked for and when its session
        // started, by the journal's own two times (#2954).
        let committed = state
            .store
            .agent_runtime_transition(&admitted.intent.operation_id)
            .await
            .unwrap()
            .unwrap();
        let at = |unix_ms| {
            chrono::DateTime::from_timestamp_millis(unix_ms)
                .unwrap()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        assert!(
            handoff.contains(&format!(
                "as requested. The restart was asked for at {} and this session started at {}, ",
                at(committed.intent.requested_at_ms),
                at(committed.updated_at_ms)
            )),
            "{handoff}"
        );
        assert!(
            handoff.contains(" later: a cron job due in between may not have fired. These cron"),
            "{handoff}"
        );
    }
}

/// Commits `admitted` through the journal, without a Host: its target is a
/// terminal session the fake Host never started.
pub(super) async fn commit_to_a_terminal(
    state: &ServiceState,
    admitted: &AgentRuntimeTransitionRecordV1,
) {
    let started = start_a_terminal(state, admitted).await;
    state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: started.intent.operation_id.clone(),
            expected_journal_revision: started.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::Committed,
            advanced_at_ms: started.updated_at_ms,
        })
        .await
        .unwrap();
}

/// Starts `admitted`'s target through the journal, without a Host: a
/// terminal session the fake Host never started, on the login the change
/// names. The change is left for its commit.
async fn start_a_terminal(
    state: &ServiceState,
    admitted: &AgentRuntimeTransitionRecordV1,
) -> AgentRuntimeTransitionRecordV1 {
    let operation_id = &admitted.intent.operation_id;
    let launch = dure_app::agent_runtime_native_launch_identity_v1(operation_id);
    let at_ms = admitted.updated_at_ms;
    let mut authority = state
        .store
        .agent_checkpoint_binding_authority(&admitted.intent.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    authority.binding.binding_generation += 1;
    authority.binding.session_id = launch.session_id;
    // A switch is to the provider's default login. Any other change stays on
    // the login its Agent runs on.
    if admitted
        .intent
        .target_execution_profile
        .reference_id()
        .is_none()
    {
        authority.binding.credential_reference_id = None;
    }
    authority.binding.bound_at_ms = at_ms;
    authority.host_instance_id = "switched-host".into();
    authority.terminal_epoch = "switched-terminal".into();
    authority.updated_at_ms = at_ms;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    let mut record = admitted.clone();
    for advance in [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: Some(launch.launch_idempotency_key),
            authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli { authority }),
        },
    ] {
        record = state
            .store
            .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: operation_id.clone(),
                expected_journal_revision: record.journal_revision,
                advance,
                advanced_at_ms: at_ms,
            })
            .await
            .unwrap();
    }
    record
}

/// The answer to the switch names what it ended, also when it is asked again.
/// A later request for the runtime that is already selected ended nothing, so
/// its answer names nothing.
#[tokio::test]
async fn only_the_switch_that_ended_a_schedule_reports_it() {
    let (_root, _destination, mut state, _launcher) = setup(Vec::new()).await;
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let switch = switch_to(AgentInteractionProfileV1::NativeCli);
    let _ = agent_runtime_transition_apply::apply(&state, "scheduled-ended", switch.clone()).await;
    commit_to_a_terminal(&state, &active_switch(&state).await.unwrap()).await;

    for (attempt, body, reported) in [
        ("scheduled-ended", switch.clone(), Some(&json!([]))),
        (
            "already-selected",
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                expected_source_revision: Some(2),
                ..switch
            },
            None,
        ),
    ] {
        let receipt = agent_runtime_transition_apply::apply(&state, attempt, body)
            .await
            .unwrap();
        let receipt = serde_json::to_value(&receipt).unwrap();
        assert_eq!(receipt["selectionRevision"], 2, "{receipt}");
        assert_eq!(receipt.get("scheduledBeforeRestart"), reported, "{receipt}");
    }
}

mod message_wake;
mod restored_session;
mod session_agents;
mod stopped_turn;
// Its left processes are told apart by their Unix process sessions.
#[cfg(unix)]
mod switch_processes;
mod turn_model;
