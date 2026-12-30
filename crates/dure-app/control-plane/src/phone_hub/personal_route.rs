//! The personal workspace's route (#2651): what its channels say to an
//! agent of this backend reaches the agent's inbox, once. What the person
//! or their own agents say waits for no turn (#2973): the inbox takes it
//! while the agent works, and announces it as any Message.
//!
//! The home rules decide ([`crate::team::Opened::plan_delivery`],
//! [`crate::team::Opened::plan_turn`]); this follows the agents' turns and
//! hands on what the rules give each agent. A mention goes to the agent's
//! inbox before anything of the decision is kept, under IDs its delivery
//! names, so a backend that stops in between hands on the same again and
//! the inbox takes it once. Without an inbox, [`Typing`] records the
//! attempt before the Host call. Anyone else's mention for an agent whose turn
//! runs waits at the home, on disk before the host hears so, until a reading
//! of the agent's runtime says the turn ended. An agent whose turn ended
//! with background work still running reads as working here, so such a
//! mention waits for that work too.
//!
//! One route runs while this backend hosts. It reads the turns of the
//! agents something waits for, more rarely while nothing moves, and wakes
//! at once when the workspace makes a delivery. What waits for an agent that
//! stopped waits until it runs again, unread (#3407): its Resume or Start
//! changes its runtime, and a Chat agent's relaunched provider records its
//! start in its conversation; either wakes the route.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use agent_orchestration::domain::{ChannelOrigin, InteractionSender, SenderOrigin};
use dure_app::{AgentIdV1, DomainStore as _};
use dure_team::home::HomeChange;
use dure_team::id::{AgentRef, DeliveryId, HomeId, OrgId, ResourceId, TurnId};
use futures_util::future::BoxFuture;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::error::RecvError;

use crate::agent_change_feed::AgentChangeEvent;
use crate::agent_conversation::AgentConversationNotificationV1;
use crate::agent_conversation_outcome::{
    ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS, latest_turn_completed, read_tail,
};
use crate::agent_final_response::inspect_terminal;
use crate::agent_inbox::{AgentInbox, Away, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::agent_runtime_transition_apply::deferred::{MessageWake, message_wake};
use crate::backend_log::event::WorkStep;
use crate::child_result_delivery::ChildParent;
use crate::hmux_session_inspection::{AgentRuntimeAttention, HmuxSessionInspection};
use crate::run_links::{ChildRuntime, child_runtime, terminal_exited};
use crate::team::{
    AnsweredBy, Mention, Opened, PersonalError, PersonalWorkspace, Planned, Reading,
    record_work_failed,
};
use crate::{BackendDispatchError, ServiceState};

use super::personal_replies::{Failure, how_to_answer};

/// How many waiting deliveries, and agents whose turn it follows, one pass
/// takes up besides those it reads at every pass: the next pass goes on
/// past them, so none waits behind others that can't move.
const PASS_LIMIT: usize = 64;

/// How soon a pass follows one that moved something.
const FIRST_REST: Duration = Duration::from_secs(2);

/// How long a pass waits at most while something waits for an agent: a
/// turn that ends is seen this late at worst.
const LONGEST_REST: Duration = Duration::from_secs(10);

/// Where an Agent's turns stand by its runtime's own count.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum AgentTurns {
    /// Its process is gone, or it was stopped.
    Ended,
    /// It was removed from this backend: no record of it is kept, or its
    /// removal stopped it.
    Removed,
    /// Nothing can be told now: it is between runtimes, being stopped or
    /// removed, or its Host did not answer or reports no state.
    Unknown,
    /// An Agent that hibernated: no turn runs, and a Message wakes it. A
    /// Chat's conversation takes that Message at once; a terminal Agent is
    /// given it once it runs. One that no Message wakes now, as at its usage
    /// limit, is `Unknown`.
    Asleep,
    /// `finished` turns have finished in the count `epoch` names, and one
    /// runs now, or waits for its person's answer, when `working`.
    /// `background_work` is true when the foreground turn ended with
    /// background work still running so automatic Work replies can still be
    /// checked even before the first fully idle completion count increments.
    Counted {
        epoch: String,
        finished: u64,
        working: bool,
        background_work: bool,
    },
}

/// Reads an Agent's turns: its runtime, or a test's stand-in.
pub(crate) trait TurnReader: Send + Sync {
    fn read<'a>(
        &'a self,
        state: &'a ServiceState,
        agent: &'a AgentIdV1,
    ) -> BoxFuture<'a, AgentTurns>;
}

/// Reads them where the backend reads a Run's child: a terminal Agent's
/// count from its exact Host, a Chat Agent's from its conversation.
pub(crate) struct Runtimes;

impl TurnReader for Runtimes {
    fn read<'a>(
        &'a self,
        state: &'a ServiceState,
        agent: &'a AgentIdV1,
    ) -> BoxFuture<'a, AgentTurns> {
        Box::pin(async move {
            read_runtime(state, agent)
                .await
                .unwrap_or(AgentTurns::Unknown)
        })
    }
}

