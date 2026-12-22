//! What one Claude Code hook event says about its agent.
//!
//! The desktop's hook endpoint decides the events of local sessions with these
//! rules, and the Hmux runtime's state-report broker those of remote ones. A
//! reporter adds only what it alone knows: the Host generation it delivers to
//! and which process ran the hook.

use crate::native_approval::{ClaudePermissionPrompt, claude_permission_prompt};
use hmux_session_protocol::{
    AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES, AGENT_STATE_REPORT_MAX_WORKING_TTL_MS,
    AgentApprovalChoice, AgentApprovalRequest, AgentQuestionRequest, AgentRuntimeActivity,
    AgentRuntimeAttention, AgentStartupGate, AgentStateReport, AgentStateReportCausality,
    AgentTurnFailure, ProviderConversationIdentityReport,
};
use serde_json::{Map, Value};
use std::fmt;
use std::path::{Path, PathBuf};

/// The provider id a Claude conversation is reported under.
pub const CLAUDE_PROVIDER_ID: &str = "claude";

/// The most prompt text a report keeps for the pane's activity line.
const PROMPT_MAX_CHARS: usize = 4096;

/// What one Claude hook event reports.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeHookReport {
    /// The provider-neutral report. Its request id is the conversation's,
    /// and it names no Host generation: the reporter fences it to the one it
    /// delivers to.
    pub report: AgentStateReport,
    /// The transcript the event names, for a reporter that follows a
    /// conversation Claude continued into a new one.
    pub transcript_path: Option<PathBuf>,
    /// The conversation the Claude process that ran the hook runs from now
    /// on, when the event says so.
    pub session_start: Option<ClaudeSessionStart>,
    /// The prompt a person submitted, bounded, for the pane's activity line.
    pub prompt: Option<String>,
}

/// What a Claude `SessionStart` of the provider itself says: the
/// conversation its process runs from now on. Claude reports one when it
/// starts or resumes a conversation, and when `/clear`, `/resume` or
/// `/branch` moves the same process to another one in place. A subagent's
/// start is about its own context and says nothing of the kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeSessionStart {
    pub conversation_id: String,
    /// `/clear` started it. Only an interactive `/clear` reports source
    /// `clear`; a child Claude process that inherits the hook environment
    /// starts with `startup`.
    pub cleared: bool,
}

/// Why a hook event cannot be reported at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClaudeHookError(&'static str);

impl fmt::Display for ClaudeHookError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for ClaudeHookError {}

/// What an event says the agent is doing, before it is spelled as a report.
enum HookState {
    /// At its prompt, with nothing for a person to attend to.
    Waiting,
    /// A turn runs. `background` work is a subagent's, which starts no turn
    /// of the provider's own.
    Working { background: bool },
    /// The provider's turn ended while background work it started is still
    /// pending, so its prompt accepts input. `scheduled_only` when the
    /// provider lists nothing in flight, so only prompts it submits later can
    /// be pending.
    TurnEndedWithBackgroundWork { scheduled_only: bool },
    /// The turn ended and nothing else runs.
    Done,
    /// At an approval a person answers, with what it asks when it is a
    /// plain approval.
    AwaitingApproval(Option<AgentApprovalRequest>),
    /// At a question a person answers, with what it asks when a card can say
    /// all of it.
    AwaitingAnswer(Option<AgentQuestionRequest>),
    /// Stopped at a sign-in a person must complete.
    SignInRequired,
    /// Past the sign-in it was stopped at, without starting a turn.
    SignedIn,
    /// The turn ended on an API error, for this reason.
    Failed(AgentTurnFailure),
}

