//! One alert when a finished turn answers only what the person typed
//! (#3242). A turn that took a Work message is answered in Work, which
//! alerts (#3143), and any other finished turn stays silent (#3124). The
//! watch hands over each reading it looks at, in a terminal or on chat.
//!
//! For terminal agents, the Hmux Host records at the PTY write boundary
//! whether the completed turn was submitted solely by the person
//! (`last_turn_by_person`), so automated turns never trigger transcript reads.
//! For chat agents, SQLite `agent_person_inputs` is authoritative.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use dure_app::AgentIdV1;
use dure_hub_protocol::notice::{NoticeReply, NoticeTurn, check_notice_text, is_unseen_character};
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::beginning;
use dure_team::host::RECENT_TEXT_CHARACTERS;
use dure_team::id::AgentRef;
use dure_team::redact::redact;
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::{Clock, On, Shown};
use crate::agent_final_response::turn::{self, Completed};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::phone_hub::notice_record::opaque;
use crate::phone_hub::notices::{Sender, alert_answer, resolve};
use crate::phone_hub::personal_ops;
use crate::phone_hub::personal_replies::answers_a_work_message;
use crate::{BackendDispatchError, ServiceState};

/// How long after it ended a turn is news, such as one that ended while the
/// backend restarted.
const NEWS_FOR_MS: i64 = 10 * 60 * 1000;
/// Longer than [`NEWS_FOR_MS`]: past it the turn is too old to alert.
const ALERTED_FOR_MS: i64 = 60 * 60 * 1000;
/// Small clock/flush tolerance (for whole-second RFC3339 timestamps) when
/// ignoring stale turns from a resumed conversation while waiting for a newly
/// counted turn to flush.
const RESUMED_TURN_SKEW_MS: i64 = 1_000;
/// How often a turn the Host counted is looked for: its provider may write
/// it some seconds later.
const READS: usize = 5;
/// How many turns are read at once.
const READS_AT_ONCE: usize = 3;

pub(super) struct AnswerAlerts {
    initialized_since: bool,
    seen: BTreeMap<AgentIdV1, Seen>,
    /// Each looks for one finished turn. None holds up the watch.
    looks: JoinSet<()>,
    reads: Arc<Semaphore>,
    waits: Waits,
}

struct Seen {
    epoch: String,
    turns: u64,
    /// When the agent was last observed resting at this turn count (never
    /// advanced while working), so a slow Stop hook or settle hold never
    /// pushes the cutoff past the turn's actual finish timestamp.
    last_rested_at_ms: Option<i64>,
    /// Set after a non-person terminal turn completes without reading the
    /// transcript: as soon as the agent starts `Working` on a later turn, a
    /// single baseline read captures the prior turn's key so a fast person
    /// turn cannot accidentally read that automated turn before flushing.
    need_baseline: bool,
    /// Shared with active `Look` tasks for this epoch; advancing it cancels a
    /// stale retry if another turn finishes before the earlier transcript read.
    latest_turns: Arc<AtomicU64>,
    /// The turn read last, held by one look of the agent at a time.
    turn: Arc<Mutex<Option<String>>>,
}

#[derive(Clone, Copy)]
struct Waits {
    /// Between two reads for one turn.
    between: Duration,
    /// For one read. Past it nothing is raised.
    within: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            between: Duration::from_secs(2),
            within: Duration::from_secs(10),
        }
    }
}

impl Default for AnswerAlerts {
    fn default() -> Self {
        Self {
            initialized_since: false,
            seen: BTreeMap::new(),
            looks: JoinSet::new(),
            reads: Arc::new(Semaphore::new(READS_AT_ONCE)),
            waits: Waits::default(),
        }
    }
}