async fn read_runtime(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<AgentTurns, BackendDispatchError> {
    // A removed agent's runtime reads as stopped: it is told apart first.
    if super::personal_ops::removed(state, agent).await? {
        return Ok(AgentTurns::Removed);
    }
    Ok(match child_runtime(state, agent).await? {
        ChildRuntime::Stopped { .. } | ChildRuntime::Gone => AgentTurns::Ended,
        ChildRuntime::Changing => match read_from(&state.store, agent).await {
            Ok(AgentRuntimeObservedV1::Transitioning {
                transition,
                source_close,
            }) if transition.dormant_conversation().is_some()
                || (source_close.is_none()
                    && matches!(message_wake(state, &transition).await, MessageWake::Wakes)) =>
            {
                AgentTurns::Asleep
            }
            _ => AgentTurns::Unknown,
        },
        ChildRuntime::Terminal(selection, authority) => {
            match inspect_terminal(state, &selection, &authority).await? {
                Some(inspection) => terminal_turns(&authority.terminal_epoch, &inspection),
                // Another provider runs in its Session now.
                None => AgentTurns::Unknown,
            }
        }
        ChildRuntime::Chat(binding) => {
            let unavailable = |_| BackendDispatchError::from("team_route_conversation_unavailable");
            let Some(page) = read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
                .await
                .map_err(unavailable)?
            else {
                return Ok(AgentTurns::Unknown);
            };
            let finished = latest_turn_completed(&state.store, &page.binding)
                .await
                .map_err(unavailable)?;
            // The timeline alone, not the login a queued prompt waits on
            // (#2662): that prompt is the turn the home holds for whoever
            // asked, and runs once someone signs in. Read as ended, it would
            // hand the next teammate's mention on behind it, and the turn it
            // runs would be counted as that teammate's. A Chat a backend start
            // left ended rests: its conversation takes a Message, which
            // starts it (#3248).
            let reading = ConversationOutcome::from_page(&page);
            if reading.exit_to_report().is_some() {
                return Ok(AgentTurns::Ended);
            }
            let activity = reading.activity;
            AgentTurns::Counted {
                epoch: dure_phone_hub::row_state::chat_count(
                    page.binding.interaction_session_id.as_str(),
                    page.binding.timeline_epoch.as_str(),
                ),
                finished: finished
                    .and_then(|row| u64::try_from(row).ok())
                    .unwrap_or(0),
                working: match activity.attention {
                    ConversationAttention::ApprovalRequired
                    | ConversationAttention::InputRequired => true,
                    ConversationAttention::Error => false,
                    ConversationAttention::None => !activity.quiescent,
                },
                background_work: false,
            }
        }
    })
}

/// A terminal Agent's turns, as its Host reads them. A question, approval
/// or dialog keeps its turn going; a turn that failed ended.
fn terminal_turns(epoch: &str, inspection: &HmuxSessionInspection) -> AgentTurns {
    if terminal_exited(inspection) {
        return AgentTurns::Ended;
    }
    let Some(runtime) = &inspection.agent_runtime_state else {
        return AgentTurns::Unknown;
    };
    AgentTurns::Counted {
        epoch: epoch.to_owned(),
        finished: inspection.turn_completed_count().unwrap_or(0),
        working: match runtime.attention {
            AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired => true,
            AgentRuntimeAttention::Error => false,
            AgentRuntimeAttention::None => !inspection.is_agent_quiescent(),
        },
        background_work: inspection.has_background_work(),
    }
}

/// What the route keeps between passes, since this backend started: the
/// count each agent's runtime gave last, once what that reading decided was
/// kept, where the next pass goes on in what waits, and the agents it reads
/// at every pass. A backend that starts has none of it, and takes any turn
/// it can't place as one that ran.
#[derive(Default)]
pub(crate) struct Route {
    counted: BTreeMap<AgentRef, (String, u64)>,
    reply_scanned: bool,
    /// Whether this route withdrew what removed agents left open
    /// ([`super::personal_ops::withdraw_left_open`]).
    removed_swept: bool,
    /// When the next question that waits has its time (#2843).
    next_due_ms: Option<i64>,
    /// The questions whose time came that the rules would not pass.
    passes_refused: BTreeSet<(ResourceId, u64)>,
    replying: BTreeSet<AgentRef>,
    /// Opaque, process-local keys only. No conversation content enters
    /// the log, and a polling pass does not repeat a turn's failure.
    reported_replies: std::collections::VecDeque<[u8; 32]>,
    /// A still-running turn can append more history. Once a read hit
    /// the limit, wait for a new completion or wake before trying again.
    exhausted: BTreeSet<AgentRef>,
    /// The last of the busy agents the last pass took up, while more follow.
    busy_after: Option<AgentRef>,
    /// The last of the waiting deliveries the last pass took up, while more
    /// follow.
    pending_after: Option<DeliveryId>,
    /// The agents that are here and busy: a turn of theirs runs, or is
    /// claimed. Their turn's end is seen at the next pass, wherever the
    /// pages are; one that ended is read only as the pages come to it.
    live: BTreeSet<AgentRef>,
    /// The agents last read as stopped with something waiting for them.
    /// What waits for one of them waits until it runs again (#3407): it is
    /// passed over, and the agent is read for it only when its runtime
    /// changes, as its Resume or Start does, or after the route wakes for
    /// the workspace.
    stopped: BTreeSet<AgentRef>,
    /// The stopped agents whose reply was looked for and isn't there yet:
    /// each stays in `replying`, unread, until it may run again.
    asleep: BTreeSet<AgentRef>,
    /// The route woke for the workspace: the next pass reads the stopped
    /// agents first.
    recheck: bool,
}

/// What a reading does to the count the route keeps, once kept.
enum Count {
    Keep,
    Set(String, u64),
    Forget,
}

impl Route {
    fn reply_failed(
        &mut self,
        agent: &AgentRef,
        count: &Count,
        key: Option<&str>,
        code: &'static str,
    ) {
        use crate::backend_log::{
            event::{Reason, work_step_failed},
            record,
        };
        let mut hash = Sha256::new();
        hash.update(code);
        hash.update([0]);
        hash.update(agent.as_str());
        hash.update([0]);
        if let Some(key) = key {
            hash.update(key);
        } else if let Count::Set(epoch, finished) = count {
            hash.update(epoch);
            hash.update(finished.to_le_bytes());
        }
        let id = hash.finalize().into();
        if self.reported_replies.contains(&id) {
            return;
        }
        if self.reported_replies.len() >= 1024 {
            self.reported_replies.pop_front();
        }
        self.reported_replies.push_back(id);
        record(work_step_failed(
            WorkStep::Route,
            None,
            Reason::of(code),
            None,
        ));
    }

    /// A workspace change is a discovery trigger; timed turn checks are not.
    /// The stopped agents are read again after it.
    pub(crate) fn woken(&mut self) {
        self.exhausted.clear();
        self.reply_scanned = false;
        self.recheck = true;
    }

    /// Takes in whose runtime changed: whether one of them was read as
    /// stopped, so what waits for it may go now. After a resync, the next
    /// pass reads them all first.
    pub(crate) fn runtime_changed(&mut self, changed: &AgentChangeEvent) -> bool {
        match changed {
            // Any of them may run again: the next pass reads them first.
            AgentChangeEvent::Resync => {
                self.recheck = true;
                self.awaits_a_run()
            }
            AgentChangeEvent::Changed(agents) => {
                let before = self.stopped.len() + self.asleep.len();
                let same = |agent: &AgentRef| {
                    !agents
                        .iter()
                        .any(|changed| changed.as_str() == agent.as_str())
                };
                self.stopped.retain(same);
                self.asleep.retain(same);
                self.stopped.len() + self.asleep.len() != before
            }
        }
    }

    /// Whether anything waits for a stopped agent to run again.
    fn awaits_a_run(&self) -> bool {
        !self.stopped.is_empty() || !self.asleep.is_empty()
    }

    pub(crate) async fn discover_replies(
        &mut self,
        opened: &Opened,
        home: &HomeId,
    ) -> Result<bool, PersonalError> {
        if self.reply_scanned {
            return Ok(false);
        }
        self.replying
            .extend(super::personal_replies::discover(opened, home).await?);
        self.reply_scanned = true;
        Ok(true)
    }

    /// The reading of `agent`'s turns the home rules take, and the count to
    /// keep once they kept it; `None` when nothing can be told now.
    fn reading(&self, agent: &AgentRef, turns: AgentTurns) -> Option<(Reading, Count)> {
        let (epoch, finished, working) = match turns {
            AgentTurns::Ended => return Some((Reading::Exited, Count::Forget)),
            AgentTurns::Removed => return Some((Reading::Removed, Count::Forget)),
            AgentTurns::Asleep => return Some((Reading::Waiting { ran: None }, Count::Keep)),
            AgentTurns::Unknown => return None,
            AgentTurns::Counted {
                epoch,
                finished,
                working,
                ..
            } => (epoch, finished, working),
        };
        let reading = if working {
            Reading::Working(turn_id(&epoch, finished + 1))
        } else {
            let ran = self
                .counted
                .get(agent)
                .is_none_or(|(last_epoch, last_finished)| {
                    last_epoch != &epoch || finished > *last_finished
                });
            Reading::Waiting {
                ran: ran.then(|| turn_id(&epoch, finished)),
            }
        };
        Some((reading, Count::Set(epoch, finished)))
    }

    fn keep(&mut self, agent: &AgentRef, count: Count) {
        match count {
            Count::Keep => {}
            Count::Set(epoch, finished) => {
                self.counted.insert(agent.clone(), (epoch, finished));
            }
            Count::Forget => {
                self.counted.remove(agent);
            }
        }
    }
}

/// The turn that finishes as the count `epoch` reaches `finished`, named as
/// the home records it.
fn turn_id(epoch: &str, finished: u64) -> TurnId {
    let digest = digest(&[epoch, &finished.to_string()]);
    TurnId::new(format!("turn-{digest}")).expect("a hex digest is a valid id")
}

pub(super) fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let digest = hash.finalize();
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Runs the route of `workspace` while `backend` lives and hosts it. It
/// passes again soon after it moved something, less often the longer what
/// waits stays as it is, and not at all while nothing waits, until the
/// workspace wakes it or an agent that stopped has its runtime changed.
pub(super) async fn follow(
    backend: Weak<ServiceState>,
    workspace: Arc<PersonalWorkspace>,
    _lock: Arc<super::HostLock>,
) {
    let wake = workspace.route_wake();
    // A stopped agent's Resume or Start commits a change to its runtime,
    // and a Chat agent's relaunched provider records its start in its
    // conversation, however it was relaunched.
    let Some((mut changes, mut conversations)) = backend.upgrade().map(|state| {
        (
            state
                .agent_runtime_changes
                .feed_with_coalesce(Duration::ZERO),
            state.agent_conversations.state_notifications(),
        )
    }) else {
        return;
    };
    let mut conversations_open = true;
    let mut route = Route::default();
    let mut rest = FIRST_REST;
    while !workspace.stopping() {
        let Some(state) = backend.upgrade() else {
            return;
        };
        // Nothing waits in a workspace never founded: founding it wakes this.
        let passed = match workspace.opened_if_kept().await {
            Ok(Some(opened)) => pass(&state, &opened, &mut route, &Runtimes).await,
            Ok(None) => Ok(Passed::default()),
            Err(PersonalError::Closed) => return,
            Err(error) => Err(error),
        };
        drop(state);
        if workspace.stopping() {
            return;
        }
        // How long to wait, and how long after that if nothing moves.
        let (wait, next) = match passed {
            Ok(Passed { moved: true, .. }) => (Some(FIRST_REST), FIRST_REST),
            Ok(Passed { waiting: true, .. }) => (Some(rest), rest * 2),
            Ok(Passed { waiting: false, .. }) => (None, FIRST_REST),
            Err(error) => {
                if !error.is_let_go() {
                    record_work_failed(WorkStep::Route, None, &error);
                }
                (Some(rest), rest * 2)
            }
        };
        rest = next.min(LONGEST_REST);
        let mut deadline = wait.map(|wait| tokio::time::Instant::now() + wait);
        // A question's time comes, also when nothing else moves.
        if let Some(due) = route.next_due_ms.map(when_due) {
            deadline = Some(deadline.map_or(due, |it| it.min(due)));
        }
        let woken = loop {
            let changed = tokio::select! {
                () = rest_until(deadline) => break false,
                () = wake.notified() => break true,
                Ok(changed) = changes.next() => changed,
                notification = conversations.recv(), if conversations_open => match notification {
                    // Only a stopped agent's conversation is looked up.
                    Ok(_) if !route.awaits_a_run() => continue,
                    Ok(notification) => {
                        let Some(state) = backend.upgrade() else {
                            return;
                        };
                        match conversation_change(&state, &notification).await {
                            Some(changed) => changed,
                            None => continue,
                        }
                    }
                    Err(RecvError::Lagged(_)) => AgentChangeEvent::Resync,
                    Err(RecvError::Closed) => {
                        conversations_open = false;
                        continue;
                    }
                },
            };
            // An agent that may run again after it stopped is followed as
            // closely as one something was just given to.
            if route.runtime_changed(&changed) {
                rest = FIRST_REST;
                break false;
            }
        };
        if woken {
            rest = FIRST_REST;
            route.woken();
        }
    }
}

/// The agent whose conversation `notification` changed, when its runtime
/// may have changed with it: its provider started or stopped there.
pub(crate) async fn conversation_change(
    state: &ServiceState,
    notification: &AgentConversationNotificationV1,
) -> Option<AgentChangeEvent> {
    use crate::agent_conversation::AgentConversationNotificationKindV1 as Kind;
    use dure_app::AgentTimelineStore;
    if !notification
        .kinds
        .iter()
        .any(|kind| matches!(kind, Kind::Timeline | Kind::Runtime))
    {
        return None;
    }
    match state
        .store
        .agent_interaction(&notification.interaction_session_id)
        .await
    {
        Ok(binding) => binding.map(|binding| AgentChangeEvent::Changed(vec![binding.agent_id])),
        // Unread, it may be any agent's.
        Err(_) => Some(AgentChangeEvent::Resync),
    }
}

/// When the route passes for a question whose time is `due_ms`: just after
/// it, by the wall clock the workspace keeps time by, and in a minute at
/// most, to read that clock again after the computer slept.
fn when_due(due_ms: i64) -> tokio::time::Instant {
    let now_ms = crate::team::system_clock()();
    let wait = due_ms
        .saturating_sub(now_ms)
        .clamp(0, super::personal_passed::LOOK_AGAIN_MS);
    let wait = u64::try_from(wait).unwrap_or(0);
    tokio::time::Instant::now() + Duration::from_millis(wait.saturating_add(50))
}

/// Sleeps until `deadline`, or for ever without one.
async fn rest_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// How often the files no message carries are looked for: each waits a
/// day, so an hour more is soon enough.
const SWEEP_FILES_EVERY: Duration = Duration::from_secs(60 * 60);

/// Drops, now and then, the files that waited a day for a message to carry
/// them (#2651), while the workspace is hosted here.
pub(super) async fn sweep_files(
    workspace: Weak<PersonalWorkspace>,
    stop: Arc<tokio::sync::Notify>,
    _lock: Arc<super::HostLock>,
) {
    loop {
        tokio::select! {
            () = stop.notified() => return,
            () = tokio::time::sleep(SWEEP_FILES_EVERY) => {}
        }
        let Some(workspace) = workspace.upgrade() else {
            return;
        };
        match workspace.opened_if_kept().await {
            Ok(Some(opened)) => {
                let Ok(_sweep) = opened.begin_work() else {
                    return;
                };
                if let Err(error) = opened.sweep_files().await
                    && !error.is_let_go()
                {
                    record_work_failed(WorkStep::SweepFiles, None, &error);
                }
            }
            Ok(None) => {}
            Err(PersonalError::Closed) => return,
            Err(error) => {
                record_work_failed(WorkStep::SweepFiles, None, &error);
            }
        }
    }
}

/// What one pass came to.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Passed {
    /// Something was handed on or kept.
    pub(crate) moved: bool,
    /// Something still waits for an agent's turn.
    pub(crate) waiting: bool,
}