/// Decides what one Claude hook event reports, or `None` for an event with
/// no activity authority (an informational notification, a subagent's
/// failure): the Host keeps its last fact. `source_sequence` is the event's
/// place in the source order, captured by the reporter before it read the
/// event; reports without one are unordered.
pub fn claude_hook_report(
    event: &Value,
    source_sequence: Option<u64>,
) -> Result<Option<ClaudeHookReport>, ClaudeHookError> {
    let object = event
        .as_object()
        .ok_or(ClaudeHookError("Claude hook body must be a JSON object"))?;
    let name = object
        .get("hook_event_name")
        .and_then(Value::as_str)
        .ok_or(ClaudeHookError("Claude hook event is missing"))?;
    let conversation_id = object
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .ok_or(ClaudeHookError("Claude hook session identity is missing"))?;
    let work_id = object
        .get("prompt_id")
        .and_then(Value::as_str)
        .filter(|value| {
            (8..=256).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:+-".contains(&byte))
        })
        .map(str::to_string);
    let subagent = names_a_subagent(object);
    let Some(state) = hook_state(
        name,
        object,
        subagent,
        source_sequence.is_none() || work_id.is_some(),
    )?
    else {
        return Ok(None);
    };
    // A conversation identity is a promise that `claude --resume <id>` works.
    // Claude hands out the session id at SessionStart but writes the
    // transcript only once a prompt lands, so an untouched pane has an id and
    // no conversation; resuming it exits with "No conversation found". The
    // transcript on disk is the fact the promise rests on. Until it exists
    // the report carries activity only and a replacement launch starts fresh.
    let transcript_path = object.get("transcript_path").and_then(Value::as_str);
    let conversation_identity = transcript_path
        .map(Path::new)
        .is_some_and(|path| path.is_absolute() && path.is_file())
        .then(|| ProviderConversationIdentityReport {
            provider_id: CLAUDE_PROVIDER_ID.to_string(),
            conversation_id: conversation_id.to_string(),
            previous_conversation_id: None,
            expected_fence: None,
        });
    let mut report = AgentStateReport {
        progress: None,
        request_id: conversation_id.to_string(),
        identity_only: false,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::None,
        turn_completed: false,
        turn_completion_id: None,
        causality: source_sequence.map(|sequence| AgentStateReportCausality {
            sequence,
            work_id: work_id.clone(),
        }),
        working_ttl_ms: None,
        conversation_identity,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        approval_request: None,
        question_request: None,
        turn_failure: None,
        resolved_startup_gate: None,
    };
    match state {
        HookState::Waiting => {}
        // A turn ends at a complete semantic boundary, never at a timer, so
        // working reports hold the lease for the protocol maximum, like the
        // Codex and Pi reporters: a single long tool call, or a long think
        // between tool calls, keeps the session visibly busy.
        HookState::Working { background } => {
            report.activity = AgentRuntimeActivity::Working;
            report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
            report.background_work = background;
        }
        HookState::TurnEndedWithBackgroundWork { scheduled_only } => {
            report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
            report.background_work = true;
            report.scheduled_only = scheduled_only;
        }
        HookState::Done => {
            report.turn_completed = true;
            report.turn_completion_id = work_id;
        }
        HookState::AwaitingApproval(request) => {
            report.attention = AgentRuntimeAttention::ApprovalRequired;
            report.approval_request = request;
        }
        HookState::AwaitingAnswer(request) => {
            report.attention = AgentRuntimeAttention::InputRequired;
            report.question_request = request;
        }
        HookState::SignInRequired => {
            report.attention = AgentRuntimeAttention::InputRequired;
            report.startup_gate = Some(AgentStartupGate::Login);
        }
        // Idle again: the gate a successful sign-in passed ends, and only
        // that gate.
        HookState::SignedIn => report.resolved_startup_gate = Some(AgentStartupGate::Login),
        HookState::Failed(failure) => {
            report.attention = AgentRuntimeAttention::Error;
            report.turn_failure = Some(failure);
        }
    }
    Ok(Some(ClaudeHookReport {
        report,
        transcript_path: transcript_path.map(PathBuf::from),
        session_start: (name == "SessionStart" && !subagent).then(|| ClaudeSessionStart {
            conversation_id: conversation_id.to_string(),
            cleared: object.get("source").and_then(Value::as_str) == Some("clear"),
        }),
        prompt: (name == "UserPromptSubmit")
            .then(|| object.get("prompt").and_then(Value::as_str))
            .flatten()
            .map(|prompt| prompt.chars().take(PROMPT_MAX_CHARS).collect()),
    }))
}

/// Claude names the subagent whose work fired a hook.
fn names_a_subagent(object: &Map<String, Value>) -> bool {
    object
        .get("agent_id")
        .and_then(Value::as_str)
        .is_some_and(|agent| !agent.is_empty())
}

/// Terminal task statuses Claude Code writes for background tasks that have
/// already ended (such as a command stopped with `TaskStop`, completed, or
/// failed). Anything else — including missing, empty, or unknown statuses —
/// fails closed and continues to count as running work (#2961).
const ENDED_BACKGROUND_TASK_STATUSES: [&str; 7] = [
    "completed",
    "failed",
    "error",
    "stopped",
    "killed",
    "cancelled",
    "canceled",
];

/// Whether a Claude `Stop` hook's `background_tasks` field proves no
/// background task is still running.
///
/// An empty array proves nothing runs. An array whose every entry is a JSON
/// object with an explicit terminal `status` also proves nothing runs: Claude
/// Code can keep ended task entries in `background_tasks` after `TaskStop` or
/// completion (#2961). Missing, malformed, or active/unknown entries return
/// `false`.
pub fn claude_background_tasks_settled(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|tasks| tasks.iter().all(background_task_has_ended))
}

