use super::*;
use AgentRuntimeActivity::{Waiting, Working};
use hmux_session_protocol::AgentApprovalChoice::{Approve, Deny};

fn decided(event: Value, source_sequence: Option<u64>) -> Option<ClaudeHookReport> {
    claude_hook_report(&event, source_sequence).unwrap()
}

/// The report for one event, ordered as every current reporter orders it.
fn report(event: Value) -> AgentStateReport {
    decided(event, Some(42)).expect("an activity report").report
}

fn event(name: &str) -> Value {
    serde_json::json!({ "hook_event_name": name, "session_id": "fixture-conversation" })
}

fn with(mut event: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        event[key] = value.clone();
    }
    event
}

#[test]
fn causal_source_order_and_native_work_identity_survive_normalization() {
    for name in ["UserPromptSubmit", "PreToolUse", "Stop"] {
        let input = with(
            event(name),
            serde_json::json!({
                "prompt_id": "fixture-parent-turn", "background_tasks": [], "session_crons": [],
            }),
        );
        let report = decided(input, Some(123_456_789)).unwrap().report;
        assert_eq!(
            report.causality,
            Some(AgentStateReportCausality {
                sequence: 123_456_789,
                work_id: Some("fixture-parent-turn".into()),
            })
        );
        assert_eq!(report.request_id, "fixture-conversation");
        assert_eq!(report.turn_completed, name == "Stop");
        assert_eq!(
            report.turn_completion_id.as_deref(),
            (name == "Stop").then_some("fixture-parent-turn")
        );
    }
}

#[test]
fn events_map_to_the_host_state_contract() {
    let max = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    for (input, activity, attention, ttl) in [
        (
            event("SessionStart"),
            Waiting,
            AgentRuntimeAttention::None,
            None,
        ),
        (
            event("UserPromptSubmit"),
            Working,
            AgentRuntimeAttention::None,
            max,
        ),
        (
            event("PreToolUse"),
            Working,
            AgentRuntimeAttention::None,
            max,
        ),
        (
            with(
                event("Notification"),
                serde_json::json!({ "notification_type": "permission_prompt" }),
            ),
            Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            None,
        ),
    ] {
        let label = input.to_string();
        let report = report(input);
        assert_eq!(report.activity, activity, "{label}");
        assert_eq!(report.attention, attention, "{label}");
        assert_eq!(report.working_ttl_ms, ttl, "{label}");
        assert!(!report.turn_completed, "{label}");
        assert!(!report.background_work, "{label}");
        assert_eq!(report.approval_request, None, "{label}");
    }
}

#[test]
fn events_without_activity_authority_report_nothing() {
    for input in [
        with(
            event("Notification"),
            serde_json::json!({ "notification_type": "idle_prompt" }),
        ),
        event("Notification"),
        with(
            event("StopFailure"),
            serde_json::json!({ "agent_id": "fixture-subagent", "error": "server_error" }),
        ),
    ] {
        assert_eq!(decided(input.clone(), Some(7)), None, "{input}");
    }
}

#[test]
fn an_event_that_cannot_be_reported_is_refused() {
    for (input, message) in [
        (
            serde_json::json!([]),
            "Claude hook body must be a JSON object",
        ),
        (
            serde_json::json!({ "session_id": "fixture-conversation" }),
            "Claude hook event is missing",
        ),
        (
            serde_json::json!({ "hook_event_name": "Stop" }),
            "Claude hook session identity is missing",
        ),
        (
            serde_json::json!({ "hook_event_name": "Stop", "session_id": "" }),
            "Claude hook session identity is missing",
        ),
        (
            serde_json::json!({ "hook_event_name": "Stop", "session_id": "x".repeat(257) }),
            "Claude hook session identity is missing",
        ),
        (event("SubagentStop"), "Claude hook event is unsupported"),
    ] {
        assert_eq!(
            claude_hook_report(&input, Some(1)).unwrap_err().to_string(),
            message,
            "{input}"
        );
    }
}