/// One pass: each agent something may wait for is read and its record
/// brought in step, then each waiting delivery is decided. A pass takes up a
/// page of the busy agents, one of the waiting deliveries, and the agents
/// it reads at every pass; the next goes on past the pages, so what can't
/// move now holds up nothing behind it. A delivery is decided only for an
/// agent read in this pass: one whose turns can't be told now waits, one that
/// stopped waits until it runs again, and one that was removed is no longer
/// here to take it.
///
/// What the rules refuse for one item is said and passed over; the store
/// failing ends the pass.
pub(crate) async fn pass(
    state: &ServiceState,
    opened: &Opened,
    route: &mut Route,
    reader: &dyn TurnReader,
) -> Result<Passed, PersonalError> {
    let home = HomeId::new(state.scope_id.as_str())
        .map_err(|_| PersonalError::Unavailable("this backend has no home id".to_string()))?;
    route.discover_replies(opened, &home).await?;
    // Once as hosting begins; a failure is tried again when it next begins.
    if !std::mem::replace(&mut route.removed_swept, true)
        && let Err(error) = super::personal_ops::withdraw_left_open(state, opened, &home).await
    {
        record_work_failed(WorkStep::WithdrawQuestions, None, &error);
    }
    // After a wake, an agent that runs again without a word of it gets what
    // waits for it in this pass, ahead of the page it would fill.
    if std::mem::take(&mut route.recheck) {
        for agent in &route.stopped | &route.asleep {
            let Ok(agent_id) = AgentIdV1::new(agent.as_str()) else {
                continue;
            };
            // One whose runtime can't be told now stays passed over.
            if !matches!(
                reader.read(state, &agent_id).await,
                AgentTurns::Ended | AgentTurns::Unknown
            ) {
                route.stopped.remove(&agent);
                route.asleep.remove(&agent);
            }
        }
    }
    // A pass that goes on past a page has not seen what waits before it:
    // only one from the start may let the route rest. Not so for the busy
    // agents: one that stopped keeps its claim, and would keep it awake.
    let past_a_page = route.pending_after.is_some();
    let pending = opened
        .pending(
            &home,
            route.pending_after.clone(),
            PASS_LIMIT,
            route.stopped.clone(),
        )
        .await?;
    let busy = opened.busy(route.busy_after.clone(), PASS_LIMIT).await?;
    // Where the next pass goes on: past a full page, or from the start.
    let pending_after = (pending.len() == PASS_LIMIT)
        .then(|| pending.last().map(|(delivery, _)| delivery.clone()))
        .flatten();
    let busy_after = (busy.len() == PASS_LIMIT)
        .then(|| busy.last().cloned())
        .flatten();
    let waited_for: BTreeSet<AgentRef> = pending.iter().map(|(_, agent)| agent.clone()).collect();
    let mut agents: BTreeSet<AgentRef> = busy.into_iter().collect();
    agents.extend(route.live.iter().cloned());
    agents.extend(route.replying.difference(&route.asleep).cloned());
    agents.extend(pending.iter().map(|(_, agent)| agent.clone()));
    let mut passed = Passed::default();
    // Each agent read in this pass, and whether it is still here.
    let mut read = BTreeMap::new();
    for agent in &agents {
        let Ok(agent_id) = AgentIdV1::new(agent.as_str()) else {
            continue;
        };
        let turns = reader.read(state, &agent_id).await;
        let has_background_work = matches!(
            turns,
            AgentTurns::Counted {
                background_work: true,
                ..
            }
        );
        let Some((reading, count)) = route.reading(agent, turns) else {
            passed.waiting = true;
            continue;
        };
        let here = !matches!(reading, Reading::Exited | Reading::Removed);
        // Only what the reply comes to in this pass lets it sleep.
        route.asleep.remove(agent);
        if matches!(reading, Reading::Exited) {
            if waited_for.contains(agent) {
                route.stopped.insert(agent.clone());
            }
        } else if route.stopped.remove(agent) {
            // What waits for it was passed over in this pass: the next
            // one takes it.
            passed.waiting = true;
        }
        let may_have_finished = matches!(&count, Count::Set(_, finished) if *finished > 0)
            || has_background_work
            || matches!(&reading, Reading::Exited | Reading::Waiting { .. });
        let working = matches!(reading, Reading::Working(_));
        let unchanged = working
            && route.exhausted.contains(agent)
            && matches!((&count, route.counted.get(agent)), (Count::Set(epoch, n), Some((old, last))) if old == epoch && last == n);
        if !unchanged && (may_have_finished || working && route.replying.contains(agent)) {
            route.exhausted.remove(agent);
            match super::personal_replies::finish(
                state,
                opened,
                &home,
                &agent_id,
                may_have_finished,
            )
            .await
            {
                Ok(finished) => {
                    if finished.missing && !working && !matches!(count, Count::Set(_, 0)) {
                        route.reply_failed(agent, &count, None, "reply_unreadable");
                    }
                    if finished.limited {
                        route.reply_failed(agent, &count, None, "reply_history_limit");
                    }
                    for key in &finished.expired {
                        route.reply_failed(agent, &count, Some(key), "reply_expired");
                    }
                    for key in &finished.skipped {
                        route.reply_failed(agent, &count, Some(key), "reply_skipped");
                    }
                    passed.moved |= finished.posted;
                    passed.waiting |= finished.reading;
                    if finished.unanswered
                        && !finished.posted
                        && matches!(&reading, Reading::Waiting { .. })
                    {
                        match super::personal_nudges::give(state, opened, &home, &agent_id).await {
                            Ok(sent) => passed.moved |= sent,
                            Err(_) => passed.waiting = true,
                        }
                    }
                    let exhausted = finished.limited || !finished.expired.is_empty();
                    if working && exhausted && !finished.waiting {
                        route.exhausted.insert(agent.clone());
                    }
                    if finished.waiting || working && exhausted {
                        route.replying.insert(agent.clone());
                        // Held notes have no pending delivery to rediscover
                        // on Resume. Keep the reply, asleep until then.
                        if !finished.posted
                            && !finished.reading
                            && matches!(reading, Reading::Exited)
                        {
                            route.asleep.insert(agent.clone());
                        }
                    } else {
                        route.replying.remove(agent);
                    }
                }
                Err(failure) => {
                    let (key, code) = match &failure {
                        Failure::Unreadable => (None, "reply_unreadable"),
                        Failure::Post(key) => (Some(key.as_str()), "reply_post_failed"),
                    };
                    if !working || matches!(failure, Failure::Post(_)) {
                        route.reply_failed(agent, &count, key, code);
                    }
                    // Retry the reply without holding new input behind
                    // a temporarily unavailable completed-turn history.
                    passed.waiting = true;
                    route.replying.insert(agent.clone());
                }
            }
        }
        if matches!(&reading, Reading::Removed) {
            route.replying.remove(agent);
        }
        read.insert(agent.clone(), here);
        let present = present(state, agent, here).await?;
        let planned = opened
            .plan_turn(&home, agent.clone(), reading, present)
            .await;
        let busy_after_it = planned.as_ref().is_ok_and(|planned| planned.busy);
        let busy = match handed(state, opened, &home, planned).await? {
            Handed::Kept => {
                passed.moved = true;
                route.keep(agent, count);
                busy_after_it
            }
            Handed::Nothing => {
                route.keep(agent, count);
                busy_after_it
            }
            // The turn that ended is on record: only the next one ends the
            // claim of what was kept.
            Handed::Part => {
                passed.moved = true;
                passed.waiting = true;
                route.keep(agent, count);
                true
            }
            // Its record is as it was: read it again at the next pass.
            Handed::Not => {
                passed.waiting = true;
                true
            }
        };
        if here && busy {
            route.live.insert(agent.clone());
        } else if route.live.remove(agent) {
            // Its turn on what it was given ended, or the agent did. The
            // Work list reads again whether it has the person's message.
            state.phone_hub.personal_progress.invalidate();
        }
    }
    for (delivery, agent) in pending {
        let Some(&here) = read.get(&agent) else {
            continue;
        };
        // It waits, unread, for its agent to run again.
        if route.stopped.contains(&agent) {
            continue;
        }
        let present = present(state, &agent, here).await?;
        let planned = opened.plan_delivery(&home, delivery, present).await;
        // What it took claims the agent's next turn.
        let busy = planned.as_ref().is_ok_and(|planned| planned.busy);
        match handed(state, opened, &home, planned).await? {
            Handed::Kept => {
                passed.moved = true;
                if busy {
                    route.live.insert(agent);
                }
            }
            Handed::Nothing => {}
            Handed::Part | Handed::Not => passed.waiting = true,
        }
    }
    route.busy_after = busy_after;
    route.pending_after = pending_after;
    // An agent that ended reads nothing of what still claims its turn, and
    // is waited for only as the pages come to it.
    passed.waiting |= past_a_page
        || !route.live.is_empty()
        || !route.replying.is_subset(&route.asleep)
        || route.busy_after.is_some()
        || route.pending_after.is_some();
    // The questions whose time came pass; the route wakes for the next.
    let refused = &mut route.passes_refused;
    let passing =
        super::personal_passed::pass_due(state, opened, &home, PASS_LIMIT, refused).await?;
    passed.moved |= passing.moved;
    route.next_due_ms = passing.next_ms;
    Ok(passed)
}

