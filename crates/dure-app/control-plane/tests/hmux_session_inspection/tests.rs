use crate::inspection::*;
use serde_json::json;
use std::time::Duration;

/// Every busy reason, in order. Adding a variant fails this match: chain
/// it in before `None`, and the test below asks for its code in the list
/// the CLI and the app read.
fn next_busy_reason(reason: Option<AgentBusyReason>) -> Option<AgentBusyReason> {
    use AgentBusyReason::*;
    match reason {
        None => Some(StateUnavailable),
        Some(StateUnavailable) => Some(Starting),
        Some(Starting) => Some(Working),
        Some(Working) => Some(BackgroundWork),
        Some(BackgroundWork) => Some(AttentionRequired),
        Some(AttentionRequired) => Some(InputPending),
        Some(InputPending) => Some(ObservationChanged),
        Some(ObservationChanged) => None,
    }
}

#[test]
fn busy_reason_codes_are_the_clients_list() {
    let module = include_str!("../../../../../cli/lib/contracts/agent-busy-reasons.mjs");
    let list = module
        .split_once("AGENT_BUSY_REASONS = Object.freeze([")
        .and_then(|(_, rest)| rest.split_once("]);"))
        .expect("the list the CLI and the app read")
        .0;
    let listed: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    let codes: Vec<&str> = std::iter::successors(next_busy_reason(None), |reason| {
        next_busy_reason(Some(*reason))
    })
    .map(AgentBusyReason::code)
    .collect();
    assert_eq!(codes, listed);
}

fn inspection() -> serde_json::Value {
    json!({
        "schema_version": 1,
        "session_id": "session-1",
        "workspace_id": "workspace-1",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "claude",
        "runner_principal": "runner-principal-1",
        "runner_instance": "runner-instance-1",
        "channel_epoch": "1",
        "host_instance_id": "host-instance-1",
        "terminal_epoch": "terminal-epoch-1",
        "output_seq": "9",
        "health": "healthy",
        "agentRuntimeState": {
            "terminal_epoch": "terminal-epoch-1",
            "revision": "3",
            "observed_through_output_seq": "9",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "source": "provider_event",
            "turn_completed_count": "1"
        },
        "providerConversationIdentity": {
            "session_id": "session-1",
            "workspace_id": "workspace-1",
            "runner_principal": "runner-principal-1",
            "runner_instance": "runner-instance-1",
            "channel_epoch": "1",
            "host_instance_id": "host-instance-1",
            "terminal_epoch": "terminal-epoch-1",
            "revision": "1",
            "observed_through_output_seq": "9",
            "provider_id": "claude",
            "conversation_id": "conversation-1",
            "source": "provider_event"
        }
    })
}

fn expected() -> ExpectedHmuxSession<'static> {
    ExpectedHmuxSession {
        session_id: "session-1",
        workspace_id: "workspace-1",
        runner_principal: "runner-principal-1",
        runner_instance: "runner-instance-1",
        channel_epoch: "1",
        host_instance_id: "host-instance-1",
        terminal_epoch: "terminal-epoch-1",
    }
}

#[test]
fn only_a_record_that_can_tell_shows_that_nothing_was_said() {
    let nothing_was_said = |named: bool, exit: Option<&str>| {
        let mut value = inspection();
        value["lifecycle"] = json!("exited");
        value["health"] = json!("exited");
        value["exitReason"] = json!(exit);
        if !named {
            value["providerConversationIdentity"] = serde_json::Value::Null;
        }
        serde_json::from_value::<HmuxSessionInspection>(value)
            .unwrap()
            .nothing_was_said()
    };
    assert!(nothing_was_said(false, Some("provider_exit")));
    assert!(!nothing_was_said(true, Some("provider_exit")));
    // Its Host died without a word, or the record doesn't say how it ended.
    assert!(!nothing_was_said(false, Some("abandoned_ready_generation")));
    assert!(!nothing_was_said(false, None));
}

