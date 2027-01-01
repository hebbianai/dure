//! The public exec stream. Deliberately ignore tool output and local paths.
use super::*;
use dure_app::AgentTurnFailureReasonV1 as Reason;

#[derive(Debug, PartialEq)]
pub(super) enum Event<'a> {
    Thread(Option<&'a str>),
    Started,
    Commentary(&'a str),
    Answer(&'a str),
    Completed,
    Error(&'a str),
    Failed(Failure),
}

#[derive(Debug, PartialEq)]
pub(super) struct Failure {
    pub reason: Reason,
    pub error: CommandError,
}

const ACTIVE_TURN: &str = "remote thread already has an active turn";

fn busy_line(line: &str) -> bool {
    let line = line.trim();
    line.eq_ignore_ascii_case(ACTIVE_TURN)
        || line.eq_ignore_ascii_case("Error: remote thread already has an active turn")
}

// Only the start RPC's own status counts. The JSON-RPC code alone
// carries no information about the gRPC failure.
fn task_limit_line(line: &str) -> bool {
    let Some(status) = line
        .trim()
        .strip_prefix("Error: thread/start failed: gRPC failed")
    else {
        return false;
    };
    let status = status
        .strip_prefix("; request outcome may be unknown")
        .unwrap_or(status);
    let status = status.strip_suffix(" (code -32000)").unwrap_or(status);
    status.starts_with(": RpcStatus { code: 8,") && status.find('}') == Some(status.len() - 1)
}

const DIAGNOSTIC_BYTES: usize = 8192;

/// Bound the retained diagnostics as before, but check complete lines
/// across read boundaries, including after the diagnostic buffer fills.
#[derive(Default)]
pub(super) struct Diagnostics {
    prefix: Vec<u8>,
    line: Vec<u8>,
    cut: bool,
    last: Option<String>,
    busy: bool,
    task_limit: bool,
}

impl Diagnostics {
    pub fn push(&mut self, bytes: &[u8]) {
        self.prefix
            .extend_from_slice(&bytes[..bytes.len().min(DIAGNOSTIC_BYTES - self.prefix.len())]);
        for chunk in bytes.split_inclusive(|c| *c == b'\n') {
            let n = chunk.len().min(DIAGNOSTIC_BYTES - self.line.len());
            self.line.extend_from_slice(&chunk[..n]);
            self.cut |= n < chunk.len();
            if chunk.ends_with(b"\n") {
                self.busy |= self.is_busy_line();
                self.task_limit |= self.complete_line().is_some_and(task_limit_line);
                if let Some(line) = self.detail() {
                    self.last = Some(line);
                }
                self.line.clear();
                self.cut = false;
            }
        }
    }

    // Preserve the provider's spacing. The ordinary receipt formatter folds
    // whitespace and would silently lose the end of an oversized line.
    fn detail(&self) -> Option<String> {
        use crate::workspace_git::DETAIL_BYTES;

        let mut text = crate::provider_sign_in::plain_text(&self.line);
        text.retain(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'));
        let text = text.strip_prefix("Error: ").unwrap_or(&text);
        if text.trim().is_empty() {
            return None;
        }
        let text = dure_team::redact::redact(text).text;
        if self.cut || text.len() > DETAIL_BYTES {
            let mut end = text.len().min(DETAIL_BYTES - '…'.len_utf8());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            return Some(format!("{}…", &text[..end]));
        }
        Some(text)
    }

    fn complete_line(&self) -> Option<&str> {
        // A truncated line may look like a complete diagnostic.
        if self.line.len() == DIAGNOSTIC_BYTES {
            return None;
        }
        std::str::from_utf8(&self.line).ok()
    }

    fn is_busy_line(&self) -> bool {
        self.line.len() < 256 && self.complete_line().is_some_and(busy_line)
    }

    pub fn failure(&self, before_start: bool, refused: bool) -> Failure {
        if before_start && (self.busy || self.is_busy_line()) {
            Failure::from_message(ACTIVE_TURN, true)
        } else {
            let mut failure = Failure::from_message(&String::from_utf8_lossy(&self.prefix), false);
            if refused && failure.error.code == "cloud_turn_failed" {
                let detail = self
                    .detail()
                    .or_else(|| self.last.clone())
                    .unwrap_or_default();
                // Codex has already exited. This names its answer and lets
                // the person try elsewhere. Dure adds no stop here.
                // Not a refusal: cloud_start_refused
                failure.error = CommandError::new("cloud_start_refused", detail);
            }
            failure
        }
    }

    pub fn task_limit(&self) -> bool {
        self.task_limit || self.complete_line().is_some_and(task_limit_line)
    }

    pub fn is_ambiguous(&self) -> bool {
        !connection_failed(&String::from_utf8_lossy(&self.prefix))
    }
}

// An unclassified transport error can follow submission. Retry only when
// the client could not establish a connection.
pub(super) fn connection_failed(message: &str) -> bool {
    let text = message.to_ascii_lowercase();
    [
        "failed to connect",
        "could not connect",
        "connection refused",
        "network is unreachable",
        "network is down",
        "network unavailable",
        "offline",
        "dns error",
        "failed to lookup address",
        "client error (connect)",
        "error trying to connect",
        "no route to host",
    ]
    .iter()
    .any(|reason| text.contains(reason))
}

impl Failure {
    // The fallback says the turn failed. Only a terminal event can say that.
    pub fn classified(self) -> Option<Self> {
        (self.error.code != "cloud_turn_failed").then_some(self)
    }

    pub fn from_message(message: &str, before_start: bool) -> Self {
        let lower = message.to_ascii_lowercase();
        let contains = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
        let (reason, code, detail) = if before_start && message.lines().any(busy_line) {
            (Reason::ProviderError, "cloud_thread_busy", ACTIVE_TURN)
        } else if contains(&[
            "usage limit",
            "usage_limit",
            "usagelimit",
            "out of credits",
            "quota exceeded",
        ]) {
            (
                Reason::UsageLimit,
                "usage_limit",
                "This account has reached its Codex usage limit.",
            )
        } else if contains(&[
            "rate limit",
            "rate_limit",
            "ratelimit",
            "too many requests",
            "429",
        ]) {
            (
                Reason::RateLimit,
                "rate_limit",
                "Codex is rate limiting this account. Try again later.",
            )
        } else if contains(&[
            "sign in",
            "signed in",
            "log in",
            "logged in",
            "login",
            "unauthorized",
            "401",
            "authentication",
        ]) {
            (
                Reason::AuthenticationFailed,
                "cloud_sign_in",
                "Sign in to Codex with a ChatGPT account that has access to Codex Cloud.",
            )
        } else if contains(&["environment", "asenvcfg_", "unpublished"]) {
            (
                Reason::ProviderError,
                "cloud_environment_unavailable",
                "Check the environment ID and publish the environment in Codex.",
            )
        } else {
            (
                Reason::ProviderError,
                "cloud_turn_failed",
                "Codex Cloud could not finish the turn. Check the thread in Codex before retrying.",
            )
        };
        Self {
            reason,
            error: CommandError::new(code, detail),
        }
    }

    pub fn busy() -> Self {
        Self::from_message(ACTIVE_TURN, true)
    }

    pub fn lost_thread() -> Self {
        Self {
            reason: Reason::ProviderError,
            error: CommandError::new(
                "cloud_not_resumable",
                "This agent cannot resume without its cloud thread ID. Check the thread in Codex.",
            ),
        }
    }
}

pub(super) fn event(value: &Value, before_start: bool) -> Option<Event<'_>> {
    let message = || {
        value["error"]["message"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .unwrap_or_default()
    };
    Some(match value["type"].as_str()? {
        "thread.started" => Event::Thread(
            value["thread_id"]
                .as_str()
                .filter(|id| dure_provider_adapter::exact_uuid_identity(id)),
        ),
        "turn.started" => Event::Started,
        "item.completed" if value["item"]["type"] == "agent_message" => {
            let item = &value["item"];
            let text = item["text"].as_str().filter(|s| !s.is_empty())?;
            match item["phase"].as_str() {
                Some("commentary") => Event::Commentary(text),
                Some("final_answer") | None => Event::Answer(text),
                _ => return None,
            }
        }
        "turn.completed" => Event::Completed,
        "turn.failed" => Event::Failed(Failure::from_message(message(), before_start)),
        "error" => Event::Error(message()),
        _ => return None,
    })
}

/// Only pass through links the provider supplied. Never construct a review URL
/// from a thread ID or interpret a local file link as a cloud change.
pub(super) fn links(value: &Value) -> impl Iterator<Item = String> + '_ {
    ["thread_url", "pr_url", "pull_request_url", "url"]
        .into_iter()
        .flat_map(move |key| [value.get(key), value["item"].get(key)])
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|raw| reqwest::Url::parse(raw).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && matches!(
                    url.host_str(),
                    Some("chatgpt.com" | "github.com" | "codex.openai.com")
                )
        })
        .map(|url| format!("<{url}>"))
}
