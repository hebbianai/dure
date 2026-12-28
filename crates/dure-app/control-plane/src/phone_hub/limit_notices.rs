//! One alert for the agents stopped at a login's limit. Reuse the Host pass
//! and the chat feed so this also covers agents no screen has listed.
#[path = "limit_moves.rs"]
mod moves;
pub(crate) use moves::LimitMoves;

use std::collections::BTreeMap;
use std::path::Path;

use dure_app::{AgentExecutionProfileV1, AgentIdV1, WorkflowSessionGenerationV1};
use dure_hub_protocol::notice::{LimitFacts, STOPPED_AGENT, check_notice_text};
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
use crate::{interaction_wake, private_record};

struct Stop {
    agent: AgentIdV1,
    key: String,
    session: Option<WorkflowSessionGenerationV1>,
    reading: LimitReading,
    episode: String,
    event: String,
}

enum Lookup {
    Absent,
    Retry,
}

/// A lookup from the desktop has no pass observation. Inspect the current
/// generation in that case only, and compare the whole event id in both.
async fn current(
    state: &ServiceState,
    agent: &AgentIdV1,
    event: &str,
    host: Option<&AgentRuntimeState>,
    now: i64,
) -> Result<Stop, Lookup> {
    let runtime = child_runtime(state, agent)
        .await
        .map_err(|_| Lookup::Retry)?;
    current_on(state, agent, event, host, now, runtime).await
}

async fn current_on(
    state: &ServiceState,
    agent: &AgentIdV1,
    event: &str,
    host: Option<&AgentRuntimeState>,
    now: i64,
    runtime: ChildRuntime,
) -> Result<Stop, Lookup> {
    let (key, session, reading) = match runtime {
        ChildRuntime::Terminal(selection, authority) => {
            let inspection;
            let runtime = match host {
                Some(runtime) => runtime,
                None => {
                    inspection = inspect_terminal(state, &selection, &authority)
                        .await
                        .map_err(|_| Lookup::Retry)?
                        .ok_or(Lookup::Absent)?;
                    inspection
                        .agent_runtime_state
                        .as_ref()
                        .ok_or(Lookup::Absent)?
                }
            };
            let key = &authority.binding.session_id;
            if runtime.lifecycle != hmux_session_inspection::AgentRuntimeLifecycle::Running
                || (runtime.attention != hmux_session_inspection::AgentRuntimeAttention::Error
                    && runtime.terminal_dialog().is_none())
                || event
                    != event_id(
                        key,
                        &authority.terminal_epoch,
                        runtime.attention_id().ok_or(Lookup::Absent)?,
                    )
            {
                return Err(Lookup::Absent);
            }
            let reading =
                terminal_reading(state, &selection, &authority.terminal_epoch, runtime, now)
                    .await
                    .map_err(|_| Lookup::Retry)?
                    .ok_or(Lookup::Absent)?;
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
            let page = read_tail(&state.store, &binding, 1)
                .await
                .map_err(|_| Lookup::Retry)?
                .ok_or(Lookup::Absent)?;
            let epoch = chat_count(
                binding.interaction_session_id.as_str(),
                binding.timeline_epoch.as_str(),
            );
            if ConversationActivity::from_page(&page).attention != ConversationAttention::Error {
                return Err(Lookup::Absent);
            }
            let failure = page.latest_failure.as_ref().ok_or(Lookup::Absent)?;
            if event != event_id(agent.as_str(), &epoch, failure.item_id.as_str()) {
                return Err(Lookup::Absent);
            }
            (
                agent.to_string(),
                None,
                chat_reading(state, &page, now)
                    .await
                    .map_err(|_| Lookup::Retry)?
                    .ok_or(Lookup::Absent)?,
            )
        }
        _ => return Err(Lookup::Absent),
    };
    Ok(Stop {
        agent: agent.clone(),
        key,
        session,
        reading,
        episode: opaque(&(agent, event)),
        event: event.into(),
    })
}

fn event_id(key: &str, epoch: &str, attention: &str) -> String {
    Episode {
        kind: EpisodeKind::Failure,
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
        && current(state, agent, event, None, now).await.is_ok()
}

/// Whether `LimitNotices` owns `event` for a terminal agent bound to `key`,
/// so a `Producer::Screen` Question/Failure alert never duplicates or overrides
/// the limit notice on paired phones (#4724).
pub(crate) async fn owns_limit_for_session(
    state: &ServiceState,
    key: &str,
    event: &str,
    now: i64,
) -> bool {
    if !state.phone_hub.notices.on() {
        return false;
    }
    let Some(owners) =
        crate::agent_runtime_session_lookup::session_owners(state, key, None, 4).await
    else {
        return false;
    };
    for owner in owners {
        if current(state, &owner.binding.agent_id, event, None, now)
            .await
            .is_ok()
        {
            return true;
        }
    }
    false
}

fn opaque(key: &impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(key).expect("limit identity"))
    )
}