#[test]
fn what_became_of_a_first_prompt_is_read_of_its_own_terminal_only() {
    use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

    let of = |said: Option<serde_json::Value>, terminal_epoch: &str| {
        let mut value = inspection();
        if let Some(said) = said {
            value["agentRuntimeState"]["fresh_prompt"] = said;
        }
        let session: HmuxSessionInspection = serde_json::from_value(value).unwrap();
        // What it can't read of this costs nothing of the rest.
        assert!(session.provider_reported());
        session.first_prompt(terminal_epoch)
    };
    let gone = json!({"state": "let_go", "reason": "agent_exited"});
    let own = "terminal-epoch-1";
    assert_eq!(of(Some(gone.clone()), own), FirstPrompt::LetGo(AgentExited));
    assert_eq!(of(Some(gone), "terminal-epoch-2"), FirstPrompt::Unknown);
    // An older Host says nothing, and a newer one what this can't know.
    assert_eq!(of(None, own), FirstPrompt::NotSaid);
    for said in [
        json!(null),
        json!("held"),
        json!({"reason": "agent_exited"}),
        json!({"state": "handed_over"}),
        json!({"state": "let_go", "reason": "moon_phase"}),
    ] {
        assert_eq!(of(Some(said), own), FirstPrompt::NotSaid);
    }

    let mut stopped = inspection();
    stopped["lifecycle"] = json!("exited");
    stopped["health"] = json!("exited");
    stopped["agentRuntimeState"] = json!(null);
    let stopped: HmuxSessionInspection = serde_json::from_value(stopped).unwrap();
    assert_eq!(stopped.first_prompt(own), FirstPrompt::Unknown);
}

#[test]
fn only_the_providers_own_report_counts_as_reported() {
    let parsed =
        |value: serde_json::Value| serde_json::from_value::<HmuxSessionInspection>(value).unwrap();
    assert!(parsed(inspection()).provider_reported());
    let mut inferred = inspection();
    inferred["agentRuntimeState"]["source"] = json!("process_lifecycle");
    assert!(!parsed(inferred).provider_reported());
    let mut unknown = inspection();
    unknown["agentRuntimeState"]["source"] = json!("a_later_source");
    assert!(!parsed(unknown).provider_reported());
    let mut none = inspection();
    none["agentRuntimeState"] = json!(null);
    assert!(!parsed(none).provider_reported());
}

/// A fresh start needs the provider's own report and the Host's word that
/// nothing typed waits; anything less keeps the source (#2821).
#[test]
fn a_fresh_start_needs_the_providers_report_and_nothing_typed() {
    let mut fresh = inspection();
    fresh["controllerInputPending"] = json!(false);
    fresh
        .as_object_mut()
        .unwrap()
        .remove("providerConversationIdentity");
    fresh["agentRuntimeState"]
        .as_object_mut()
        .unwrap()
        .remove("turn_completed_count");
    let parsed = |value: &serde_json::Value| {
        serde_json::from_value::<HmuxSessionInspection>(value.clone()).unwrap()
    };
    assert!(parsed(&fresh).before_first_turn());
    assert_eq!(parsed(&fresh).fresh_start_refusal(), None);

    let mut answered = fresh.clone();
    answered["agentRuntimeState"]["turn_completed_count"] = json!("1");
    assert!(!parsed(&answered).before_first_turn());
    let mut resumed = fresh.clone();
    resumed["providerConversationIdentity"] = inspection()["providerConversationIdentity"].clone();
    assert!(!parsed(&resumed).before_first_turn());

    let mut typed = fresh.clone();
    typed["controllerInputPending"] = json!(true);
    assert_eq!(
        parsed(&typed).fresh_start_refusal(),
        Some(AgentBusyReason::InputPending)
    );
    let mut unknown = fresh.clone();
    unknown
        .as_object_mut()
        .unwrap()
        .remove("controllerInputPending");
    let mut inferred = fresh.clone();
    inferred["agentRuntimeState"]["source"] = json!("process_lifecycle");
    for cannot_say in [unknown, inferred] {
        assert_eq!(
            parsed(&cannot_say).fresh_start_refusal(),
            Some(AgentBusyReason::StateUnavailable),
            "{cannot_say}"
        );
    }
}