/// The agent, when this backend runs it and it is `here` to take what is
/// given it.
async fn present(
    state: &ServiceState,
    agent: &AgentRef,
    here: bool,
) -> Result<BTreeSet<AgentRef>, PersonalError> {
    if !here {
        return Ok(BTreeSet::new());
    }
    let runs = super::personal_ops::here(state, agent)
        .await
        .map_err(|error| PersonalError::Unavailable(error.code))?;
    Ok(runs.then(|| agent.clone()).into_iter().collect())
}

/// What became of one planned decision.
enum Handed {
    /// Something was handed on, or kept.
    Kept,
    /// There was nothing to hand on or keep.
    Nothing,
    /// Some of it was handed on and kept. The next pass retries the rest.
    Part,
    /// A handoff or the decision failed. The next pass decides it again.
    Not,
}

/// Hands on what one decision gives, and keeps it, unless planning it was
/// refused. Only the store failing is an error.
async fn handed(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    planned: Result<Planned, PersonalError>,
) -> Result<Handed, PersonalError> {
    match planned {
        Ok(planned) if planned.is_empty() => Ok(Handed::Nothing),
        Ok(planned) => hand_on(state, opened, home, planned).await,
        Err(error @ PersonalError::Unavailable(_)) => {
            record_work_failed(WorkStep::Decide, None, &error);
            Ok(Handed::Not)
        }
        Err(error) => Err(error),
    }
}

