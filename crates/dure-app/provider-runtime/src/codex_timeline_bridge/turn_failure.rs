use dure_app::{AgentTurnFailureCauseV1, AgentTurnFailureReasonV1};
use serde_json::Value;

/// Classifies the app-server's `TurnError.codexErrorInfo` into the shared
/// turn-failure vocabulary. The enum is the provider's own contract (codex
/// app-server protocol v2), so no text matching is involved. `None` means the
/// error carried no classification at all.
///
/// Every limit of the signed-in account is a usage limit, so a move to
/// another account goes at once (#3246): the plan's usage or quota
/// (`usageLimitExceeded`, which Codex also sends for a plan without the
/// model's usage) and the spend limit set on the account's API key, project,
/// organization or gateway. A session budget is Codex's own limit on the
/// conversation, checked before anything is sent, so another account would
/// stop at it too: it stays a provider error.
pub(super) fn codex_error_reason(error: &Value) -> Option<AgentTurnFailureReasonV1> {
    match error.get("codexErrorInfo")? {
        Value::String(info) => Some(match info.as_str() {
            "usageLimitExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded"
            | "gatewaySpendLimitExceeded" => AgentTurnFailureReasonV1::UsageLimit,
            "rateLimitExceeded" => AgentTurnFailureReasonV1::RateLimit,
            "unauthorized" => AgentTurnFailureReasonV1::AuthenticationFailed,
            "contextWindowExceeded" => AgentTurnFailureReasonV1::ContextWindowExceeded,
            _ => AgentTurnFailureReasonV1::ProviderError,
        }),
        // Transport variants ({httpConnectionFailed: {httpStatusCode}}, ...)
        // only classify through the upstream HTTP status they forward.
        Value::Object(info) => Some(AgentTurnFailureReasonV1::from_http_status(
            info.values()
                .next()
                .and_then(|detail| detail.get("httpStatusCode"))
                .and_then(Value::as_u64),
        )),
        _ => None,
    }
}

fn stream_broke(turn: &Value) -> bool {
    turn.pointer("/error/message")
        .and_then(Value::as_str)
        .is_some_and(|words| words.starts_with("stream disconnected before completion"))
}

/// Why the turn failed, when that fault passes by itself, so that recovery can
/// go on with the turn (#4529): Codex got no answer, or the provider answered
/// with a server error or was overloaded.
pub(crate) fn passing_failure_cause(turn: &Value) -> Option<AgentTurnFailureCauseV1> {
    if turn.get("status").and_then(Value::as_str) != Some("failed") {
        return None;
    }
    let (error, status) = match turn.pointer("/error/codexErrorInfo")? {
        Value::String(info) => match info.as_str() {
            "serverOverloaded" => ("overloaded", None),
            // Codex names an HTTP 500 so, and leaves its status out.
            "internalServerError" => ("server_error", Some(500)),
            // Codex 0.180 classifies a broken stream only while it still
            // tries again. The turn it then gives up on says so in its words.
            "other" if stream_broke(turn) => ("server_error", None),
            _ => return None,
        },
        Value::Object(info) => {
            let (kind, detail) = info.iter().next()?;
            if !matches!(
                kind.as_str(),
                "httpConnectionFailed"
                    | "responseStreamConnectionFailed"
                    | "responseStreamDisconnected"
                    | "responseTooManyFailedAttempts"
            ) {
                return None;
            }
            let status = detail.get("httpStatusCode").and_then(Value::as_u64);
            (
                "server_error",
                status.and_then(|status| status.try_into().ok()),
            )
        }
        _ => return None,
    };
    let cause = AgentTurnFailureCauseV1 {
        error: Some(error.into()),
        status,
        required_runtime_version: None,
    };
    cause.passing().is_some().then_some(cause)
}

/// The reason a failed turn carries as its lifecycle detail; `None` for any
/// other terminal status, so callers cannot attach a reason to a completed
/// or interrupted turn.
pub(crate) fn turn_failure_reason(turn: &Value) -> Option<AgentTurnFailureReasonV1> {
    if turn.get("status").and_then(Value::as_str) != Some("failed") {
        return None;
    }
    Some(
        turn.get("error")
            .and_then(codex_error_reason)
            .unwrap_or(AgentTurnFailureReasonV1::ProviderError),
    )
}
