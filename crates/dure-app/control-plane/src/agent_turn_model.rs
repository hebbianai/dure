//! The model and effort each Agent's latest turn ran on, as its provider
//! recorded them, beside what the Agent is set to (#4181). An Agent set to
//! nothing runs its account's default, and a person can pick another model
//! inside the provider, so only the provider's records say what it runs.
//! Reading them starts, stops and stores nothing.
use dure_app::{
    AgentIdV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1,
};
use dure_provider_profile::transcript::{
    ProviderTurnRun, newest_conversation_file, read_latest_turn_run, records_turn_settings,
    split_antigravity_effort,
};
use futures_util::{StreamExt as _, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::ServiceState;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};

pub(crate) const OPERATION: &str = "agent_runtime.turn_model.list";
/// More than a full page of Sessions names.
const MAX_AGENTS: usize = 1024;
/// One Host that doesn't answer must not hold up the others' models.
const HOST_PATIENCE: Duration = Duration::from_millis(800);
/// How long a conversation is read in the file it was found in. Its provider
/// can go on in another one, such as one of another project's folder.
const FOUND_FOR: Duration = Duration::from_secs(600);

/// What each Agent's latest turn ran on, as last read. `dure ls` asks for all
/// of them each time, and finding the files takes longer than all the rest.
#[derive(Default)]
pub(crate) struct TurnModels(Mutex<HashMap<AgentIdV1, KeptRun>>);

#[derive(Clone)]
struct KeptRun {
    selection: AgentRuntimeSelectionV1,
    conversation: String,
    path: PathBuf,
    found_at: Instant,
    /// The file's size and time before it was read.
    stamp: (u64, SystemTime),
    run: Option<ProviderTurnRun>,
}

impl KeptRun {
    fn read(
        selection: AgentRuntimeSelectionV1,
        conversation: String,
        path: PathBuf,
        found_at: Instant,
    ) -> Option<Self> {
        let stamp = stamp(&path)?;
        let provider = selection.provider_id.as_str();
        let run = read_latest_turn_run(&path, provider, |run| ran_another_model(&selection, run));
        Some(Self {
            run: run.ok()?,
            selection,
            conversation,
            path,
            found_at,
            stamp,
        })
    }