/// Hands on what goes to inboxes, then keeps the rest of the decision.
/// If one fails, settle earlier releases before retrying the rest.
async fn hand_on(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    mut planned: Planned,
) -> Result<Handed, PersonalError> {
    if planned.is_empty() {
        return Ok(Handed::Nothing);
    }
    let _decision = opened.begin_work()?;
    {
        let _handoff = opened.handoff.lock().await;
        if !current(state, opened, &planned).await? {
            return Ok(Handed::Not);
        }
    }
    for index in 0..planned.inbox.len() {
        let given = give(state, opened, &planned.inbox[index], &mut planned.at_home).await;
        if let Err(error) = given {
            if Away::of(&error).is_none() {
                let agent = AgentIdV1::new(planned.inbox[index].item.agent.as_str()).ok();
                record_work_failed(WorkStep::HandOn, agent.as_ref(), &error);
            }
            let _handoff = opened.handoff.lock().await;
            let mut confirmed = planned.confirmed_releases();
            withdraw_revised(state, opened, &mut confirmed, index + 1).await?;
            if !confirmed.keeps() {
                return Ok(Handed::Not);
            }
            opened.keep(home, confirmed).await?;
            return Ok(Handed::Part);
        }
    }
    let _handoff = opened.handoff.lock().await;
    let count = planned.inbox.len();
    withdraw_revised(state, opened, &mut planned, count).await?;
    if !planned.keeps() {
        return Ok(Handed::Not);
    }
    opened.keep(home, planned).await?;
    Ok(Handed::Kept)
}