#[test]
fn compaction_refuses_the_stop_fence_for_switch_when_idle_and_the_rest_clock() {
    let mut observed = inspection();
    observed["controllerInputPending"] = json!(false);
    observed["semanticIdleMs"] = json!("1000");
    let read = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
    };
    let idle = read(&observed);
    assert!(idle.is_agent_quiescent());
    assert!(idle.managed_stop_quiescence_fence().is_ok());
    assert_eq!(idle.semantic_idle_age(), Ok(Duration::from_secs(1)));
    observed["agentRuntimeState"]["compacting_since_unix_ms"] = json!(123);
    for activity in ["waiting", "working"] {
        observed["agentRuntimeState"]["activity"] = json!(activity);
        let busy = read(&observed);
        assert!(!busy.is_agent_quiescent());
        assert!(!busy.is_stop_boundary());
        assert!(!busy.is_agent_at_rest());
        let runtime = busy.agent_runtime_state.as_ref().unwrap();
        assert!(!runtime.may_be_at_rest("terminal-epoch-1"));
        assert_eq!(busy.busy_reason(), AgentBusyReason::Working);
        assert_eq!(
            busy.managed_stop_quiescence_fence().unwrap_err(),
            "hmux_agent_runtime_not_quiescent"
        );
        assert!(busy.semantic_idle_age().is_err());
    }
}

/// The managed class implies semantic idle observation, so a managed
/// inspection that lists no capability still reads its idle age, and a
/// malformed age refuses without breaking ordinary inspection.
#[test]
fn semantic_idle_age_is_read_from_every_managed_host_without_breaking_ordinary_inspection() {
    for value in [
        json!(null),
        json!(1),
        json!(true),
        json!({}),
        json!("01"),
        json!("-1"),
        json!("18446744073709551616"),
        json!("1000 "),
    ] {
        let mut observed = inspection();
        observed["semanticIdleMs"] = value.clone();
        observed["controllerInputPending"] = json!(false);
        let parsed =
            parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected()).unwrap();
        assert!(parsed.is_agent_quiescent());
        assert!(parsed.managed_stop_quiescence_fence().is_ok());
        assert_eq!(
            parsed.semantic_idle_age(),
            Err("hmux_semantic_idle_observation_unavailable")
        );
    }
    let mut observed = inspection();
    observed["controllerInputPending"] = json!(false);
    let parse = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
    };
    assert_eq!(
        parse(&observed).semantic_idle_age(),
        Err("hmux_semantic_idle_observation_unavailable")
    );
    for age in [0, 86_400_000, u64::MAX] {
        observed["semanticIdleMs"] = json!(age.to_string());
        assert_eq!(
            parse(&observed).semantic_idle_age(),
            Ok(Duration::from_millis(age))
        );
    }
    observed["controllerInputPending"] = json!(null);
    assert_eq!(
        parse(&observed).semantic_idle_age(),
        Err("hmux_semantic_idle_observation_unavailable")
    );
    observed["controllerInputPending"] = json!(true);
    assert_eq!(
        parse(&observed).semantic_idle_age(),
        Err("hmux_controller_input_pending")
    );
    observed["controllerInputPending"] = json!(false);
    observed["agentRuntimeState"]["activity"] = json!("working");
    assert_eq!(
        parse(&observed).semantic_idle_age(),
        Err("hmux_agent_runtime_not_quiescent")
    );
}

/// At a limit the Host may report the turn's failure with or without the
/// work beside it; either way the limit is what is named. Other failures,
/// and a limit the Host did not type, are not limits.
#[test]
fn a_turn_settled_on_a_usage_or_rate_limit_is_at_the_provider_limit() {
    let at = |failure: &str, background_work: bool| {
        let mut observed = inspection();
        let state = &mut observed["agentRuntimeState"];
        state["activity"] = json!("waiting");
        state["attention"] = json!("error");
        state["attention_id"] = json!("attention-3");
        state["turn_failure"] = json!(failure);
        state["background_work"] = json!(background_work);
        parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected()).unwrap()
    };
    use dure_app::AgentTurnFailureReasonV1::{RateLimit, UsageLimit};
    for (failure, background_work, limit) in [
        ("usage_limit", false, Some(UsageLimit)),
        ("rate_limit", false, Some(RateLimit)),
        ("rate_limit", true, Some(RateLimit)),
        ("authentication_failed", false, None),
        ("provider_error", false, None),
        ("quota_exhausted_v9", false, None),
    ] {
        assert_eq!(
            at(failure, background_work).limit_failure(),
            limit,
            "{failure}, background work {background_work}"
        );
    }
    // Beside work its turn left, the limit is no stop boundary, but it
    // is the limit all the same.
    assert_eq!(at("rate_limit", true).settled_turn_failure(), None);
    let idle =
        parse_exact_hmux_session(&serde_json::to_vec(&inspection()).unwrap(), &expected()).unwrap();
    assert_eq!(idle.limit_failure(), None);
}

