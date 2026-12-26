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
    Error(Failure),
    Failed(Failure),
}

#[derive(Debug, PartialEq)]
pub(super) struct Failure {
    pub reason: Reason,
    pub error: CommandError,
}

impl Failure {
    // The fallback says the turn failed. Only a terminal event can say that.
    pub fn classified(self) -> Option<Self> {
        (self.error.code != "cloud_turn_failed").then_some(self)
    }

    pub fn from_message(message: &str, before_start: bool) -> Self {
        let lower = message.to_ascii_lowercase();
        let contains = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
        let (reason, code, detail) = if before_start
            && matches!(
                lower.trim(),
                "error: remote thread already has an active turn"
                    | "remote thread already has an active turn"
            ) {
            (
                Reason::ProviderError,
                "cloud_thread_busy",
                "remote thread already has an active turn",
            )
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
    let failure = || {
        Failure::from_message(
            value["error"]["message"]
                .as_str()
                .or_else(|| value["message"].as_str())
                .unwrap_or_default(),
            before_start,
        )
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
        "turn.failed" => Event::Failed(failure()),
        "error" => Event::Error(failure()),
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