/// If a message was edited or deleted while its delivery was being handed on,
/// withdraw any non-retraction input that landed in the queue and drop that
/// delivery from the settlement plan. Never withdraw a retraction notice.
async fn withdraw_revised(
    state: &ServiceState,
    opened: &Opened,
    planned: &mut Planned,
    count: usize,
) -> Result<(), PersonalError> {
    let mut dropped = Vec::new();
    for mention in &planned.inbox[..count] {
        if mention.delivery.retracted() {
            continue;
        }
        let (conversation, seq) = (mention.item.conversation.clone(), mention.seq);
        let stands = opened.message_stands(conversation.clone(), seq).await;
        let gone = !stands.unwrap_or(true);
        let revised = if gone {
            super::personal_delivery::deleted(state, opened, conversation, seq).await;
            true
        } else {
            !opened.current_delivery(&mention.delivery).await?
        };
        if revised && let Ok(agent) = AgentIdV1::new(mention.delivery.agent.as_str()) {
            let ids = mention_ids(&opened.organization, &mention.delivery.id);
            let _ = crate::agent_inbox::withdraw_all(state, &agent, &ids, gone).await;
            if matches!(
                crate::agent_inbox::queued_input(state, &agent, &ids, false).await,
                Ok(Some(crate::agent_inbox::Handed::Withdrawn))
            ) {
                dropped.push(mention.delivery.id.clone());
            }
        }
    }
    for id in &dropped {
        planned.drop_delivery(id);
    }
    Ok(())
}

/// A crash after the inbox accepted input but before settlement leaves
/// the host pointing at a used idempotency key. Finish that handoff before
/// the author changes the message, without submitting the old input again.
pub(super) async fn recover_handoff(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    conversation: &ResourceId,
    seq: u64,
) -> Result<Option<dure_team::conversation::Delivery>, PersonalError> {
    use super::personal_delivery::{HandedTo, handed_to};
    let mut launched = None;
    use dure_team::conversation::DeliveryState;
    for delivery in opened
        .message_deliveries(conversation.clone(), vec![seq])
        .await?
    {
        if delivery.sender.author != opened.person {
            continue;
        }
        if delivery.state == DeliveryState::Held
            && crate::agent_start::is_note_delivery(&delivery.id)
        {
            // A launched Run owns its immutable initial prompt outside the
            // home queue. A change must follow it on the ordinary route.
            let agent = AgentIdV1::new(delivery.agent.as_str())
                .map_err(|e| PersonalError::Unavailable(e.to_string()))?;
            if crate::agent_start::start_note(state, &agent, &delivery.id)
                .await
                .is_some()
            {
                launched = Some(delivery);
            }
            continue;
        }
        if delivery.state != DeliveryState::Pending {
            continue;
        }
        // A terminal without an inbox can have received the words before
        // the backend stopped. Its durable typing attempt is the evidence.
        let interrupted = !opened
            .still_unconfirmed(vec![delivery.clone()])
            .await?
            .0
            .is_empty();
        let agent = AgentIdV1::new(delivery.agent.as_str())
            .map_err(|error| PersonalError::Unavailable(error.to_string()))?;
        if interrupted
            || !matches!(
                handed_to(state, opened, &agent, &delivery)
                    .await
                    .map_err(|e| PersonalError::Unavailable(e.message))?,
                HandedTo::Terminal
            )
        {
            let plan = opened
                .plan_delivery(home, delivery.id, [delivery.agent].into())
                .await?;
            opened.keep(home, plan).await?;
        }
    }
    Ok(launched)
}