#[test]
fn a_settled_limit_failure_is_a_stop_boundary_on_a_negotiated_host() {
    let failed = || {
        let mut observed = inspection();
        observed["capabilities"] =
            json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
        observed["controllerInputPending"] = json!(false);
        let state = &mut observed["agentRuntimeState"];
        state["activity"] = json!("waiting");
        state["attention"] = json!("error");
        state["attention_id"] = json!("attention-3");
        state["turn_failure"] = json!("rate_limit");
        observed
    };
    let parse = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
    };

    let parsed = parse(&failed());
    assert_eq!(
        parsed.settled_turn_failure(),
        Some(dure_app::AgentTurnFailureReasonV1::RateLimit)
    );
    assert!(parsed.is_stop_boundary());
    let fence = parsed.managed_stop_quiescence_fence().unwrap();
    assert_eq!(fence.runtime_revision(), 3);
    assert_eq!(fence.observed_through_output_seq(), 9);
    // A failed turn is never idle: hibernation and child results stay
    // quiescence-only.
    assert!(!parsed.is_agent_quiescent());
    let mut idle_capable = failed();
    idle_capable["capabilities"] = json!([
        hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY,
        hmux_session_protocol::SEMANTIC_IDLE_OBSERVATION_CAPABILITY,
    ]);
    idle_capable["semanticIdleMs"] = json!("1000");
    assert_eq!(
        parse(&idle_capable).semantic_idle_age(),
        Err("hmux_agent_runtime_not_quiescent")
    );

    let mut older_host = failed();
    older_host["capabilities"] = json!([]);
    let mut input_pending = failed();
    input_pending["controllerInputPending"] = json!(true);
    let mut input_unknown = failed();
    input_unknown
        .as_object_mut()
        .unwrap()
        .remove("controllerInputPending");
    let mut background = failed();
    background["agentRuntimeState"]["background_work"] = json!(true);
    let mut untyped = failed();
    untyped["agentRuntimeState"]
        .as_object_mut()
        .unwrap()
        .remove("turn_failure");
    let mut asking = failed();
    asking["agentRuntimeState"]["attention"] = json!("input_required");
    for refused in [
        older_host,
        input_pending,
        input_unknown,
        background,
        untyped,
        asking,
    ] {
        let parsed = parse(&refused);
        assert_eq!(parsed.settled_turn_failure(), None);
        assert!(!parsed.is_stop_boundary());
        assert!(parsed.managed_stop_quiescence_fence().is_err());
    }

    // A reason this backend does not know is no reason, never a
    // malformed descriptor.
    let mut unknown = failed();
    unknown["agentRuntimeState"]["turn_failure"] = json!("quota_exhausted_v9");
    let parsed = parse(&unknown);
    assert_eq!(parsed.settled_turn_failure(), None);
    assert!(parsed.managed_stop_quiescence_fence().is_err());
}

/// A dialog in the terminal waits for a person; a missing sign-in is
/// recovery's to answer, and a running turn or an exit waits for nobody.
#[test]
fn only_an_unanswered_question_awaits_a_person() {
    let awaits = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut observed = inspection();
        let state = &mut observed["agentRuntimeState"];
        state["activity"] = json!("waiting");
        state["attention"] = json!("input_required");
        state["attention_id"] = json!("attention-3");
        change(state);
        parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected())
            .unwrap()
            .awaits_person()
    };
    assert!(awaits(&|_| ()));
    assert!(awaits(
        &|state| state["input_reason"] = json!("terminal_dialog")
    ));
    assert!(!awaits(&|state| state["startup_gate"] = json!("login")));
    assert!(!awaits(&|state| {
        state["attention"] = json!("none");
        state["attention_id"] = serde_json::Value::Null;
    }));
}

