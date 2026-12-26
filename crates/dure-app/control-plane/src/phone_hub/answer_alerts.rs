//! One alert when a finished turn answers only what the person typed
//! (#3242). A turn that took a Work message is answered in Work, which
//! alerts (#3143), and any other finished turn stays silent (#3124). The
//! watch hands over each reading it looks at, in a terminal or on chat.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dure_app::AgentIdV1;
use dure_hub_protocol::notice::{check_notice_text, is_unseen_character};
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::beginning;
use dure_team::host::RECENT_TEXT_CHARACTERS;
use dure_team::id::AgentRef;
use dure_team::redact::redact;

use super::Shown;
use crate::ServiceState;
use crate::agent_final_response::turn::{self, Completed};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::phone_hub::notice_record::opaque;
use crate::phone_hub::notices::{Sender, alert_answer, resolve};
use crate::phone_hub::personal_ops;
use crate::phone_hub::personal_replies::{answers_a_work_message, started_with_its_run};

/// How long after it ended a turn is news, such as one that ended while the
/// backend restarted.
const NEWS_FOR_MS: i64 = 10 * 60 * 1000;
/// Longer than [`NEWS_FOR_MS`]: past it the turn is too old to alert.
const ALERTED_FOR_MS: i64 = 60 * 60 * 1000;
/// How often a turn the Host counted is looked for: its provider may write
/// it a moment later.
const READS: u8 = 5;

#[derive(Default)]
pub(super) struct AnswerAlerts {
    seen: BTreeMap<AgentIdV1, Seen>,
    /// The agents that finished a turn not read yet.
    due: BTreeSet<AgentIdV1>,
}

struct Seen {
    epoch: String,
    turns: u64,
    /// The turn read last.
    turn: Option<String>,
    reads: u8,
}

impl AnswerAlerts {
    /// Heard in memory alone. The turn is read once the reading's own alert
    /// went out ([`Self::announce`]).
    pub(super) fn observe(&mut self, shown: &Shown) {
        let (epoch, turns) = (
            &shown.reading.terminal_epoch,
            shown.reading.turn_completed_count,
        );
        let seen = self.seen.get(&shown.agent_id);
        if seen.is_some_and(|seen| seen.epoch == *epoch && seen.turns == turns) {
            return;
        }
        let turn = seen.and_then(|seen| seen.turn.clone());
        self.seen.insert(
            shown.agent_id.clone(),
            Seen {
                epoch: epoch.clone(),
                turns,
                turn,
                reads: 0,
            },
        );
        if turns > 0 {
            self.due.insert(shown.agent_id.clone());
        }
    }

    pub(super) fn forget(&mut self, agent: &AgentIdV1) {
        self.seen.remove(agent);
        self.due.remove(agent);
    }

    pub(super) async fn announce(&mut self, state: &Arc<ServiceState>, now: i64) {
        let due = std::mem::take(&mut self.due);
        if !state.phone_hub.notices.on() {
            return;
        }
        let since = state.phone_hub.notices.record.answers_since(now).await;
        for agent in due {
            let Some(seen) = self.seen.get_mut(&agent) else {
                continue;
            };
            let read = turn::read(state, &agent).await;
            match read {
                Ok(Some(turn)) if seen.turn.as_ref() != Some(&turn.key) => {
                    seen.turn = Some(turn.key.clone());
                    alert(state, &agent, &turn, since, now).await;
                }
                Err(error) if error.code == "agent_runtime_native_history_unsupported" => {}
                // Not written yet, or not readable now.
                _ => {
                    seen.reads += 1;
                    if seen.reads < READS {
                        self.due.insert(agent);
                    }
                }
            }
        }
    }
}

/// Raises the alert of `turn` when it is due one. The turn is recorded
/// first: one that cannot be recorded could alert again after a restart.
async fn alert(
    state: &Arc<ServiceState>,
    agent: &AgentIdV1,
    turn: &Completed,
    since: i64,
    now: i64,
) {
    let Some((sender, text)) = due(state, agent, turn, since, now).await else {
        return;
    };
    let id = opaque(&("answer", agent, &turn.key));
    let mut record = state.phone_hub.notices.record.open(now).await;
    if record.insert(id.clone(), now + ALERTED_FOR_MS).is_some() || !record.save().await {
        return;
    }
    // It waits for the desktop to say whether the person looks at the agent.
    let state = Arc::clone(state);
    tokio::spawn(async move { alert_answer(&state, sender, &id, text).await });
}

/// Who `turn` is from and its answer's first line, when it is due an alert.
/// What cannot be read raises nothing.
async fn due(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &Completed,
    since: i64,
    now: i64,
) -> Option<(Sender, String)> {
    let (started, finished) = (turn.started_at_ms?, turn.finished_at_ms?);
    if !turn.inputs_complete
        || finished <= since
        || now.saturating_sub(finished) > NEWS_FOR_MS
        || !typed_by_the_person(turn)
    {
        return None;
    }
    let text = first_line(turn.response.as_deref()?)?;
    if answers_a_work_message(state, agent, turn).await.ok()?
        || started_with_its_run(state, agent, turn).await.ok()?
        || wrote_to_the_person(state, agent, started, finished).await?
    {
        return None;
    }
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent.clone()),
        session: None,
    };
    Some((resolve(state, &claim).await?, text))
}

/// Whether the person typed every prompt the turn took. What a provider adds
/// to a turn by itself, such as its environment, says nothing either way.
fn typed_by_the_person(turn: &Completed) -> bool {
    let mut prompts = turn
        .inputs
        .iter()
        .filter(|input| input.taken && input.origin != InputOrigin::Provider)
        .peekable();
    prompts.peek().is_some() && prompts.all(|input| input.by_person)
}

/// Whether the agent wrote to the person during the turn (`dure notify`),
/// which alerted then.
async fn wrote_to_the_person(
    state: &ServiceState,
    agent: &AgentIdV1,
    started: i64,
    finished: i64,
) -> Option<bool> {
    let (opened, home) = personal_ops::opened(state, None).await.ok()?;
    let agent = AgentRef::new(agent.as_str()).ok()?;
    opened
        .agent_wrote_between(home, agent, started, finished)
        .await
        .ok()
}

/// The answer's first line with words, as a notice may show it.
fn first_line(answer: &str) -> Option<String> {
    redact(answer).text.lines().find_map(|line| {
        let shown: String = line
            .chars()
            .filter(|character| !is_unseen_character(*character))
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .collect();
        let shown = beginning(shown.trim(), RECENT_TEXT_CHARACTERS);
        check_notice_text(&shown).is_ok().then_some(shown)
    })
}

#[cfg(test)]
#[path = "answer_alerts_tests.rs"]
mod tests;