impl Shown {
    // Capture this before the asynchronous transcript read. In a Chat the
    // reading's synthetic terminal epoch is not a conversation id.
    pub(super) fn reply_target(&self) -> Option<NoticeReply> {
        match &self.on {
            On::Terminal => Some(NoticeReply::TerminalEpoch(
                self.reading.terminal_epoch.clone().try_into().ok()?,
            )),
            On::Chat(chat) => Some(NoticeReply::InteractionSessionId(
                chat.interaction_session_id
                    .as_str()
                    .to_owned()
                    .try_into()
                    .ok()?,
            )),
        }
    }

    // Capture the turn count at the same moment as `reply_target`, in the
    // same count as `AgentReadMarkV1` (`<interaction session>:<timeline epoch>`
    // for a Chat, never from a later reading).
    pub(super) fn answer_turn(&self, turns: u64) -> Option<NoticeTurn> {
        if turns == 0 {
            return None;
        }
        let terminal_epoch = match &self.on {
            On::Terminal => self.reading.terminal_epoch.clone(),
            On::Chat(chat) => dure_phone_hub::row_state::chat_count(
                chat.interaction_session_id.as_str(),
                chat.timeline_epoch.as_str(),
            ),
        };
        let turn = NoticeTurn {
            terminal_epoch,
            turns,
        };
        turn.is_valid().then_some(turn)
    }
}

impl AnswerAlerts {
    /// Heard in memory alone: a finished turn is looked for in its own task.
    pub(super) fn observe(&mut self, state: &Arc<ServiceState>, shown: &Shown, now_ms: &Clock) {
        while self.looks.try_join_next().is_some() {}
        if !state.phone_hub.notices.on() {
            return;
        }
        let now = (now_ms)() as i64;
        if !self.initialized_since {
            self.initialized_since = true;
            let state = Arc::clone(state);
            self.looks.spawn(async move {
                state.phone_hub.notices.record.answers_since(now).await;
            });
        }
        let (epoch, turns) = (
            &shown.reading.terminal_epoch,
            shown.reading.turn_completed_count,
        );
        let resting = shown.reading.activity
            == hmux_session_protocol::AgentRuntimeActivity::Waiting
            && shown.reading.attention == hmux_session_protocol::AgentRuntimeAttention::None
            && !shown.reading.background_work;
        if let Some(seen) = self.seen.get_mut(&shown.agent_id)
            && seen.epoch == *epoch
            && seen.turns == turns
        {
            if resting {
                seen.last_rested_at_ms = Some(now);
            } else if seen.need_baseline
                && shown.reading.activity == hmux_session_protocol::AgentRuntimeActivity::Working
            {
                seen.need_baseline = false;
                let state = Arc::clone(state);
                let agent = shown.agent_id.clone();
                let latest_turns = Arc::clone(&seen.latest_turns);
                let turn = Arc::clone(&seen.turn);
                let reads = Arc::clone(&self.reads);
                let within = self.waits.within;
                self.looks.spawn(async move {
                    baseline_turn(state, agent, turns, latest_turns, turn, reads, within).await;
                });
            }
            return;
        }
        let previous = self.seen.remove(&shown.agent_id);
        let watched = previous.is_some();
        let earliest_finished_ms = previous
            .as_ref()
            .filter(|prev| prev.epoch == *epoch)
            .and_then(|prev| prev.last_rested_at_ms)
            .map(|at| at.saturating_sub(RESUMED_TURN_SKEW_MS));
        let (latest_turns, turn) = match previous {
            Some(prev) if prev.epoch == *epoch => {
                prev.latest_turns.store(turns, Ordering::Release);
                (prev.latest_turns, prev.turn)
            }
            Some(prev) => {
                prev.latest_turns.store(u64::MAX, Ordering::Release);
                (Arc::new(AtomicU64::new(turns)), prev.turn)
            }
            None => (Arc::new(AtomicU64::new(turns)), Arc::default()),
        };
        let non_person_terminal =
            turns > 0 && matches!(shown.on, On::Terminal) && !shown.reading.last_turn_by_person;
        self.seen.insert(
            shown.agent_id.clone(),
            Seen {
                epoch: epoch.clone(),
                turns,
                last_rested_at_ms: resting.then_some(now),
                need_baseline: non_person_terminal,
                latest_turns: Arc::clone(&latest_turns),
                turn: Arc::clone(&turn),
            },
        );
        if turns == 0 || non_person_terminal {
            return;
        }
        let look = Look {
            reply: shown
                .reply_target()
                .map(|target| (shown.key.clone(), target)),
            answer_turn: shown
                .answer_turn(turns)
                .map(|turn| (shown.key.clone(), turn)),
            state: Arc::clone(state),
            agent: shown.agent_id.clone(),
            watched,
            target_turns: turns,
            latest_turns,
            earliest_finished_ms,
            turn,
            reads: Arc::clone(&self.reads),
            waits: self.waits,
            now_ms: Arc::clone(now_ms),
        };
        self.looks.spawn(look.run());
    }