/// Claude ends a turn that failed on an API error with StopFailure and no
/// Stop (Claude Code 2.1.331 with the API unreachable reports
/// `server_error`). The turn is over and its prompt is idle, so the session
/// must leave `working`: a failed sign-in asks a person to sign in, any other
/// failure is the turn's error.
#[test]
fn a_failed_turn_ends_with_sign_in_or_its_error() {
    use AgentRuntimeAttention::{Error, InputRequired};
    use AgentStartupGate::Login;
    use AgentTurnFailure::{ProviderError, RateLimit, UsageLimit};
    for (error, attention, turn_failure, startup_gate) in [
        (
            Some(Value::from("authentication_failed")),
            InputRequired,
            None,
            Some(Login),
        ),
        (
            Some("server_error".into()),
            Error,
            Some(ProviderError),
            None,
        ),
        (Some("rate_limit".into()), Error, Some(RateLimit), None),
        (Some("billing_error".into()), Error, Some(UsageLimit), None),
        (Some("unknown".into()), Error, Some(ProviderError), None),
        (Some(Value::from(7)), Error, Some(ProviderError), None),
        (None, Error, Some(ProviderError), None),
    ] {
        let mut input = with(
            event("StopFailure"),
            serde_json::json!({
                "prompt_id": "fixture-parent-turn",
                "last_assistant_message": "API Error: Can't reach the API server",
            }),
        );
        if let Some(error) = error.clone() {
            input["error"] = error;
        }
        let report = report(input);
        assert_eq!(report.activity, Waiting, "{error:?}");
        assert_eq!(report.attention, attention, "{error:?}");
        assert_eq!(report.turn_failure, turn_failure, "{error:?}");
        assert_eq!(report.startup_gate, startup_gate, "{error:?}");
        assert!(!report.turn_completed);
        assert_eq!(report.turn_completion_id, None);
        assert_eq!(report.working_ttl_ms, None);
        assert!(!report.background_work);
        assert_eq!(
            report.causality,
            Some(AgentStateReportCausality {
                sequence: 42,
                work_id: Some("fixture-parent-turn".into()),
            })
        );
    }
}

#[test]
fn a_successful_sign_in_ends_the_sign_in_wait() {
    let report = report(with(
        event("Notification"),
        serde_json::json!({
            "notification_type": "auth_success", "message": "Claude Code login successful",
        }),
    ));
    assert_eq!(report.activity, Waiting);
    assert_eq!(report.attention, AgentRuntimeAttention::None);
    assert_eq!(report.resolved_startup_gate, Some(AgentStartupGate::Login));
    assert!(!report.turn_completed);
    assert_eq!(report.startup_gate, None);
}

#[test]
fn a_session_start_names_its_conversation_and_how_it_began() {
    // Only an interactive `/clear` reports source `clear`. Every source names
    // the conversation the reporting process runs from now on.
    for (source, cleared) in [
        (Some("clear"), true),
        (Some("startup"), false),
        (Some("resume"), false),
        (Some("fork"), false),
        (Some("compact"), false),
        (None, false),
    ] {
        let mut input = event("SessionStart");
        if let Some(source) = source {
            input["source"] = source.into();
        }
        assert_eq!(
            decided(input, None).unwrap().session_start,
            Some(ClaudeSessionStart {
                conversation_id: "fixture-conversation".into(),
                cleared,
            }),
            "{source:?}"
        );
    }
    // Another event, or a subagent's start, says nothing about the
    // conversation the process runs.
    for input in [
        with(
            event("UserPromptSubmit"),
            serde_json::json!({ "source": "clear" }),
        ),
        with(
            event("SessionStart"),
            serde_json::json!({ "source": "resume", "agent_id": "fixture-subagent" }),
        ),
    ] {
        assert_eq!(decided(input, None).unwrap().session_start, None);
    }
}