impl Stop {
    fn unresolved_key(&self) -> String {
        opaque(&(&self.episode, self.reading.stop.resets_at_ms))
    }

    fn muted(&self, state: &ServiceState, stored: Option<bool>) -> bool {
        stored.unwrap_or_else(|| {
            state
                .phone_hub
                .alerting()
                .is_some_and(|a| a.muted(&self.key, self.agent.as_str()))
        })
    }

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LimitObserved {
    /// Not a limit episode.
    None,
    /// A limit episode that recovery is moving, continuing, or settling:
    /// neither a notice nor a fallback Question/Failure alert should fire yet.
    Moving,
    /// A limit episode left stopped at the limit: `LimitNotices` owns it when
    /// the phone takes agent messages; otherwise the phone falls back to the
    /// old Question/Failure alert.
    Stopped,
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

    pub(super) async fn observe(
        &mut self,
        state: &ServiceState,
        shown: &Shown,
        now: i64,
    ) -> Option<LimitObserved> {
        self.forget(&shown.agent_id);
        let limit_candidate = shown.reading.attention == AgentRuntimeAttention::Error
            || shown
                .failure
                .as_ref()
                .is_some_and(|host| host.terminal_dialog().is_some());
        if !state.phone_hub.notices.on() || !limit_candidate {
            return Some(LimitObserved::None);
        }
        let Some(episode) = attention::due(&shown.reading, None).0 else {
            return Some(LimitObserved::None);
        };
        let stop = match current(
            state,
            &shown.agent_id,
            &shown.event_id(&episode),
            shown.failure.as_ref(),
            now,
        )
        .await
        {
            Ok(stop) => stop,
            Err(Lookup::Retry) => return None,
            Err(Lookup::Absent) => {
                // A move can already hold the runtime while this pass still
                // has the Host's typed stop. Never turn it into an approval.
                return Some(
                    if shown
                        .failure
                        .as_ref()
                        .is_some_and(|host| host.limit_failure().is_some())
                    {
                        LimitObserved::Moving
                    } else {
                        LimitObserved::None
                    },
                );
            }
        };
        // Recovery can give up without changing a chat's activity. Keep
        // rechecking it on the pass until it moves or its turn changes.
        if stop.reading.stop.recovery == LimitRecovery::OnAnotherAccount {
            return Some(LimitObserved::Moving);
        }
        let since = *self.since.entry(stop.episode.clone()).or_insert(now);
        let moving = matches!(
            stop.reading.stop.recovery,
            LimitRecovery::Underway | LimitRecovery::ContinuesAt(_)
        ) || stop.reading.stop.is_settling(since, now);
        self.pending.insert(stop.agent.clone(), stop);
        Some(if moving {
            LimitObserved::Moving
        } else {
            LimitObserved::Stopped
        })
    }

    async fn groups(&mut self, state: &ServiceState, now: i64) -> BTreeMap<String, Vec<Stop>> {
        let mut groups = BTreeMap::<String, Vec<Stop>>::new();
        let pending = std::mem::take(&mut self.pending);
        let since = std::mem::take(&mut self.since);
        if pending.is_empty() {
            return groups;
        }
        let Ok(mutes) = state
            .store
            .agent_mutes_of(&pending.keys().cloned().collect::<Vec<_>>())
            .await
        else {
            return groups;
        };
        let mutes: BTreeMap<_, _> = mutes.into_iter().map(|m| (m.agent_id, m.muted)).collect();
        for (agent, stop) in pending {
            if !matches!(
                stop.reading.stop.recovery,
                LimitRecovery::LeavesStopped
                    | LimitRecovery::Undecided
                    | LimitRecovery::AwaitsReading
            ) || stop.reading.stop.resets_at_ms.is_some_and(|at| at <= now)
            {
                continue;
            }
            if stop.muted(state, mutes.get(&agent).copied()) {
                continue;
            }
            self.since
                .insert(stop.episode.clone(), since[&stop.episode]);
            groups.entry(stop.window()).or_default().push(stop);
        }
        groups
    }

    pub(super) async fn announce(&mut self, state: &ServiceState, now: i64) {
        let mut groups = self.groups(state, now).await;
        groups.retain(|_, group| {
            !group
                .iter()
                .any(|s| s.reading.stop.is_settling(self.since[&s.episode], now))
        });
        state.limit_moves.refresh(state, &groups, now).await;
        if groups.is_empty() {
            return;
        }
        let path = &state.phone_hub.notices.limits_path;
        let sent = self.sent.get_or_insert_with(|| load(path));
        let before = sent.clone();
        sent.retain(|_, until| *until > now);
        let mut held = None;
        for (id, mut group) in groups {
            let reset = group[0].reading.stop.resets_at_ms;
            // A Host may keep showing yesterday's stop when a peer hits a
            // fresh limit. A receipt follows its own episode, never the peer.
            // A provider can report a reset before usage identifies the
            // exhausted window. Associate the richer reading with that stop.
            let overlaps = group.iter().any(|s| sent.contains_key(&s.unresolved_key()));
            // Renew once a day while a Host still shows the same episode.
            let until = (now / MARGIN + 2) * MARGIN;
            group.retain(|s| {
                if let Some(expiry) = sent.get_mut(&s.episode) {
                    *expiry = (*expiry).max(until);
                    return overlaps;
                }
                true
            });
            if group.is_empty() {
                continue;
            }
            if !sent.contains_key(&id) && !overlaps {
                if reset.is_some() && held.is_none() {
                    held = interaction_wake::held_at_limit(state, now).await;
                }
                if !deliver(state, &group, held.as_deref()).await {
                    continue;
                }
            }
            let expiry = reset.map_or(until, |at| at.saturating_add(MARGIN));
            if reset.is_some() {
                sent.insert(id.clone(), expiry);
            }
            for stop in group {
                if stop.reading.window.is_none() {
                    sent.insert(stop.unresolved_key(), expiry);
                }
                sent.insert(stop.episode, expiry);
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

async fn limit_account(state: &ServiceState, reading: &LimitReading) -> Option<String> {
    let name = account_name(&state.store, &reading.provider, &reading.login)
        .await
        .ok()?;
    Some(
        name.filter(|n| Some(n.as_str()) != reading.login.reference_id())
            .unwrap_or_else(|| "This account".into()),
    )
}

async fn deliver(
    state: &ServiceState,
    group: &[Stop],
    held: Option<&[WorkflowSessionGenerationV1]>,
) -> bool {
    let first = &group[0];
    let reading = &first.reading;
    let Some(account) = limit_account(state, reading).await else {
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
    let Ok(count) = u16::try_from(group.len()) else {
        return false;
    };
    let limit = LimitNotice::new(reading, &account, count, waiting.map(|n| n as u16));
    announce_limit(state, &first.agent, &first.key, limit).await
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

/// The same facts as the English alert, for a desktop to render in
/// the reader's language and time zone. Never sent to a team conversation.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LimitNotice {
    count: u16,
    account: String,
    window: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<Scope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resets_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting: Option<u16>,
}

#[derive(Clone, serde::Serialize)]
struct Scope {
    kind: &'static str,
    name: String,
}

impl LimitNotice {
    fn new(reading: &LimitReading, account: &str, count: u16, waiting: Option<u16>) -> Self {
        let window = reading.window.as_ref();
        let resets_at_ms = reading.stop.resets_at_ms;
        Self {
            count,
            account: shown_name(&redact(account).text),
            window: window.map_or("usage", |w| w.window),
            scope: window.and_then(|w| {
                Some(Scope {
                    kind: w.identity.as_ref()?.0,
                    name: w.scope.clone()?,
                })
            }),
            resets_at_ms,
            waiting: resets_at_ms.and(waiting),
        }
    }

    pub(crate) fn group_count(&self) -> Option<u16> {
        (self.count > 1).then_some(self.count)
    }

    /// What the text says, for the phone to say in its own words.
    pub(crate) fn phone_facts(&self) -> Option<LimitFacts> {
        LimitFacts::new(
            &self.account,
            self.window,
            self.scope.as_ref().map(|scope| scope.name.as_str()),
            self.resets_at_ms,
            self.waiting,
        )
    }

    /// Omit only names the notice cannot carry. Keep the count, reset and
    /// held-message facts for both the desktop and its relay.
    pub(crate) fn words(mut self, now: i64) -> (String, Self) {
        if check_notice_text(&self.account).is_err()
            || self.account.chars().any(dure_team::conversation::is_format)
        {
            self.account = "This account".into();
        }
        let mut text = self.sentence(now);
        if check_notice_text(&text).is_err() {
            self.scope = None;
            text = self.sentence(now);
        }
        (text, self)
    }

    fn sentence(&self, now: i64) -> String {
        let one = self.count == 1;
        let lead = if one {
            STOPPED_AGENT.to_owned()
        } else {
            dure_hub_protocol::notice::stopped_agents(self.count)
        };
        let kind = match self.window {
            "weekly" => "weekly",
            "5h" => "5-hour",
            _ => "usage",
        };
        let scope = self
            .scope
            .as_ref()
            .map_or_else(String::new, |s| format!(" for {}", s.name));
        let mut text = format!("{lead}. {} is at its {kind} limit{scope}.", self.account);
        if let Some(at) = self.resets_at_ms {
            let remaining = at.saturating_sub(now).max(1);
            let (unit, length) = if remaining >= MARGIN {
                ("day", MARGIN)
            } else if remaining >= 3_600_000 {
                ("hour", 3_600_000)
            } else {
                ("minute", 60_000)
            };
            let n = remaining.saturating_add(length - 1) / length;
            text += &format!(" It resets in {n} {unit}{}.", if n == 1 { "" } else { "s" });
            text += &match self.waiting {
                Some(0) if one => " It waits until you give it work.".into(),
                Some(0) => " They wait until you give them work.".into(),
                Some(1) if one => " It goes on when the limit resets.".into(),
                Some(n) if n == self.count => " They go on when it resets.".into(),
                Some(1) => {
                    " One has a message waiting and goes on then. The rest wait for work.".into()
                }
                Some(n) => {
                    format!(" {n} have messages waiting and go on then. The rest wait for work.")
                }
                None => String::new(),
            };
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limit_stop::LimitStop;
    use crate::provider_login_observation::ProviderLoginObservationV1;
    use dure_provider_profile::login_usage::{ModelUsageWindowV1, UsageWindowV1};

    #[test]
    fn an_unidentified_window_follows_the_same_episode_and_reset_only() {
        let mut stop = Stop {
            agent: AgentIdV1::new("worker").unwrap(),
            key: "seat".into(),
            session: None,
            episode: opaque(&"failure"),
            event: "failure".into(),
            reading: LimitReading {
                stop: LimitStop {
                    resets_at_ms: Some(42),
                    recovery: LimitRecovery::LeavesStopped,
                },
                window: None,
                provider: dure_app::ProviderIdV1::new("provider").unwrap(),
                login: AgentExecutionProfileV1::ProviderDefault,
            },
        };
        let key = stop.unresolved_key();
        let before = stop.window();
        stop.reading.window = Some(crate::provider_login_observation::LaunchLimit {
            window: "weekly",
            scope: None,
            identity: None,
            resets_at_ms: 42,
        });
        assert_ne!(before, stop.window());
        assert_eq!(key, stop.unresolved_key());
        stop.reading.stop.resets_at_ms = Some(43);
        assert_ne!(key, stop.unresolved_key());
        stop.reading.stop.resets_at_ms = Some(42);
        stop.episode = opaque(&"another");
        assert_ne!(key, stop.unresolved_key());
    }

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
        // An account with an invisible joiner cannot be relayed verbatim.
        // The bounded fallback still carries the group and its reset.
        let (safe, facts) = LimitNotice::new(&reading, "Studio 👩‍💻", 2, Some(0)).words(0);
        assert_eq!(
            safe,
            "2 agents stopped. This account is at its weekly limit for Fable. It resets in 1 minute. They wait until you give them work."
        );
        assert_eq!(facts.group_count(), Some(2));
        assert_eq!(
            serde_json::to_value(facts.phone_facts()).unwrap(),
            serde_json::json!({
                "window": "weekly", "scope": { "name": "Fable" },
                "resets_at_ms": 60_000, "waiting": 0,
            })
        );
        let (_, formatted) = LimitNotice::new(&reading, "Studio \u{0600}", 2, Some(0)).words(0);
        assert_eq!(formatted.account, "This account");
        let mut long = facts;
        long.scope.as_mut().unwrap().name = "x".repeat(280);
        let (safe, facts) = long.words(0);
        assert!(check_notice_text(&safe).is_ok());
        assert!(facts.scope.is_none());
        // The phone is told no more than the shortened text says.
        assert!(facts.phone_facts().unwrap().scope.is_none());
        assert_eq!(facts.group_count(), Some(2));
        let mut single = LimitNotice::new(&reading, "Work", 1, Some(0));
        single.resets_at_ms = Some(4 * MARGIN);
        let named = single.phone_facts().unwrap();
        assert_eq!(named.account.as_deref(), Some("Work"));
        assert_eq!(named.resets_at_ms, Some(4 * MARGIN));
        assert_eq!(
            single.words(0).0,
            "It stopped. Work is at its weekly limit for Fable. It resets in 4 days. It waits until you give it work."
        );
        let prefix =
            "5 agents stopped. Work is at its weekly limit for Fable. It resets in 1 minute.";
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
                LimitNotice::new(&reading, "Work", 5, held).words(0).0,
                format!("{prefix}{suffix}")
            );
        }
    }
}