/// Plans are snapshots. If the author won the race, leave settlement to
/// the next plan. Check a whole release before handing on any part of it.
async fn current(
    state: &ServiceState,
    opened: &Opened,
    planned: &Planned,
) -> Result<bool, PersonalError> {
    for mention in &planned.inbox {
        let delivery = &mention.delivery;
        if !opened.current_delivery(delivery).await? {
            return Ok(false);
        }
        if delivery.retracted() {
            // The home can have taken the input while Chat still queues it.
            // Leave that queue to its owner and wait for the handoff.
            use crate::agent_inbox::Handed;
            match super::personal_delivery::retracted_chat_input(state, opened, delivery)
                .await
                .map_err(|error| PersonalError::Unavailable(error.message))?
            {
                Some(Handed::Waits) => return Ok(false),
                Some(Handed::Withdrawn) => {
                    // Skip just this input. An earlier version may have reached
                    // the agent. The next plan checks its own queue receipt.
                    opened.unqueue(delivery.clone()).await?;
                    return Ok(false);
                }
                Some(Handed::Taken) | None => {}
            }
        } else if withdraw_previous(state, opened, delivery).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A home may have accepted a delivery whose input still waits at its
/// destination. Cancel that copy by its exact ID before dispatching another.
/// Run at edit time and again during recovery before giving the new words.
pub(super) async fn withdraw_previous(
    state: &ServiceState,
    opened: &Opened,
    delivery: &dure_team::conversation::Delivery,
) -> Result<bool, PersonalError> {
    let Some(previous) = delivery
        .update
        .as_ref()
        .and_then(|update| update.previous.as_ref())
    else {
        return Ok(false);
    };
    if delivery.retracted()
        || delivery.state != dure_team::conversation::DeliveryState::Pending
        || delivery.sender.author != opened.person
    {
        return Ok(false);
    }
    let ids = mention_ids(&opened.organization, previous);
    let agent = AgentIdV1::new(delivery.agent.as_str())
        .map_err(|e| PersonalError::Unavailable(e.to_string()))?;
    if withdraw_waiting(state, &agent, &ids).await? {
        opened.unqueue(delivery.clone()).await?;
        return Ok(true);
    }
    Ok(false)
}

async fn withdraw_waiting(
    state: &ServiceState,
    agent: &AgentIdV1,
    ids: &InboxMessageIds,
) -> Result<bool, PersonalError> {
    use crate::agent_inbox::{self, Handed};
    let result = match agent_inbox::queued_input(state, agent, ids, false).await {
        Ok(Some(Handed::Withdrawn)) => Ok(true),
        Ok(Some(Handed::Waits)) => match agent_inbox::withdraw(state, agent, ids).await {
            Ok(outcome) => Ok(outcome != Some(Handed::Taken)),
            Err(error) => {
                // A simultaneous queue drain can win the claim.
                match agent_inbox::queued_input(state, agent, ids, false).await {
                    Ok(Some(Handed::Taken)) => Ok(false),
                    Ok(Some(Handed::Withdrawn)) => Ok(true),
                    Err(error) => Err(error),
                    _ => Err(error),
                }
            }
        },
        Ok(_) => Ok(false),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => Ok(false),
        other => other.map_err(|e| PersonalError::Unavailable(e.message)),
    }
}

/// Hands on what one decision gives and keeps none of it: a backend that
/// stops right after it handed on.
#[cfg(test)]
pub(crate) async fn hand_only(state: &ServiceState, opened: &Opened, planned: &Planned) {
    let _handoff = opened.handoff.lock().await;
    if !current(state, opened, planned).await.unwrap() {
        return;
    }
    for mention in &planned.inbox {
        give(state, opened, mention, &mut Vec::new())
            .await
            .expect("handed on");
    }
}

/// Whether `inbox`'s agent receives automatic Work final-response return when
/// it completes a turn that took a person's direct message.
pub(super) fn supports_automatic_reply(inbox: &AgentInbox) -> bool {
    match inbox {
        AgentInbox::Conversation(_) => true,
        AgentInbox::Session(session) | AgentInbox::Terminal(session) => {
            crate::agent_final_response::turn::native_provider_supports_auto_reply(
                session.provider_id.as_str(),
            )
        }
        AgentInbox::Resting(resting) => {
            crate::agent_final_response::turn::native_provider_supports_auto_reply(
                resting.provider_id.as_str(),
            )
        }
    }
}

/// Work's receipt for a terminal without an inbox. Only the final Host
/// call can put the words on their way. A crash from then on leaves the
/// notice in place, as does a lost receipt or a failed settlement.
pub(crate) struct Typing<'a> {
    opened: &'a Opened,
    mention: &'a Mention,
    at_home: &'a mut Vec<HomeChange>,
}

impl Typing<'_> {
    pub(crate) async fn record(&self, unconfirmed: bool) -> Result<(), BackendDispatchError> {
        self.opened
            .keep_at_home(vec![self.mention.typing(unconfirmed)])
            .await
            .map_err(super::personal_ops::personal_error)
    }

    /// What a later answer about this attempt settles.
    pub(crate) fn attempt(&self) -> TypingAttempt {
        TypingAttempt(self.mention.item.delivery.clone())
    }

    /// Clear the notice in the same transaction as Taken. Clearing it
    /// earlier would let a restart replay a confirmed write.
    pub(crate) fn confirmed(self) {
        self.at_home.push(self.mention.typing(false));
    }
}

/// An attempt to type a Work message that its agent's Host still holds.
pub(crate) struct TypingAttempt(DeliveryId);

