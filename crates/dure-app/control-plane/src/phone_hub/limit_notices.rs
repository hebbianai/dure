//! One alert for the agents stopped at a login's limit. Reuse the Host pass
//! and the chat feed so this also covers agents no screen has listed.
use std::collections::BTreeMap;
use std::path::Path;

use dure_app::{AgentExecutionProfileV1, AgentIdV1, WorkflowSessionGenerationV1};
use dure_hub_protocol::notice::check_notice_text;
use dure_phone_hub::attention::{self, Episode, EpisodeKind};
use dure_phone_hub::row_state::chat_count;
use dure_team::redact::redact;
use hmux_session_protocol::AgentRuntimeAttention;
use sha2::{Digest, Sha256};

use super::Shown;
use crate::ServiceState;
use crate::agent_conversation_outcome::{ConversationActivity, ConversationAttention, read_tail};
use crate::agent_final_response::inspect_terminal;
use crate::agent_recovery::{account_name, shown_name};
use crate::hmux_session_inspection::{self, AgentRuntimeState};
use crate::limit_stop::{LimitReading, LimitRecovery, chat_reading, terminal_reading};
use crate::phone_hub::notices::announce_limit;
use crate::run_links::{ChildRuntime, child_runtime};
use crate::{interaction_wake, private_record, utc_minute};

struct Stop {
    agent: AgentIdV1,
    key: String,
    session: Option<WorkflowSessionGenerationV1>,
    reading: LimitReading,
    episode: String,
}

/// A lookup from the desktop has no pass observation. Inspect the current
/// generation in that case only, and compare the whole event id in both.
async fn current(
    state: &ServiceState,
    agent: &AgentIdV1,
    event: &str,
    host: Option<&AgentRuntimeState>,
    now: i64,
) -> Option<Stop> {
    let (key, session, reading) = match child_runtime(state, agent).await.ok()? {
        ChildRuntime::Terminal(selection, authority) => {
            let inspection;
            let runtime = match host {
                Some(runtime) => runtime,
                None => {
                    inspection = inspect_terminal(state, &selection, &authority)
                        .await
                        .ok()??;
                    inspection.agent_runtime_state.as_ref()?
                }
            };
            let key = &authority.binding.session_id;
            if runtime.lifecycle != hmux_session_inspection::AgentRuntimeLifecycle::Running
                || runtime.attention != hmux_session_inspection::AgentRuntimeAttention::Error
                || event != event_id(key, &authority.terminal_epoch, runtime.attention_id()?)
            {
                return None;
            }
            let reading =
                terminal_reading(state, &selection, &authority.terminal_epoch, runtime, now)
                    .await
                    .ok()??;
            (
                key.clone(),
                Some(WorkflowSessionGenerationV1::from_checkpoint_authority(
                    &authority,
                    &selection.provider_id,
                )),
                reading,
            )
        }
        ChildRuntime::Chat(binding) if host.is_none() => {
            let page = read_tail(&state.store, &binding, 1).await.ok()??;
            let epoch = chat_count(
                binding.interaction_session_id.as_str(),
                binding.timeline_epoch.as_str(),
            );
            if ConversationActivity::from_page(&page).attention != ConversationAttention::Error {
                return None;
            }
            let failure = page.latest_failure.as_ref()?;
            if event != event_id(agent.as_str(), &epoch, failure.item_id.as_str()) {
                return None;
            }
            (
                agent.to_string(),
                None,
                chat_reading(state, &page, now).await.ok()??,
            )
        }
        _ => return None,
    };
    Some(Stop {
        agent: agent.clone(),
        key,
        session,
        reading,
        episode: opaque(&(agent, event)),
    })
}

fn event_id(key: &str, epoch: &str, attention: &str) -> String {
    Episode {
        kind: EpisodeKind::Approval,
        id: format!("attention:{attention}"),
    }
    .event_id(&format!("hmux:{key}"), epoch)
}

pub(crate) async fn owns_limit(
    state: &ServiceState,
    agent: &AgentIdV1,
    event: &str,
    now: i64,
) -> bool {
    state.phone_hub.notices.subscribers() > 0
        && current(state, agent, event, None, now).await.is_some()
}

fn opaque(key: &impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(key).expect("limit identity"))
    )
}

