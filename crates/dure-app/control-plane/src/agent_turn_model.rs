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
    ProviderTurnRun, read_latest_turn_run_roots, records_turn_settings,
};
use futures_util::{StreamExt as _, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

use crate::ServiceState;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};

pub(crate) const OPERATION: &str = "agent_runtime.turn_model.list";
/// More than a full page of Sessions names.
const MAX_AGENTS: usize = 1024;
/// One Host that doesn't answer must not hold up the others' models.
const HOST_PATIENCE: Duration = Duration::from_millis(800);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentTurnModelV1 {
    agent_id: AgentIdV1,
    /// What Dure starts the Agent on. No model means its account's default.
    selected: SelectedV1,
    /// `None` when no turn of its conversation could be read.
    latest_turn: Option<LatestTurnV1>,
    /// Whether a turn since the selection was made ran on another model.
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
        let at_ms = run
            .recorded_at
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok())
            .map(|at| at.timestamp_millis());
        Self {
            model: run.model,
            effort: run.effort,
            at_ms,
        }
    }
}

/// `agent_runtime.turn_model.list`: one entry for each named Agent whose
/// provider records its turns' models. Any other Agent is left out.
pub(crate) async fn list(state: &ServiceState, body: &Value) -> Result<Value, String> {
    let body: ListBody = serde_json::from_value(body.clone())
        .ok()
        .filter(|body: &ListBody| body.schema_version == 1 && body.agent_ids.len() <= MAX_AGENTS)
        .ok_or("agent_runtime_inspect_request_invalid")?;
    let agents: Vec<_> = stream::iter(body.agent_ids)
        .map(|agent_id| read(state, agent_id))
        .buffered(8)
        .filter_map(std::future::ready)
        .collect()
        .await;
    Ok(json!({ "schemaVersion": 1, "agents": agents }))
}

async fn read(state: &ServiceState, agent_id: AgentIdV1) -> Option<AgentTurnModelV1> {
    let (observed, _) = read_unwaited(state, &agent_id).await.ok()?;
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
    if !records_turn_settings(selection.provider_id.as_str()) {
        return None;
    }
    let latest_turn = match conversation(state, &selection, &authority, runs).await {
        Some(conversation) => latest_turn(state, &selection, conversation).await,
        None => None,
    };
    Some(AgentTurnModelV1 {
        agent_id,
        differs: latest_turn
            .as_ref()
            .is_some_and(|turn| differs(&selection, turn)),
        selected: SelectedV1 {
            model: selection.model,
            effort: selection.effort,
        },
        latest_turn,
    })
}

/// The conversation the Agent runs now: a running terminal's as its Host says,
/// which follows Claude's `/clear`, and otherwise the recorded one.
async fn conversation(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    runs: bool,
) -> Option<String> {
    if let (true, AgentRuntimeBindingAuthorityV1::NativeCli { authority }) = (runs, authority) {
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

async fn latest_turn(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation: String,
) -> Option<LatestTurnV1> {
    let roots = crate::agent_runtime_native_io::native_transcript_roots(state, selection)
        .await
        .ok()?;
    let provider = selection.provider_id.as_str().to_owned();
    tokio::task::spawn_blocking(move || {
        read_latest_turn_run_roots(&roots, &provider, &conversation)
    })
    .await
    .ok()?
    .ok()?
    .map(LatestTurnV1::from)
}

/// Whether `turn` ran on another model than `selection` names. A turn older
/// than the selection ran on the one before it and says nothing.
fn differs(selection: &AgentRuntimeSelectionV1, turn: &LatestTurnV1) -> bool {
    let (Some(selected), Some(ran), Some(at_ms)) = (&selection.model, &turn.model, turn.at_ms)
    else {
        return false;
    };
    at_ms >= selection.updated_at_ms
        && !names_model(selection.provider_id.as_str(), selected.as_str(), ran)
}

/// The names Claude Code takes for the newest model of a family. It takes
/// others too, such as `opusplan`, that no single model answers to.
const CLAUDE_FAMILIES: [&str; 4] = ["fable", "haiku", "opus", "sonnet"];

/// Whether the model a provider reports as `ran` is what `selected` asks
/// for. A selection that doesn't say which model it means counts as met.
fn names_model(provider: &str, selected: &str, ran: &str) -> bool {
    if provider != "claude" {
        return selected == ran;
    }
    // Claude reports a model without its context-window suffix (`[1m]`).
    let selected = selected.split('[').next().unwrap_or(selected);
    if CLAUDE_FAMILIES.contains(&selected) {
        return ran.split('-').any(|part| part == selected);
    }
    if !selected.starts_with("claude-") {
        return true;
    }
    // It may report the dated release of the model that was asked for.
    ran.strip_prefix(selected).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('-')
                .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
    })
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
        ] {
            assert_eq!(
                names_model(provider, selected, ran),
                same,
                "{provider}: {selected} and {ran}"
            );
        }
    }
}
