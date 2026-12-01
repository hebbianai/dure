use dure_provider_hooks::claude::claude_hook_report;
use serde_json::Value;

pub(super) const HOST_REPORT_CAPABILITY: &str = "managed_claude_host_report_v1";
pub(super) const CAUSAL_HOST_REPORT_CAPABILITY: &str = "managed_claude_host_report_causality_v1";

#[derive(Debug)]
pub(super) struct ClaudeHookReport {
    pub(super) host_request: crate::hmux::AgentStateReportRequest,
    pub(super) transcript_path: Option<std::path::PathBuf>,
    /// The conversation a `SessionStart` says its Claude process runs now.
    pub(super) session_start: Option<crate::hmux::ClaudeSessionStart>,
    /// The prompt a person submitted, for the pane's activity line.
    pub(super) prompt: Option<String>,
}

/// The workspace and session a report's Host serves.
pub(super) type HostSession = (Option<String>, String);

impl ClaudeHookReport {
    pub(super) fn host_session(&self) -> HostSession {
        (
            self.host_request.workspace_id.clone(),
            self.host_request.session_id.clone(),
        )
    }
}

/// The Claude process that ran the hook, as the app-owned hook companion
/// names it. Older companions and the script hook name none.
fn hook_parent_process(header: Option<String>) -> Option<u32> {
    header
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|process| *process > 1)
}

/// The exact Host generation the hook's headers fence a report to.
fn reported_fence(
    mut header: impl FnMut(&str) -> Option<String>,
) -> Result<crate::hmux::ReportedSessionFence, String> {
    let mut required = |name: &str| {
        header(name).ok_or_else(|| format!("managed Claude hook header is missing: {name}"))
    };
    Ok(crate::hmux::ReportedSessionFence {
        session_id: required("X-Hebbian-Hmux-Session-Id")?,
        workspace_id: required("X-Hebbian-Hmux-Workspace-Id")?,
        runner_principal: required("X-Hebbian-Hmux-Runner-Principal")?,
        runner_instance: required("X-Hebbian-Hmux-Runner-Instance")?,
        channel_epoch: required("X-Hebbian-Hmux-Channel-Epoch")?,
        host_instance_id: required("X-Hebbian-Hmux-Host-Instance-Id")?,
        terminal_epoch: required("X-Hebbian-Hmux-Terminal-Epoch")?,
    })
}