/// A provider stopped at its sign-in, on a Host that projects the gate,
/// shows an authentication failure recovery acts on, and admits the
/// fenced stop an account switch needs. A plain question, an older Host,
/// unsent input or someone typing keeps the session.
#[test]
fn a_settled_sign_in_gate_is_a_recoverable_stop_boundary_on_a_negotiated_host() {
    let signed_out = || {
        let mut observed = inspection();
        observed["capabilities"] =
            json!([hmux_session_protocol::AGENT_RUNTIME_SIGN_IN_GATE_CAPABILITY]);
        observed["controllerInputPending"] = json!(false);
        let state = &mut observed["agentRuntimeState"];
        state["activity"] = json!("waiting");
        state["attention"] = json!("input_required");
        state["attention_id"] = json!("attention-3");
        state["startup_gate"] = json!("login");
        observed
    };
    let parse = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
    };

    let parsed = parse(&signed_out());
    assert_eq!(
        parsed.settled_turn_failure(),
        Some(dure_app::AgentTurnFailureReasonV1::AuthenticationFailed)
    );
    assert!(parsed.is_stop_boundary());
    assert!(parsed.managed_stop_quiescence_fence().is_ok());
    assert!(!parsed.is_agent_quiescent());

    let mut older_host = signed_out();
    older_host["capabilities"] =
        json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
    let mut question = signed_out();
    question["agentRuntimeState"]
        .as_object_mut()
        .unwrap()
        .remove("startup_gate");
    let mut input_pending = signed_out();
    input_pending["controllerInputPending"] = json!(true);
    let mut unknown_gate = signed_out();
    unknown_gate["agentRuntimeState"]["startup_gate"] = json!("workspace_trust_v9");
    for refused in [older_host, question, input_pending, unknown_gate] {
        let parsed = parse(&refused);
        assert_eq!(parsed.settled_turn_failure(), None);
        assert!(!parsed.is_stop_boundary());
        assert!(parsed.managed_stop_quiescence_fence().is_err());
    }
}

/// A turn that ended on any provider error is settled, whether or not its
/// reporter named why, so a Host that admits that stop lets a switch end
/// it. Recovery still acts only on a typed reason, and a running turn,
/// a pending question or unsent input keeps the session.
#[test]
fn a_settled_error_without_a_reason_is_a_stop_boundary_on_a_host_that_admits_it() {
    let failed = || {
        let mut observed = inspection();
        observed["capabilities"] =
            json!([hmux_session_protocol::MANAGED_PROVIDER_SETTLED_ERROR_STOP_CAPABILITY]);
        observed["controllerInputPending"] = json!(false);
        let state = &mut observed["agentRuntimeState"];
        state["activity"] = json!("waiting");
        state["attention"] = json!("error");
        state["attention_id"] = json!("attention-3");
        observed
    };
    let parse = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
    };

    let mut unknown_reason = failed();
    unknown_reason["capabilities"] = json!([
        hmux_session_protocol::MANAGED_PROVIDER_SETTLED_ERROR_STOP_CAPABILITY,
        hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY,
    ]);
    unknown_reason["agentRuntimeState"]["turn_failure"] = json!("quota_exhausted_v9");
    for settled in [failed(), unknown_reason] {
        let parsed = parse(&settled);
        assert!(parsed.is_stop_boundary());
        let fence = parsed.managed_stop_quiescence_fence().unwrap();
        assert_eq!(fence.runtime_revision(), 3);
        assert_eq!(fence.observed_through_output_seq(), 9);
        assert_eq!(parsed.settled_turn_failure(), None);
        assert!(!parsed.is_agent_quiescent());
    }

    // A Host that admits a stop only at a typed failure would refuse it.
    let mut typed_only_host = failed();
    typed_only_host["capabilities"] =
        json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
    let mut running = failed();
    running["agentRuntimeState"]["activity"] = json!("working");
    running["agentRuntimeState"]["attention"] = json!("none");
    running["agentRuntimeState"]
        .as_object_mut()
        .unwrap()
        .remove("attention_id");
    let mut input_pending = failed();
    input_pending["controllerInputPending"] = json!(true);
    let mut input_unknown = failed();
    input_unknown
        .as_object_mut()
        .unwrap()
        .remove("controllerInputPending");
    let mut background = failed();
    background["agentRuntimeState"]["background_work"] = json!(true);
    let mut asking = failed();
    asking["agentRuntimeState"]["attention"] = json!("input_required");
    let mut approving = failed();
    approving["agentRuntimeState"]["attention"] = json!("approval_required");
    for refused in [
        typed_only_host,
        running,
        input_pending,
        input_unknown,
        background,
        asking,
        approving,
    ] {
        let parsed = parse(&refused);
        assert!(!parsed.is_stop_boundary(), "{refused}");
        assert!(parsed.managed_stop_quiescence_fence().is_err(), "{refused}");
    }
}

