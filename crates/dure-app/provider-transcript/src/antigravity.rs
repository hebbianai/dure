//! Antigravity CLI's own conversation logs: one JSON step per line in
//! `<brain>/<conversation-id>/.system_generated/logs/transcript_full.jsonl`.
//!
//! `USER_INPUT` steps wrap the person's text in `<USER_REQUEST>...</USER_REQUEST>`
//! ahead of metadata blocks such as `<ADDITIONAL_METADATA>`. A `PLANNER_RESPONSE`
//! step with no `tool_calls` and a finished status carries the turn's final reply;
//! steps with `tool_calls` carry tool invocations.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};

use crate::{
    ConversationTurnRole, Found, NewestRecords, ProviderSessionSettings, ProviderTurnRun,
    recorded_at, safe_id,
};

const USER_REQUEST_OPEN: &str = "<USER_REQUEST>";
const USER_REQUEST_CLOSE: &str = "</USER_REQUEST>";

/// Extracts the prompt text from an Antigravity `USER_INPUT` content block,
/// unwrapping `<USER_REQUEST>...</USER_REQUEST>` and dropping trailing metadata
/// tags while preserving plain unframed content as-is.
pub(crate) fn unwrap_user_request(text: &str) -> &str {
    let trimmed = text.trim_start();
    let Some(after_open) = trimmed.strip_prefix(USER_REQUEST_OPEN) else {
        return text;
    };
    let Some(end) = after_open.rfind(USER_REQUEST_CLOSE) else {
        return text;
    };
    let body = &after_open[..end];
    let body = body
        .strip_prefix("\r\n")
        .or_else(|| body.strip_prefix('\n'))
        .unwrap_or(body);
    body.strip_suffix("\r\n")
        .or_else(|| body.strip_suffix('\n'))
        .unwrap_or(body)
}

/// Whether `value` is a `USER_INPUT` step written by Antigravity with a
/// non-explicit source (such as a synthetic system input).
pub(crate) fn antigravity_hidden_input(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("USER_INPUT")
        && value
            .get("source")
            .and_then(Value::as_str)
            .is_some_and(|source| source != "USER_EXPLICIT")
}

/// An Antigravity transcript step as a conversation turn: an explicit user
/// request or a model text response. Tool-only planner steps, tool results
/// (`GENERIC`), `SYSTEM_MESSAGE` and `CHECKPOINT` steps are not turns.
#[must_use]
pub fn antigravity_turn(value: &Value) -> Option<(ConversationTurnRole, String)> {
    match value.get("type").and_then(Value::as_str)? {
        "USER_INPUT" => {
            if antigravity_hidden_input(value) {
                return None;
            }
            let raw = value.get("content").and_then(Value::as_str)?;
            let unwrapped = unwrap_user_request(raw);
            (!unwrapped.trim().is_empty())
                .then(|| (ConversationTurnRole::User, unwrapped.to_owned()))
        }
        "PLANNER_RESPONSE" => {
            let text = value.get("content").and_then(Value::as_str)?;
            (!text.trim().is_empty()).then(|| (ConversationTurnRole::Agent, text.to_owned()))
        }
        _ => None,
    }
}

/// Whether `value` is a `PLANNER_RESPONSE` step that finishes a model turn:
/// no pending `tool_calls` and a finished status (`DONE` or absent).
pub(crate) fn antigravity_final_reply(value: &Value) -> bool {
    if value.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
        return false;
    }
    let status_done = matches!(
        value.get("status").and_then(Value::as_str),
        Some("DONE") | None
    );
    let has_tool_calls = value
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty());
    status_done && !has_tool_calls
}

/// The levels `agy --effort` takes, lowest first (agy 1.5.30 `--help`).
pub const ANTIGRAVITY_EFFORT_LEVELS: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