#[test]
fn only_a_submitted_prompt_is_kept_bounded_for_the_activity_line() {
    let long = "가".repeat(PROMPT_MAX_CHARS + 10);
    let submitted = decided(
        with(
            event("UserPromptSubmit"),
            serde_json::json!({ "prompt": long }),
        ),
        Some(1),
    )
    .unwrap();
    assert_eq!(submitted.prompt.unwrap().chars().count(), PROMPT_MAX_CHARS);
    let other = decided(
        with(
            event("PreToolUse"),
            serde_json::json!({ "prompt": "not a prompt" }),
        ),
        Some(1),
    )
    .unwrap();
    assert_eq!(other.prompt, None);
}

#[test]
fn missing_work_identity_cannot_establish_quiescence_in_order() {
    for prompt_id in [
        Value::Null,
        "".into(),
        "invalid id".into(),
        "short".into(),
        7.into(),
        "x".repeat(257).into(),
    ] {
        let mut input = with(
            event("Stop"),
            serde_json::json!({ "background_tasks": [], "session_crons": [] }),
        );
        if !prompt_id.is_null() {
            input["prompt_id"] = prompt_id.clone();
        }
        let report = report(input.clone());
        assert_eq!(report.activity, Working, "{prompt_id}");
        assert!(!report.background_work, "{prompt_id}");
        assert!(!report.turn_completed, "{prompt_id}");
        assert_eq!(report.causality.unwrap().work_id, None, "{prompt_id}");
        // An unordered report has no order to protect.
        let unordered = decided(input, None).unwrap().report;
        assert!(unordered.turn_completed, "{prompt_id}");
        assert_eq!(unordered.turn_completion_id, None, "{prompt_id}");
        assert_eq!(unordered.causality, None, "{prompt_id}");
    }
}

#[test]
fn background_work_snapshot_controls_completion() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../../scripts/qa/fixtures/claude-background-work.json"
    ))
    .unwrap();
    for case in cases {
        let mut input = case["input"].clone();
        input["session_id"] = "fixture-conversation".into();
        input["prompt_id"] = "fixture-parent-turn".into();
        let label = case["name"].as_str().unwrap();
        let Some(outcome) = decided(input, None) else {
            assert!(case["activity"].is_null(), "{label}");
            continue;
        };
        let report = outcome.report;
        let background = case["background"].as_bool().unwrap_or(false);
        assert_eq!(
            report.activity == Working,
            case["activity"] == "working",
            "{label}",
        );
        assert_eq!(report.background_work, background, "{label}");
        assert_eq!(
            report.scheduled_only,
            case["scheduledOnly"].as_bool().unwrap_or(false),
            "{label}",
        );
        assert_eq!(
            report.attention == AgentRuntimeAttention::ApprovalRequired,
            case["attention"] == "approval_required",
            "{label}",
        );
        let completed = case["completed"].as_bool().unwrap();
        assert_eq!(report.turn_completed, completed, "{label}");
        assert_eq!(
            report.turn_completion_id.as_deref(),
            completed.then_some("fixture-parent-turn"),
            "{label}",
        );
        assert_eq!(
            report.working_ttl_ms,
            (case["activity"] == "working" || background)
                .then_some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS),
            "{label}",
        );
    }
}