    pub(super) fn forget(&mut self, agent: &AgentIdV1) {
        if let Some(seen) = self.seen.remove(agent) {
            seen.latest_turns.store(u64::MAX, Ordering::Release);
        }
    }
}

struct Look {
    reply: Option<(String, NoticeReply)>,
    answer_turn: Option<(String, NoticeTurn)>,
    state: Arc<ServiceState>,
    agent: AgentIdV1,
    /// Whether the turn was counted while the agent was watched, not before.
    watched: bool,
    target_turns: u64,
    latest_turns: Arc<AtomicU64>,
    /// Earliest plausible finish timestamp for a newly counted turn in the same
    /// epoch, so an older turn from a resumed conversation is not mistaken for
    /// a turn whose transcript has not flushed yet.
    earliest_finished_ms: Option<i64>,
    turn: Arc<Mutex<Option<String>>>,
    reads: Arc<Semaphore>,
    waits: Waits,
    now_ms: Clock,
}

impl Look {
    fn superseded(&self) -> bool {
        self.latest_turns.load(Ordering::Acquire) != self.target_turns
    }

    async fn run(self) {
        let now = || (self.now_ms)() as i64;
        self.state
            .phone_hub
            .notices
            .record
            .answers_since(now())
            .await;
        let mut last = self.turn.lock().await;
        for read in 0..READS {
            if self.superseded() {
                return;
            }
            if read > 0 {
                tokio::time::sleep(self.waits.between).await;
                if self.superseded() {
                    return;
                }
            }
            match self.read().await {
                Some(Ok(Some(turn))) if last.as_ref() != Some(&turn.key) => {
                    if self.superseded() {
                        return;
                    }
                    if self
                        .earliest_finished_ms
                        .is_some_and(|min| turn.finished_at_ms.is_some_and(|at| at < min))
                    {
                        continue;
                    }
                    let handled = alert(
                        &self.state,
                        &self.agent,
                        &turn,
                        now(),
                        self.reply.as_ref(),
                        self.answer_turn.as_ref(),
                    )
                    .await;
                    *last = Some(turn.key);
                    // One of a conversation the agent goes on with, or an
                    // ineligible earlier turn read before the newly counted
                    // person turn flushed, is not the turn that ended just now.
                    if !self.watched
                        || (handled && turn.finished_at_ms.is_none_or(|at| is_news(at, now())))
                    {
                        return;
                    }
                }
                Some(Err(error)) if error.code == "agent_runtime_native_history_unsupported" => {
                    return;
                }
                // Not written yet, or not readable now.
                Some(_) => {}
                None => return,
            }
        }
    }

    /// None when it takes too long. It then goes on alone, and still counts
    /// as one of the reads that run at once.
    async fn read(&self) -> Option<Result<Option<Completed>, BackendDispatchError>> {
        read_turn(&self.state, &self.agent, &self.reads, self.waits.within).await
    }
}