/// Scheduled prompts are never an idle boundary, but a Host that admits
/// ending their provider gives the exact fence that says so. Work that
/// runs, an open question, typed input or an older Host gives none.
#[test]
fn a_turn_that_ended_with_only_scheduled_prompts_takes_a_fence_that_says_so() {
    let ended = || {
        let mut observed = inspection();
        observed["capabilities"] =
            json!([hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY]);
        observed["controllerInputPending"] = json!(false);
        let state = &mut observed["agentRuntimeState"];
        state["activity"] = json!("working");
        state["background_work"] = json!(true);
        state["scheduled_only"] = json!(true);
        observed
    };
    let parse = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
    };

    let parsed = parse(&ended());
    assert!(!parsed.is_stop_boundary());
    assert!(parsed.managed_stop_quiescence_fence().is_err());
    let fence = parsed.managed_stop_scheduled_work_fence().unwrap();
    assert!(fence.ends_scheduled_work());
    assert_eq!(fence.runtime_revision(), 3);
    assert_eq!(fence.observed_through_output_seq(), 9);

    let mut older_host = ended();
    older_host["capabilities"] = json!([]);
    let mut running = ended();
    running["agentRuntimeState"]["scheduled_only"] = json!(false);
    let mut asking = ended();
    asking["agentRuntimeState"]["activity"] = json!("waiting");
    asking["agentRuntimeState"]["background_work"] = json!(false);
    asking["agentRuntimeState"]["scheduled_only"] = json!(false);
    asking["agentRuntimeState"]["attention"] = json!("input_required");
    asking["agentRuntimeState"]["attention_id"] = json!("attention-3");
    let mut input_pending = ended();
    input_pending["controllerInputPending"] = json!(true);
    let mut idle = ended();
    idle["agentRuntimeState"]["activity"] = json!("waiting");
    idle["agentRuntimeState"]["background_work"] = json!(false);
    idle["agentRuntimeState"]["scheduled_only"] = json!(false);
    // Unsent text is what holds the restart then, not the schedule.
    assert_eq!(
        parse(&input_pending).busy_reason(),
        AgentBusyReason::InputPending
    );
    assert_eq!(parse(&ended()).only_scheduled_work(), Some(true));
    assert_eq!(parse(&running).only_scheduled_work(), Some(false));
    assert_eq!(parse(&older_host).only_scheduled_work(), None);
    for refused in [older_host, running, asking, input_pending, idle] {
        assert!(
            parse(&refused).managed_stop_scheduled_work_fence().is_err(),
            "{refused}"
        );
    }
}

#[test]
fn pending_input_protects_a_waiting_provider_without_fabricating_legacy_evidence() {
    for pending in [None, Some(false), Some(true)] {
        let mut observed = inspection();
        if let Some(pending) = pending {
            observed["controllerInputPending"] = json!(pending);
        }
        let parsed =
            parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected()).unwrap();
        assert!(
            parsed.is_agent_quiescent(),
            "input is not provider activity"
        );
        assert_eq!(parsed.controller_input_pending, pending);
        // Unsent text is work a stop would lose: no stop boundary, and the
        // refusal names it. Input a Host leaves unknown keeps the idle
        // boundary, as the stop fence does (#2694).
        assert_eq!(parsed.is_stop_boundary(), pending != Some(true));
        let result = parsed.managed_stop_quiescence_fence();
        if pending == Some(true) {
            assert_eq!(parsed.busy_reason().code(), "controller_input_pending");
            assert_eq!(result.unwrap_err(), "hmux_controller_input_pending");
        } else {
            assert_eq!(result.unwrap().observed_through_output_seq(), 9);
        }
    }
}