impl Stop {
    fn window(&self) -> String {
        let reading = &self.reading;
        let login = match &reading.login {
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: Some(generation),
                ..
            } => ("generation", Some(generation.as_str())),
            login => ("reference", login.reference_id()),
        };
        opaque(&(
            &reading.provider,
            login,
            reading.window.as_ref().map(|w| (w.window, &w.identity)),
            reading.stop.resets_at_ms,
        ))
    }
}

#[derive(Default)]
pub(super) struct LimitNotices {
    pending: BTreeMap<AgentIdV1, Stop>,
    since: BTreeMap<String, i64>,
    sent: Option<BTreeMap<String, i64>>,
}

impl LimitNotices {
    // Only this pass's Hosts can contribute to a notice. The chat feed's
    // outstanding candidates are read again at the end of the pass.
    pub(super) fn begin(&mut self) {
        self.pending.clear();
    }

    pub(super) fn forget(&mut self, agent: &AgentIdV1) {
        self.pending.remove(agent);
    }

    pub(super) fn pending(&self, agent: &AgentIdV1) -> bool {
        self.pending.contains_key(agent)
    }

    pub(super) async fn observe(&mut self, state: &ServiceState, shown: &Shown, now: i64) -> bool {
        self.forget(&shown.agent_id);
        if !state.phone_hub.notices.on() || shown.reading.attention != AgentRuntimeAttention::Error
        {
            return false;
        }
        let Some(episode) = attention::due(&shown.reading, None).0 else {
            return false;
        };
        let Some(stop) = current(
            state,
            &shown.agent_id,
            &shown.event_id(&episode),
            shown.failure.as_ref(),
            now,
        )
        .await
        else {
            return false;
        };
        if matches!(
            stop.reading.stop.recovery,
            LimitRecovery::Undecided | LimitRecovery::LeavesStopped
        ) && stop.reading.stop.resets_at_ms.is_none_or(|at| at > now)
        {
            self.since.entry(stop.episode.clone()).or_insert(now);
            self.pending.insert(stop.agent.clone(), stop);
        }
        true
    }

    pub(super) async fn announce(&mut self, state: &ServiceState, now: i64) {
        let pending = std::mem::take(&mut self.pending);
        let since = std::mem::take(&mut self.since);
        if pending.is_empty() {
            return;
        }
        let Ok(mutes) = state
            .store
            .agent_mutes_of(&pending.keys().cloned().collect::<Vec<_>>())
            .await
        else {
            return;
        };
        let mut groups = BTreeMap::<String, Vec<Stop>>::new();
        for (agent, stop) in pending {
            if mutes.iter().find(|m| m.agent_id == agent).map_or_else(
                || {
                    state
                        .phone_hub
                        .alerting()
                        .is_some_and(|a| a.muted(&stop.key, agent.as_str()))
                },
                |m| m.muted,
            ) {
                continue;
            }
            self.since
                .insert(stop.episode.clone(), since[&stop.episode]);
            groups.entry(stop.window()).or_default().push(stop);
        }
        let path = &state.phone_hub.notices.limits_path;
        let sent = self.sent.get_or_insert_with(|| load(path));
        let before = sent.clone();
        sent.retain(|_, until| *until > now);
        let mut held = None;
        for (id, group) in groups {
            if group
                .iter()
                .any(|s| s.reading.stop.is_settling(self.since[&s.episode], now))
            {
                continue;
            }
            let first = &group[0];
            let reset = first.reading.stop.resets_at_ms;
            // Without a reset, overlapping episodes identify one window.
            // A new stop after the last one cleared has a new episode.
            if !sent.contains_key(&id) && !group.iter().any(|s| sent.contains_key(&s.episode)) {
                if reset.is_some() && held.is_none() {
                    held = interaction_wake::held_at_limit(state, now).await;
                }
                if !deliver(state, &group, held.as_deref()).await {
                    continue;
                }
            }
            if let Some(at) = reset {
                sent.insert(id, at.saturating_add(MARGIN));
            }
            for stop in group {
                let expiry = sent.entry(stop.episode).or_default();
                if *expiry <= now.saturating_add(MARGIN / 2) {
                    *expiry = reset.unwrap_or(now).saturating_add(MARGIN);
                }
            }
        }
        while sent.len() > MAX_SENT {
            let oldest = sent.iter().min_by_key(|(_, at)| *at).unwrap().0.clone();
            sent.remove(&oldest);
        }
        if *sent != before {
            let record = sent.clone();
            let path = path.clone();
            let _ =
                tokio::task::spawn_blocking(move || private_record::write(&path, &record)).await;
        }
    }
}