async fn read_turn(
    state: &Arc<ServiceState>,
    agent: &AgentIdV1,
    reads: &Arc<Semaphore>,
    within: Duration,
) -> Option<Result<Option<Completed>, BackendDispatchError>> {
    let permit = Arc::clone(reads).acquire_owned().await.ok()?;
    let (state, agent) = (Arc::clone(state), agent.clone());
    let read = tokio::spawn(async move {
        let _permit = permit;
        turn::read(&state, &agent).await
    });
    timeout(within, read).await.ok()?.ok()
}

/// Captures the key of the prior non-person turn once the agent starts working
/// on a later turn, aborting if `latest_turns` has already advanced so it can
/// never swallow the new turn's key.
async fn baseline_turn(
    state: Arc<ServiceState>,
    agent: AgentIdV1,
    target_turns: u64,
    latest_turns: Arc<AtomicU64>,
    turn: Arc<Mutex<Option<String>>>,
    reads: Arc<Semaphore>,
    within: Duration,
) {
    let mut last = turn.lock().await;
    if latest_turns.load(Ordering::Acquire) != target_turns {
        return;
    }
    if let Some(Ok(Some(completed))) = read_turn(&state, &agent, &reads, within).await
        && latest_turns.load(Ordering::Acquire) == target_turns
    {
        *last = Some(completed.key);
    }
}

/// Raises the alert of `turn` when it is due one. The turn is recorded
/// first: one that is not kept could alert again after a restart. Returns
/// `true` when `turn` was an eligible person turn (alerted now or previously),
/// `false` when it was ineligible (automated/Work/`dure notify`/stale).
async fn alert(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &Completed,
    now: i64,
    reply: Option<&(String, NoticeReply)>,
    answer_turn: Option<&(String, NoticeTurn)>,
) -> bool {
    let record = &state.phone_hub.notices.record;
    let since = record.answers_since(now).await;
    let Some((sender, text, started, finished)) = due(state, agent, turn, since, now).await else {
        return false;
    };
    let id = opaque(&("answer", agent, &turn.key));
    let open = record.open(now).await;
    if open.keep(id.clone(), now + ALERTED_FOR_MS).await {
        let from_phone = state
            .phone_hub
            .notices
            .store
            .activity()
            .take_prompted_from_phone(&sender.key, started, finished);
        let target = reply
            .filter(|(key, _)| key == &sender.key)
            .map(|(_, target)| target.clone());
        let observed_turn = answer_turn
            .filter(|(key, _)| key == &sender.key)
            .map(|(_, observed)| observed.clone());
        alert_answer(
            state,
            sender,
            &id,
            text,
            finished,
            from_phone,
            target,
            observed_turn,
        )
        .await;
    }
    true
}

fn is_news(finished: i64, now: i64) -> bool {
    now.saturating_sub(finished) <= NEWS_FOR_MS
}

/// Who `turn` is from and its answer's first line, when it is due an alert.
/// What cannot be read raises nothing.
async fn due(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &Completed,
    since: i64,
    now: i64,
) -> Option<(Sender, String, i64, i64)> {
    let (started, finished) = (turn.started_at_ms?, turn.finished_at_ms?);
    if !turn.inputs_complete
        || finished <= since
        || !is_news(finished, now)
        || !typed_by_the_person(turn)
    {
        return None;
    }
    let text = first_line(turn.response.as_deref()?)?;
    if answers_a_work_message(state, agent, turn).await.ok()?
        || wrote_to_the_person(state, agent, started, finished).await?
    {
        return None;
    }
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent.clone()),
        session: None,
    };
    Some((resolve(state, &claim).await?, text, started, finished))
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
/// which alerted then. Uses [`personal_ops::existing`] so checking does not
/// eagerly create a personal workspace that was never founded.
async fn wrote_to_the_person(
    state: &ServiceState,
    agent: &AgentIdV1,
    started: i64,
    finished: i64,
) -> Option<bool> {
    let Some(opened) = personal_ops::existing(state).await.ok()? else {
        return Some(false);
    };
    let home = personal_ops::home_of(state).ok()?;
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