#[test]
fn ended_background_tasks_do_not_hold_turn_completion_while_active_or_unknown_ones_do() {
    for status in [
        "completed",
        "failed",
        "error",
        "stopped",
        "killed",
        "cancelled",
        "canceled",
        "Completed",
        "KILLED",
    ] {
        let stop = report(with(
            event("Stop"),
            serde_json::json!({
                "prompt_id": "fixture-parent-turn",
                "background_tasks": [
                    { "id": "b1", "type": "local_bash", "status": status },
                ],
                "session_crons": [],
            }),
        ));
        assert_eq!(stop.activity, Waiting, "{status}");
        assert!(!stop.background_work, "{status}");
        assert!(!stop.scheduled_only, "{status}");
        assert!(stop.turn_completed, "{status}");
        assert_eq!(
            stop.turn_completion_id.as_deref(),
            Some("fixture-parent-turn"),
            "{status}"
        );
        assert_eq!(stop.working_ttl_ms, None, "{status}");
    }

    // Active, unknown, missing-status, or malformed entries fail closed, even
    // beside an ended task entry.
    for tasks in [
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": "running" }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": "pending" }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": "in_progress" }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": "starting" }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": "" }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": null }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash", "status": 1 }]),
        serde_json::json!([{ "id": "b1", "type": "local_bash" }]),
        serde_json::json!(["killed"]),
        serde_json::json!([null]),
        serde_json::json!([
            { "id": "b1", "type": "local_bash", "status": "killed" },
            { "id": "b2", "type": "subagent", "status": "running" },
        ]),
        serde_json::json!([
            { "id": "b1", "type": "local_bash", "status": "stopped" },
            { "id": "b2", "type": "local_bash" },
        ]),
        serde_json::json!([
            { "id": "b1", "type": "local_bash", "status": "completed" },
            "unexpected",
        ]),
    ] {
        let stop = report(with(
            event("Stop"),
            serde_json::json!({
                "prompt_id": "fixture-parent-turn",
                "background_tasks": tasks,
                "session_crons": [],
            }),
        ));
        assert_eq!(stop.activity, Waiting, "{tasks}");
        assert!(stop.background_work, "{tasks}");
        assert!(!stop.scheduled_only, "{tasks}");
        assert!(!stop.turn_completed, "{tasks}");
        assert_eq!(
            stop.working_ttl_ms,
            Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS),
            "{tasks}"
        );
    }

    // Ended tasks with pending session crons still report scheduled-only work.
    let scheduled = report(with(
        event("Stop"),
        serde_json::json!({
            "prompt_id": "fixture-parent-turn",
            "background_tasks": [{ "id": "b1", "type": "local_bash", "status": "killed" }],
            "session_crons": [{ "id": "cron-1", "recurring": false }],
        }),
    ));
    assert_eq!(scheduled.activity, Waiting);
    assert!(scheduled.background_work);
    assert!(scheduled.scheduled_only);
    assert!(!scheduled.turn_completed);

    // An ordered Stop with ended tasks still requires a valid prompt_id.
    let without_prompt_id = report(with(
        event("Stop"),
        serde_json::json!({
            "background_tasks": [{ "id": "b1", "type": "local_bash", "status": "killed" }],
            "session_crons": [],
        }),
    ));
    assert_eq!(without_prompt_id.activity, Working);
    assert!(!without_prompt_id.background_work);
    assert!(!without_prompt_id.turn_completed);
}

#[test]
fn a_subagent_tool_call_is_background_work() {
    let report = report(with(
        event("PreToolUse"),
        serde_json::json!({ "agent_id": "fixture-subagent" }),
    ));
    assert_eq!(report.activity, Working);
    assert!(report.background_work);
    assert_eq!(
        report.working_ttl_ms,
        Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS)
    );
}

fn permission_report(fields: Value) -> AgentStateReport {
    report(with(event("PermissionRequest"), fields))
}

#[test]
fn a_permission_prompt_carries_its_command_and_offered_answers() {
    let report = permission_report(serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test -p dure", "description": "Run tests" },
        "permission_suggestions": [{ "type": "addRules" }],
    }));
    assert_eq!(report.activity, Waiting);
    assert_eq!(report.attention, AgentRuntimeAttention::ApprovalRequired);
    let request = report.approval_request.expect("the prompt's content");
    assert_eq!(request.tool_name, "Bash");
    assert_eq!(request.summary, "cargo test -p dure");
    assert!(request.whole);
    // What Claude would stop asking about is wider than this request.
    assert_eq!(request.choices, vec![Approve, Deny]);
    assert_eq!(
        request.dialog.unwrap().name,
        "approve Bash: cargo test -p dure"
    );
    assert_eq!(request.dialog_name, None, "the Host names what is open");

    let request = permission_report(serde_json::json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "/tmp/fixture.txt", "content": "secret body" },
    }))
    .approval_request
    .unwrap();
    assert_eq!(request.summary, "/tmp/fixture.txt");
    assert!(!request.whole);
    assert_eq!(request.choices, vec![Approve, Deny]);
}

