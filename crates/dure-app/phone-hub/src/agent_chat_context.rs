//! Only the original tail can prove continuity. The phone's message rows
//! omit evidence and coalesce tools, so their sequence gaps prove nothing.
use dure_app::AgentTimelineLifecycleStateV1 as State;
use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1, AgentSpawnModelSelectionV1,
    AgentTimelineItemBodyV1 as Body, AgentTimelinePageV1,
};
use dure_hub_protocol::agent_chat::AgentChatContextUsage;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What a backend declares when a read can say which model is chosen.
pub const SELECTION_CAPABILITY: &str = "agent_conversation.read.selection.v1";

/// A remote tail can exceed the transport byte limit on every poll. Keep
/// only recent failures, scoped to this hub and this conversation.
#[derive(Default)]
pub struct ContextBackoff(Mutex<VecDeque<FailedTail>>);

struct FailedTail {
    profile: String,
    session: dure_app::AgentInteractionSessionIdV1,
    epoch: dure_app::AgentTimelineEpochV1,
    at: Instant,
}

impl ContextBackoff {
    pub(super) fn allows(
        &self,
        profile: &str,
        binding: &AgentInteractionBindingV1,
        now: Instant,
    ) -> bool {
        !self
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .any(|tail| {
                tail.profile == profile
                    && tail.session == binding.interaction_session_id
                    && tail.epoch == binding.timeline_epoch
                    && now.saturating_duration_since(tail.at) < Duration::from_secs(180)
            })
    }

    pub(super) fn failed(&self, profile: &str, binding: &AgentInteractionBindingV1, now: Instant) {
        let mut recent = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if recent.len() == 64 {
            recent.pop_front();
        }
        recent.push_back(FailedTail {
            profile: profile.to_owned(),
            session: binding.interaction_session_id.clone(),
            epoch: binding.timeline_epoch.clone(),
            at: now,
        });
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Selection {
    authority: AgentRuntimeBindingAuthorityV1,
    // Only an explicit null says the provider chooses the model.
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    model: Option<AgentSpawnModelSelectionV1>,
}

pub(crate) fn context_usage(
    binding: &AgentInteractionBindingV1,
    page: &AgentTimelinePageV1,
    selection: Selection,
) -> Option<AgentChatContextUsage> {
    let namespace = match binding.provider_id.as_str() {
        "claude" => "provider.claude",
        "codex" => "provider.codex",
        _ => return None,
    };
    if !binding.same_history_authority(&page.binding)
        || page.final_cursor.epoch != binding.timeline_epoch
    {
        return None;
    }

    // A model pick between turns need not write a timeline row.
    let (counts, model) = reading(page, namespace)?;
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current } =
        selection.authority
    else {
        return None;
    };
    if !binding.same_history_authority(&current) {
        return None;
    }
    let Some(selected) = selection
        .model
        .as_ref()
        .map(AgentSpawnModelSelectionV1::as_str)
    else {
        return Some(counts); // Provider default.
    };
    if selected == model {
        return Some(counts);
    }
    // As on desktop, an unresolved Claude alias alone says nothing
    // about which concrete model is running.
    let matches = match resolved_model(page, namespace, selected) {
        Some(resolved) => resolved == model,
        None => binding.provider_id.as_str() == "claude" && !selected.starts_with("claude-"),
    };
    matches.then_some(counts)
}

fn reading<'a>(
    page: &'a AgentTimelinePageV1,
    namespace: &str,
) -> Option<(AgentChatContextUsage, &'a str)> {
    let mut expected = page.final_cursor.sequence;
    let mut reported = None;
    let mut counts = None;
    for row in page.rows.iter().rev() {
        if row.cursor.epoch != page.binding.timeline_epoch || row.cursor.sequence != expected {
            return None;
        }
        expected = expected.checked_sub(1)?;
        let (source, kind, value) = match &row.item.body {
            Body::HistoryBoundary { .. } => return None,
            Body::Lifecycle {
                state: State::SessionReady | State::SessionExited,
                ..
            } if counts.is_some() => return None,
            Body::ProviderEvidence {
                namespace,
                kind,
                value,
            } => (namespace, kind.as_str(), value),
            _ => continue,
        };
        if kind == "conversation_summary" && counts.is_none() {
            return None;
        }
        if source != namespace {
            continue;
        }
        let model = value
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        match kind {
            "context_usage" => {
                // Never skip a broken report in favour of an older one.
                if counts.is_some() {
                    return None;
                }
                counts = Some(AgentChatContextUsage {
                    used_tokens: value.get("usedTokens")?.as_u64()?,
                    capacity_tokens: value.get("capacityTokens")?.as_u64().filter(|n| *n > 0)?,
                });
                if value.get("model").is_none() {
                    // Codex reports the model separately, before the counts.
                    continue;
                }
            }
            "turn_settings" | "provider_session_initialized" => {
                if model.is_none() {
                    continue;
                }
                if counts.is_some()
                    && kind == "turn_settings"
                    && value.get("phase")?.as_str()? != "ran"
                {
                    return None;
                }
            }
            _ => continue,
        }
        let model = model?;
        if reported.is_some_and(|later| later != model) {
            return None;
        }
        if let Some(counts) = counts {
            return Some((counts, model));
        }
        reported = Some(model);
    }
    None
}

fn resolved_model<'a>(
    page: &'a AgentTimelinePageV1,
    provider: &str,
    selected: &str,
) -> Option<&'a str> {
    let catalog = page
        .rows
        .iter()
        .rev()
        .find_map(|row| match &row.item.body {
            Body::ProviderEvidence {
                namespace,
                kind,
                value,
            } if namespace == provider && kind == "provider_catalog" => Some(value),
            _ => None,
        })?;
    catalog
        .get("models")?
        .as_array()?
        .iter()
        .find(|entry| entry["value"] == selected)?
        .get("resolvedModel")?
        .as_str()
        .filter(|s| !s.trim().is_empty())
}
