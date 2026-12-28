//! Only the original tail can prove continuity. The phone's message rows
//! omit evidence and coalesce tools, so their sequence gaps prove nothing.
use dure_app::AgentTimelineLifecycleStateV1 as State;
use dure_app::{AgentInteractionBindingV1, AgentTimelineItemBodyV1 as Body, AgentTimelinePageV1};
use dure_hub_protocol::agent_chat::AgentChatContextUsage;
use serde_json::Value;

pub(crate) fn context_usage(
    binding: &AgentInteractionBindingV1,
    page: &AgentTimelinePageV1,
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

    let mut expected = page.final_cursor.sequence;
    let mut reported = None;
    let mut counts = None;
    for row in page.rows.iter().rev() {
        if row.cursor.epoch != binding.timeline_epoch || row.cursor.sequence != expected {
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
        if kind == "conversation_summary" {
            return None;
        }
        if source != namespace {
            continue;
        }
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
                if counts.is_some()
                    && kind == "turn_settings"
                    && value.get("phase")?.as_str()? != "ran"
                {
                    return None;
                }
            }
            _ => continue,
        }
        let model = value
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())?;
        if reported.is_some_and(|later| later != model) {
            return None;
        }
        if counts.is_some() {
            return counts;
        }
        reported = Some(model);
    }
    None
}