#[test]
fn a_question_carries_what_it_asks_beside_its_input_request() {
    let question = permission_report(serde_json::json!({
        "tool_name": "AskUserQuestion",
        "tool_input": { "questions": [{
            "question": "Which database?",
            "header": "Database",
            "options": [{ "label": "PostgreSQL" }, { "label": "SQLite" }],
        }] },
    }));
    assert_eq!(question.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(question.approval_request, None);
    let request = question.question_request.unwrap();
    assert_eq!(request.questions[0].question, "Which database?");
    assert_eq!(
        request.dialog.unwrap().name,
        "answer: Which database? (PostgreSQL · SQLite)"
    );
}

#[test]
fn prompts_that_are_not_plain_approvals_carry_no_request() {
    let question = permission_report(serde_json::json!({ "tool_name": "AskUserQuestion" }));
    assert_eq!(question.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(question.approval_request, None);
    assert_eq!(question.question_request, None);
    for fields in [
        serde_json::json!({ "tool_input": { "command": "ls" } }),
        serde_json::json!({ "tool_name": "x".repeat(129), "tool_input": { "command": "ls" } }),
        serde_json::json!({ "tool_name": "Bash\u{7}", "tool_input": { "command": "ls" } }),
    ] {
        let report = permission_report(fields);
        assert_eq!(report.attention, AgentRuntimeAttention::ApprovalRequired);
        assert_eq!(report.approval_request, None);
    }
}

/// The plan review waits for the person like any approval, by the dialog it
/// is asked in alone.
#[test]
fn the_plan_review_is_reported_by_its_dialog() {
    let report =
        permission_report(serde_json::json!({ "tool_name": "ExitPlanMode", "tool_input": {} }));
    assert_eq!(report.attention, AgentRuntimeAttention::ApprovalRequired);
    let request = report.approval_request.unwrap();
    assert_eq!(request.tool_name, "ExitPlanMode");
    let dialog = request.dialog.unwrap();
    assert_eq!(dialog.name, "approve plan");
    assert!(dialog.terminal_only);
}

#[test]
fn a_conversation_is_reported_only_once_its_transcript_exists() {
    let transcripts = tempfile::tempdir().unwrap();
    let transcript = transcripts.path().join("fixture-conversation.jsonl");
    let start = |path: &str| {
        decided(
            with(
                event("SessionStart"),
                serde_json::json!({ "transcript_path": path }),
            ),
            Some(1),
        )
        .unwrap()
    };
    // Claude assigns the session id before any transcript exists, so the id
    // is not resumable until the first prompt lands (#729).
    for path in [
        transcript.to_str().unwrap(),
        "",
        "relative/fixture-conversation.jsonl",
    ] {
        let outcome = start(path);
        assert_eq!(outcome.report.conversation_identity, None, "{path}");
        assert_eq!(
            outcome.transcript_path.as_deref(),
            Some(Path::new(path)),
            "{path}"
        );
    }
    assert_eq!(
        decided(event("SessionStart"), Some(1))
            .unwrap()
            .report
            .conversation_identity,
        None
    );
    std::fs::write(&transcript, "{\"type\":\"user\"}\n").unwrap();
    assert_eq!(
        start(transcript.to_str().unwrap())
            .report
            .conversation_identity,
        Some(ProviderConversationIdentityReport {
            provider_id: "claude".into(),
            conversation_id: "fixture-conversation".into(),
            previous_conversation_id: None,
            expected_fence: None,
        })
    );
}