fn background_task_has_ended(entry: &Value) -> bool {
    entry
        .as_object()
        .and_then(|task| task.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|status| {
            ENDED_BACKGROUND_TASK_STATUSES
                .iter()
                .any(|ended| status.eq_ignore_ascii_case(ended))
        })
}

/// What the event `name` says, or `None` when it says nothing about the
/// agent's activity. `stop_may_complete` is false for an ordered Stop that
/// names no work, which can never prove the turn it ends.
fn hook_state(
    name: &str,
    object: &Map<String, Value>,
    subagent: bool,
    stop_may_complete: bool,
) -> Result<Option<HookState>, ClaudeHookError> {
    Ok(Some(match name {
        "SessionStart" => HookState::Waiting,
        // UserPromptSubmit opens the turn and PreToolUse re-reports it, so
        // the Host keeps one fresh working lease per tool call. A subagent's
        // tool call is background work: it must not start the parent's turn.
        "UserPromptSubmit" => HookState::Working { background: false },
        "PreToolUse" => HookState::Working {
            background: subagent,
        },
        // Parent Stop can precede background child, shell or MCP completion.
        // Only a settled `background_tasks` registry (empty, or every entry
        // explicitly ended) together with an empty `session_crons` registry
        // proves whole-session quiescence. Missing or malformed fields are
        // unknown, never settled.
        "Stop" => {
            let empty_crons = object
                .get("session_crons")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
            let nothing_runs = claude_background_tasks_settled(object.get("background_tasks"));
            if !nothing_runs || !empty_crons {
                HookState::TurnEndedWithBackgroundWork {
                    scheduled_only: nothing_runs,
                }
            } else if stop_may_complete {
                HookState::Done
            } else {
                HookState::Working { background: false }
            }
        }
        "Notification" => match object.get("notification_type").and_then(Value::as_str) {
            Some("permission_prompt") => HookState::AwaitingApproval(None),
            // Claude Code signed in (/login succeeded): the sign-in it was
            // stopped at, if any, is past. Its confirmation then waits for the
            // person's Enter or Escape (see the Host).
            Some("auth_success") => HookState::SignedIn,
            _ => return Ok(None),
        },
        // A turn that failed on an API error ends in StopFailure, never Stop,
        // and Claude does not retry it: nothing runs until someone sends
        // input again. A subagent's failure ends only its own work; the
        // parent's turn reports its own end.
        "StopFailure" if subagent => return Ok(None),
        "StopFailure" => match object.get("error").and_then(Value::as_str) {
            // A missing or expired login stops Claude at its sign-in until a
            // person signs in.
            Some("authentication_failed") => HookState::SignInRequired,
            // Why any other turn failed, in the provider-neutral vocabulary
            // of the structured drivers. A capacity refusal Claude reports as
            // `rate_limit` counts as one; any other class, or none, is a
            // provider error.
            Some("rate_limit") => HookState::Failed(AgentTurnFailure::RateLimit),
            Some("billing_error") => HookState::Failed(AgentTurnFailure::UsageLimit),
            _ => HookState::Failed(AgentTurnFailure::ProviderError),
        },
        // The prompt itself, with what it asks. The person still answers it,
        // in the terminal or from a chat that shows the request.
        "PermissionRequest" => permission_request(object),
        _ => return Err(ClaudeHookError("Claude hook event is unsupported")),
    }))
}

/// What a `PermissionRequest` asks: a question or an approval, with the
/// request a chat can show.
fn permission_request(object: &Map<String, Value>) -> HookState {
    let prompt = match claude_permission_prompt(object, AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES) {
        ClaudePermissionPrompt::Question(request) => return HookState::AwaitingAnswer(request),
        // Named by its dialog, so the Host tells it from its notice of
        // another approval that waits.
        ClaudePermissionPrompt::Plan(request) => {
            return HookState::AwaitingApproval(Some(request));
        }
        ClaudePermissionPrompt::Approval(prompt) => prompt,
    };
    HookState::AwaitingApproval(
        prompt
            .map(|prompt| AgentApprovalRequest {
                tool_name: prompt.tool_name,
                summary: prompt.summary,
                choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
                whole: prompt.whole,
                dialog: prompt.dialog,
                dialog_name: None,
                always: None,
                reason: None,
            })
            .filter(AgentApprovalRequest::is_valid),
    )
}

#[cfg(test)]
mod tests;