async fn deliver(
    state: &ServiceState,
    group: &[Stop],
    held: Option<&[WorkflowSessionGenerationV1]>,
) -> bool {
    let first = &group[0];
    let reading = &first.reading;
    let Ok(account) = account_name(state, &reading.provider, &reading.login).await else {
        return false;
    };
    let waiting = held.map(|held| {
        group
            .iter()
            .filter(|s| {
                s.session
                    .as_ref()
                    .is_some_and(|session| held.contains(session))
            })
            .count()
    });
    let text = words(reading, &account, group.len(), waiting);
    announce_limit(state, &first.agent, &first.key, text).await
}

const MAX_SENT: usize = 2048;
const MARGIN: i64 = 24 * 60 * 60 * 1000;

fn load(path: &Path) -> BTreeMap<String, i64> {
    private_record::read_bounded(path, (MAX_SENT * 100) as u64)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, i64>>(&bytes).ok())
        .filter(|ids| {
            ids.len() <= MAX_SENT
                && ids
                    .keys()
                    .all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .unwrap_or_default()
}

fn words(reading: &LimitReading, account: &str, count: usize, held: Option<usize>) -> String {
    let agents = if count == 1 {
        "1 agent".to_owned()
    } else {
        format!("{count} agents")
    };
    let window = reading.window.as_ref();
    let kind = match window.map(|w| w.window) {
        Some("weekly") => "weekly",
        Some("5h") => "5-hour",
        _ => "usage",
    };
    let scope = window
        .and_then(|w| w.scope.as_ref())
        .map_or_else(String::new, |s| format!(" for {s}"));
    let account = shown_name(&redact(account).text);
    let mut text = format!("{agents} stopped at the {kind} limit{scope} on {account}.");
    if let Some(at) = reading.stop.resets_at_ms {
        text += &format!(" It resets at {}.", utc_minute(at));
        match held {
            Some(0) => text += " They wait until you give them work.",
            Some(n) if n == count => text += " They go on when it resets.",
            Some(1) => {
                text += " One has a message waiting and goes on then. The rest wait for work."
            }
            Some(n) => {
                text +=
                    &format!(" {n} have messages waiting and go on then. The rest wait for work.")
            }
            None => {}
        }
    }
    if check_notice_text(&text).is_ok() {
        text
    } else {
        format!("{agents} stopped at the {kind} limit.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limit_stop::LimitStop;
    use crate::provider_login_observation::ProviderLoginObservationV1;
    use dure_provider_profile::login_usage::{ModelUsageWindowV1, UsageWindowV1};

    #[test]
    fn the_selected_models_week_and_the_held_messages_decide_the_last_sentence() {
        let mut login = ProviderLoginObservationV1::default();
        login.usage.model_weekly.push(ModelUsageWindowV1 {
            model: "Fable".into(),
            window: UsageWindowV1 {
                used_percent: 100.0,
                resets_at_ms: Some(60_000),
                captured_at_ms: 1,
            },
        });
        assert!(login.launch_limit(Some("another"), 2).is_none());
        let window = login.launch_limit(Some("fable"), 2).unwrap();
        let reading = LimitReading {
            stop: LimitStop {
                resets_at_ms: Some(window.resets_at_ms),
                recovery: LimitRecovery::LeavesStopped,
            },
            window: Some(window),
            provider: dure_app::ProviderIdV1::new("provider").unwrap(),
            login: AgentExecutionProfileV1::ProviderDefault,
        };
        let prefix = "5 agents stopped at the weekly limit for Fable on Work. It resets at 1970-01-01 00:01 UTC.";
        for (held, suffix) in [
            (None, ""),
            (Some(0), " They wait until you give them work."),
            (
                Some(2),
                " 2 have messages waiting and go on then. The rest wait for work.",
            ),
            (Some(5), " They go on when it resets."),
        ] {
            assert_eq!(
                words(&reading, "Work", 5, held),
                format!("{prefix}{suffix}")
            );
        }
    }
}
