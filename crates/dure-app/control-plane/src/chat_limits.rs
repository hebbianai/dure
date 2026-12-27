//! The Chat agents a usage limit stopped, with when that limit resets, for
//! the card a phone draws of the stop (#4588).
//!
//! It names the reset the desktop's card names, by the same rule
//! (`src/lib/agents/chat/failureLimit.ts`): the account's usage as this host
//! last read it decides, and the provider's own words only say which model's
//! limit it was. The reset a provider reports with the failure is left out,
//! as the desktop's card doesn't say that one either. Nothing here asks a
//! provider, and only a conversation the activity feed already found stopped
//! at a limit is read.

use std::collections::HashMap;

use dure_app::{
    AGENT_PROVIDER_ERROR_CODE_V1, AgentIdV1, AgentRuntimeTransitionStore as _,
    AgentTimelineItemBodyV1, AgentTimelinePageV1,
};
use dure_phone_hub::row_state::chat_count;

use crate::ServiceState;
use crate::agent_conversation_outcome::{
    ChatRuntime, ConversationActivity, ConversationAttention, OUTCOME_TAIL_ROWS, chat_runtime,
    read_tail,
};
use crate::agent_recovery::AgentLimitReachedV1;
use crate::limit_stop::{changed_account, is_limit};
use crate::provider_login_observation::{LaunchLimit, ProviderLoginObservationV1};

/// Each Chat agent whose last turn stopped at a limit that still holds it at
/// `now_ms`, where a usage reading says until when. One that can't be read
/// now is left out.
pub(crate) async fn reached(state: &ServiceState, now_ms: i64) -> Vec<AgentLimitReachedV1> {
    let mut limits = Vec::new();
    for agent_id in state.agent_conversation_runtimes.stopped_at_limit() {
        limits.extend(limit_of(state, &agent_id, now_ms).await);
    }
    limits
}

/// [`reached`] by Agent id, as the phone's hub serves its rows.
pub(crate) async fn resets(state: &ServiceState, now_ms: i64) -> HashMap<String, u64> {
    reached(state, now_ms)
        .await
        .into_iter()
        .filter_map(|limit| {
            let resets_at_ms = u64::try_from(limit.resets_at_ms).ok()?;
            Some((limit.agent_id.as_str().to_owned(), resets_at_ms))
        })
        .collect()
}

async fn limit_of(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    now_ms: i64,
) -> Option<AgentLimitReachedV1> {
    let runtime = chat_runtime(&state.store, agent_id).await.ok()??;
    let rests = runtime.rests_at_limit();
    let binding = match runtime {
        ChatRuntime::Running(binding) => binding,
        ChatRuntime::Dormant { binding, .. } if rests => binding,
        _ => return None,
    };
    let page = read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
        .await
        .ok()??;
    if !stopped_at_limit(&page) {
        return None;
    }
    let failure = page.latest_failure.as_ref()?;
    let selection = state.store.agent_runtime_selection(agent_id).await.ok()??;
    // The limit of the account it left holds it no more.
    if changed_account(state, &selection, failure.created_at_ms)
        .await
        .ok()?
    {
        return None;
    }
    let binding = &page.binding;
    let login = state
        .credential_profiles
        .observe_profile_login(&binding.provider_id, &binding.execution_profile, now_ms)
        .await?;
    let model = selection
        .model
        .as_ref()
        .map(|model| model.as_str())
        .or_else(|| model_it_runs(&page));
    Some(AgentLimitReachedV1 {
        agent_id: agent_id.clone(),
        terminal_epoch: chat_count(
            binding.interaction_session_id.as_str(),
            binding.timeline_epoch.as_str(),
        ),
        attention_id: failure.item_id.as_str().to_owned(),
        resets_at_ms: card_reset(&login, failure_words(&page), model, now_ms)?,
    })
}

/// Whether the conversation stands still on a turn a limit stopped: nothing
/// runs, waits to run or asks the person since.
pub(crate) fn stopped_at_limit(page: &AgentTimelinePageV1) -> bool {
    ConversationActivity::from_page(page).attention == ConversationAttention::Error
        && page
            .latest_failure
            .as_ref()
            .is_some_and(|failure| is_limit(failure.reason))
}

/// What the provider said of the failed turn, where the page holds it.
fn failure_words(page: &AgentTimelinePageV1) -> Option<&str> {
    let failure = page.latest_failure.as_ref()?;
    let mut newest_first = page.rows.iter().rev().map(|row| &row.item);
    let input = newest_first
        .find(|item| item.item_id == failure.item_id)?
        .client_message_id
        .as_ref()?;
    newest_first
        .filter(|item| item.client_message_id.as_ref() == Some(input))
        .find_map(|item| match &item.body {
            AgentTimelineItemBodyV1::Error { code, message }
                if code == AGENT_PROVIDER_ERROR_CODE_V1 =>
            {
                Some(message.as_str())
            }
            _ => None,
        })
}

/// The model the provider said it runs, for an agent set to none.
fn model_it_runs(page: &AgentTimelinePageV1) -> Option<&str> {
    page.rows.iter().rev().find_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
            if kind == "provider_session_initialized" =>
        {
            value.get("model")?.as_str()
        }
        _ => None,
    })
}

/// When the limit that stopped a turn resets, as `failureLimitOf` and its
/// reader name it: a full window over every model decides; else the model
/// the provider named, if the login or the agent knows it; else the agent's.
fn card_reset(
    login: &ProviderLoginObservationV1,
    words: Option<&str>,
    model: Option<&str>,
    now_ms: i64,
) -> Option<i64> {
    let resets = |limit: LaunchLimit| limit.resets_at_ms;
    let full = login.full_window(model, now_ms);
    let general = full.as_ref().is_some_and(|limit| limit.scope.is_none());
    let Some(named) = words.and_then(limit_named).filter(|_| !general) else {
        return full.map(resets);
    };
    // A model's name is capitalized; "5-hour" and "weekly" are over every model.
    if !named.starts_with(char::is_uppercase) {
        return None;
    }
    let family = family_words(named).next()?;
    let of_family = |limit: &LaunchLimit| {
        let scope = limit.scope.as_deref().unwrap_or_default();
        family_words(scope).any(|word| word == family)
    };
    let windows = login.usage.model_weekly.iter();
    let known = model
        .into_iter()
        .chain(windows.map(|window| window.model.as_str()))
        .flat_map(family_words)
        .any(|word| word == family);
    full.filter(of_family)
        .or_else(|| {
            let named = login.full_window(known.then_some(named), now_ms);
            named.filter(of_family)
        })
        .map(resets)
}

/// What limit `words` name: "You've hit your Fable 5 limit".
fn limit_named(words: &str) -> Option<&str> {
    const LONGEST: usize = 60;
    let rest = words.trim_start().strip_prefix("You've hit your ")?;
    let first = rest.chars().next()?.len_utf8();
    let named = &rest[..first + rest[first..].find(" limit")?];
    (named.chars().count() <= LONGEST && !named.contains(['\n', '\r'])).then_some(named)
}

/// The words of a model's name that tell it from the provider's others: not
/// its version, nor the name they all share.
fn family_words(name: &str) -> impl Iterator<Item = String> {
    name.to_lowercase()
        .split(|character: char| !character.is_ascii_lowercase())
        .filter(|word| !matches!(*word, "" | "claude" | "gpt"))
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .into_iter()
}

#[cfg(test)]
#[path = "chat_limits_tests.rs"]
mod tests;