/// Read one hook event with the provider-owned Claude rules, which the Hmux
/// broker applies to remote sessions too, and fence the report to the Host
/// generation the hook names. Events without activity authority report
/// nothing; the Host retains its last fact.
pub(super) fn normalize_hook_report(
    input: Value,
    mut header: impl FnMut(&str) -> Option<String>,
) -> Result<Option<ClaudeHookReport>, String> {
    let source_sequence = header("X-Hebbian-Hmux-Source-Sequence")
        .map(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|sequence| *sequence > 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| "Claude hook source sequence is invalid".to_string())
        })
        .transpose()?;
    let fence = reported_fence(&mut header)?;
    let Some(decided) =
        claude_hook_report(&input, source_sequence).map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let report = decided.report;
    Ok(Some(ClaudeHookReport {
        session_start: decided
            .session_start
            .map(|start| crate::hmux::ClaudeSessionStart {
                conversation_id: start.conversation_id,
                cleared: start.cleared,
                reporting_process: hook_parent_process(header("X-Hebbian-Hook-Parent-Process-Id")),
            }),
        transcript_path: decided.transcript_path,
        prompt: decided.prompt,
        host_request: crate::hmux::AgentStateReportRequest {
            session_id: fence.session_id.clone(),
            workspace_id: Some(fence.workspace_id.clone()),
            activity: report.activity,
            attention: report.attention,
            turn_completed: report.turn_completed,
            turn_completion_id: report.turn_completion_id,
            causality: report.causality,
            working_ttl_ms: report.working_ttl_ms,
            conversation_identity: report.conversation_identity.map(|identity| {
                crate::hmux::ReportedProviderConversationIdentity {
                    provider_id: identity.provider_id,
                    conversation_id: identity.conversation_id,
                    previous_conversation_id: None,
                    expected_fence: Some(fence.clone()),
                }
            }),
            expected_session_fence: Some(fence),
            expected_observation: None,
            background_work: report.background_work,
            approval_request: report.approval_request,
            turn_failure: report.turn_failure,
            startup_gate: report.startup_gate,
            resolved_startup_gate: report.resolved_startup_gate,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(sequence: Option<&'static str>) -> impl FnMut(&str) -> Option<String> {
        move |name: &str| match name {
            "X-Hebbian-Hmux-Source-Sequence" => sequence.map(str::to_string),
            "X-Hebbian-Hook-Parent-Process-Id" => None,
            _ => Some(format!("fixture-{name}")),
        }
    }

    /// The desktop reports exactly what the provider-owned rules decide,
    /// fenced to the hook's Host generation.
    #[test]
    fn the_report_is_the_shared_decision_fenced_to_the_hooks_generation() {
        let transcripts = tempfile::tempdir().unwrap();
        let transcript = transcripts.path().join("fixture-conversation.jsonl");
        std::fs::write(&transcript, "{\"type\":\"user\"}\n").unwrap();
        let event = |fields: Value| {
            let mut event = serde_json::json!({
                "session_id": "fixture-conversation",
                "prompt_id": "fixture-parent-turn",
                "transcript_path": transcript.to_string_lossy(),
            });
            for (key, value) in fields.as_object().unwrap() {
                event[key] = value.clone();
            }
            event
        };
        for input in [
            event(serde_json::json!({ "hook_event_name": "SessionStart", "source": "clear" })),
            event(serde_json::json!({ "hook_event_name": "UserPromptSubmit", "prompt": "go" })),
            event(serde_json::json!({ "hook_event_name": "PreToolUse", "agent_id": "child" })),
            event(serde_json::json!({
                "hook_event_name": "Stop", "background_tasks": [], "session_crons": [],
            })),
            event(serde_json::json!({ "hook_event_name": "Stop", "background_tasks": [{}] })),
            event(serde_json::json!({ "hook_event_name": "StopFailure", "error": "rate_limit" })),
            event(serde_json::json!({
                "hook_event_name": "StopFailure", "error": "authentication_failed",
            })),
            event(serde_json::json!({
                "hook_event_name": "Notification", "notification_type": "auth_success",
            })),
            event(serde_json::json!({
                "hook_event_name": "PermissionRequest", "tool_name": "Bash",
                "tool_input": { "command": "ls" }, "permission_suggestions": [{}],
            })),
        ] {
            let label = input.to_string();
            let shared = claude_hook_report(&input, Some(9)).unwrap().unwrap();
            let normalized = normalize_hook_report(input, header(Some("9")))
                .unwrap()
                .unwrap();
            let request = normalized.host_request;
            let fence = request.expected_session_fence.clone().unwrap();
            assert_eq!(request.session_id, "fixture-X-Hebbian-Hmux-Session-Id");
            assert_eq!(fence.session_id, request.session_id, "{label}");
            assert_eq!(
                request.workspace_id.as_deref(),
                Some(fence.workspace_id.as_str()),
                "{label}"
            );
            assert_eq!(
                fence.terminal_epoch,
                "fixture-X-Hebbian-Hmux-Terminal-Epoch"
            );
            let report = shared.report;
            assert_eq!(request.activity, report.activity, "{label}");
            assert_eq!(request.attention, report.attention, "{label}");
            assert_eq!(request.turn_completed, report.turn_completed, "{label}");
            assert_eq!(
                request.turn_completion_id, report.turn_completion_id,
                "{label}"
            );
            assert_eq!(request.causality, report.causality, "{label}");
            assert_eq!(request.working_ttl_ms, report.working_ttl_ms, "{label}");
            assert_eq!(request.background_work, report.background_work, "{label}");
            assert_eq!(request.approval_request, report.approval_request, "{label}");
            assert_eq!(request.turn_failure, report.turn_failure, "{label}");
            assert_eq!(request.startup_gate, report.startup_gate, "{label}");
            assert_eq!(
                request.resolved_startup_gate, report.resolved_startup_gate,
                "{label}"
            );
            let identity = request.conversation_identity.unwrap();
            assert_eq!(identity.provider_id, "claude");
            assert_eq!(identity.conversation_id, "fixture-conversation");
            assert_eq!(identity.expected_fence, Some(fence), "{label}");
            assert_eq!(
                normalized.transcript_path, shared.transcript_path,
                "{label}"
            );
            assert_eq!(normalized.prompt, shared.prompt, "{label}");
            assert_eq!(
                normalized
                    .session_start
                    .map(|start| (start.conversation_id, start.cleared)),
                shared
                    .session_start
                    .map(|start| (start.conversation_id, start.cleared)),
                "{label}"
            );
        }
    }

    #[test]
    fn events_without_activity_authority_still_need_the_fence() {
        let input = serde_json::json!({
            "hook_event_name": "Notification", "session_id": "fixture-conversation",
        });
        assert!(normalize_hook_report(input.clone(), header(None))
            .unwrap()
            .is_none());
        let error = normalize_hook_report(input, |_| None).unwrap_err();
        assert!(error.contains("X-Hebbian-Hmux-Session-Id"), "{error}");
    }

    #[test]
    fn a_malformed_source_order_is_refused() {
        let input = serde_json::json!({
            "hook_event_name": "Stop", "session_id": "fixture-conversation",
            "background_tasks": [], "session_crons": [],
        });
        for sequence in ["0", "+1", "-1", "invalid", "18446744073709551616"] {
            assert!(normalize_hook_report(input.clone(), header(Some(sequence))).is_err());
        }
        let report = normalize_hook_report(input, header(Some("123")))
            .unwrap()
            .unwrap()
            .host_request;
        assert_eq!(report.causality.unwrap().sequence, 123);
    }

    #[test]
    fn a_session_start_names_the_process_that_ran_the_hook() {
        let start = |process: Option<&'static str>| {
            normalize_hook_report(
                serde_json::json!({
                    "hook_event_name": "SessionStart", "session_id": "fixture-next",
                    "source": "resume",
                }),
                move |name: &str| match name {
                    "X-Hebbian-Hmux-Source-Sequence" => None,
                    "X-Hebbian-Hook-Parent-Process-Id" => process.map(str::to_string),
                    _ => Some("fixture-id".to_string()),
                },
            )
            .unwrap()
            .unwrap()
            .session_start
            .unwrap()
        };
        assert_eq!(
            start(Some("4242")),
            crate::hmux::ClaudeSessionStart {
                conversation_id: "fixture-next".into(),
                cleared: false,
                reporting_process: Some(4242),
            }
        );
        // A hook that names no process, or no valid one, names none.
        for process in [
            None,
            Some("0"),
            Some("1"),
            Some("+4242"),
            Some("4242x"),
            Some("4294967296"),
        ] {
            assert_eq!(start(process).reporting_process, None, "{process:?}");
        }
    }
}