#[test]
fn exact_handshake_projects_the_provider_conversation_identity() {
    let parsed =
        parse_exact_hmux_session(&serde_json::to_vec(&inspection()).unwrap(), &expected()).unwrap();
    assert_eq!(
        parsed
            .provider_conversation_identity
            .as_ref()
            .unwrap()
            .conversation_id,
        "conversation-1"
    );
    assert_eq!(parsed.turn_completed_count(), Some(1));
    assert!(parsed.is_agent_quiescent());
}

#[test]
fn runtime_completion_count_defaults_to_zero_and_rejects_noncanonical_values() {
    let mut fresh = inspection();
    fresh["agentRuntimeState"]
        .as_object_mut()
        .unwrap()
        .remove("turn_completed_count");
    let parsed =
        parse_exact_hmux_session(&serde_json::to_vec(&fresh).unwrap(), &expected()).unwrap();
    assert_eq!(parsed.turn_completed_count(), Some(0));

    fresh["agentRuntimeState"]["turn_completed_count"] = json!("01");
    assert_eq!(
        parse_exact_hmux_session(&serde_json::to_vec(&fresh).unwrap(), &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::AgentRuntimeStateMismatch
    );
}

#[test]
fn conversation_identity_from_another_generation_fails_closed() {
    let mut stale = inspection();
    stale["providerConversationIdentity"]["host_instance_id"] = json!("other-host");
    assert_eq!(
        parse_exact_hmux_session(&serde_json::to_vec(&stale).unwrap(), &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::ProviderConversationIdentityMismatch
    );
}

#[test]
fn runtime_state_ahead_of_the_exact_snapshot_fails_closed() {
    let mut future = inspection();
    future["agentRuntimeState"]["observed_through_output_seq"] = json!("10");
    assert_eq!(
        parse_exact_hmux_session(&serde_json::to_vec(&future).unwrap(), &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::AgentRuntimeStateMismatch
    );
}

#[test]
fn exact_stale_transport_is_unavailable_not_an_identity_mismatch() {
    let mut stale = inspection();
    stale["health"] = json!("stale_transport");
    stale["output_seq"] = json!("0");
    stale["agentRuntimeState"] = serde_json::Value::Null;
    stale["providerConversationIdentity"] = serde_json::Value::Null;
    let bytes = serde_json::to_vec(&stale).unwrap();

    for result in [
        parse_exact_hmux_session(&bytes, &expected()),
        parse_exact_hmux_session_for_transition(&bytes, &expected()),
    ] {
        let failure = result.unwrap_err();
        assert_eq!(failure, HmuxSessionInspectionFailure::DescriptorUnavailable);
        assert!(!failure.proves_identity_mismatch());
    }

    stale["health"] = json!("unprobed");
    assert_eq!(
        parse_exact_hmux_session(&serde_json::to_vec(&stale).unwrap(), &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::DescriptorUnprobed
    );

    stale["host_instance_id"] = json!("different-host");
    assert_eq!(
        parse_exact_hmux_session_for_transition(&serde_json::to_vec(&stale).unwrap(), &expected(),)
            .unwrap_err(),
        HmuxSessionInspectionFailure::DescriptorMismatch,
    );
}

#[test]
fn transition_inspection_accepts_only_the_exact_exited_tombstone() {
    let mut exited = inspection();
    exited["lifecycle"] = json!("exited");
    exited["health"] = json!("exited");
    exited["agentRuntimeState"] = serde_json::Value::Null;
    exited["providerConversationIdentity"] = serde_json::Value::Null;
    let bytes = serde_json::to_vec(&exited).unwrap();

    assert_eq!(
        parse_exact_hmux_session(&bytes, &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::DescriptorUnavailable
    );
    assert!(
        parse_exact_hmux_session_for_transition(&bytes, &expected())
            .unwrap()
            .is_exited_exact()
    );
}

#[test]
fn quiescence_fence_uses_the_same_exact_handshake_projection() {
    let parsed =
        parse_exact_hmux_session(&serde_json::to_vec(&inspection()).unwrap(), &expected()).unwrap();
    let fence = parsed.managed_stop_quiescence_fence().unwrap();
    assert_eq!(fence.terminal_epoch(), "terminal-epoch-1");
    assert_eq!(fence.runtime_revision(), 3);
    assert_eq!(fence.observed_through_output_seq(), 9);
}

#[test]
fn exact_inspection_pairs_waiting_revision_with_current_output_high_water() {
    let mut advanced = inspection();
    advanced["output_seq"] = json!("10");
    let parsed =
        parse_exact_hmux_session(&serde_json::to_vec(&advanced).unwrap(), &expected()).unwrap();

    assert!(parsed.is_agent_quiescent());
    let fence = parsed.managed_stop_quiescence_fence().unwrap();
    assert_eq!(fence.runtime_revision(), 3);
    assert_eq!(fence.observed_through_output_seq(), 10);
}

#[test]
fn ordinary_probe_preserves_pre_observation_snapshot_compatibility() {
    let mut legacy = inspection();
    legacy.as_object_mut().unwrap().remove("output_seq");
    legacy.as_object_mut().unwrap().remove("agentRuntimeState");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("providerConversationIdentity");
    let bytes = serde_json::to_vec(&legacy).unwrap();

    assert!(parse_exact_hmux_session(&bytes, &expected()).is_ok());
    assert_eq!(
        parse_exact_hmux_session_for_transition(&bytes, &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::DescriptorMismatch
    );
}

#[test]
fn malformed_or_mismatched_descriptors_are_identity_failures_not_transport_failures() {
    assert_eq!(
        parse_exact_hmux_session(b"not-json", &expected()).unwrap_err(),
        HmuxSessionInspectionFailure::DescriptorMalformed
    );
    assert!(HmuxSessionInspectionFailure::DescriptorMalformed.proves_identity_mismatch());
    assert!(HmuxSessionInspectionFailure::DescriptorMismatch.proves_identity_mismatch());
    assert!(!HmuxSessionInspectionFailure::DescriptorUnavailable.proves_identity_mismatch());
    assert!(!HmuxSessionInspectionFailure::DescriptorTimeout.proves_identity_mismatch());
}

#[test]
fn background_work_beside_ready_prompt_is_not_a_running_turn_and_is_ready_for_wake() {
    let parse = |value: &serde_json::Value| {
        parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected())
            .unwrap()
            .agent_runtime_state
            .unwrap()
    };

    let waiting = parse(&inspection());
    assert!(!waiting.is_turn_running());
    assert!(waiting.ready_for_wake("terminal-epoch-1"));

    let mut foreground = inspection();
    foreground["agentRuntimeState"]["activity"] = json!("working");
    foreground["agentRuntimeState"]["background_work"] = json!(false);
    let foreground = parse(&foreground);
    assert!(foreground.is_turn_running());
    assert!(!foreground.ready_for_wake("terminal-epoch-1"));

    for scheduled_only in [false, true] {
        let mut background = inspection();
        background["agentRuntimeState"]["activity"] = json!("working");
        background["agentRuntimeState"]["background_work"] = json!(true);
        background["agentRuntimeState"]["scheduled_only"] = json!(scheduled_only);
        let background = parse(&background);
        assert!(
            !background.is_turn_running(),
            "scheduled_only={scheduled_only}"
        );
        assert!(
            background.ready_for_wake("terminal-epoch-1"),
            "scheduled_only={scheduled_only}"
        );
    }

    let mut approval = inspection();
    approval["agentRuntimeState"]["attention"] = json!("approval_required");
    approval["agentRuntimeState"]["attention_id"] = json!("att-1");
    assert!(!parse(&approval).ready_for_wake("terminal-epoch-1"));
}