impl TypingAttempt {
    /// The agent got it: takes the stored attempt off the message, so that a
    /// backend started later doesn't take it for one nobody knows the result
    /// of. The route keeps the delivery right after it handed it on, and only
    /// then may the attempt go ([`Typing::confirmed`]).
    pub(crate) async fn arrived(self, state: &ServiceState) {
        const TRIES: usize = 20;
        for _ in 0..TRIES {
            if let Ok((opened, _)) = super::personal_ops::opened(state, None).await
                && let Ok(true) = opened.typing_arrived(self.0.clone()).await
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

/// Gives one mention to its agent's inbox.
async fn give(
    state: &ServiceState,
    opened: &Opened,
    mention: &Mention,
    at_home: &mut Vec<HomeChange>,
) -> Result<(), BackendDispatchError> {
    let agent_id = AgentIdV1::new(mention.item.agent.as_str())
        .map_err(|_| BackendDispatchError::from("team_route_agent_invalid"))?;
    let recipient = ChildParent::Agent {
        agent_id,
        session: None,
    };
    let Some(inbox) = AgentInbox::waking(state, &recipient).await? else {
        return Err(BackendDispatchError::from("team_route_agent_gone"));
    };
    let author = match &mention.by_agent {
        Some(agent) => Author::Agent(agent_name(state, agent).await),
        None if mention.item.sender.author == opened.person => Author::Person,
        None => Author::Other(mention.item.sender.author.as_str().to_owned()),
    };
    // Only a Session's inbox keeps the sender for its agent to read.
    let sender_read = match &inbox {
        AgentInbox::Session(_) => true,
        AgentInbox::Resting(resting) => resting.has_inbox,
        AgentInbox::Terminal(_) | AgentInbox::Conversation(_) => false,
    };
    let auto_reply = supports_automatic_reply(&inbox);
    let files = received(opened, mention).await.map_err(|error| {
        BackendDispatchError::from(format!("team_route_files_not_received: {error}"))
    })?;
    let message = message(opened, mention, &author, sender_read, auto_reply, &files);
    let typing = Typing {
        opened,
        mention,
        at_home,
    };
    inbox
        .deliver_with(
            state,
            message,
            false,
            Some(crate::agent_inbox::Typing::Work(typing)),
            None,
        )
        .await
}

/// A file a mention's message carries, as its agent is given it.
enum Given {
    /// Its path on this computer.
    At(PathBuf),
    /// Its name: it could not be put here.
    NotPut(String),
}

/// The files a mention's message carries, put where its agent opens them.
/// One that can't be put there holds back neither its words nor the
/// mentions after it: the agent is told so.
async fn received(opened: &Opened, mention: &Mention) -> Result<Vec<Given>, PersonalError> {
    let item = &mention.item;
    let files = opened
        .files_of(item.conversation.clone(), mention.seq)
        .await?;
    let mut given = Vec::with_capacity(files.len());
    for file in &files {
        given.push(match opened.receive(file).await {
            Ok(path) => Given::At(path),
            Err(error) => {
                let agent = AgentIdV1::new(item.agent.as_str()).ok();
                record_work_failed(WorkStep::PutFile, agent.as_ref(), &error);
                Given::NotPut(file.name.clone())
            }
        });
    }
    Ok(given)
}

/// Who wrote a mention, as its agent is told.
enum Author {
    /// The person this backend runs for, or a process of theirs that named
    /// no agent.
    Person,
    /// An agent of this backend, by its name.
    Agent(String),
    /// Anyone else, by their id in the workspace.
    Other(String),
}

async fn agent_name(state: &ServiceState, agent: &AgentRef) -> String {
    let named = match AgentIdV1::new(agent.as_str()) {
        Ok(agent_id) => state.store.agent(&agent_id).await.ok().flatten(),
        Err(_) => None,
    };
    named.map_or_else(|| agent.as_str().to_owned(), |record| record.display_name)
}

/// `text` on one line, without what could steer a terminal.
fn words(text: &str) -> String {
    text.chars().filter(|char| !char.is_control()).collect()
}

/// `text` as it stands in a code span.
fn code(text: &str) -> String {
    words(text).replace('`', "'")
}

pub(crate) const WORK_INPUT_PREFIX: &str = "team-mention-";

/// The IDs the Message of one delivery takes, in either kind of inbox.
pub(crate) fn mention_ids(organization: &OrgId, delivery: &DeliveryId) -> InboxMessageIds {
    let key = digest(&[organization.as_str(), delivery.as_str()]);
    InboxMessageIds {
        interaction_id: format!("message.team-mention.{key}"),
        input_id: format!("{WORK_INPUT_PREFIX}{key}"),
    }
}

/// The Message a mention is: where it was written, how to answer there, and
/// its text, quoted, under the beginning of the message it answers when it
/// says which. Its IDs are its delivery's. Views take what is written around
/// the person's text away again, so a change of its form goes to both
/// readers (`dure_app::work_message_preview` names the other).
fn message(
    opened: &Opened,
    mention: &Mention,
    author: &Author,
    sender_read: bool,
    auto_reply: bool,
    files: &[Given],
) -> InboxMessage {
    let item = &mention.item;
    let (organization, conversation, delivery) = (
        opened.organization.as_str(),
        item.conversation.as_str(),
        item.delivery.as_str(),
    );
    let place = mention.channel.as_deref().map_or_else(
        || "a direct conversation".to_owned(),
        |name| format!("#{}", words(name)),
    );
    let who = match author {
        Author::Person => "The user".to_owned(),
        Author::Agent(name) => format!("Agent {}", words(name)),
        Author::Other(id) => words(id),
    };
    let title = format!("{who} wrote to you in {place}");
    // A name is its writer's: in Dure's own words it is code, never text.
    let (where_, by) = (
        mention.channel.as_deref().map_or_else(
            || "a direct conversation".to_owned(),
            |name| format!("`#{}`", code(name)),
        ),
        match author {
            Author::Person => "The user".to_owned(),
            Author::Agent(name) => format!("Agent `{}`", code(name)),
            Author::Other(id) => format!("`{}`", code(id)),
        },
    );
    let known = if sender_read {
        " Dure marks a mention by this Message's sender `origin`, never by its label, which any \
         sender can write."
    } else {
        ""
    };
    // A direct conversation is read as one line of messages, by the app and
    // the phone alike: an answer there is a plain post, never a thread
    // reply. One to the user is what `dure notify` keeps there (#2651).
    let answer = match (&mention.channel, author) {
        (Some(_), _) => format!(
            "To read it with its thread, run `dure channel read {conversation} {seq}`. To reply \
             in its thread, run `dure channel post {conversation} --reply-to {thread} -- <text>`.",
            seq = mention.seq,
            thread = item.thread,
        ),
        // The person waits on the answer and sees nothing until it comes
        // (#2967): a long one first says what it checks.
        (None, Author::Person) => format!(
            "The person is waiting for your answer. {}",
            how_to_answer(auto_reply)
        ),
        (None, _) => format!("To answer, run `dure channel post {conversation} -- <text>`."),
    };
    // One that says which message it answers may answer a question of the
    // agent's, on its card or in words: nothing here says it answers none,
    // also where that message can't be quoted.
    let claim = match mention.answers {
        Some(_) => "It approves nothing.",
        None => "It answers no question you asked and approves nothing.",
    };
    let mut markdown = format!(
        "{by} wrote to you in {where_} of the user's personal workspace (message {seq}).{known} \
         {answer} {claim}\n\n",
        seq = mention.seq,
    );
    if let Some(answered) = &mention.answers
        && let Some(quoted) = &answered.words
    {
        let whose = match answered.by {
            AnsweredBy::Reader => "your ",
            AnsweredBy::Writer => "their own ",
            AnsweredBy::Other => "",
        };
        let quoted = words(quoted);
        markdown.push_str(&format!("In reply to {whose}\"{quoted}\":\n"));
    }
    crate::client_link::quote(&mut markdown, &item.body);
    // The files it carries, where they were put for it on this computer.
    if !files.is_empty() {
        markdown.push_str("\nFiles sent with it, on this computer:\n\n");
        for file in files {
            let line = match file {
                Given::At(path) => words(&path.to_string_lossy()),
                Given::NotPut(name) => {
                    format!("{}: it could not be put on this computer", words(name))
                }
            };
            markdown.push_str(&format!("- {line}\n"));
        }
    }
    let origin = ChannelOrigin {
        organization: organization.to_owned(),
        conversation: conversation.to_owned(),
        seq: mention.seq,
        thread: item.thread,
        delivery: delivery.to_owned(),
        by_owner: item.by_owner,
    };
    InboxMessage {
        ids: mention_ids(&opened.organization, &item.delivery),
        title,
        markdown,
        from: Some(InteractionSender::from_origin(SenderOrigin::Channel(
            origin,
        ))),
        // What the person wrote is theirs, as their typing is: it lifts a
        // pause of theirs. An agent's post is not.
        hearing: if matches!(author, Author::Person) && item.by_owner {
            Hearing::PersonsTurn
        } else {
            Hearing::OwnTurn
        },
        chat_notice: None,
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_failures_are_deduplicated_by_turn_and_code() {
        let mut route = Route::default();
        let agent = AgentRef::new("agent").unwrap();
        let _ = crate::backend_log::take_recorded();
        for _ in 0..2 {
            route.reply_failed(&agent, &Count::Keep, Some("turn"), "reply_skipped");
            route.reply_failed(&agent, &Count::Keep, Some("turn"), "reply_post_failed");
        }
        assert_eq!(crate::backend_log::take_recorded().len(), 2);
    }

    /// The route rests until just after a question's time, and a minute at
    /// most, so that a computer that slept reads the wall clock again (#2843).
    #[test]
    fn the_route_rests_until_a_question_s_time_and_a_minute_at_most() {
        let now = crate::team::system_clock()();
        let rest =
            |due_ms: i64| when_due(due_ms).saturating_duration_since(tokio::time::Instant::now());
        assert!(rest(now - 5_000) <= Duration::from_millis(50));
        let soon = rest(now + 2_000);
        let (least, most) = (Duration::from_millis(1_800), Duration::from_millis(2_050));
        assert!(soon > least && soon <= most, "{soon:?}");
        let later = rest(now + 3_600_000);
        let (least, most) = (Duration::from_millis(59_000), Duration::from_millis(60_050));
        assert!(later > least && later <= most, "{later:?}");
    }
}