/// `gemini-4-neon-high` is `gemini-4-neon` at `high`. An ID without an effort
/// suffix is a model of its own.
#[must_use]
pub fn split_antigravity_effort(id: &str) -> (&str, Option<&'static str>) {
    ANTIGRAVITY_EFFORT_LEVELS
        .iter()
        .find_map(|level| {
            id.strip_suffix(level)
                .and_then(|base| base.strip_suffix('-'))
                .filter(|base| !base.is_empty())
                .map(|base| (base, Some(*level)))
        })
        .unwrap_or((id, None))
}

/// The model and level a `PLANNER_RESPONSE` step ran on, which agy (1.6.4)
/// names on each. A model without a level says nothing: agy starts its default
/// model, without a word, when `--effort` names a level the model lacks, and a
/// relaunch adds the level it had before.
pub(crate) fn antigravity_turn_settings(value: &Value) -> Option<ProviderSessionSettings> {
    let (model, effort) = antigravity_step_model(value)?;
    Some(
        effort.map_or_else(ProviderSessionSettings::default, |effort| {
            ProviderSessionSettings {
                model: Some(model.to_owned()),
                effort: Some(effort.to_owned()),
            }
        }),
    )
}

/// The model the person picked since the prompt before, which agy (1.6.4)
/// writes behind their next one under the name it shows. The words of the
/// prompt itself say nothing.
pub(crate) fn antigravity_picked_model(value: &Value) -> Option<&str> {
    if value.get("type").and_then(Value::as_str) != Some("USER_INPUT") {
        return None;
    }
    let (_, added) = value
        .get("content")
        .and_then(Value::as_str)?
        .rsplit_once("</USER_REQUEST>")?;
    let (_, change) = added.split_once("The user changed setting `Model Selection` from ")?;
    let (_, picked) = change.split_once(" to ")?;
    let (name, _) = picked.split_once(". ")?;
    (!name.trim().is_empty()).then_some(name)
}

pub(crate) fn antigravity_step_model(value: &Value) -> Option<(&str, Option<&'static str>)> {
    if value.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
        return None;
    }
    let id = value.get("model").and_then(Value::as_str)?;
    (!id.trim().is_empty()).then(|| split_antigravity_effort(id))
}

/// What the latest model step ran on. agy asked for it once the step before it,
/// the person's prompt or a tool's result, was there.
pub(crate) fn antigravity_latest_run(
    mut newest_first: NewestRecords<'_>,
) -> Option<Found<ProviderTurnRun>> {
    let mut run = newest_first.find_map(|value| {
        let (model, effort) = antigravity_step_model(&value)?;
        Some(ProviderTurnRun {
            model: Some(model.to_owned()),
            effort: effort.map(str::to_owned),
            recorded_at: recorded_at(&value),
            asked_at: None,
        })
    })?;
    run.asked_at = newest_first.next().as_ref().and_then(recorded_at);
    Some(if run.asked_at.is_some() {
        Found::Settled(run)
    } else {
        Found::SoFar(run)
    })
}

/// The full transcript file of Antigravity conversation `conversation_id` under
/// `<brain>/<conversation_id>/.system_generated/logs/transcript_full.jsonl`.
#[must_use]
pub fn find_antigravity_conversation(brain: &Path, conversation_id: &str) -> Option<PathBuf> {
    if !safe_id(conversation_id) {
        return None;
    }
    let mut components = Path::new(conversation_id).components();
    if !matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return None;
    }
    let path = brain
        .join(conversation_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl");
    path.is_file().then_some(path)
}

/// Completed explicit inputs. Keep references only, never the person's
/// words. A contiguous tail proves absence back to its earliest timestamp.
#[derive(Default)]
pub struct AntigravityWorkInputs {
    recorded: std::collections::BTreeSet<String>,
    complete_from_ms: Option<i64>,
    latest_digest_ms: Option<i64>,
    latest_input_ms: Option<i64>,
}