    /// This one while its file is as it was read, or else read again.
    fn current(self) -> Option<Self> {
        if stamp(&self.path) == Some(self.stamp) {
            return Some(self);
        }
        Self::read(self.selection, self.conversation, self.path, self.found_at)
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
    agents: Vec<AskedV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskedV1 {
    agent_id: AgentIdV1,
    /// From a caller that has just heard it from the Agent's Host, which is
    /// then not asked again.
    #[serde(default)]
    running: Option<RunningV1>,
}

/// The conversation a terminal Session runs, as its Host says. It counts only
/// while the Agent is bound to that Session, and is looked for only among the
/// conversations of the Agent's own account.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunningV1 {
    session_id: String,
    conversation_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentTurnModelV1 {
    agent_id: AgentIdV1,
    /// What Dure starts the Agent on. No model means its account's default.
    selected: SelectedV1,
    /// `None` when no turn of its conversation could be read.
    latest_turn: Option<LatestTurnV1>,
    /// Whether the latest turn ran on another model although the selection
    /// was already made when the model was asked.
    differs: bool,
}

#[derive(Debug, Serialize)]
struct SelectedV1 {
    model: Option<AgentSpawnModelSelectionV1>,
    effort: Option<AgentSpawnEffortSelectionV1>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LatestTurnV1 {
    model: Option<String>,
    effort: Option<String>,
    at_ms: Option<i64>,
}

impl From<ProviderTurnRun> for LatestTurnV1 {
    fn from(run: ProviderTurnRun) -> Self {
        Self {
            at_ms: unix_ms(run.recorded_at.as_deref()),
            model: run.model,
            effort: run.effort,
        }
    }
}

fn unix_ms(recorded: Option<&str>) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(recorded?).ok()?;
    Some(at.timestamp_millis())
}

/// `agent_runtime.turn_model.list`: one entry for each named Agent whose
/// provider records its turns' models. Any other Agent is left out.
pub(crate) async fn list(state: &ServiceState, body: &Value) -> Result<Value, String> {
    let body: ListBody = serde_json::from_value(body.clone())
        .ok()
        .filter(|body: &ListBody| body.schema_version == 1 && body.agents.len() <= MAX_AGENTS)
        .ok_or("agent_runtime_inspect_request_invalid")?;
    let agents: Vec<_> = stream::iter(body.agents)
        .map(|asked| read(state, asked))
        .buffered(8)
        .filter_map(std::future::ready)
        .collect()
        .await;
    Ok(json!({ "schemaVersion": 1, "agents": agents }))
}

async fn read(state: &ServiceState, asked: AskedV1) -> Option<AgentTurnModelV1> {
    let AskedV1 { agent_id, running } = asked;
    let (observed, _) = read_unwaited(state, &agent_id).await.ok()?;
    let (selection, authority, runs) = source(observed)?;
    if !records_turn_settings(selection.provider_id.as_str()) {
        return None;
    }
    let run = match conversation(state, &selection, &authority, runs, running).await {
        Some(conversation) => latest_run(state, &selection, conversation).await,
        None => None,
    };
    Some(AgentTurnModelV1 {
        agent_id,
        differs: run.as_ref().is_some_and(|run| differs(&selection, run)),
        selected: SelectedV1 {
            model: selection.model,
            effort: selection.effort,
        },
        latest_turn: run.map(LatestTurnV1::from),
    })
}

fn source(
    observed: AgentRuntimeObservedV1,
) -> Option<(
    AgentRuntimeSelectionV1,
    AgentRuntimeBindingAuthorityV1,
    bool,
)> {
    let rests = observed.resting_since_ms().is_some();
    let (selection, authority, runs) = match observed {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (*selection, *authority, true),
        AgentRuntimeObservedV1::Closed { close, .. } => {
            (close.intent.source, close.intent.source_authority, false)
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } if rests => (
            transition.intent.source,
            transition.intent.source_authority,
            false,
        ),
        AgentRuntimeObservedV1::Transitioning { .. } | AgentRuntimeObservedV1::Unmanaged => {
            return None;
        }
    };
    Some((selection, authority, runs))
}

pub(super) struct CurrentConversation {
    pub selection: AgentRuntimeSelectionV1,
    pub id: String,
    pub runs: bool,
    pub chat: Option<dure_app::AgentInteractionBindingV1>,
}

/// A chat has a delivery journal even before a provider names its file.
pub(super) async fn current(
    state: &ServiceState,
    observed: AgentRuntimeObservedV1,
) -> Option<CurrentConversation> {
    let (selection, authority, runs) = source(observed)?;
    let chat = match &authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => Some(binding.clone()),
        _ if selection.provider_id.as_str() != "claude" => return None,
        _ => None,
    };
    let id = conversation(state, &selection, &authority, runs, None)
        .await
        .or_else(|| chat.as_ref().map(|b| b.timeline_epoch.to_string()))?;
    Some(CurrentConversation {
        selection,
        id,
        runs,
        chat,
    })
}

/// The conversation the Agent runs now: a running terminal's as its Host says,
/// which follows Claude's `/clear`, and otherwise the recorded one. `given` is
/// what its Host has said already.
async fn conversation(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    runs: bool,
    given: Option<RunningV1>,
) -> Option<String> {
    if let (true, AgentRuntimeBindingAuthorityV1::NativeCli { authority }) = (runs, authority) {
        if let Some(given) = given.filter(|given| given.session_id == authority.binding.session_id)
        {
            return Some(given.conversation_id);
        }
        let inspection = tokio::time::timeout(
            HOST_PATIENCE,
            crate::agent_final_response::inspect_terminal(state, selection, authority),
        )
        .await;
        if let Ok(Ok(Some(inspection))) = inspection {
            return crate::agent_runtime_transition_apply::native_source_conversation(
                authority,
                &inspection,
            );
        }
    }
    authority.provider_conversation_ref().map(str::to_owned)
}

async fn latest_run(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation: String,
) -> Option<ProviderTurnRun> {
    let kept = || {
        state
            .turn_models
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let last = kept()
        .get(&selection.agent_id)
        .filter(|last| {
            last.selection == *selection
                && last.conversation == conversation
                && last.found_at.elapsed() < FOUND_FOR
        })
        .cloned();
    let mut now = match last {
        Some(last) => tokio::task::spawn_blocking(|| last.current()).await.ok()?,
        None => None,
    };
    if now.is_none() {
        let roots = crate::agent_runtime_native_io::native_transcript_roots(state, selection)
            .await
            .ok()?;
        let selection = selection.clone();
        now = tokio::task::spawn_blocking(move || {
            let provider = selection.provider_id.as_str();
            let path = newest_conversation_file(&roots, &[], provider, &conversation).ok()?;
            KeptRun::read(selection, conversation, path, Instant::now())
        })
        .await
        .ok()?;
    }
    let now = now?;
    let run = now.run.clone();
    kept().insert(now.selection.agent_id.clone(), now);
    run
}

/// Whether `run` was on another model than `selection` names although the
/// selection was made before the model was asked. One asked earlier, also when
/// it answered later, says nothing: a Claude Chat takes a pick while it works,
/// from its next call.
fn differs(selection: &AgentRuntimeSelectionV1, run: &ProviderTurnRun) -> bool {
    ran_another_model(selection, run)
        && unix_ms(run.asked_at.as_deref())
            .is_some_and(|asked_at_ms| asked_at_ms >= selection.updated_at_ms)
}

fn ran_another_model(selection: &AgentRuntimeSelectionV1, run: &ProviderTurnRun) -> bool {
    let (Some(selected), Some(ran)) = (&selection.model, &run.model) else {
        return false;
    };
    !names_model(selection.provider_id.as_str(), selected.as_str(), ran)
}

/// The names Claude Code takes for the newest model of a family. It takes
/// others too, such as `opusplan`, that no single model answers to.
pub(crate) const CLAUDE_MODEL_FAMILIES: [&str; 4] = ["fable", "haiku", "opus", "sonnet"];

/// Splits a trailing context-window qualifier (`[1m]`) from a model identifier.
pub(crate) fn split_model_window_suffix(model: &str) -> (&str, &str) {
    match model.find('[') {
        Some(index) => (&model[..index], &model[index..]),
        None => (model, ""),
    }
}

/// Whether `candidate` is an 8-digit dated release of `canonical`
/// (`claude-haiku-5-5-20261001` for `claude-haiku-5-5`).
pub(crate) fn is_claude_dated_release(canonical: &str, candidate: &str) -> bool {
    canonical.starts_with("claude-")
        && candidate.strip_prefix(canonical).is_some_and(|rest| {
            rest.strip_prefix('-')
                .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Whether the model a provider reports as `ran` is what `selected` asks
/// for. A selection that doesn't say which model it means counts as met.
fn names_model(provider: &str, selected: &str, ran: &str) -> bool {
    if provider == "antigravity" {
        // A selection may name the level too.
        return split_antigravity_effort(selected).0 == ran;
    }
    if provider != "claude" {
        return selected == ran;
    }
    // Claude reports `message.model` without its context-window suffix (`[1m]`).
    let (selected, _) = split_model_window_suffix(selected);
    if CLAUDE_MODEL_FAMILIES.contains(&selected) {
        return ran.split('-').any(|part| part == selected);
    }
    if !selected.starts_with("claude-") {
        return true;
    }
    // It may report the dated release of the model that was asked for.
    selected == ran || is_claude_dated_release(selected, ran)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_names_the_model_its_provider_reports_for_it() {
        for (provider, selected, ran, same) in [
            ("claude", "claude-opus-5-6", "claude-opus-5-6", true),
            ("claude", "claude-opus-5-6[1m]", "claude-opus-5-6", true),
            (
                "claude",
                "claude-haiku-5-5",
                "claude-haiku-5-5-20261001",
                true,
            ),
            ("claude", "claude-opus-5", "claude-opus-5-6", false),
            ("claude", "claude-fable-5-2", "claude-opus-5-6", false),
            ("claude", "opus", "claude-opus-5-6", true),
            ("claude", "sonnet[1m]", "claude-opus-5-6", false),
            // These don't say which model answers.
            ("claude", "opusplan", "claude-sonnet-5-6", true),
            ("claude", "eu.vendor.claude-opus", "claude-opus-5-6", true),
            ("codex", "gpt-6-astra", "gpt-6-astra", true),
            ("codex", "gpt-6-astra", "gpt-6-astra-mini", false),
            ("antigravity", "gemini-4-neon", "gemini-4-neon", true),
            ("antigravity", "gemini-4-neon-low", "gemini-4-neon", true),
            ("antigravity", "gemini-4-carbon", "gemini-4-neon", false),
        ] {
            assert_eq!(
                names_model(provider, selected, ran),
                same,
                "{provider}: {selected} and {ran}"
            );
        }
    }
}