struct CachedInputs {
    file: same_file::Handle,
    len: u64,
    modified: std::time::SystemTime,
    inputs: std::sync::Arc<AntigravityWorkInputs>,
}

impl AntigravityWorkInputs {
    #[must_use]
    pub fn read(brain: &Path, conversation_id: &str) -> Option<std::sync::Arc<Self>> {
        use crate::MAX_TRANSCRIPT_PAGE_SOURCE_BYTES as LIMIT;
        use std::sync::{Arc, Mutex};
        static CACHE: Mutex<Vec<CachedInputs>> = Mutex::new(Vec::new());
        let path = find_antigravity_conversation(brain, conversation_id)?;
        let mut file = crate::transcript_file::TranscriptFile::open(&path).ok()?;
        let len = file.metadata().len();
        let modified = file.metadata().modified().ok()?;
        let identity = same_file::Handle::from_path(&path).ok()?;
        {
            let cache = CACHE.lock().ok()?;
            if let Some(entry) = cache.iter().find(|entry| {
                entry.file == identity && entry.len == len && entry.modified == modified
            }) {
                return Some(Arc::clone(&entry.inputs));
            }
        }
        let (start, bytes) = file.tail(None, 0, LIMIT, LIMIT + 1).ok()??.whole_records();
        let mut inputs = Self {
            complete_from_ms: (start == 0 && !bytes.is_empty()).then_some(i64::MIN),
            ..Self::default()
        };
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let Ok(step) = serde_json::from_slice::<Value>(line) else {
                inputs.complete_from_ms = None;
                continue;
            };
            if !line.ends_with(b"\n") || !step["type"].is_string() {
                inputs.complete_from_ms = None;
                continue;
            }
            let timestamp = || {
                step["created_at"]
                    .as_str()
                    .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                    .map(|time| time.timestamp_millis())
            };
            if inputs.complete_from_ms.is_none() {
                inputs.complete_from_ms = timestamp();
            }
            if step["type"] != "USER_INPUT" || antigravity_hidden_input(&step) {
                continue;
            }
            if step["source"] != "USER_EXPLICIT" || step["status"] != "DONE" {
                inputs.complete_from_ms = None;
                continue;
            }
            let Some(raw) = step["content"].as_str() else {
                inputs.complete_from_ms = None;
                continue;
            };
            inputs.latest_input_ms = inputs.latest_input_ms.max(timestamp());
            for wake in crate::InboxWake::joined(unwrap_user_request(raw)) {
                if wake.messages > 1 {
                    // Legacy digests named a whole backlog with one reference.
                    inputs.latest_digest_ms = inputs.latest_digest_ms.max(timestamp());
                }
                inputs.recorded.insert(wake.reference);
            }
        }
        let inputs = Arc::new(inputs);
        let mut cache = CACHE.lock().ok()?;
        cache.retain(|entry| entry.file != identity);
        if cache.len() >= 16 {
            cache.remove(0);
        }
        cache.push(CachedInputs {
            file: identity,
            len,
            modified,
            inputs: Arc::clone(&inputs),
        });
        Some(inputs)
    }

    /// A resumed agy can keep its old queue invisible until the next
    /// explicit input. Restored messages retain their pre-stop timestamps.
    #[must_use]
    pub fn has_input_since(&self, at_ms: i64) -> bool {
        self.latest_input_ms.is_some_and(|at| at >= at_ms)
    }

    /// The reference survives message edits and changed attachment paths.
    #[must_use]
    pub fn recorded(&self, reference: &str, sent_at_ms: i64) -> Option<bool> {
        if self.recorded.contains(reference)
            || self.latest_digest_ms.is_some_and(|at| at >= sent_at_ms)
        {
            return Some(true);
        }
        self.complete_from_ms
            .filter(|start| *start <= sent_at_ms)
            .map(|_| false)
    }
}

#[cfg(test)]
#[path = "antigravity_tests.rs"]
mod tests;
