//! Tells a Run’s current parent what became of it. When a child
//! finishes a turn and waits, needs input or approval, exits or is stopped,
//! its parent hears once. A stop at rest after a turn the parent already
//! heard stays in the Run and the parent's waits without a second notice, and
//! one under a policy that reports no turns is held back with them
//! ([`stops`]). A terminal parent's exact Session receives one durable
//! Message through the same path as `dure send --track`, and is woken to read
//! it ([`crate::agent_inbox`]). Several children that end close together for a
//! terminal parent are gathered into one Message ([`endings`]). A Chat parent
//! receives the same text in its
//! conversation: a running turn takes it at the provider's next step, and
//! otherwise it waits in the parent's queue in one notice for all its
//! children, each child with its newest outcome
//! ([`crate::child_result_notices`]).
//!
//! The default parent link is the Run's recorded request: the exact Session that
//! started it, or the Agent, which is reached on the runtime it runs on now.
//! A Session stands for the one Agent recorded on it, since an account switch
//! or a rehost moves that Agent to another one.
//! A Run that records both reaches the Agent; the Session is where it reaches
//! an Agent whose runtime this backend doesn't manage.
//! A restarted control plane never sends an outcome again: a terminal
//! parent's Message has a stable ID per outcome and parent, and a Chat
//! parent's notice records what its parent heard.
//!
//! The Run's policy ([`crate::child_result_policy`]) decides which outcomes
//! the parent hears about. A Message is short: what happened, the pull
//! requests the child named and the first paragraph of its answer, with the
//! command that prints the whole answer.
//!
//! A child is observed on whichever runtime it runs on now: a terminal child
//! through its Host, a chat child through its committed conversation. A chat
//! conversation is read again only after it changed, so an idle chat child
//! costs no reads. A turn a chat child finished while work its provider
//! started still runs is no outcome yet, as background work on a Host keeps a
//! terminal child's turn from being one (#2723). Nothing in the conversation
//! announces when that work ends, so such a child is read again each pass
//! until it does. A terminal child's Host is inspected again only after the
//! Host pass read it showing another outcome or could not read it
//! ([`host_reads`]), so a child costs no Hmux process of its own while the
//! pass reads the same outcome.
//!
//! A child stopped at its provider's limit may go on by itself within
//! moments, on another account, so its lead hears of the stop once account
//! recovery settled what it does, and of when the limit resets
//! ([`crate::limit_stop`]).
//!
//! A lead that can't receive now pauses its children's results. Only open
//! unread requests are checked until [`crate::agent_runtime_changes`]
//! announces a change. A lead that rests in its terminal can receive:
//! a result starts it (#3928), after the reset when its account is at a limit. They are never given up for it. A
//! person or another agent may bring the lead back at any time. A child with
//! a notice that still waits in the lead's queue is read on, so one that is
//! out of date is withdrawn before the lead takes it.
//!
//! A parent that asks where its children stand (`agent_spawn.children`) is
//! answered from the same reading ([`settlement`]), so waiting for a child
//! and being told about it follow one rule.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentSpawnJournalReceiptV1, AgentSpawnParentClientV1,
    AgentSpawnParentV1, AgentSpawnPreviewRequestV1, AgentTimelinePageV1,
    CLIENT_OUTBOX_MAX_CHILD_RESPONSE_BYTES_V1, ChildOutcomeV1, ChildResultNoticeV1,
    ChildResultNotifyV1, ClientOutboxChildOutcomeV1, ClientOutboxContentV1, ClientOutboxSenderV1,
    ClientOutboxStateV1, OperationIdV1, client_outbox_child_response,
};
use hmux_session_protocol::AgentInputReason;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::{self, error::TryRecvError};
use tokio::time::{Duration, Instant, MissedTickBehavior};

use crate::agent_change_feed::{AgentChangeEvent, AgentChangeFeed};
use crate::agent_conversation::{
    AgentConversationNotificationKindV1, AgentConversationNotificationV1,
};
use crate::agent_conversation_outcome::{
    ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS, client_exit_before_queued_turn,
    completed_turn_behind, latest_turn_completed, read_tail,
};
use crate::agent_final_response::{
    AgentInterface, AnswerSource, chat_answer, cut, inspect_terminal, terminal_source,
};
use crate::agent_inbox::{
    AgentInbox, Away, Hearing, InboxMessage, InboxMessageIds, Resting, Typing,
};
use crate::agent_recovery::passing_fault;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::agent_runtime_transition_apply::deferred::{MessageWake, message_wake};
use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::agent_spawn_parents::session_lead;
use crate::child_result_notices::{NoticeOutcome, NoticeUpdate};
#[path = "../../../../hmux/crates/hmux-cli/src/first_prompt_words.rs"]
mod first_prompt_words;
use crate::first_prompt::FirstPrompt;
use crate::hmux_session_inspection::{AgentRuntimeAttention, HmuxSessionInspection};
use crate::limit_stop::{LimitRecovery, LimitStop, limit_stop};
use crate::managed_structured_runtime::cloud;
use crate::run_links::{ChildRuntime, LinkedParent, child_runtime, terminal_exited};
use crate::runtime_login_failures::{PersonWait, WaitsFor};
use crate::session_chat_runtime::BACKGROUND_WORK_READ;
use crate::structured_provider_runtime::ProviderWork;
use crate::{BackendDispatchError, ServiceState, now_ms};
use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

mod endings;
mod host_reads;
mod requests;
mod transfers;
#[cfg(test)]
pub(crate) use endings::{FAIL_BATCH_DELIVERY, STOP_AFTER_BATCH_OPEN};
#[cfg(test)]
pub(crate) use requests::{FAIL_REQUEST_READ, REQUEST_READS};
mod stops;
use endings::{EndingWindows, TerminalEnding, TerminalEndingBatch, TerminalParentKey};
pub(crate) use host_reads::ChildHosts;
use host_reads::Due;
pub(crate) use requests::awaiting_first_pass;
pub(crate) use stops::{resting_chat, resting_terminal};

const TICK: Duration = Duration::from_secs(5);
const RETRY_BASE_MS: i64 = 5_000;
const MAX_RETRY_MS: i64 = 5 * 60 * 1_000;
/// How long a paused child waits before its lead is looked up again without
/// an announced change, such as a Host that answers again.
const PAUSE_RECHECK_MS: i64 = 30 * 60 * 1_000;
/// A Run this old whose lead moved since, or whose first prompt failed, is not
/// caught up on: a turn it had finished, or its end, when this control plane
/// first reads it is news no more. A request that still waits for someone
/// always is.
const OLD_RUN_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
/// How much of an answer's first paragraph a Message quotes; the parent reads
/// the rest with `dure runs response`.
const SUMMARY_BYTES: usize = 512;
const MAX_PULL_REQUESTS: usize = 8;
const GITHUB: &str = "https://github.com/";
/// Limit process and worktree probes without delaying a normal result.
const EPISODE_CHECK_INTERVAL_MS: i64 = 5 * 60 * 1_000;
/// How long one child's settlement may take, so a parent's page of children
/// answers within its request deadline when one Host does not.
const SETTLEMENT_TIMEOUT: Duration = Duration::from_millis(1_500);

#[cfg(test)]
tokio::task_local! {
    static TEST_SETTLEMENT_TIMEOUT: Duration;
}

#[cfg(test)]
pub(crate) async fn with_settlement_timeout<T>(
    timeout: Duration,
    work: impl std::future::Future<Output = T>,
) -> T {
    TEST_SETTLEMENT_TIMEOUT.scope(timeout, work).await
}

fn settlement_timeout() -> Duration {
    #[cfg(test)]
    {
        TEST_SETTLEMENT_TIMEOUT
            .try_with(|timeout| *timeout)
            .unwrap_or(SETTLEMENT_TIMEOUT)
    }
    #[cfg(not(test))]
    {
        SETTLEMENT_TIMEOUT
    }
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut deliveries = ChildResultDeliveries::new(&state);
    loop {
        let ending_flush = async {
            match deliveries.ending_windows.next_flush() {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = interval.tick() => {}
            () = state.child_hosts.became_due() => {}
            () = ending_flush => {}
        }
        if !state.is_mutation_authority() {
            deliveries.ending_windows.clear();
            continue;
        }
        // A failed pass leaves every undelivered outcome to the next tick.
        if tick(&state, &mut deliveries).await.is_err() {
            deliveries.ending_windows.clear();
            if state.run_links.awaiting_first_delivery_pass() {
                // Failed discovery cannot keep an open request from waking.
                state.run_links.record_settled(BTreeSet::new());
            }
        }
    }
}

/// What this control plane has delivered since it started. It is a cache in
/// front of the durable records: a terminal parent's inbox, and a Chat
/// parent's notice.
pub(crate) struct ChildResultDeliveries {
    children: BTreeMap<OperationIdV1, LinkedChild>,
    /// Settled children already finished and evicted from `children` so the
    /// 5-second pass iterates only active runs.
    finished: BTreeSet<OperationIdV1>,
    /// How many of the backend's Run links this has taken up.
    seen_links: usize,
    /// Which chat conversations changed since they were last read.
    changes: broadcast::Receiver<AgentConversationNotificationV1>,
    /// Which Agents' runtime changed since the last pass.
    lead_changes: AgentChangeFeed,
    /// Per-terminal-parent coalesce windows for nearby child endings.
    ending_windows: EndingWindows,
}

impl ChildResultDeliveries {
    /// Subscribes before the first read, so no change between the two is
    /// missed. A new control plane has read nothing, so it reads each chat
    /// child once.
    pub(crate) fn new(state: &ServiceState) -> Self {
        Self {
            children: BTreeMap::new(),
            finished: BTreeSet::new(),
            seen_links: 0,
            changes: state.agent_conversations.state_notifications(),
            lead_changes: state
                .agent_runtime_changes
                .feed_with_coalesce(Duration::ZERO),
            ending_windows: EndingWindows::default(),
        }
    }

    /// Takes up every child that waits for a lead whose runtime changed.
    fn resume_for_changed_leads(&mut self) {
        let Some(event) = self.lead_changes.queued() else {
            return;
        };
        for child in self.children.values_mut() {
            let Some(lead) = &child.lead else {
                continue;
            };
            if match &event {
                AgentChangeEvent::Resync => true,
                AgentChangeEvent::Changed(changed) => changed.contains(lead),
            } {
                child.retry_at_ms = 0;
                // How long its earlier Host was silent says nothing of it now.
                child.failures = 0;
            }
        }
    }

    /// A control plane that starts now, with every known Run started at
    /// `created_at_ms`.
    #[cfg(test)]
    pub(crate) async fn with_runs_from(state: &ServiceState, created_at_ms: i64) -> Self {
        let mut deliveries = Self::new(state);
        refresh_children(state, &mut deliveries).await.unwrap();
        for child in deliveries.children.values_mut() {
            child.created_at_ms = created_at_ms;
        }
        deliveries
    }

    /// Moves every child's next try `minutes` closer, as if they had passed.
    #[cfg(test)]
    pub(crate) fn minutes_later(&mut self, minutes: i64) {
        let passed = minutes * 60 * 1_000;
        let duration = Duration::from_millis(passed.unsigned_abs());
        for child in self.children.values_mut() {
            child.retry_at_ms = child.retry_at_ms.saturating_sub(passed);
            child.unfinished_checked_at_ms = child.unfinished_checked_at_ms.saturating_sub(passed);
            child.quiet_retry_at_ms = child.quiet_retry_at_ms.saturating_sub(passed);
            if let Some((_, since)) = &mut child.settling {
                *since = since.checked_sub(duration).unwrap();
            }
        }
        self.ending_windows.shift_back(duration);
    }

    /// Overrides the terminal-ending coalesce window for deterministic tests.
    #[cfg(test)]
    pub(crate) fn set_ending_coalesce(&mut self, window: Duration) {
        self.ending_windows.set_coalesce(window);
    }

    /// Expires any pending terminal-ending coalesce windows immediately.
    #[cfg(test)]
    pub(crate) fn advance_ending_coalesce(&mut self) {
        self.ending_windows.flush_now();
    }

    /// Forgets the reading of every chat conversation that changed. Streamed
    /// text alone changes no outcome. When changes were dropped, every chat
    /// child is read again.
    fn forget_changed_conversations(&mut self) {
        let mut changed = BTreeSet::new();
        let mut all = false;
        loop {
            match self.changes.try_recv() {
                Ok(change) => {
                    if !change
                        .kinds
                        .iter()
                        .all(|kind| *kind == AgentConversationNotificationKindV1::LiveText)
                    {
                        changed.insert(change.interaction_session_id);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Lagged(_)) => all = true,
                Err(TryRecvError::Closed) => {
                    all = true;
                    break;
                }
            }
        }
        for child in self.children.values_mut() {
            if child
                .conversation
                .as_ref()
                .is_some_and(|reading| all || changed.contains(&reading.interaction_session_id))
            {
                child.conversation = None;
            }
        }
    }

    /// Forgets the inspection of every terminal child whose next inspection
    /// is due, by what the Host pass read of its Host.
    fn forget_changed_terminals(&mut self, state: &ServiceState) {
        let due = state.child_hosts.take_due();
        for child in self.children.values_mut() {
            if match &due {
                Due::Every => true,
                Due::These(due) => due.contains(&child.agent_id),
            } {
                if !child
                    .terminal
                    .as_ref()
                    .is_some_and(|held| state.host_absences.archives(&held.authority))
                {
                    child.terminal = None;
                }
                // A backed-off uninspected terminal whose Host pass just
                // finished (for example recording a missing Host record)
                // should be re-observed promptly rather than sitting on its
                // backoff timer (#2180).
                if !child.paused && child.failures > 0 {
                    child.retry_at_ms = 0;
                }
            }
        }
    }

    /// Tells the Host pass which terminal children's inspections are kept,
    /// so it reads their Hosts. A finished child is observed no more.
    fn hold_terminals(&self, state: &ServiceState) {
        state.child_hosts.hold(
            self.children
                .values()
                .filter(|child| !child.finished)
                .filter_map(|child| {
                    let reading = child.terminal.as_ref()?;
                    Some((child.agent_id.clone(), reading.inspection.clone()))
                })
                .collect(),
        );
        state.child_hosts.watch_uninspected(
            self.children
                .values()
                .filter(|child| {
                    !child.finished
                        && !child.paused
                        && child.terminal.is_none()
                        && child.failures > 0
                })
                .map(|child| child.agent_id.clone())
                .collect(),
        );
    }
}

struct LinkedChild {
    agent_id: AgentIdV1,
    name: String,
    parent: LinkedParent,
    // Outcome IDs keep the original identity across moves. A question is
    // addressed separately to each agent while it remains open.
    recorded: LinkedParent,
    created_at_ms: i64,
    /// Whether its first prompt failed ([`crate::run_links::RunLink`]).
    prompt_failed: bool,
    held_epoch: Option<String>,
    /// Whether what it reports was read yet, by this control plane or, for a
    /// Chat parent, by an earlier one.
    read: bool,
    /// The marker of what an old Run already showed then ([`OLD_RUN_MS`]),
    /// which stays no news however long its lead takes to be reached.
    old_news: Option<String>,
    /// The marker of the last outcome the parent received, or that waits
    /// for it in a Chat parent's notice.
    delivered: Option<String>,
    /// Hearing a later question never makes the first loss news again.
    loss_told: bool,
    /// Check for keyed requests on startup and after a send. Released
    /// backends sent unkeyed requests, which we cannot identify or settle.
    check_requests: bool,
    /// The marker of the last finished turn the parent received, which a
    /// dialog the child's program opens after it does not replace. Before the
    /// first one, a Chat parent's is the loss of the first prompt it heard.
    heard_turn: Option<String>,
    /// The marker of an error that recovery has not settled, and since when
    /// the parent isn't told of it. This clock stands still while the computer
    /// sleeps, as recovery does.
    settling: Option<(String, Instant)>,
    /// The parent conversation whose notice holds an outcome of this child.
    waiting_in: Option<AgentInteractionSessionIdV1>,
    failures: u32,
    retry_at_ms: i64,
    /// The Agent it last reported to, whose runtime change is worth a try;
    /// none for a plain shell.
    lead: Option<AgentIdV1>,
    /// The lead cannot receive. Only outstanding requests need observation.
    paused: bool,
    /// The close its policy holds back, so that a pass needn't read again how
    /// the child rested ([`Observation::HeldStop`]).
    held_stop: Option<OperationIdV1>,
    /// Its parent has nothing more to hear for now ([`RunLinks::is_settled`]).
    settled: bool,
    /// The child ended and its parent heard: nothing more will be sent.
    finished: bool,
    /// The last reading of the child's chat conversation, kept until the
    /// conversation changes, unless background work held back its turn.
    conversation: Option<ConversationReading>,
    /// Dure repairs the child's conversation after a passing fault, or is
    /// about to (#4529). Until its parent heard of the failure, the conversation
    /// is read at each pass, since nothing announces that a repair takes too
    /// long.
    repairs: bool,
    /// The last exact inspection of the child's terminal Host, kept until the
    /// Host pass reads that Host showing another outcome or cannot read it.
    terminal: Option<TerminalReading>,
    /// Last quiet turn or unfinished rest handled separately from outcomes.
    episode_handled: Option<String>,
    quiet_retry_at_ms: i64,
    /// Last wall-clock ms this child was checked for unreported unfinished work.
    unfinished_checked_at_ms: i64,
    /// Whether an unfinished check already ran with a live Host inspection
    /// (so transient startup `Observation::Unknown` lock contention does not
    /// suppress the first check once the Host inspection arrives).
    unfinished_checked_with_host: bool,
}

impl LinkedChild {
    fn still_reports_to(&self, routes: &crate::run_links::NoticeParents) -> bool {
        routes.current(&self.agent_id, &self.recorded) == self.parent
    }
    /// Observation and host inspection are unlocked. Fence only the
    /// actual write, against the destination observed for this child.
    async fn committing<'a>(
        &self,
        state: &'a ServiceState,
    ) -> Result<Option<tokio::sync::RwLockReadGuard<'a, ()>>, BackendDispatchError> {
        let guard = state.agent_manager_lock.read().await;
        let routes = crate::run_links::NoticeParents::read(&state.store).await?;
        Ok(self.still_reports_to(&routes).then_some(guard))
    }

    /// Leaves the child alone until its lead can receive again, or `until`.
    /// What it reports by then is read anew.
    fn pause(&mut self, until: i64) {
        self.paused = true;
        self.failures = 0;
        self.retry_at_ms = until;
    }

    /// Leaves the child alone for a lead whose Host didn't answer: a moment at
    /// first, and up to [`PAUSE_RECHECK_MS`] while it stays silent.
    fn pause_for_silent_lead(&mut self, now: i64) {
        let failures = self.failures.saturating_add(1);
        self.pause(now.saturating_add(retry_delay_ms(failures, PAUSE_RECHECK_MS)));
        self.failures = failures;
    }

    /// The parent was sent this outcome on its own.
    fn sent(&mut self, observed: &ObservedOutcome) {
        if observed.outcome == ChildOutcomeV1::TurnCompleted {
            self.heard_turn = Some(observed.marker.clone());
        }
        let loss = is_loss(&observed.marker);
        self.loss_told |= loss;
        self.delivered = Some(observed.marker.clone());
        // Reporting a missed start can precede a turn that is still running.
        self.settled = !loss
            || self
                .terminal
                .as_ref()
                .is_none_or(|t| shown_outcome(&t.inspection).2 == "launch_failed");
        self.finished = observed.outcome.ends_run();
    }

    /// Since when the parent isn't told of the stop `marker` names, while
    /// recovery may still continue the child by itself.
    fn settling_since(&mut self, marker: &str, now: i64) -> i64 {
        let since = match &self.settling {
            Some((settling, since)) if settling == marker => *since,
            _ => Instant::now(),
        };
        self.settling = Some((marker.to_owned(), since));
        now.saturating_sub(i64::try_from(since.elapsed().as_millis()).unwrap_or(i64::MAX))
    }

    fn is_old(&self, now: i64) -> bool {
        now.saturating_sub(self.created_at_ms) > OLD_RUN_MS
    }

    /// Keeps what an old Run already showed when it was first read as no news
    /// ([`OLD_RUN_MS`]).
    fn note_old_news(&mut self, observed: &ObservedOutcome, now: i64) {
        if self.is_old(now)
            && matches!(
                observed.outcome,
                ChildOutcomeV1::TurnCompleted
                    | ChildOutcomeV1::SessionEnded
                    | ChildOutcomeV1::Exited
                    | ChildOutcomeV1::Stopped
            )
        {
            self.old_news = Some(observed.marker.clone());
        }
    }

    fn is_old_news(&self, observed: &ObservedOutcome) -> bool {
        self.old_news.as_deref() == Some(observed.marker.as_str())
    }

    fn back_off(&mut self, now: i64) {
        self.failures = self.failures.saturating_add(1);
        self.retry_at_ms = now.saturating_add(retry_delay_ms(self.failures, MAX_RETRY_MS));
    }

    /// Takes in its part in its Chat parent's notice.
    fn take_in(&mut self, part: &ChildResultNoticeV1) {
        if let Some(epoch) = self.held_epoch.as_deref() {
            let pending = part.pending.as_ref().map(|p| &p.marker);
            // A queued loss itself still has to reach the lead.
            self.loss_told = pending.is_none_or(|marker| !is_loss(marker))
                && (self.loss_told
                    || part
                        .heard
                        .iter()
                        .chain(&part.heard_turn)
                        .chain(pending)
                        .any(|marker| tells_the_loss(marker, epoch)));
        }
        self.heard_turn.clone_from(&part.heard_turn);
        self.waiting_in = part
            .pending
            .as_ref()
            .map(|_| part.interaction_session_id.clone());
        self.delivered = part
            .pending
            .as_ref()
            .map(|pending| pending.marker.clone())
            .or_else(|| part.heard.clone());
    }
}

fn is_loss(marker: &str) -> bool {
    marker.starts_with("first_prompt:")
}

/// Whether a parent that heard `marker` also heard that this terminal's held
/// first prompt was lost: it is told before any turn or exit. A question
/// doesn't show it: an agent also asks while it starts, with its prompt held.
fn tells_the_loss(marker: &str, epoch: &str) -> bool {
    marker.split_once(':').is_some_and(|(kind, rest)| {
        matches!(kind, "first_prompt" | "turn_completed" | "exited")
            && rest
                .strip_prefix(epoch)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    })
}

struct ConversationReading {
    interaction_session_id: AgentInteractionSessionIdV1,
    observation: Observation,
}

struct TerminalReading {
    /// The Host generation it inspected.
    authority: AgentCheckpointBindingAuthorityV1,
    inspection: HmuxSessionInspection,
}

/// Who started a Run, as its request records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ChildParent {
    /// The exact terminal Session that started the Run.
    Session(AgentSpawnParentV1),
    /// The Agent that started the Run. It is reached on the runtime it runs
    /// on now. `session` is the Session the Run recorded beside it, if any.
    Agent {
        agent_id: AgentIdV1,
        session: Option<AgentSpawnParentV1>,
    },
}

impl ChildParent {
    /// The Agent names the manager exactly, so it is used when both are
    /// recorded.
    pub(crate) fn of(request: &AgentSpawnPreviewRequestV1) -> Option<Self> {
        match (&request.parent_agent, &request.parent) {
            (Some(parent), session) => Some(Self::Agent {
                agent_id: parent.agent_id.clone(),
                session: session.clone(),
            }),
            (None, Some(parent)) => Some(Self::Session(parent.clone())),
            (None, None) => None,
        }
    }
}

pub(crate) async fn tick(
    state: &ServiceState,
    deliveries: &mut ChildResultDeliveries,
) -> Result<(), BackendDispatchError> {
    refresh_children(state, deliveries).await?;
    transfers::resume(state, deliveries).await?;
    deliveries.resume_for_changed_leads();
    deliveries.forget_changed_conversations();
    deliveries.forget_changed_terminals(state);
    let delivered = deliver_outcomes(state, deliveries).await;
    state.run_links.record_settled(
        deliveries
            .children
            .iter()
            .filter(|(_, child)| child.settled || child.finished)
            .map(|(operation_id, _)| operation_id)
            .chain(&deliveries.finished)
            .cloned()
            .collect(),
    );
    deliveries.hold_terminals(state);
    delivered
}

/// Hands each child's newest outcome to its parent, and each Chat parent's
/// changes to its notice, a conversation at a time.
pub(crate) async fn deliver_outcomes(
    state: &ServiceState,
    deliveries: &mut ChildResultDeliveries,
) -> Result<(), BackendDispatchError> {
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    let mut notices: BTreeMap<AgentInteractionSessionIdV1, ConversationNotices> = BTreeMap::new();
    let mut endings: BTreeMap<TerminalParentKey, TerminalEndingBatch> = BTreeMap::new();
    // The leads found unable to receive in this pass, and until when.
    let mut away: BTreeMap<AgentIdV1, i64> = BTreeMap::new();
    let mut requests = if deliveries
        .children
        .values()
        .any(|child| child.check_requests)
    {
        requests::unread(state).await.ok()
    } else {
        None
    };
    for (operation_id, child) in &mut deliveries.children {
        let unread = requests
            .as_mut()
            .map(|batch| {
                let unread = batch.remove(operation_id.as_str()).unwrap_or_default();
                child.check_requests = !unread.is_empty();
                unread
            })
            .unwrap_or_default();
        let open = unread.iter().any(|(r, _)| !r.is_settled_message());
        let inspect = child.paused && open && child.failures == 0;
        if !child.finished && (child.retry_at_ms <= now || inspect) {
            // A lead is looked at once for all its paused children, and while
            // its runtime changes not at all: the change's end is announced.
            if child.paused
                && child.retry_at_ms <= now
                && let Some(lead) = &child.lead
            {
                if !away.contains_key(lead)
                    && let Some(until) = away_until(state, lead, now).await
                {
                    away.insert(lead.clone(), until);
                }
                if let Some(until) = away.get(lead) {
                    child.retry_at_ms = *until;
                    if !open {
                        child.terminal = None;
                        continue;
                    }
                }
            }
            child.paused = child.retry_at_ms > now;
            match deliver_outcome(state, operation_id, child, unread).await {
                Ok(None) if child.paused => {}
                Ok(None) => child.failures = 0,
                Ok(Some(ChildDelivery::Chat(notice))) => notices
                    .entry(notice.conversation())
                    .or_default()
                    .add(operation_id, *notice),
                Ok(Some(ChildDelivery::TerminalEnding(ending))) => {
                    TerminalEndingBatch::add(&mut endings, operation_id.clone(), *ending);
                }
                Err(_) => child.back_off(now),
            }
            // A failed batch read must not evict the last chance to settle.
            if child.check_requests && requests.is_none() {
                child.finished = false;
            }
            // Only what its records say holds for the lead's other children:
            // not a Host that missed one probe, nor the Session one Run named.
            if child.paused
                && child.failures == 0
                && child.retry_at_ms != i64::MAX
                && let Some(lead) = &child.lead
            {
                away.insert(lead.clone(), child.retry_at_ms);
            }
        }
        if child.paused && !open {
            child.terminal = None;
        }
        // What the queue did with a waiting notice is taken in either way.
        if let Some(conversation) = &child.waiting_in {
            notices.entry(conversation.clone()).or_default();
        }
    }
    for (conversation, notices) in notices {
        let ConversationNotices {
            binding,
            updates,
            members,
        } = notices;
        let _delivery = state.agent_manager_lock.read().await;
        let routes = crate::run_links::NoticeParents::read(&state.store).await?;
        let updates = updates
            .into_iter()
            .filter(|update| {
                deliveries
                    .children
                    .get(&update.operation_id)
                    .is_some_and(|child| child.still_reports_to(&routes))
            })
            .collect();
        let delivered = deliver_notices(state, &conversation, binding, updates).await;
        let Ok(parts) = delivered else {
            for operation_id in &members {
                if let Some(child) = deliveries.children.get_mut(operation_id) {
                    child.back_off(now);
                }
            }
            continue;
        };
        let parts: BTreeMap<_, _> = parts
            .into_iter()
            .map(|part| (part.operation_id.clone(), part))
            .collect();
        for (operation_id, child) in &mut deliveries.children {
            match parts.get(operation_id) {
                Some(part)
                    if members.contains(operation_id)
                        || child.waiting_in.as_ref() == Some(&conversation) =>
                {
                    child.take_in(part)
                }
                Some(_) => {}
                None if child.waiting_in.as_ref() == Some(&conversation) => {
                    child.waiting_in = None;
                }
                None => {}
            }
            if members.contains(operation_id) {
                child.failures = 0;
            }
        }
    }
    deliveries.ending_windows.retain_active(&endings);
    for (key, batch) in endings {
        let active_sibling = endings::has_other_active_sibling(&deliveries.children, &batch);
        if deliveries.ending_windows.is_due(&key, active_sibling) {
            endings::deliver_batch(state, &key, batch, &mut deliveries.children, now).await;
        }
    }
    if requests.is_none() {
        for child in deliveries.children.values_mut() {
            if child.check_requests {
                child.finished = false;
            }
        }
    }
    let settled: Vec<OperationIdV1> = deliveries
        .children
        .iter()
        .filter(|(_, child)| child.finished && child.waiting_in.is_none())
        .map(|(operation_id, _)| operation_id.clone())
        .collect();
    for operation_id in settled {
        deliveries.children.remove(&operation_id);
        deliveries.finished.insert(operation_id);
    }
    Ok(())
}

/// The changes to one Chat parent's notice in a pass.
#[derive(Default)]
struct ConversationNotices {
    binding: Option<AgentInteractionBindingV1>,
    updates: Vec<NoticeUpdate>,
    members: BTreeSet<OperationIdV1>,
}

impl ConversationNotices {
    fn add(&mut self, operation_id: &OperationIdV1, notice: ChildNotice) {
        if let ChildNoticeTarget::Binding(binding) = notice.target {
            self.binding = Some(*binding);
        }
        self.members.insert(operation_id.clone());
        self.updates.push(notice.update);
    }
}

/// A deferred delivery produced by one child's pass: either an update to its
/// Chat parent's notice, or a terminal parent's ending held for coalescing.
enum ChildDelivery {
    Chat(Box<ChildNotice>),
    TerminalEnding(Box<TerminalEnding>),
}

/// A change to a child's part in its Chat parent's notice.
struct ChildNotice {
    target: ChildNoticeTarget,
    update: NoticeUpdate,
}

/// The conversation that holds the notice: the one the parent was found on
/// now, or the one an outcome already waits in.
enum ChildNoticeTarget {
    Binding(Box<AgentInteractionBindingV1>),
    Waiting(AgentInteractionSessionIdV1),
}

impl ChildNotice {
    fn conversation(&self) -> AgentInteractionSessionIdV1 {
        match &self.target {
            ChildNoticeTarget::Binding(binding) => binding.interaction_session_id.clone(),
            ChildNoticeTarget::Waiting(conversation) => conversation.clone(),
        }
    }
}

/// Delivers one Chat parent's notice, on the conversation's current binding.
async fn deliver_notices(
    state: &ServiceState,
    conversation: &AgentInteractionSessionIdV1,
    binding: Option<AgentInteractionBindingV1>,
    updates: Vec<NoticeUpdate>,
) -> Result<Vec<ChildResultNoticeV1>, BackendDispatchError> {
    let binding = match binding {
        Some(binding) => binding,
        None => match state
            .agent_conversations
            .binding(conversation)
            .await
            .map_err(|error| BackendDispatchError::from(error.code()))?
        {
            Some(binding) => binding,
            // The conversation is gone, and what waited in it with it.
            None => return Ok(Vec::new()),
        },
    };
    crate::child_result_notices::update(state, &binding, updates).await
}

fn retry_delay_ms(failures: u32, longest: i64) -> i64 {
    RETRY_BASE_MS
        .saturating_mul(1_i64 << failures.saturating_sub(1).min(16))
        .min(longest)
}

async fn refresh_children(
    state: &ServiceState,
    deliveries: &mut ChildResultDeliveries,
) -> Result<(), BackendDispatchError> {
    state.run_links.refresh(state).await?;
    let parents = crate::run_links::NoticeParents::read(&state.store).await?;
    for (run, child) in &mut deliveries.children {
        let current = parents.current(&child.agent_id, &child.recorded);
        // Two moves can return to the same parent between ticks. Its queued
        // part may have left in the first move even though its ID is unchanged.
        if current != child.parent || child.waiting_in.is_some() {
            let part = state
                .store
                .child_result_notice(run)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?;
            if current == child.parent && part.as_ref().is_some_and(|p| p.pending.is_some()) {
                continue;
            }
            child.parent = current;
            child.conversation = None;
            child.terminal = None;
            child.lead = None;
            child.retry_at_ms = 0;
            child.failures = 0;
            child.finished = false;
            child.paused = false;
            child.check_requests = true;
            child.settled = false;
            child.held_stop = None;
            child.waiting_in = None;
            child.heard_turn = None;
            child.delivered = None;
            if let Some(part) = part {
                child.take_in(&part);
            }
        }
    }
    let (links, seen) = state.run_links.since(deliveries.seen_links);
    // What a Chat parent heard of each child, and what waits for it, as an
    // earlier control plane recorded it, before the child is observed.
    let mut parts = Vec::with_capacity(links.len());
    for link in &links {
        parts.push(
            state
                .store
                .child_result_notice(&link.operation_id)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?,
        );
    }
    deliveries.seen_links = seen;
    for (link, part) in links.into_iter().zip(parts) {
        if deliveries.finished.contains(&link.operation_id) {
            continue;
        }
        let std::collections::btree_map::Entry::Vacant(entry) =
            deliveries.children.entry(link.operation_id)
        else {
            continue;
        };
        let child = entry.insert(LinkedChild {
            parent: parents.current(&link.agent_id, &link.parent),
            agent_id: link.agent_id,
            name: link.name,
            recorded: link.parent,
            created_at_ms: link.created_at_ms,
            prompt_failed: link.prompt_failed,
            held_epoch: link.held_epoch,
            read: part.is_some(),
            old_news: None,
            delivered: None,
            loss_told: false,
            check_requests: true,
            heard_turn: None,
            settling: None,
            waiting_in: None,
            failures: 0,
            retry_at_ms: 0,
            lead: None,
            paused: false,
            held_stop: None,
            settled: false,
            finished: false,
            conversation: None,
            repairs: false,
            terminal: None,
            episode_handled: None,
            quiet_retry_at_ms: 0,
            unfinished_checked_at_ms: 0,
            unfinished_checked_with_host: false,
        });
        if let Some(part) = part {
            child.take_in(&part);
        }
    }
    Ok(())
}

/// The input wait the child's Host raised itself, by its reason; a reason
/// this backend does not know is a plain input wait.
fn input_wait(reason: Option<AgentInputReason>) -> ChildOutcomeV1 {
    match reason {
        Some(AgentInputReason::TerminalDialog | AgentInputReason::ResumeChoice) => {
            ChildOutcomeV1::DialogOpen
        }
        Some(AgentInputReason::HeldPrompts) => ChildOutcomeV1::HeldPrompts,
        // A start that waits on a person, at a first-run question or at
        // something nobody can name, waits like any other input.
        Some(
            AgentInputReason::FirstRunPrompt
            | AgentInputReason::StartHeld
            | AgentInputReason::Unknown,
        )
        | None => ChildOutcomeV1::InputRequired,
    }
}

#[derive(Clone)]
struct ObservedOutcome {
    outcome: ChildOutcomeV1,
    interface: AgentInterface,
    /// Distinguishes this outcome from every earlier one of the same Run.
    marker: String,
    /// A permission can be reported ahead of a question that is still open.
    open_requests: Vec<String>,
    /// Where a finished turn's answer is kept.
    result: Option<AnswerSource>,
    /// The local client's exit reason or the provider's cleaned failure.
    diagnostic: Option<String>,
    /// Where the changes of a cloud child's finished turn are.
    cloud_result: Option<String>,
    /// The person a chat child's queued input waits on (#2662): to sign its
    /// own login in again, as its runtime could not be reattached on it,
    /// with the runtime's code for it and the check of its account's folder
    /// that failed, if one did; or to resume it, as recovery stopped trying
    /// it. The error is that wait. No turn failed, so no limit stopped it.
    wait: Option<PersonWait>,
}

impl ObservedOutcome {
    fn lost_client(
        session: &AgentInteractionSessionIdV1,
        (id, reason): &(dure_app::AgentTimelineItemIdV1, String),
    ) -> Self {
        Self {
            outcome: ChildOutcomeV1::SessionEnded,
            interface: AgentInterface::Chat,
            marker: format!("exited:{session}:{id}"),
            open_requests: Vec::new(),
            result: None,
            diagnostic: Some(reason.clone()),
            cloud_result: None,
            wait: None,
        }
    }
}

/// What a child reports now.
#[derive(Clone)]
enum Observation {
    Outcome(ObservedOutcome),
    /// This stop ended the Run after a turn the parent heard.
    QuietStop(String),
    /// This stop ended a Run at rest, whose finished turns its policy holds
    /// back. The stop is held back with them.
    HeldStop,
    /// No outcome yet. A quiet interval can be reported without ending work.
    Working(Option<String>),
    /// The Host was read and the parent already heard the loss.
    Settled,
    /// No runtime remains to answer a request.
    Gone,
    /// It can't be read now, so what it reported last stands.
    Unknown,
}

/// Hands the child's newest outcome to its parent. Non-ending terminal
/// Messages and a computer's agent's outbox entry are sent here; terminal
/// endings are returned for [`endings`] coalescing, and a change to a Chat
/// parent's notice is returned for [`crate::child_result_notices`].
async fn deliver_outcome(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    child: &mut LinkedChild,
    unread: Vec<requests::Request>,
) -> Result<Option<ChildDelivery>, BackendDispatchError> {
    let nothing = |child: &LinkedChild| {
        child.waiting_in.as_ref().map(|conversation| {
            ChildDelivery::Chat(Box::new(ChildNotice {
                target: ChildNoticeTarget::Waiting(conversation.clone()),
                update: NoticeUpdate {
                    operation_id: operation_id.clone(),
                    heard_turn: child.heard_turn.clone(),
                    outcome: None,
                },
            }))
        })
    };
    let notify = crate::child_result_policy::notify(state, operation_id).await?;
    // Turning off future notices must not orphan a held request.
    if notify == ChildResultNotifyV1::None && unread.is_empty() {
        child.settled = true;
        child.terminal = None;
        child.conversation = None;
        return Ok(nothing(child));
    }
    let observation = observe_child(state, operation_id, child, notify).await?;
    let mut pending = None;
    if !matches!(observation, Observation::Unknown) {
        child.settled = matches!(observation, Observation::Gone | Observation::Settled);
        for request in unread {
            let Some(_delivery) = child.committing(state).await? else {
                return Ok(None);
            };
            if requests::settle(state, operation_id, child, &request, &observation).await? {
                pending = Some(request);
            }
        }
    }
    // A paused parent need not be contacted to retire its stale requests.
    if child.paused {
        return Ok(None);
    }
    let observed = match observation {
        Observation::Outcome(observed) => observed,
        Observation::QuietStop(turn) => {
            // Chat can put a dropped, unread steer back in its queue. Keep
            // that turn for the parent. Only obsolete prompts are withdrawn.
            if child.delivered.as_deref() == Some(turn.as_str()) || child.waiting_in.is_none() {
                child.finished = true;
                return Ok(None);
            }
            return Ok(nothing(child));
        }
        // As with any outcome held back below, a later policy can report it.
        Observation::HeldStop => {
            child.read = true;
            child.settled = true;
            return Ok(nothing(child));
        }
        Observation::Working(quiet) => {
            child.read = true;
            if let Some(episode) = quiet {
                if notify != ChildResultNotifyV1::None {
                    report_quiet(state, operation_id, child, episode).await?;
                }
            } else {
                maybe_deliver_unfinished(state, operation_id, child, false).await?;
            }
            return Ok(nothing(child));
        }
        Observation::Settled => {
            child.read = true;
            return Ok(nothing(child));
        }
        Observation::Gone => {
            child.conversation = None;
            return Ok(None);
        }
        Observation::Unknown => {
            maybe_deliver_unfinished(state, operation_id, child, true).await?;
            return Ok(None);
        }
    };
    let first_reading = !std::mem::replace(&mut child.read, true);
    // An outcome held back is not recorded as delivered: a policy that
    // reports it still does while it is the child's current outcome.
    if !observed.outcome.reported_under(notify) {
        child.settled = true;
        maybe_deliver_unfinished(state, operation_id, child, false).await?;
        return Ok(nothing(child));
    }
    if pending.is_none() && child.delivered.as_deref() == Some(observed.marker.as_str()) {
        child.settled = true;
        child.finished = observed.outcome.ends_run();
        return Ok(None);
    }
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    let host = child.terminal.as_ref().map(|reading| &reading.inspection);
    let start_wait = host
        .filter(|_| observed.outcome == ChildOutcomeV1::InputRequired)
        .and_then(StartWait::of);
    let limit = if observed.outcome == ChildOutcomeV1::Error
        && observed.wait.is_none()
        && !is_loss(&observed.marker)
    {
        // Recovery may continue a chat child while the next try waits for
        // its runtime, so an error not yet told is read again each time.
        child.conversation = None;
        let limit = limit_stop(state, &child.agent_id, host, now)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_limit_unavailable"))?;
        let since = child.settling_since(&observed.marker, now);
        let repaired = match child.terminal.as_ref().map(|reading| &reading.inspection) {
            Some(host) => passing_fault::is_repaired(state, &child.agent_id, host, since, now)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_limit_unavailable"))?,
            // A computer that just woke asks the provider first.
            None => {
                child.repairs
                    && now.saturating_sub(since) < dure_app::PASSING_FAULT_DECIDED_WITHIN_MS
            }
        };
        if repaired || limit.is_some_and(|stop| stop.is_settling(since, now)) {
            return Ok(nothing(child));
        }
        limit
    } else {
        None
    };
    let answer = async {
        match &observed.result {
            Some(source) => source.read(state).await,
            None => None,
        }
    };
    if first_reading && child.prompt_failed {
        child.note_old_news(&observed, now);
    }
    let parent = match &child.parent {
        LinkedParent::Here(parent) => parent.clone(),
        LinkedParent::Client(parent) => {
            // One that heard of this Run before hears the rest of it too.
            if child.is_old_news(&observed)
                && !crate::client_outbox::child_result_was_left(state, operation_id).await?
            {
                child.sent(&observed);
                return Ok(None);
            }
            // The computer names the outcome in its own words, and quotes
            // what this backend knows of the limit, the login or the question.
            let said = match (&limit, &observed.wait) {
                (Some(stop), _) => Some(match &observed.diagnostic {
                    Some(reason) => format!("{reason} {}", stop.summary()),
                    None => stop.summary(),
                }),
                (None, Some(wait)) => Some(person_wait_summary(&child.agent_id, wait)),
                (None, None) => match start_wait {
                    Some(wait) => Some(format!("It {}.", wait.state())),
                    None => observed.diagnostic.clone().or(answer.await),
                },
            };
            leave_for_client(
                state,
                operation_id,
                child,
                &observed.marker,
                parent,
                observed.outcome.into(),
                said,
            )
            .await?;
            child.sent(&observed);
            return Ok(None);
        }
    };
    let (recipient, moved) = recipient(state, &child.agent_id, &parent).await?;
    let question = matches!(
        observed.outcome,
        ChildOutcomeV1::ApprovalRequired | ChildOutcomeV1::InputRequired
    );
    let parent = match &child.recorded {
        LinkedParent::Here(original) if !question => original.clone(),
        _ => parent,
    };
    if pending.is_none() && !question {
        let id = interaction_id(operation_id, &parent, &observed.marker);
        // A moved part has its own durable retry ID. Only resume may
        // send it, even if the destination reappears during this pass.
        if transfers::waiting(state, &id).await? {
            return Ok(None);
        }
        if state
            .store
            .terminal_child_outcome_read(&id)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))?
        {
            child.sent(&observed);
            return Ok(None);
        }
    }
    if first_reading && moved {
        child.note_old_news(&observed, now);
    }
    let old_news = child.is_old_news(&observed);
    child.lead = match &recipient {
        ChildParent::Agent { agent_id, .. } => Some(agent_id.clone()),
        ChildParent::Session(_) => None,
    };
    let inbox = match AgentInbox::waking(state, &recipient).await {
        // What is typed leaves no record, so after a restart of this backend an
        // old result would start its lead again: it waits until the lead runs.
        Ok(Some(AgentInbox::Resting(Resting {
            has_inbox: false, ..
        }))) => {
            child.pause(now.saturating_add(PAUSE_RECHECK_MS));
            return Ok(None);
        }
        Ok(Some(inbox)) => inbox,
        // Removed, or a plain shell that exited.
        Ok(None) => {
            child.pause(i64::MAX);
            return Ok(None);
        }
        Err(error) => {
            match Away::of(&error).filter(|_| child.waiting_in.is_none()) {
                Some(Away::Unavailable) => {
                    let until = match &child.lead {
                        Some(lead) => away_until(state, lead, now).await,
                        None => None,
                    };
                    child.pause(until.unwrap_or(now.saturating_add(PAUSE_RECHECK_MS)));
                }
                Some(Away::Silent) => child.pause_for_silent_lead(now),
                None => return Err(error),
            }
            return Ok(None);
        }
    };
    let final_response = answer.await;
    let (title, mut markdown) = match (&observed.wait, &observed.diagnostic) {
        (Some(wait), _) if wait.waits_for != WaitsFor::Login => {
            resume_wait_message(&child.name, &child.agent_id, operation_id, wait)
        }
        (Some(wait), _) => login_wait_message(
            &child.name,
            &child.agent_id,
            operation_id,
            &wait.reason_code,
            wait.check,
        ),
        (None, Some(reason)) if observed.outcome == ChildOutcomeV1::SessionEnded => (
            format!("Dure lost contact with {} on Codex Cloud", child.name),
            format!(
                "Your child Run **{name}**\n\n{reason}\n\nRead the conversation with `dure read {name}`.\nAgent `{}` · Run `{operation_id}`.\n",
                child.agent_id,
                name = child.name,
            ),
        ),
        (None, Some(why)) if is_loss(&observed.marker) => (
            format!("{} missed its first prompt", child.name),
            format!(
                "{why}\n\nAgent `{}` · Run `{operation_id}`.\n",
                child.agent_id
            ),
        ),
        (None, _) => result_message(
            &child.name,
            &child.agent_id,
            operation_id,
            observed.outcome,
            observed.interface,
            final_response.as_deref(),
            match &limit {
                Some(stop) => Some(OutcomeDetail::Limit(stop)),
                None => start_wait.map(OutcomeDetail::Start),
            },
        ),
    };
    if observed.outcome == ChildOutcomeV1::Error
        && !is_loss(&observed.marker)
        && let Some(reason) = &observed.diagnostic
    {
        markdown.push_str(&format!("\n{reason}\n"));
    }
    if let Some(result) = &observed.cloud_result {
        markdown.push_str(&format!("\n{result}\n"));
    }
    if observed.wait.is_none()
        && matches!(
            observed.outcome,
            ChildOutcomeV1::Exited
                | ChildOutcomeV1::SessionEnded
                | ChildOutcomeV1::Error
                | ChildOutcomeV1::Stopped
        )
        && let Some(summary) = crate::agent_unfinished::worktree_for_agent(state, &child.agent_id)
            .await
            .and_then(|worktree| worktree.summary())
    {
        markdown.push_str(&format!("\nUnfinished work in its worktree: {summary}.\n"));
    }
    let binding = match inbox {
        AgentInbox::Conversation(binding) => binding,
        _ if old_news => {
            child.sent(&observed);
            return Ok(None);
        }
        inbox => {
            if !question
                && endings::already_delivered(
                    state,
                    &inbox,
                    operation_id,
                    &parent,
                    &observed.marker,
                )
                .await?
            {
                child.sent(&observed);
                return Ok(None);
            }
            if pending.is_none() && endings::is_ending(observed.outcome) {
                return Ok(Some(ChildDelivery::TerminalEnding(Box::new(
                    TerminalEnding {
                        key: TerminalParentKey::of(&recipient),
                        recipient,
                        recorded_parent: parent,
                        inbox,
                        observed,
                        name: child.name.clone(),
                        title,
                        markdown,
                    },
                ))));
            }
            let Some(_delivery) = child.committing(state).await? else {
                return Ok(None);
            };
            let wake = if let (AgentInbox::Session(session), Some((record, delivery))) =
                (&inbox, pending)
            {
                if record.is_settled_message()
                    && !state
                        .store
                        .revise_child_request(&record, &delivery, title, markdown, None)
                        .await
                        .map_err(crate::orchestration_store_error)?
                {
                    return Ok(None);
                }
                Some((session, delivery))
            } else {
                send_message(
                    state,
                    inbox,
                    operation_id,
                    &parent,
                    &observed,
                    child,
                    (title, markdown),
                )
                .await?;
                None
            };
            // A failed open or revision must leave the earlier result
            // recoverable. A failed wake still leaves a durable question.
            if question {
                state
                    .store
                    .supersede_child_steer(operation_id, &observed.marker)
                    .await
                    .map_err(crate::orchestration_store_error)?;
            }
            if let Some((session, delivery)) = wake {
                let context = crate::exact_orchestration_context(state, session).await?;
                crate::interaction_wake::wake_exact_session_delivery(
                    state,
                    session,
                    &context,
                    &mut [delivery],
                    now,
                    true,
                )
                .await?;
            }
            child.sent(&observed);
            return Ok(None);
        }
    };
    Ok(Some(ChildDelivery::Chat(Box::new(ChildNotice {
        target: ChildNoticeTarget::Binding(Box::new(binding)),
        update: NoticeUpdate {
            operation_id: operation_id.clone(),
            heard_turn: child.heard_turn.clone(),
            outcome: Some(NoticeOutcome {
                earlier_input_id: input_id(operation_id, &parent, &observed.marker),
                terminal_message_id: interaction_id(operation_id, &parent, &observed.marker),
                old_news,
                marker: observed.marker,
                outcome: observed.outcome,
                agent_id: child.agent_id.clone(),
                name: child.name.clone(),
                markdown,
            }),
        },
    }))))
}

fn marker_already_reported_result(marker: &str) -> bool {
    marker.starts_with("turn_completed:")
        || marker.starts_with("first_prompt:")
        || marker.starts_with("error:")
        || marker.starts_with("exited:")
        || marker.starts_with("session_ended:")
        || marker.starts_with("stopped:")
}

/// Durable check across restarts that the parent has not already been told of
/// a finished turn, first-prompt loss, error, or end for `operation_id`.
async fn parent_already_heard_result(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    child: &LinkedChild,
) -> Result<bool, BackendDispatchError> {
    if child.heard_turn.is_some()
        || child
            .delivered
            .as_deref()
            .is_some_and(marker_already_reported_result)
    {
        return Ok(true);
    }
    if let Some(notice) = state
        .store
        .child_result_notice(operation_id)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?
        && (notice.heard_turn.is_some()
            || notice
                .heard
                .as_deref()
                .is_some_and(marker_already_reported_result)
            || notice
                .pending
                .as_ref()
                .is_some_and(|p| marker_already_reported_result(&p.marker))
            || notice
                .heard_part
                .as_ref()
                .is_some_and(|p| marker_already_reported_result(&p.marker)))
    {
        return Ok(true);
    }
    state
        .store
        .terminal_child_result_already_sent(operation_id)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))
}

fn unfinished_run_prefix(operation_id: &OperationIdV1) -> String {
    let mut hash = Sha256::new();
    hash.update(b"dure-child-unfinished-run/v1\0");
    hash.update(operation_id.as_str().as_bytes());
    let hex: String = hash.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("child-unfinished-{hex}-")
}

/// Sends ONE durable notice to the parent when a child rested >= 1 h (or hit
/// `RepairRequired`) without finishing and no turn, first-prompt loss, error,
/// or end was already delivered (including across restarts). Explicit stops
/// never send a second message here: they enrich `"was stopped"` in place
/// above or stay quiet in Work (#4859).
async fn maybe_deliver_unfinished(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    child: &mut LinkedChild,
    allow_repair: bool,
) -> Result<(), BackendDispatchError> {
    if !matches!(child.parent, LinkedParent::Here(_)) {
        return Ok(());
    }
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    let has_host = child.terminal.is_some();
    let fresh_host = has_host && !child.unfinished_checked_with_host;
    if now.saturating_sub(child.created_at_ms) > OLD_RUN_MS
        || (!fresh_host
            && child.unfinished_checked_at_ms > 0
            && now.saturating_sub(child.unfinished_checked_at_ms) < EPISODE_CHECK_INTERVAL_MS)
    {
        return Ok(());
    }
    if parent_already_heard_result(state, operation_id, child).await? {
        child.unfinished_checked_at_ms = now;
        child.unfinished_checked_with_host |= has_host;
        return Ok(());
    }
    let host = child.terminal.as_ref().map(|reading| &reading.inspection);
    let Some(unfinished) =
        crate::agent_unfinished::evaluate(state, &child.agent_id, host, now).await?
    else {
        child.unfinished_checked_at_ms = now;
        child.unfinished_checked_with_host |= has_host;
        return Ok(());
    };
    child.unfinished_checked_at_ms = now;
    child.unfinished_checked_with_host |= has_host;
    let eligible = match unfinished.trigger {
        dure_app::AgentUnfinishedTriggerV1::Rested => true,
        dure_app::AgentUnfinishedTriggerV1::Ended => {
            allow_repair && unfinished.episode.starts_with("repair:")
        }
        dure_app::AgentUnfinishedTriggerV1::Stopped => false,
    };
    if !eligible
        || child.episode_handled.as_deref().is_some_and(|sent| {
            crate::agent_unfinished::episode_matches_dismissal(sent, &unfinished.episode)
        })
    {
        return Ok(());
    }
    let title = format!("{} ended without a result", child.name);
    let mut markdown = format!(
        "Your child Run **{}** ended without a result.\n",
        child.name
    );
    if let Some(summary) = unfinished.worktree.as_ref().and_then(|w| w.summary()) {
        markdown.push_str(&format!("\nUnfinished work in its worktree: {summary}.\n"));
    }
    if let Some(sentence) = unfinished.last_sentence.as_deref() {
        markdown.push_str(&format!("\nLast line:\n\n> {sentence}\n"));
    }
    markdown.push_str(&format!(
        "\nContinue it with `dure send {} <text>`.\nAgent `{}` · Run `{}`.\n",
        child.name,
        child.agent_id.as_str(),
        operation_id.as_str()
    ));
    send_episode(
        state,
        operation_id,
        child,
        unfinished.episode,
        title,
        markdown,
    )
    .await
}

const QUIET: &str = "quiet:";
pub(crate) const QUIET_HEADLINE: &str = "has had no output for at least an hour";
pub(crate) const QUIET_DETAIL: &str = "went at least an hour with no output and very little CPU use during a turn. A command may be waiting";

/// The Host owns the clock and the CPU test. A different quiet interval in
/// the same turn is new information, even if we missed the intervening output.
fn quiet_episode(inspection: &HmuxSessionInspection) -> Option<String> {
    let since = inspection
        .agent_runtime_state
        .as_ref()?
        .quiet_since_unix_ms()?;
    Some(format!("{QUIET}{}:{since}", inspection.terminal_epoch))
}

async fn report_quiet(
    state: &ServiceState,
    run: &OperationIdV1,
    child: &mut LinkedChild,
    episode: String,
) -> Result<(), BackendDispatchError> {
    if child.episode_handled.as_ref() == Some(&episode) {
        return Ok(());
    }
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    if now < child.quiet_retry_at_ms {
        return Ok(());
    }
    child.quiet_retry_at_ms = now.saturating_add(EPISODE_CHECK_INTERVAL_MS);
    let Some(waiting) = deliberate_wait(state, child).await else {
        return Ok(());
    };
    if waiting {
        child.episode_handled = Some(episode.clone());
    } else if let LinkedParent::Client(parent) = &child.parent {
        let Some(_delivery) = child.committing(state).await? else {
            return Ok(());
        };
        if leave_for_client(
            state,
            run,
            child,
            &episode,
            parent,
            ClientOutboxChildOutcomeV1::Quiet,
            None,
        )
        .await?
        {
            child.episode_handled = Some(episode.clone());
        }
    } else {
        let title = format!("{} {QUIET_HEADLINE}", child.name);
        let check = if child.terminal.is_some() {
            format!(
                "Check its current terminal with `dure read {}`.",
                child.agent_id
            )
        } else {
            format!(
                "Check its conversation with `dure transcript {}`.",
                child.agent_id
            )
        };
        let markdown = format!(
            "Your child Run **{}** {QUIET_DETAIL}.\n\n{check}\nAgent `{}` · Run `{run}`.\n",
            child.name, child.agent_id
        );
        send_episode(state, run, child, episode.clone(), title, markdown).await?;
    }
    if child.episode_handled.as_ref() == Some(&episode) {
        child.quiet_retry_at_ms = 0;
    }
    Ok(())
}

/// Check on the child's backend, also for older Hosts. Missing process
/// evidence postpones only this notice.
async fn deliberate_wait(state: &ServiceState, child: &LinkedChild) -> Option<bool> {
    if state
        .heavy_turns
        .waiting_by_agent()
        .contains_key(child.agent_id.as_str())
    {
        return Some(true);
    }
    let Some(terminal) = &child.terminal else {
        // A Chat driver already excluded deliberate waits in its own tree.
        return Some(false);
    };
    let provider = terminal.inspection.live_provider_process()?;
    crate::agent_runtime_transition_apply::left_work::has_dure_wait(provider).await
}

fn episode_ids(run: &OperationIdV1, original: &ChildParent, episode: &str) -> InboxMessageIds {
    let digest = outcome_digest(
        run,
        original,
        crate::agent_unfinished::notice_episode_key(episode),
    );
    if episode.starts_with(QUIET) {
        InboxMessageIds {
            interaction_id: format!("message.child-quiet.{digest}"),
            input_id: format!("child-quiet-{digest}"),
        }
    } else {
        InboxMessageIds {
            interaction_id: format!("message.child-unfinished.{digest}"),
            input_id: format!("{}{digest}", unfinished_run_prefix(run)),
        }
    }
}

/// A transfer can still be pending after the recipient took the notice.
/// Check all routes, including a possible terminal write. Chat can keep an
/// attempted steer even when it refused it, so also check its queued copy.
async fn quiet_notice_taken(
    state: &ServiceState,
    outcome: &str,
    ids: &InboxMessageIds,
) -> Result<bool, BackendDispatchError> {
    use crate::agent_conversation_api::{InputState, refused_steer_requeue_id};
    if state
        .store
        .terminal_child_outcome_delivered(outcome)
        .await
        .map_err(crate::orchestration_store_error)?
        || state
            .store
            .child_typing_attempted(outcome, &ids.typing_key())
            .await
            .map_err(crate::orchestration_store_error)?
    {
        return Ok(true);
    }
    let id = dure_app::AgentClientMessageIdV1::new(&ids.input_id)
        .map_err(|_| BackendDispatchError::from("agent_inbox_input_invalid"))?;
    for session in state
        .store
        .child_notice_sessions(&id)
        .await
        .map_err(crate::orchestration_store_error)?
    {
        let conversations = &state.agent_conversations;
        let mut status = conversations
            .input_state(&session, &id)
            .await
            .map_err(|error| BackendDispatchError::from(error.code()))?;
        if status == InputState::SteerRefused {
            let queued = refused_steer_requeue_id(&id)
                .map_err(|error| BackendDispatchError::from(error.code()))?;
            status = conversations
                .input_state(&session, &queued)
                .await
                .map_err(|error| BackendDispatchError::from(error.code()))?;
        }
        match status {
            InputState::Undelivered | InputState::SteerRefused => {}
            InputState::Awaiting => return Err("agent_inbox_silent".into()),
            InputState::Queued | InputState::Taken | InputState::Canceled => return Ok(true),
        }
    }
    Ok(false)
}

/// The original parent fixes the IDs, the current one receives the notice.
/// An episode never settles a turn or displaces a pending result.
async fn send_episode(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    child: &mut LinkedChild,
    episode: String,
    title: String,
    markdown: String,
) -> Result<(), BackendDispatchError> {
    let LinkedParent::Here(parent) = &child.parent else {
        return Ok(());
    };
    let ids = episode_ids(
        operation_id,
        match &child.recorded {
            LinkedParent::Here(original) => original,
            _ => parent,
        },
        &episode,
    );
    let quiet = episode.starts_with(QUIET);
    let taken = if quiet {
        quiet_notice_taken(state, &ids.interaction_id, &ids).await?
    } else {
        state
            .store
            .terminal_child_outcome_read(&ids.interaction_id)
            .await
            .map_err(crate::orchestration_store_error)?
    };
    if taken || transfers::waiting(state, &ids.interaction_id).await? {
        child.episode_handled = Some(episode);
        return Ok(());
    }
    let (recipient, _) = recipient(state, &child.agent_id, parent).await?;
    let inbox = match AgentInbox::waking(state, &recipient).await {
        Ok(Some(AgentInbox::Resting(Resting {
            has_inbox: false, ..
        })))
        | Ok(None)
        | Err(_) => return Ok(()),
        Ok(Some(inbox)) => inbox,
    };
    // When a terminal has no readable transcript (`rest:term:...`), including
    // after hibernation/restart or after a previously readable transcript file
    // disappears, skip if the parent already received an unfinished notice for
    // this Run.
    if crate::agent_unfinished::needs_run_unfinished_dedup(&episode) {
        let already_sent = match &inbox {
            AgentInbox::Conversation(binding) => state
                .store
                .chat_child_unfinished_already_sent(
                    &binding.interaction_session_id,
                    &unfinished_run_prefix(operation_id),
                )
                .await
                .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))?,
            _ => state
                .store
                .terminal_child_unfinished_already_sent(operation_id)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))?,
        };
        if already_sent {
            child.episode_handled = Some(episode);
            return Ok(());
        }
    }
    let Some(_delivery) = child.committing(state).await? else {
        return Ok(());
    };
    if matches!(inbox, AgentInbox::Session(_) | AgentInbox::Resting(_)) {
        let part = dure_app_sqlite::TerminalPart {
            run: operation_id.clone(),
            outcome_id: ids.interaction_id.clone(),
            marker: episode.clone(),
            outcome: None,
            name: child.name.clone(),
            title: title.clone(),
            markdown: markdown.clone(),
        };
        state
            .store
            .link_child_message(&[part], &ids.interaction_id)
            .await
            .map_err(crate::orchestration_store_error)?;
    }
    let outcome = ids.interaction_id.clone();
    inbox
        .deliver_with(
            state,
            InboxMessage {
                ids,
                title,
                markdown,
                from: None,
                hearing: Hearing::NextStep,
                chat_notice: None,
            },
            false,
            quiet.then_some(Typing::QuietChild(&outcome)),
            None,
        )
        .await?;
    child.episode_handled = Some(episode);
    Ok(())
}

/// Until when the Agent isn't worth a look, by its records alone, while its
/// runtime is changing or closed. One that a result wakes isn't away, and one
/// that rests at its usage limit is until that resets.
async fn away_until(state: &ServiceState, agent_id: &AgentIdV1, now: i64) -> Option<i64> {
    let recheck = now.saturating_add(PAUSE_RECHECK_MS);
    match read_from(&state.store, agent_id).await {
        Ok(AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close: None,
        }) => match message_wake(state, &transition).await {
            _ if transition.dormant_conversation().is_some() => None,
            MessageWake::Wakes => None,
            MessageWake::WaitsUntil(resets_at_ms) => Some(resets_at_ms.min(recheck)),
            MessageWake::Never => Some(recheck),
        },
        Ok(
            AgentRuntimeObservedV1::Transitioning { .. } | AgentRuntimeObservedV1::Closed { .. },
        ) => Some(recheck),
        _ => None,
    }
}

/// Who hears of the child: the parent its Run recorded, or for a Session that
/// an Agent ran in, that Agent. Message IDs stay those of the recorded parent,
/// so what it heard before it moved isn't sent again. Returns whether the
/// Session alone would not have been reached.
pub(crate) async fn recipient(
    state: &ServiceState,
    child: &AgentIdV1,
    parent: &ChildParent,
) -> Result<(ChildParent, bool), BackendDispatchError> {
    let ChildParent::Session(session) = parent else {
        return Ok((parent.clone(), false));
    };
    let Some(agent_id) = session_lead(&state.store, session, child).await? else {
        return Ok((parent.clone(), false));
    };
    let moved = match current_binding(state, &agent_id).await {
        CurrentBinding::Terminal(current) => current != *session,
        CurrentBinding::Chat => true,
        CurrentBinding::Unbound | CurrentBinding::Unknown => false,
    };
    Ok((
        ChildParent::Agent {
            agent_id,
            session: Some(session.clone()),
        },
        moved,
    ))
}

/// Sends the outcome to a terminal parent's inbox as its own Message.
async fn send_message(
    state: &ServiceState,
    inbox: AgentInbox,
    operation_id: &OperationIdV1,
    parent: &ChildParent,
    observed: &ObservedOutcome,
    child: &mut LinkedChild,
    (title, markdown): (String, String),
) -> Result<(), BackendDispatchError> {
    let from = requests::sender(&child.agent_id, operation_id, observed.outcome);
    let waiting = from.is_some() && observed.outcome != ChildOutcomeV1::Error;
    child.check_requests |= waiting;
    let mut id = interaction_id(operation_id, parent, &observed.marker);
    if !waiting && matches!(inbox, AgentInbox::Session(_) | AgentInbox::Resting(_)) {
        let part = dure_app_sqlite::TerminalPart {
            run: operation_id.clone(),
            outcome_id: id.clone(),
            marker: observed.marker.clone(),
            outcome: Some(observed.outcome),
            name: child.name.clone(),
            title: title.clone(),
            markdown: markdown.clone(),
        };
        state
            .store
            .link_child_message(&[part], &id)
            .await
            .map_err(crate::orchestration_store_error)?;
    }
    if waiting {
        let revision = state
            .store
            .settled_request_revision(&id)
            .await
            .map_err(crate::orchestration_store_error)?;
        if revision > 0 {
            id = format!("{id}.{revision}");
        }
    }
    let ids = InboxMessageIds {
        interaction_id: id,
        input_id: input_id(operation_id, parent, &observed.marker),
    };
    inbox
        .deliver(
            state,
            InboxMessage {
                ids,
                title,
                markdown,
                from,
                hearing: Hearing::NextStep,
                chat_notice: None,
            },
        )
        .await
}

/// Leaves the outcome for an agent of a computer in its client outbox. The
/// computer writes every word its agent reads, and quotes what the child
/// `said`: the start of its answer, the limit it stopped at, or the one-time
/// question it stands at.
async fn leave_for_client(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    child: &LinkedChild,
    marker: &str,
    parent: &AgentSpawnParentClientV1,
    outcome: ClientOutboxChildOutcomeV1,
    said: Option<String>,
) -> Result<bool, BackendDispatchError> {
    let response = said.and_then(|said| {
        let (paragraph, _) = first_paragraph(
            &said,
            CLIENT_OUTBOX_MAX_CHILD_RESPONSE_BYTES_V1 - '…'.len_utf8(),
        );
        client_outbox_child_response(&paragraph)
    });
    crate::client_outbox::leave_child_result(
        state,
        &client_entry_id(operation_id, parent, marker),
        parent,
        &ClientOutboxSenderV1::of(child.agent_id.clone(), &child.name),
        &ClientOutboxContentV1::ChildResult {
            operation_id: operation_id.clone(),
            outcome,
            response,
        },
    )
    .await
}

/// Whether this outcome is still to be read by the parent's computer.
async fn waits_for_client(
    state: &ServiceState,
    run: &OperationIdV1,
    parent: &AgentSpawnParentClientV1,
    marker: &str,
) -> Result<bool, BackendDispatchError> {
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    let status = state
        .store
        .client_outbox_status(&client_entry_id(run, parent, marker), now)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))?;
    Ok(status.is_some_and(|status| status.state == ClientOutboxStateV1::Queued))
}

async fn observe_child(
    state: &ServiceState,
    run: &OperationIdV1,
    child: &mut LinkedChild,
    notify: ChildResultNotifyV1,
) -> Result<Observation, BackendDispatchError> {
    let turns_reported = ChildOutcomeV1::TurnCompleted.reported_under(notify);
    // An inspection is kept only while the child runs on the Host it read.
    let held = child.terminal.take();
    let (selection, authority) = match child_runtime(state, &child.agent_id).await? {
        ChildRuntime::Terminal(selection, authority) => (selection, authority),
        ChildRuntime::Chat(binding) => {
            let observed = observe_chat_child(state, child, &binding, turns_reported).await?;
            // The conversation can be cached. Read live evidence from this
            // exact attachment again, even if no timeline row changed.
            if matches!(observed, Observation::Working(_))
                && let Ok(commands) = state.agent_conversation_runtimes.for_stop(&binding)
                && let Some(since) = commands.quiet_since_ms()
            {
                return Ok(Observation::Working(Some(format!(
                    "{QUIET}chat:{}:{since}",
                    binding.interaction_session_id
                ))));
            }
            return Ok(observed);
        }
        ChildRuntime::Stopped {
            operation_id,
            interface,
        } => {
            if !turns_reported && child.held_stop.as_ref() == Some(&operation_id) {
                return Ok(Observation::HeldStop);
            }
            if let Some(quiet) = stops::quiet_stop(
                state,
                run,
                &child.agent_id,
                &child.parent,
                &operation_id,
                interface,
                turns_reported,
            )
            .await?
            {
                if matches!(quiet, Observation::HeldStop) {
                    child.held_stop = Some(operation_id);
                }
                return Ok(quiet);
            }
            return Ok(Observation::Outcome(ObservedOutcome {
                outcome: ChildOutcomeV1::Stopped,
                interface,
                marker: stopped_marker(&operation_id),
                open_requests: Vec::new(),
                result: None,
                diagnostic: None,
                cloud_result: None,
                wait: None,
            }));
        }
        // One that never ran here is nobody's to hear about.
        ChildRuntime::Gone => return Ok(Observation::Gone),
        // One between runtimes reports once it settles.
        ChildRuntime::Changing => return Ok(Observation::Unknown),
    };
    let epoch = &authority.terminal_epoch;
    let archived = state.host_absences.archives(&authority);
    child.terminal = match held.filter(|held| held.authority == authority) {
        Some(held) => Some(held),
        None if archived => None,
        None => inspect_terminal(state, &selection, &authority)
            .await?
            .map(|inspection| {
                if let Ok(now) = now_ms() {
                    state
                        .agent_unfinished
                        .observe_inspection(&child.agent_id, &inspection, now);
                }
                if selection.provider_id.as_str() == "claude" {
                    let conversation =
                        crate::agent_runtime_transition_apply::native_source_conversation(
                            &authority,
                            &inspection,
                        );
                    state
                        .compactions
                        .observed(&child.agent_id, conversation.as_deref());
                }
                TerminalReading {
                    authority: authority.clone(),
                    inspection,
                }
            }),
    };
    let host = child.terminal.as_ref().map(|held| &held.inspection);
    let held = child.held_epoch.as_ref() == Some(epoch);
    let answer = if held {
        state.first_prompts.standing(epoch, host)
    } else {
        FirstPrompt::NotSaid
    };
    let (settlement, outcome) = after_loss(host, archived, answer);
    let turns = host
        .and_then(HmuxSessionInspection::turn_completed_count)
        .unwrap_or(0);
    // A person's own turn may already be over when we first see the loss.
    // Tell the parent what happened to its task first, then report that turn.
    if let FirstPrompt::LetGo(reason) = answer {
        // Skip the historical loss without spending the first reading. The
        // turn or exit behind it still needs its own old-news check below.
        if !child.read && child.prompt_failed {
            let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
            child.loss_told |= child.is_old(now);
        }
        let request = outcome
            .filter(|o| {
                matches!(
                    o,
                    ChildOutcomeV1::InputRequired | ChildOutcomeV1::ApprovalRequired
                )
            })
            .zip(host)
            .map(|(request, host)| outcome_marker(request, epoch, host));
        let loss = format!("first_prompt:{epoch}:{}", reason.as_str());
        // What waits for its lead has one place there, in a Chat's queue and
        // for another computer alike. The loss and an open request each keep
        // it until the lead has them.
        let request_waits = match (&child.parent, &request) {
            (_, None) => false,
            (LinkedParent::Here(_), Some(_)) => {
                child.waiting_in.is_some() && child.delivered == request
            }
            (LinkedParent::Client(parent), Some(request)) => {
                waits_for_client(state, run, parent, request).await?
            }
        };
        if child.loss_told
            && let LinkedParent::Client(parent) = &child.parent
            && waits_for_client(state, run, parent, &loss).await?
        {
            return Ok(Observation::Settled);
        }
        if !child.loss_told && !request_waits && ChildOutcomeV1::Error.reported_under(notify) {
            let wire = answer.wire().expect("a lost prompt carries a reason");
            let (why, send) =
                first_prompt_words::prompt_words(Some(&wire), &child.name, child.agent_id.as_str());
            let diagnostic = if settlement == "launch_failed" {
                let resume = if reason == AgentExited {
                    format!("Resume it: dure runs resume {}\n\n", child.agent_id)
                } else {
                    String::new()
                };
                format!(
                    "{why}\n\n{resume}Send it again: {} (a file with the prompt's text, of which Dure keeps no copy)",
                    send.unwrap_or_default()
                )
            } else {
                match why.rsplit_once(". ") {
                    Some((fact, _)) => format!("{fact}."),
                    None => why,
                }
            };
            return Ok(Observation::Outcome(ObservedOutcome {
                outcome: ChildOutcomeV1::Error,
                interface: AgentInterface::Terminal,
                marker: loss,
                open_requests: request.into_iter().collect(),
                result: None,
                diagnostic: Some(diagnostic),
                cloud_result: None,
                wait: None,
            }));
        }
        if settlement == "launch_failed" && outcome.is_none() {
            return Ok(Observation::Settled);
        }
    }
    // Only this reason already told the parent that the child ended.
    if held
        && outcome == Some(ChildOutcomeV1::Exited)
        && turns == 0
        && child.heard_turn.as_deref().is_none_or(is_loss)
    {
        let marker = format!("first_prompt:{epoch}:agent_exited");
        let unavailable = |_| BackendDispatchError::from("child_result_message_unavailable");
        let sent = async |marker: String| -> Result<bool, BackendDispatchError> {
            Ok(match &child.recorded {
                LinkedParent::Here(parent) => !state
                    .store
                    .orchestration_message_progress(&interaction_id(run, parent, &marker))
                    .await
                    .map_err(unavailable)?
                    .is_empty(),
                LinkedParent::Client(parent) => state
                    .store
                    .client_outbox_status(
                        &client_entry_id(run, parent, &marker),
                        now_ms()
                            .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
                    )
                    .await
                    .map_err(unavailable)?
                    .is_some(),
            })
        };
        if (child.delivered.as_ref() == Some(&marker) || sent(marker).await?)
            && !sent(format!("turn_completed:{epoch}:1")).await?
        {
            child.finished = true;
            return Ok(Observation::Settled);
        }
    }
    if archived {
        return Ok(Observation::Outcome(ObservedOutcome {
            outcome: ChildOutcomeV1::Exited,
            interface: AgentInterface::Terminal,
            marker: format!("exited:{epoch}"),
            result: terminal_source(&selection, &authority, host),
            open_requests: Vec::new(),
            diagnostic: None,
            cloud_result: None,
            wait: None,
        }));
    }
    let Some(inspection) = host else {
        return Ok(Observation::Unknown);
    };
    let Some(outcome) = outcome else {
        return Ok(if inspection.agent_runtime_state.is_some() {
            Observation::Working(quiet_episode(inspection))
        } else {
            Observation::Unknown
        });
    };
    let outcome = heard_first(
        outcome,
        &authority.terminal_epoch,
        inspection,
        child.heard_turn.as_deref(),
        turns_reported,
    );
    let marker = outcome_marker(outcome, &authority.terminal_epoch, inspection);
    // Only an answered turn has a final response; a pending question or
    // approval is the provider's prompt, not its result.
    let answered = matches!(
        outcome,
        ChildOutcomeV1::TurnCompleted | ChildOutcomeV1::Exited
    ) && turns > 0;
    let result = answered
        .then(|| terminal_source(&selection, &authority, Some(inspection)))
        .flatten();
    Ok(Observation::Outcome(ObservedOutcome {
        outcome,
        interface: AgentInterface::Terminal,
        marker,
        open_requests: Vec::new(),
        result,
        diagnostic: None,
        cloud_result: None,
        wait: None,
    }))
}

/// A chat child's newest outcome. A finished turn that has yet to reach
/// the parent may still be held back by background work.
async fn observe_chat_child(
    state: &ServiceState,
    child: &mut LinkedChild,
    binding: &AgentInteractionBindingV1,
    turns_reported: bool,
) -> Result<Observation, BackendDispatchError> {
    if let Some(reading) = &child.conversation
        && reading.interaction_session_id == binding.interaction_session_id
    {
        // Under attention-only notifications we skip the provider check below.
        // Enabling turn notices need not change the conversation.
        let check_work = turns_reported
            && matches!(&reading.observation, Observation::Outcome(current)
                if current.outcome == ChildOutcomeV1::TurnCompleted
                    && child.delivered.as_ref() != Some(&current.marker));
        if !check_work {
            return Ok(reading.observation.clone());
        }
    }
    if binding.provider_id.as_str() == "claude" {
        state.compactions.observed(
            &child.agent_id,
            binding.provider_conversation_ref.as_deref(),
        );
    }
    // A turn its parent doesn't hear of needs no word on background work.
    let Some(ChatReading {
        page,
        outcome,
        held,
        ..
    }) = read_running_chat(state, binding, turns_reported).await?
    else {
        // It moved to another runtime or can't be told yet; observe it later.
        return Ok(Observation::Unknown);
    };
    let open_requests = page
        .pending_requests
        .iter()
        .map(|pending| {
            let kind = if pending.request.kind == dure_app::AgentPendingRequestKindV1::Permission {
                ChildOutcomeV1::ApprovalRequired
            } else {
                ChildOutcomeV1::InputRequired
            };
            chat_marker(
                kind,
                &binding.interaction_session_id,
                pending.request.request_id.as_str(),
            )
        })
        .collect();
    // Dispatch can beat this pass, even finishing the next turn. Deliver
    // the lost client's own marker first. Leave the reading uncached so
    // the next pass can report the new result once the lead heard it.
    if outcome.as_ref().is_none_or(|current| {
        current.wait.is_none() && child.delivered.as_ref() != Some(&current.marker)
    }) && let Some(exit) = client_exit_before_queued_turn(&page)
    {
        let mut lost = ObservedOutcome::lost_client(&binding.interaction_session_id, &exit);
        if child.delivered.as_ref() != Some(&lost.marker) || child.waiting_in.is_some() {
            lost.open_requests = open_requests;
            return Ok(Observation::Outcome(lost));
        }
    }
    let observation = outcome.map_or(Observation::Working(None), |mut observed| {
        if !observed.outcome.ends_run() {
            observed.open_requests = open_requests;
        }
        Observation::Outcome(observed)
    });
    child.repairs = page
        .latest_failure
        .as_ref()
        .is_some_and(|failure| failure.held_until_ms.is_some());
    let heard = matches!(&observation, Observation::Outcome(outcome)
        if child.delivered.as_ref() == Some(&outcome.marker));
    child.conversation = (!held && (!child.repairs || heard)).then(|| ConversationReading {
        interaction_session_id: binding.interaction_session_id.clone(),
        observation: observation.clone(),
    });
    Ok(observation)
}

/// One reading of a chat child.
struct ChatReading {
    page: AgentTimelinePageV1,
    outcome: Option<ObservedOutcome>,
    /// Background work its provider reports still running held back the
    /// turn it finished. The reading isn't kept, since no conversation change
    /// announces when that work ends.
    held: bool,
    /// The provider reports such work, but couldn't say now whether any holds
    /// back the turn it finished.
    unsaid: bool,
}

/// A chat child's conversation tail and the outcome it reports, or `None`
/// once the conversation moved to another runtime. With `hold_turns`, a
/// finished turn is no outcome while its provider reports work it started
/// still running, or a turn the conversation records a moment later
/// (#2836); a provider that hasn't answered in time fails the reading,
/// since it may still say so. One that can't say leaves the turn as the
/// conversation gives it.
async fn read_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    hold_turns: bool,
) -> Result<Option<ChatReading>, BackendDispatchError> {
    let Some(page) = read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_conversation_unavailable"))?
    else {
        return Ok(None);
    };
    // Input behind a login the child's runtime could not be reattached on,
    // or behind a runtime only a person can start again, waits on that
    // error: the child needs attention, and nothing about it is settled, as
    // its input stays queued (#2662).
    let mut reading = ConversationOutcome::read(&page, &state.agent_conversation_runtimes);
    // An idle child settles on its newest finished turn, and an ended one
    // carries its answer, however far behind the tail that turn is.
    let settles_on_turn = reading.provider_exit.is_some()
        || (reading.activity.quiescent
            && reading.activity.attention == ConversationAttention::None);
    if reading.turn_completed.is_none() && settles_on_turn {
        reading.turn_completed = completed_turn_behind(&state.store, binding, OUTCOME_TAIL_ROWS)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_conversation_unavailable"))?;
    }
    let mut outcome = chat_outcome(&binding.interaction_session_id, &reading);
    if let Some(observed) = &mut outcome
        && observed.outcome == ChildOutcomeV1::Error
        && observed.wait.is_none()
        && binding.provider_id.as_str() == "codex"
        && let [.., error, failed] = page.rows.as_slice()
        && Some(&failed.item.item_id) == reading.latest_failure.as_ref()
        && error.item.turn_id == failed.item.turn_id
        && let dure_app::AgentTimelineItemBodyV1::Error { code, message } = &error.item.body
        && state
            .store
            .agent_runs_in_cloud(&binding.agent_id)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_conversation_unavailable"))?
    {
        observed.diagnostic = Some(cloud::failure_words(code, message));
    }
    let finished_turn = outcome
        .as_ref()
        .is_some_and(|observed| observed.outcome == ChildOutcomeV1::TurnCompleted);
    let (mut held, mut unsaid) = (false, false);
    if hold_turns && finished_turn {
        let runtimes = &state.structured_runtimes;
        let work = runtimes
            .source_work(binding, Instant::now() + BACKGROUND_WORK_READ)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_background_work_unanswered"))?;
        held = matches!(work, Some(ProviderWork::Turn | ProviderWork::Background));
        unsaid = work.is_none()
            && runtimes
                .resolve(&binding.provider_id)
                .is_some_and(|runtime| runtime.reports_background_work());
    }
    if held {
        outcome = None;
    }
    Ok(Some(ChatReading {
        page,
        outcome,
        held,
        unsaid,
    }))
}

/// [`read_chat`], for a child that isn't being stopped. It is `None` too while
/// an operation, such as a restarted backend's attach, may keep the provider
/// from saying whether work it started holds back the turn it finished.
async fn read_running_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    hold_turns: bool,
) -> Result<Option<ChatReading>, BackendDispatchError> {
    let agent = &binding.agent_id;
    let busy = state.agent_operations.try_acquire(agent).is_none();
    let reading = read_chat(state, binding, hold_turns).await?;
    Ok(reading.filter(|reading| !(busy && reading.unsaid)))
}

/// Where a launched child stands now, for a parent that asks
/// (`agent_spawn.children`).
pub(crate) struct ChildSettlement {
    /// The child's `settlement`. Its `state` is the outcome the parent's
    /// Messages report, or `working` while there is none. A terminal child
    /// whose Host reports no response state is `unobservable`, and a reading
    /// that failed is `unavailable`, never a state of the child. The newest
    /// finished turn is a terminal child's `turnCompletedCount` and a chat
    /// child's `turnCompletedSequence`, its position in the conversation.
    pub(crate) reading: Value,
    /// Names the outcome `reading` reports by the marker Messages use for that
    /// outcome, so a second question in one turn or a new exit reads as a new
    /// outcome and the same one read again does not. None while there is no
    /// outcome.
    pub(crate) outcome_id: Option<String>,
}

pub(crate) async fn settlement(state: &ServiceState, agent_id: &AgentIdV1) -> ChildSettlement {
    settlement_with_prompt(state, agent_id, None).await
}

/// Both answers use the same inspection and share the child's deadline.
pub(crate) async fn settlement_with_prompt(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    prompt: Option<(&AgentSpawnJournalReceiptV1, &mut FirstPrompt)>,
) -> ChildSettlement {
    let unavailable = |code: &str| ChildSettlement {
        reading: json!({ "state": "unavailable", "errorCode": code }),
        outcome_id: None,
    };
    let read = read_settlement(state, agent_id, prompt);
    match tokio::time::timeout(settlement_timeout(), read).await {
        Ok(Ok((reading, marker))) => ChildSettlement {
            reading,
            outcome_id: marker.as_deref().map(outcome_id),
        },
        Ok(Err(error)) => unavailable(&error.code),
        Err(_) => unavailable("child_settlement_timeout"),
    }
}

/// The child's reading, and the marker of the outcome it reports.
async fn read_settlement(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    prompt: Option<(&AgentSpawnJournalReceiptV1, &mut FirstPrompt)>,
) -> Result<(Value, Option<String>), BackendDispatchError> {
    let working = (json!({ "state": "working" }), None);
    Ok(match child_runtime(state, agent_id).await? {
        ChildRuntime::Stopped { operation_id, .. } => {
            if let Some((receipt, answer)) = prompt {
                use crate::agent_spawn_apply::{Ask, first_prompt_of_stopped};
                *answer = first_prompt_of_stopped(state, receipt, Ask::Host).await;
            }
            (
                json!({ "state": ChildOutcomeV1::Stopped.code() }),
                Some(stopped_marker(&operation_id)),
            )
        }
        ChildRuntime::Gone | ChildRuntime::Changing => working,
        ChildRuntime::Terminal(selection, authority) => {
            let archived = state.host_absences.archives(&authority);
            let host = if archived {
                None
            } else {
                inspect_terminal(state, &selection, &authority).await?
            };
            let host = host.as_ref();
            let answer = if let Some((receipt, answer)) = prompt {
                use crate::agent_spawn_apply::first_prompt_on;
                *answer = first_prompt_on(state, receipt, &selection, &authority, host).await;
                if archived && matches!(answer, FirstPrompt::NotSaid | FirstPrompt::Held) {
                    *answer = FirstPrompt::Unknown;
                }
                *answer
            } else {
                FirstPrompt::NotSaid
            };
            let (settled, outcome) = after_loss(host, archived, answer);
            if settled == "unavailable" {
                return Err("hmux_descriptor_unavailable".into());
            }
            let marker = if archived {
                Some(format!("exited:{}", authority.terminal_epoch))
            } else {
                outcome
                    .zip(host)
                    .map(|(outcome, host)| outcome_marker(outcome, &authority.terminal_epoch, host))
            };
            (
                json!({
                    "state": settled,
                    "turnCompletedCount": host.and_then(HmuxSessionInspection::turn_completed_count).map(|n| n.to_string()),
                }),
                marker,
            )
        }
        ChildRuntime::Chat(binding) => {
            let Some(ChatReading { page, outcome, .. }) =
                read_running_chat(state, &binding, true).await?
            else {
                return Ok(working);
            };
            let latest = latest_turn_completed(&state.store, &page.binding)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_conversation_unavailable"))?;
            (
                json!({
                    "state": outcome.as_ref().map_or("working", |observed| observed.outcome.code()),
                    "turnCompletedSequence": latest.map(|sequence| sequence.to_string()),
                }),
                outcome.map(|observed| observed.marker),
            )
        }
    })
}

fn chat_marker(outcome: ChildOutcomeV1, session: &AgentInteractionSessionIdV1, id: &str) -> String {
    format!("{}:{session}:{id}", outcome.code())
}

/// The outcome a chat conversation reports, if any. An ended provider is
/// known by its exit, and outranks everything the conversation read before
/// it, since nothing runs it now; like a terminal's exit, it carries the
/// newest answer. A question or approval is known by the request the person
/// must answer, so two in one turn are two outcomes; a failure by its failed
/// turn, or by how its own login failed and the input queued first; a
/// result by the turn's `TurnCompleted` row. A running turn, queued input or
/// an active goal reports nothing. Input that waits on a person after a
/// refusal outranks an exit before it, such as the failed restart a failed
/// relaunch's park records: what the child needs is that person, and sending
/// more won't run. Only a provider exit outranks a login's wait. A Chat a
/// backend start left ended reports what it did before, which its parent
/// may have heard.
fn chat_outcome(
    interaction_session_id: &AgentInteractionSessionIdV1,
    reading: &ConversationOutcome,
) -> Option<ObservedOutcome> {
    let attention = (reading.activity.attention, &reading.attention_id);
    let wait = reading.activity.person_wait.as_ref();
    let resume_wait = wait.is_some_and(|wait| wait.waits_for != WaitsFor::Login);
    if wait.is_none()
        && let Some(exit) = &reading.client_exit
    {
        return Some(ObservedOutcome::lost_client(interaction_session_id, exit));
    }
    let exit = reading.exit_to_report().filter(|_| !resume_wait);
    let (outcome, id, result) = match (exit, attention) {
        (Some(exit), _) => (
            ChildOutcomeV1::SessionEnded,
            exit.as_str().to_owned(),
            chat_answer(reading),
        ),
        (None, (ConversationAttention::ApprovalRequired, Some(id))) => (
            ChildOutcomeV1::ApprovalRequired,
            id.as_str().to_owned(),
            None,
        ),
        (None, (ConversationAttention::InputRequired, Some(id))) => {
            (ChildOutcomeV1::InputRequired, id.as_str().to_owned(), None)
        }
        (None, (ConversationAttention::Error, _)) => match wait {
            Some(wait) => (ChildOutcomeV1::Error, wait.attention_id.clone(), None),
            None => (
                ChildOutcomeV1::Error,
                reading.latest_failure.as_ref()?.as_str().to_owned(),
                None,
            ),
        },
        (None, (ConversationAttention::None, _)) if reading.activity.quiescent => {
            let turn = reading.turn_completed.as_ref()?;
            (
                ChildOutcomeV1::TurnCompleted,
                turn.item_id.as_str().to_owned(),
                chat_answer(reading),
            )
        }
        _ => return None,
    };
    Some(ObservedOutcome {
        outcome,
        interface: AgentInterface::Chat,
        marker: chat_marker(outcome, interaction_session_id, &id),
        open_requests: Vec::new(),
        result,
        diagnostic: None,
        cloud_result: reading
            .turn_completed
            .as_ref()
            .filter(|_| outcome == ChildOutcomeV1::TurnCompleted)
            .and_then(|turn| turn.cloud_result.clone()),
        wait: wait.filter(|_| exit.is_none()).cloned(),
    })
}

/// A first prompt describes the start. Only the exact idle Host with no
/// later work can still be waiting for a replacement.
pub(crate) fn after_loss(
    host: Option<&HmuxSessionInspection>,
    archived: bool,
    prompt: FirstPrompt,
) -> (&'static str, Option<ChildOutcomeV1>) {
    use ChildOutcomeV1::Exited;
    let outcome = archived
        .then_some(Exited)
        .or_else(|| host.and_then(classify));
    let turns = host.and_then(HmuxSessionInspection::turn_completed_count);
    let waiting = turns == Some(0)
        && host.is_some_and(|h| h.controller_input_pending != Some(true) && h.is_agent_quiescent());
    let state = match (outcome, prompt) {
        (Some(Exited), FirstPrompt::LetGo(AgentExited)) if turns.unwrap_or(0) == 0 => {
            "launch_failed"
        }
        (Some(outcome), _) => outcome.code(),
        (None, FirstPrompt::LetGo(_)) if waiting => "launch_failed",
        (None, FirstPrompt::Unknown) if waiting => "unobservable",
        (None, _) if host.is_some_and(|h| h.agent_runtime_state.is_some()) => "working",
        (None, FirstPrompt::NotSaid) if host.is_some() => "unobservable",
        _ => "unavailable",
    };
    (state, outcome)
}

/// The outcome a terminal child's Host shows, by its marker, before
/// [`heard_first`] puts an unheard turn ahead of it. Two inspections that
/// show the same one tell a parent nothing new.
fn shown_outcome(
    inspection: &HmuxSessionInspection,
) -> (Option<String>, FirstPrompt, &'static str) {
    let prompt = inspection.first_prompt(&inspection.terminal_epoch);
    let (state, outcome) = after_loss(Some(inspection), false, prompt);
    (
        outcome
            .map(|o| outcome_marker(o, &inspection.terminal_epoch, inspection))
            .or_else(|| quiet_episode(inspection)),
        prompt,
        state,
    )
}

/// The outcome the Host reports, if any. Working, starting and background
/// work report nothing; silence and terminal output are never evidence.
pub(crate) fn classify(inspection: &HmuxSessionInspection) -> Option<ChildOutcomeV1> {
    if terminal_exited(inspection) {
        return Some(ChildOutcomeV1::Exited);
    }
    let runtime = inspection.agent_runtime_state.as_ref()?;
    match runtime.attention {
        AgentRuntimeAttention::InputRequired => {
            return Some(input_wait(inspection.host_input_reason()));
        }
        AgentRuntimeAttention::ApprovalRequired => return Some(ChildOutcomeV1::ApprovalRequired),
        AgentRuntimeAttention::Error => return Some(ChildOutcomeV1::Error),
        AgentRuntimeAttention::None => {}
    }
    // Tell the parent the answer is finished even if unreported background commands still run.
    (inspection.is_agent_quiescent() && inspection.turn_completed_count().unwrap_or(0) > 0)
        .then_some(ChildOutcomeV1::TurnCompleted)
}

/// What the parent hears now, given the child's current `outcome` and the
/// last finished turn it received. A turn that finished just before its
/// program opened a dialog, or before its unsent text held prompts long
/// enough, is still the parent's answer, so the parent hears that turn
/// first, with its result, then the wait. A turn it already heard, or a
/// policy that reports no turns, goes straight to the wait.
fn heard_first(
    outcome: ChildOutcomeV1,
    terminal_epoch: &str,
    inspection: &HmuxSessionInspection,
    heard_turn: Option<&str>,
    turns_reported: bool,
) -> ChildOutcomeV1 {
    let turn = ChildOutcomeV1::TurnCompleted;
    let unheard_turn = inspection.turn_completed_count().unwrap_or(0) > 0
        && heard_turn != Some(outcome_marker(turn, terminal_epoch, inspection).as_str());
    if outcome.follows_a_turn() && turns_reported && unheard_turn {
        turn
    } else {
        outcome
    }
}

/// Distinguishes this outcome from every earlier one of the same Run. A
/// provider exits once per terminal, and a finished turn is known by its
/// count. One turn can ask several questions or approvals, so a pending one
/// is also known by the ID the Host gave that request.
pub(crate) fn outcome_marker(
    outcome: ChildOutcomeV1,
    terminal_epoch: &str,
    inspection: &HmuxSessionInspection,
) -> String {
    if outcome == ChildOutcomeV1::Exited {
        return format!("exited:{terminal_epoch}");
    }
    let count = inspection.turn_completed_count().unwrap_or(0);
    let marker = format!("{}:{terminal_epoch}:{count}", outcome.code());
    match inspection.attention_id() {
        // A finished turn is known by its count alone, also while a dialog
        // its program opened after it is pending.
        Some(attention_id) if outcome != ChildOutcomeV1::TurnCompleted => {
            format!("{marker}:{attention_id}")
        }
        _ => marker,
    }
}

/// A child stopped through Dure ends its Run once.
fn stopped_marker(operation_id: &OperationIdV1) -> String {
    format!("stopped:{}", operation_id.as_str())
}

/// Names an outcome without its marker's parts, the same for every parent.
fn outcome_id(marker: &str) -> String {
    short_hex(&Sha256::digest(marker.as_bytes()))
}

fn short_hex(digest: &[u8]) -> String {
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Stable ID per outcome and parent. A request that returns after its
/// settlement was read adds the revision to this ID and idempotency key.
pub(crate) fn interaction_id(
    operation_id: &OperationIdV1,
    parent: &ChildParent,
    marker: &str,
) -> String {
    format!(
        "message.child-result.{}",
        outcome_digest(operation_id, parent, marker)
    )
}

/// One conversation input per outcome and parent, under the same digest as
/// [`interaction_id`].
pub(crate) fn input_id(operation_id: &OperationIdV1, parent: &ChildParent, marker: &str) -> String {
    format!(
        "child-result-{}",
        outcome_digest(operation_id, parent, marker)
    )
}

/// One client-outbox entry per outcome and parent on a computer: the same
/// outcome always maps to the same ID, so a restarted backend that sees it
/// again doesn't leave it twice. 32 hex digits, as an entry ID is.
pub(crate) fn client_entry_id(
    operation_id: &OperationIdV1,
    parent: &AgentSpawnParentClientV1,
    marker: &str,
) -> String {
    let mut hash = Sha256::new();
    for part in [
        "client-outbox.child-result",
        operation_id.as_str(),
        parent.client_id.as_str(),
        parent.agent_id.as_str(),
        marker,
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    short_hex(&hash.finalize())
}

fn outcome_digest(operation_id: &OperationIdV1, parent: &ChildParent, marker: &str) -> String {
    let (parent, workspace) = match parent {
        ChildParent::Session(session) => (
            session.session_id.as_str(),
            Some(session.workspace_id.as_str()),
        ),
        ChildParent::Agent { agent_id, .. } => (agent_id.as_str(), None),
    };
    dure_app::child_result_digest(operation_id, parent, workspace, marker)
}

/// What a child whose provider has not got past its start waits on, where its
/// Host says so. Only a person moves it on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartWait {
    /// Its account's sign-in, missing or expired.
    SignIn,
    /// Its provider's one-time question: today only Claude's, whether to turn
    /// on Code Mode (`AgentInputReason::FirstRunPrompt`).
    FirstRunPrompt,
    /// Something in its terminal nobody can name
    /// (`AgentInputReason::StartHeld`).
    Unnamed,
}

impl StartWait {
    fn of(inspection: &HmuxSessionInspection) -> Option<Self> {
        if inspection.is_signed_out() {
            return Some(Self::SignIn);
        }
        match inspection.host_input_reason()? {
            AgentInputReason::FirstRunPrompt => Some(Self::FirstRunPrompt),
            AgentInputReason::StartHeld => Some(Self::Unnamed),
            AgentInputReason::TerminalDialog
            | AgentInputReason::ResumeChoice
            | AgentInputReason::HeldPrompts
            | AgentInputReason::Unknown => None,
        }
    }

    /// The title of its Message, after its name.
    const fn phrase(self) -> &'static str {
        match self {
            Self::SignIn => "needs a sign-in",
            Self::FirstRunPrompt => "asks whether to turn on Code Mode",
            Self::Unnamed => "has not started",
        }
    }

    /// What it does, after its name.
    const fn state(self) -> &'static str {
        match self {
            Self::SignIn => {
                "is waiting for its account to be signed in, and only a person signs it in"
            }
            Self::FirstRunPrompt => {
                "is asking once whether to turn on Code Mode, and only a person decides that"
            }
            Self::Unnamed => {
                "has not reported a start. Even after folder trust, a new account may still ask the user to choose a theme and review the security notes"
            }
        }
    }

    /// What its parent does. Each is the person's to answer, so the parent is
    /// given no command that answers it.
    fn next(self, name: &str, agent_id: &AgentIdV1) -> String {
        let agent = agent_id.as_str();
        let ask = match self {
            Self::SignIn => "Ask the user to sign in in its terminal".to_owned(),
            Self::FirstRunPrompt => {
                "Ask the user to answer it in its terminal, and never answer it for them".to_owned()
            }
            Self::Unnamed => format!(
                "Read what it shows with `dure read {name}`, and ask the user to answer it in its terminal"
            ),
        };
        format!(
            "{ask}. `dure runs open {agent} --space SPACE` shows them that terminal in the app. It does no work until then."
        )
    }
}

/// What this backend knows of an outcome beyond its name.
#[derive(Clone, Copy)]
pub(crate) enum OutcomeDetail<'a> {
    /// The limit a child whose turn failed stopped at.
    Limit(&'a LimitStop),
    /// The input the child needs is what its start waits on.
    Start(StartWait),
}

/// The title and text of the Message about one outcome, with the `detail`
/// known of it.
pub(crate) fn result_message(
    name: &str,
    agent_id: &AgentIdV1,
    operation_id: &OperationIdV1,
    outcome: ChildOutcomeV1,
    interface: AgentInterface,
    final_response: Option<&str>,
    detail: Option<OutcomeDetail<'_>>,
) -> (String, String) {
    // A chat child has no terminal; its conversation is the record.
    let (record, command, target) = match interface {
        AgentInterface::Terminal => ("terminal", "dure read", name),
        AgentInterface::Chat => ("conversation", "dure transcript", agent_id.as_str()),
    };
    let limit = match detail {
        Some(OutcomeDetail::Limit(stop)) => Some(stop),
        Some(OutcomeDetail::Start(_)) | None => None,
    };
    let start = match detail {
        Some(OutcomeDetail::Start(wait)) if outcome == ChildOutcomeV1::InputRequired => Some(wait),
        _ => None,
    };
    let phrase = match detail {
        Some(OutcomeDetail::Limit(_)) => LimitStop::PHRASE,
        Some(OutcomeDetail::Start(wait)) => wait.phrase(),
        None => outcome.phrase(),
    };
    let title = format!("{name} {phrase}");
    let state = match outcome {
        ChildOutcomeV1::TurnCompleted => "finished a turn and is waiting for more work",
        ChildOutcomeV1::InputRequired => start.map_or("is waiting for input", StartWait::state),
        ChildOutcomeV1::DialogOpen => "has a dialog open in its terminal, which is answered there",
        ChildOutcomeV1::HeldPrompts => {
            "has unsent text at its prompt that holds the tracked and inbox messages sent to it; only a person can send or clear it in its terminal"
        }
        ChildOutcomeV1::ApprovalRequired => "is waiting for an approval",
        ChildOutcomeV1::Error => "stopped on an error and is waiting",
        ChildOutcomeV1::Exited => "exited",
        ChildOutcomeV1::SessionEnded => "is not running: its session ended",
        ChildOutcomeV1::Stopped => "was stopped",
    };
    let mut body = match limit {
        Some(stop) => format!(
            "Your child Run **{name}** {phrase} and is waiting. {}\n",
            stop.explained()
        ),
        None => format!("Your child Run **{name}** {state}.\n"),
    };
    let response = final_response
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let mut more = false;
    if let Some(response) = response {
        let links = pull_request_links(response);
        if !links.is_empty() {
            body.push_str("\nPull requests:\n");
            for link in links {
                body.push_str(&format!("- {link}\n"));
            }
        }
        let summary;
        (summary, more) = first_paragraph(response, SUMMARY_BYTES);
        body.push_str(if more {
            "\nFinal response, first paragraph:\n\n"
        } else {
            "\nFinal response:\n\n"
        });
        for line in summary.lines() {
            body.push_str(if line.is_empty() { ">" } else { "> " });
            body.push_str(line);
            body.push('\n');
        }
    }
    body.push('\n');
    if more {
        body.push_str(&format!(
            "Read the full response with `dure runs response {}`.\n",
            agent_id.as_str()
        ));
    }
    let next = match outcome {
        ChildOutcomeV1::InputRequired if start.is_some() => {
            start.map_or_else(String::new, |wait| wait.next(name, agent_id))
        }
        ChildOutcomeV1::Exited | ChildOutcomeV1::Stopped => {
            format!("Read its {record} with `{command} {target}`.")
        }
        // Its runtime stays. Input to an ended provider is refused, so a
        // resume starts it again first.
        ChildOutcomeV1::SessionEnded => format!(
            "Read why in its {record} with `{command} {target}`. Start it again with `dure runs resume {} --confirm-restart`, then send it work with `dure send {name} <text>`.",
            agent_id.as_str()
        ),
        // What it asks is the person's to answer.
        ChildOutcomeV1::InputRequired
        | ChildOutcomeV1::DialogOpen
        | ChildOutcomeV1::ApprovalRequired => match interface {
            // Guarded input waits while the prompt is open; only an explicit
            // `--ignore-draft` answers it from outside the terminal.
            AgentInterface::Terminal => format!(
                "Read its {record} with `{command} {target}`. `dure send` doesn't answer it: ask the user to answer it in its terminal. Only when the user asks you to, answer it with `dure send-keys {name} <key...> --ignore-draft`."
            ),
            // A message joins its turn or waits for the next one, and no
            // command answers the request.
            AgentInterface::Chat => {
                let mut next = format!(
                    "Read what it asks with `{command} {target}`. `dure send` doesn't answer it: ask the user to answer it in the Dure app, in this agent's chat."
                );
                if outcome == ChildOutcomeV1::ApprovalRequired {
                    next.push_str(" Without the app, the user can tell you to stop it and start the work again in a Run that asks for less: `dure run --help` says what each `--permission-override` allows. Don't choose that yourself.");
                }
                next
            }
        },
        // Tracked and inbox messages are agent prompts the text holds, and
        // each one sent again joins them. A plain guarded send is refused
        // and kept nowhere. Dure never sends or clears a person's text.
        ChildOutcomeV1::HeldPrompts => format!(
            "Read its {record} with `{command} {target}`. Tracked and inbox messages to it are held until a person sends or clears that text, so don't send those again; ask the user to send or clear it. The exception is a message you sent that still stands there: the agent never took it, and `dure enter {name} --ignore-draft` submits it once nothing else stands there. A plain `dure send {name}` that failed with `hmux_input_draft_pending` was not kept: send it again once the text is cleared, or with `--track` to have it delivered then."
        ),
        ChildOutcomeV1::TurnCompleted | ChildOutcomeV1::Error => match limit {
            // Work sent before the reset starts a turn that stops the same way.
            Some(stop) if stop.recovery != LimitRecovery::OnAnotherAccount => {
                let after_the_reset = match stop.recovery {
                    // A wait that ends early is no new outcome, so the parent
                    // hears where to see it.
                    LimitRecovery::ContinuesAt(_) => format!(
                        "Input sent before then takes over and ends that wait. `dure ls` shows the wait under CONTINUES; if it is gone before then, continue the child with `dure send {name} <text>` once the limit has reset."
                    ),
                    LimitRecovery::AwaitsReading => format!(
                        "Input sent before then takes over from it. If the child is still stopped well after the limit has reset, continue it with `dure send {name} <text>`."
                    ),
                    _ => format!(
                        "Once the limit has reset, continue it with `dure send {name} <text>`."
                    ),
                };
                format!(
                    "Read its {record} with `{command} {target}`. {after_the_reset} To go on sooner, move it to another account with `dure runs switch-account {} --account ACCOUNT --confirm-restart`, then send it work.",
                    agent_id.as_str()
                )
            }
            _ => format!(
                "Read its {record} with `{command} {target}`, or answer it with `dure send {name} <text>`."
            ),
        },
    };
    body.push_str(&format!(
        "{next}\nAgent `{}` · Run `{}` · outcome `{}`.\n",
        agent_id.as_str(),
        operation_id.as_str(),
        outcome.code()
    ));
    (title, body)
}

/// A chat child's queued input waits on its own login, which its runtime
/// could not be reattached on (#2662): why, in the words the CLI says for it,
/// and that sending it more won't run.
fn login_wait_state(code: &str, check: Option<&str>) -> String {
    let mut state = "is waiting for its account to be signed in again, with a prompt queued that it has not started. Sending it more won't run: what you send waits behind that prompt.".to_owned();
    if let Some(words) = crate::runtime_login_failures::login_words(code, check) {
        state = format!("{state} {words}");
    }
    state
}

/// A chat child's queued input waits for a person, as only a person can
/// start its runtime again after its refusal, `code` (#2662), and sending it
/// more won't run. Nothing of the refusal is in its conversation.
fn resume_wait_state(code: &str) -> String {
    format!(
        "is waiting for a person: Dure couldn't start its runtime again (`{code}`), and it has a prompt queued that it has not started. Sending it more won't run: what you send waits behind that prompt."
    )
}

/// What starts the child again: a Resume, with its command, after a person
/// fixes the cause when only a person can (#3475). The app says the same.
/// Both hold also while recovery still tries it on a timer.
fn resume_wait_next(agent: &str, waits_for: WaitsFor) -> String {
    let resume = format!("`dure runs resume {agent} --confirm-restart`");
    match waits_for {
        WaitsFor::Person => format!(
            "It waits for a person to fix what keeps it from starting, then to start it again with {resume}."
        ),
        _ => format!("Start it again with {resume}."),
    }
}

/// What a computer's parent hears of a person wait: its backend's words,
/// which the computer quotes.
fn person_wait_summary(agent_id: &AgentIdV1, wait: &PersonWait) -> String {
    match wait.waits_for {
        WaitsFor::Login => format!("It {}", login_wait_state(&wait.reason_code, wait.check)),
        waits_for => format!(
            "It {} {}",
            resume_wait_state(&wait.reason_code),
            resume_wait_next(agent_id.as_str(), waits_for)
        ),
    }
}

/// The Message a parent hears of a chat child whose queued input waits for a
/// person, with the command that starts it again.
fn resume_wait_message(
    name: &str,
    agent_id: &AgentIdV1,
    operation_id: &OperationIdV1,
    wait: &PersonWait,
) -> (String, String) {
    let agent = agent_id.as_str();
    let title = format!("{name} is waiting for a person");
    let body = format!(
        "Your child Run **{name}** {}

Read its conversation with `dure transcript {agent}`. {}
Agent `{agent}` · Run `{}` · outcome `{}`.
",
        resume_wait_state(&wait.reason_code),
        resume_wait_next(agent, wait.waits_for),
        operation_id.as_str(),
        ChildOutcomeV1::Error.code()
    );
    (title, body)
}

/// The Message a parent hears of a chat child whose queued input waits on
/// its own login: the error that is, and what helps, as the CLI says it for
/// a Resume of that login.
fn login_wait_message(
    name: &str,
    agent_id: &AgentIdV1,
    operation_id: &OperationIdV1,
    code: &str,
    check: Option<&str>,
) -> (String, String) {
    use crate::runtime_login_failures::{
        clears_by_switching_again, comes_back_by_itself, preparation_check_words,
    };
    let agent = agent_id.as_str();
    // Nothing tells the backend that a folder was fixed, so a Resume is what
    // tries that login again.
    let next = if check.and_then(preparation_check_words).is_some() {
        format!("Once that is fixed, resume it: `dure runs resume {agent}`.")
    } else if comes_back_by_itself(code) {
        "Once that account can be used again, it goes on with that prompt by itself.".to_owned()
    } else if clears_by_switching_again(code) {
        format!(
            "Switch it to that account again to resume with it: `dure runs switch-account {agent} --account ACCOUNT --confirm-restart`."
        )
    } else {
        "Ask the user to sign in to its account again.".to_owned()
    };
    let title = format!("{name} is waiting for its account to be signed in again");
    let body = format!(
        "Your child Run **{name}** {}

Read its conversation with `dure transcript {agent}`. {next}
Agent `{agent}` · Run `{}` · outcome `{}`.
",
        login_wait_state(code, check),
        operation_id.as_str(),
        ChildOutcomeV1::Error.code()
    );
    (title, body)
}

/// The answer's first paragraph, cut to [`SUMMARY_BYTES`], and whether any
/// of the answer was left out.
fn first_paragraph(response: &str, bytes: usize) -> (String, bool) {
    let mut end = response.len();
    let mut offset = 0;
    for line in response.split_inclusive('\n') {
        if offset > 0 && line.trim().is_empty() {
            end = offset;
            break;
        }
        offset += line.len();
    }
    let paragraph = response[..end].trim_end();
    let (shown, cut_short) = cut(paragraph, bytes);
    let mut summary = shown.trim_end().to_owned();
    if cut_short {
        summary.push('…');
    }
    (summary, cut_short || paragraph.len() < response.len())
}

/// GitHub pull request links named in a response, normalized and in order.
pub(crate) fn pull_request_links(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    for (start, _) in text.match_indices(GITHUB) {
        let path = &text[start + GITHUB.len()..];
        let mut parts = path.splitn(4, '/');
        let (Some(owner), Some(repository), Some("pull"), Some(number)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let digits: String = number.chars().take_while(char::is_ascii_digit).collect();
        if !github_name(owner) || !github_name(repository) || digits.is_empty() {
            continue;
        }
        let link = format!("{GITHUB}{owner}/{repository}/pull/{digits}");
        if !links.contains(&link) {
            links.push(link);
        }
        if links.len() == MAX_PULL_REQUESTS {
            break;
        }
    }
    links
}

fn github_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{AgentClientMessageIdV1, AgentTurnIdV1};
    use serde_json::json;

    fn inspection(lifecycle: &str, runtime: serde_json::Value) -> HmuxSessionInspection {
        inspection_with_capabilities(lifecycle, runtime, &[])
    }

    fn inspection_with_capabilities(
        lifecycle: &str,
        runtime: serde_json::Value,
        capabilities: &[&str],
    ) -> HmuxSessionInspection {
        serde_json::from_value(json!({
            "capabilities": capabilities,
            "schema_version": 1,
            "session_id": "child-session",
            "workspace_id": "child-workspace",
            "session_class": "managed",
            "lifecycle": lifecycle,
            "provider_id": "codex",
            "runner_principal": "runner",
            "runner_instance": "instance",
            "channel_epoch": "1",
            "host_instance_id": "host",
            "terminal_epoch": "terminal",
            "output_seq": "9",
            "health": if lifecycle == "exited" { "exited" } else { "healthy" },
            "agentRuntimeState": runtime,
            "controllerInputPending": false,
        }))
        .unwrap()
    }

    #[test]
    fn only_the_loss_or_what_it_is_told_before_proves_that_a_lead_heard_it() {
        for (marker, told) in [
            ("first_prompt:epoch:write_failed", true),
            ("turn_completed:epoch:1", true),
            ("exited:epoch", true),
            ("input_required:epoch:0:ask", false),
            ("dialog_open:epoch:0:trust", false),
            ("turn_completed:epoch-2:1", false),
            ("stopped:epoch", false),
        ] {
            assert_eq!(tells_the_loss(marker, "epoch"), told, "{marker}");
        }
    }

    #[test]
    fn a_second_send_counts_as_work_before_the_first_prompt_hook_reports() {
        let mut host = inspection("ready", runtime("waiting", "none", "0"));
        host.controller_input_pending = Some(true);
        assert_eq!(
            after_loss(
                Some(&host),
                false,
                FirstPrompt::LetGo(hmux_session_protocol::FreshPromptLetGoReason::WriteFailed)
            )
            .0,
            "working"
        );
    }

    #[test]
    fn a_held_first_prompt_is_listed_again_when_lost_without_an_activity_change() {
        let mut state = runtime("waiting", "none", "0");
        state["fresh_prompt"] = json!({"state":"held"});
        let before = inspection("ready", state.clone());
        state["fresh_prompt"] = json!({"state":"let_go","reason":"write_failed"});
        assert_ne!(
            shown_outcome(&before),
            shown_outcome(&inspection("ready", state))
        );
    }

    fn runtime(activity: &str, attention: &str, turns: &str) -> serde_json::Value {
        json!({
            "terminal_epoch": "terminal",
            "revision": "3",
            "observed_through_output_seq": "9",
            "turn_completed_count": turns,
            "lifecycle": "running",
            "activity": activity,
            "attention": attention,
            "attention_id": if attention == "none" { None } else { Some("attention-1") },
            "background_work": false,
        })
    }

    #[test]
    fn quiet_child_needs_a_foreground_turn_and_a_readable_host_timestamp() {
        let mut working = runtime("working", "none", "0");
        working["quiet_since_unix_ms"] = json!(1_700_000_000_000_u64);
        let inspect = |state| inspection("ready", state);
        let host = inspect(working.clone());
        assert!(quiet_episode(&host).is_some());
        assert!(classify(&host).is_none());
        for (key, value) in [
            ("quiet_since_unix_ms", json!(null)),
            ("quiet_since_unix_ms", json!("bad")),
            ("quiet_since_unix_ms", json!(0)),
            ("background_work", json!(true)),
            ("activity", json!("waiting")),
            ("lifecycle", json!("starting")),
            ("attention", json!("input_required")),
            ("compacting_since_unix_ms", json!(1)),
        ] {
            let mut changed = working.clone();
            changed[key] = value;
            assert!(quiet_episode(&inspect(changed)).is_none(), "{key}");
        }
    }

    #[test]
    fn current_program_work_vetoes_a_stop_beside_a_provider_report() {
        let mut state = runtime("waiting", "none", "1");
        state["source"] = json!("provider_event");
        state["program_status"] = json!({"app": "goose", "state": "working"});
        let mut host = inspection("ready", state);
        assert!(host.is_stop_boundary());
        host.provider_id = "goose".into();
        assert!(!host.is_stop_boundary());
    }

    #[test]
    fn program_turns_reach_a_parent_without_proving_a_fresh_restart_safe() {
        for source in ["controller_input", "process_lifecycle"] {
            for (status, count, attention, outcome) in [
                ("idle", "0", "none", None),
                ("done", "1", "none", Some(ChildOutcomeV1::TurnCompleted)),
                ("error", "0", "error", Some(ChildOutcomeV1::Error)),
            ] {
                let mut state = runtime("waiting", attention, count);
                state["source"] = json!(source);
                state["program_status"] = json!({"app": "goose", "state": status});
                let mut host = inspection("ready", state);
                host.provider_id = "goose".into();
                assert_eq!(classify(&host), outcome);
                assert!(!host.provider_reported());
                assert!(host.fresh_start_refusal().is_some());
                let quiet = attention == "none";
                assert_eq!(host.is_stop_boundary(), quiet, "{source} {status}");
                assert_eq!(host.is_agent_at_rest(), quiet);
                assert!(
                    host.agent_runtime_state
                        .as_ref()
                        .unwrap()
                        .may_be_at_rest("terminal")
                );
                assert_eq!(host.managed_stop_quiescence_fence().is_ok(), quiet);
                assert_eq!(stops::idle_stop(&host).is_some(), status == "done");
                assert_eq!(host.settled_untyped_error(), !quiet);
            }
        }
    }

    #[test]
    fn program_status_only_vetoes_stops_during_the_providers_own_work() {
        use hmux_session_protocol::{
            MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY as SCHEDULED,
            MANAGED_PROVIDER_SETTLED_ERROR_STOP_CAPABILITY as ERROR,
        };

        fn allowed(host: &HmuxSessionInspection) -> [bool; 6] {
            [
                host.managed_stop_quiescence_fence().is_ok(),
                host.is_agent_at_rest(),
                host.is_settled_with_background_work(),
                host.managed_stop_scheduled_work_fence().is_ok(),
                stops::idle_stop(host).is_some(),
                !crate::schedule_runtime::cleanup::terminal_busy(host),
            ]
        }

        let providers = [
            ("goose", "goose"),
            ("hermes", "hermes"),
            ("kimi", "kimi-code"),
            ("oh-my-pi", "omp"),
            ("copilot", "copilot"),
            ("codex", "goose"),
        ];
        let reports = [
            None,
            Some("idle"),
            Some("done"),
            Some("error"),
            Some("working"),
        ];
        for count in ["0", "1"] {
            // Base decisions in the order of allowed(), on a Host with both capabilities.
            let quiet = [true, true, false, false, count == "1", true];
            let error = [true, false, false, false, false, true];
            let background = [false, false, true, false, false, false];
            let scheduled = [false, true, true, true, false, false];
            for (activity, attention, busy, scheduled_only, base) in [
                ("waiting", "none", false, false, quiet),
                ("waiting", "error", false, false, error),
                ("working", "none", false, false, [false; 6]),
                ("working", "none", true, false, background),
                ("working", "none", true, true, scheduled),
            ] {
                let mut state = runtime(activity, attention, count);
                state["background_work"] = json!(busy);
                state["scheduled_only"] = json!(scheduled_only);
                for source in ["controller_input", "process_lifecycle", "provider_event"] {
                    state["source"] = json!(source);
                    for (provider, app) in providers {
                        for status in reports {
                            state["program_status"] =
                                json!(status.map(|s| json!({"app": app, "state": s})));
                            let mut host = inspection_with_capabilities(
                                "ready",
                                state.clone(),
                                &[SCHEDULED, ERROR],
                            );
                            host.provider_id = provider.into();
                            let veto = provider != "codex" && status == Some("working");
                            let expected = base.map(|admitted| admitted && !veto);
                            assert_eq!(host.program_prevents_stop(), veto, "{provider} {state}");
                            assert_eq!(host.is_stop_boundary(), expected[0], "{provider} {state}");
                            assert_eq!(allowed(&host), expected, "{provider} {state}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn host_states_classify_into_the_outcomes_a_parent_is_told() {
        let cases = [
            (
                inspection("ready", runtime("waiting", "none", "1")),
                Some(ChildOutcomeV1::TurnCompleted),
            ),
            // A fresh child at its prompt has answered nothing yet.
            (inspection("ready", runtime("waiting", "none", "0")), None),
            (inspection("ready", runtime("working", "none", "4")), None),
            (
                inspection("ready", runtime("working", "input_required", "0")),
                Some(ChildOutcomeV1::InputRequired),
            ),
            (
                inspection("ready", runtime("working", "approval_required", "2")),
                Some(ChildOutcomeV1::ApprovalRequired),
            ),
            (
                inspection("ready", runtime("waiting", "error", "2")),
                Some(ChildOutcomeV1::Error),
            ),
            (
                inspection("exited", runtime("waiting", "none", "2")),
                Some(ChildOutcomeV1::Exited),
            ),
            (inspection("ready", serde_json::Value::Null), None),
        ];
        for (observed, expected) in cases {
            assert_eq!(classify(&observed), expected);
        }
        // The Host's own wait for a dialog in the terminal has its own
        // outcome; a reason this backend does not know is plain input.
        let mut dialog = runtime("waiting", "input_required", "1");
        dialog["input_reason"] = json!("terminal_dialog");
        assert_eq!(
            classify(&inspection("ready", dialog)),
            Some(ChildOutcomeV1::DialogOpen)
        );
        let mut held = runtime("waiting", "input_required", "1");
        held["input_reason"] = json!("held_prompts");
        assert_eq!(
            classify(&inspection("ready", held)),
            Some(ChildOutcomeV1::HeldPrompts)
        );
        let mut newer = runtime("waiting", "input_required", "1");
        newer["input_reason"] = json!("signed_out");
        assert_eq!(
            classify(&inspection("ready", newer)),
            Some(ChildOutcomeV1::InputRequired)
        );
        let mut background = runtime("waiting", "none", "1");
        background["background_work"] = json!(true);
        assert_eq!(classify(&inspection("ready", background)), None);
    }

    #[test]
    fn a_stop_requires_an_idle_turn_without_a_draft_or_background_work() {
        let mut last = inspection("ready", runtime("waiting", "none", "2"));
        assert_eq!(
            stops::idle_stop(&last).unwrap().1,
            "turn_completed:terminal:2"
        );
        for pending in [Some(true), None] {
            last.controller_input_pending = pending;
            assert!(stops::idle_stop(&last).is_none());
        }
        let mut background = runtime("waiting", "none", "2");
        background["background_work"] = json!(true);
        for state in [background, runtime("waiting", "none", "0"), Value::Null] {
            assert!(stops::idle_stop(&inspection("ready", state)).is_none());
        }
    }

    #[test]
    fn each_pending_request_in_one_turn_is_its_own_outcome() {
        let pending = |attention: &str, attention_id: &str, turns: &str| {
            let mut state = runtime("working", attention, turns);
            state["attention_id"] = json!(attention_id);
            inspection("ready", state)
        };
        let marker = |outcome, observed: &HmuxSessionInspection| {
            outcome_marker(outcome, "terminal", observed)
        };
        let first = pending("approval_required", "attention-4", "1");
        let approval = ChildOutcomeV1::ApprovalRequired;
        assert_eq!(
            marker(approval, &first),
            "approval_required:terminal:1:attention-4"
        );
        // The same request observed again is the same outcome.
        assert_eq!(
            marker(approval, &first),
            marker(approval, &pending("approval_required", "attention-4", "1"))
        );
        // A later request in the same turn is a new one.
        assert_ne!(
            marker(approval, &first),
            marker(approval, &pending("approval_required", "attention-7", "1"))
        );
        assert_eq!(
            marker(
                ChildOutcomeV1::InputRequired,
                &pending("input_required", "attention-9", "1")
            ),
            "input_required:terminal:1:attention-9"
        );
        // A finished turn has no pending request, and an exit is once per terminal.
        let finished = inspection("ready", runtime("waiting", "none", "2"));
        assert_eq!(
            marker(ChildOutcomeV1::TurnCompleted, &finished),
            "turn_completed:terminal:2"
        );
        assert_eq!(
            marker(
                ChildOutcomeV1::Exited,
                &inspection("exited", runtime("waiting", "none", "2"))
            ),
            "exited:terminal"
        );
    }

    /// A child finishes its turn and its program then shows a dialog that
    /// outlasts the grace. The parent still hears the turn, with its result,
    /// before it hears about the dialog, and hears that turn only once.
    #[test]
    fn a_turn_finished_before_a_dialog_is_heard_first() {
        let mut state = runtime("waiting", "input_required", "2");
        state["attention_id"] = json!("attention-5");
        state["input_reason"] = json!("terminal_dialog");
        let dialog = inspection("ready", state);
        let turn = outcome_marker(ChildOutcomeV1::TurnCompleted, "terminal", &dialog);
        assert_eq!(turn, "turn_completed:terminal:2", "the turn's own marker");
        let heard = |heard_turn: Option<&str>, turns_reported| {
            heard_first(
                ChildOutcomeV1::DialogOpen,
                "terminal",
                &dialog,
                heard_turn,
                turns_reported,
            )
        };
        assert_eq!(heard(None, true), ChildOutcomeV1::TurnCompleted);
        assert_eq!(
            heard(Some("turn_completed:terminal:1"), true),
            ChildOutcomeV1::TurnCompleted
        );
        assert_eq!(heard(Some(&turn), true), ChildOutcomeV1::DialogOpen);
        assert_eq!(
            heard(None, false),
            ChildOutcomeV1::DialogOpen,
            "no turns reported"
        );
        assert_eq!(
            heard_first(
                ChildOutcomeV1::InputRequired,
                "terminal",
                &dialog,
                None,
                true
            ),
            ChildOutcomeV1::InputRequired,
            "a question the provider asked is its own outcome"
        );
        assert_eq!(
            outcome_marker(ChildOutcomeV1::DialogOpen, "terminal", &dialog),
            "dialog_open:terminal:2:attention-5"
        );
    }

    /// A child finishes its turn with unsent text at its prompt, and that
    /// text then holds the parent's messages past the grace. The parent
    /// hears the turn first, then that its messages wait on a person.
    #[test]
    fn a_turn_finished_before_unsent_text_held_prompts_is_heard_first() {
        let mut state = runtime("waiting", "input_required", "3");
        state["attention_id"] = json!("attention-8");
        state["input_reason"] = json!("held_prompts");
        let held = inspection("ready", state);
        let turn = outcome_marker(ChildOutcomeV1::TurnCompleted, "terminal", &held);
        let heard = |heard_turn: Option<&str>| {
            heard_first(
                ChildOutcomeV1::HeldPrompts,
                "terminal",
                &held,
                heard_turn,
                true,
            )
        };
        assert_eq!(heard(None), ChildOutcomeV1::TurnCompleted);
        assert_eq!(heard(Some(&turn)), ChildOutcomeV1::HeldPrompts);
        assert_eq!(
            outcome_marker(ChildOutcomeV1::HeldPrompts, "terminal", &held),
            "held_prompts:terminal:3:attention-8"
        );
    }

    #[test]
    fn interaction_ids_are_stable_per_outcome_and_parent() {
        let operation = OperationIdV1::new("operation-1").unwrap();
        let session = AgentSpawnParentV1 {
            session_id: "parent-session".into(),
            workspace_id: "parent-workspace".into(),
        };
        let parent = ChildParent::Session(session.clone());
        let first = interaction_id(&operation, &parent, "turn_completed:terminal:1");
        // A Session parent's IDs are the ones earlier backends opened.
        assert_eq!(
            first,
            "message.child-result.144db6004b00fc44799fac1c61721c38"
        );
        assert_eq!(
            first,
            interaction_id(&operation, &parent, "turn_completed:terminal:1")
        );
        assert!(first.len() <= agent_orchestration::domain::MAX_IDEMPOTENCY_KEY_BYTES);
        assert_ne!(
            first,
            interaction_id(&operation, &parent, "turn_completed:terminal:2")
        );
        let other_parent = ChildParent::Session(AgentSpawnParentV1 {
            workspace_id: "other-workspace".into(),
            ..session
        });
        assert_ne!(
            first,
            interaction_id(&operation, &other_parent, "turn_completed:terminal:1")
        );
        // Length-prefixed parts cannot collide by moving a separator.
        assert_ne!(
            interaction_id(&OperationIdV1::new("operation-1a").unwrap(), &parent, "b"),
            interaction_id(&operation, &parent, "ab")
        );
    }

    #[test]
    fn a_parent_agent_gets_its_own_stable_ids_for_messages_and_queued_input() {
        let operation = OperationIdV1::new("operation-1").unwrap();
        let agent = ChildParent::Agent {
            agent_id: AgentIdV1::new("agent-coordinator").unwrap(),
            session: None,
        };
        let marker = "turn_completed:terminal:1";
        assert_eq!(
            interaction_id(&operation, &agent, marker),
            "message.child-result.4fa7547f0075ac7b68562d4b06445149"
        );
        let input = input_id(&operation, &agent, marker);
        assert_eq!(input, "child-result-4fa7547f0075ac7b68562d4b06445149");
        assert_eq!(input, input_id(&operation, &agent, marker));
        assert!(AgentClientMessageIdV1::new(input.clone()).is_ok());
        assert!(AgentTurnIdV1::new(input.clone()).is_ok());
        assert_ne!(
            input,
            input_id(&operation, &agent, "turn_completed:terminal:2")
        );
        assert_ne!(
            input,
            input_id(
                &operation,
                &ChildParent::Agent {
                    agent_id: AgentIdV1::new("agent-other").unwrap(),
                    session: None,
                },
                marker
            )
        );
        // A Session recorded beside the Agent keeps the Agent's IDs.
        let with_session = ChildParent::Agent {
            agent_id: AgentIdV1::new("agent-coordinator").unwrap(),
            session: Some(AgentSpawnParentV1 {
                session_id: "parent-session".into(),
                workspace_id: "parent-workspace".into(),
            }),
        };
        assert_eq!(input_id(&operation, &with_session, marker), input);
    }

    #[test]
    fn delivery_to_a_parent_agent_is_advertised() {
        assert!(
            crate::control_plane_build_identity::capabilities()
                .iter()
                .any(|capability| capability == "agent_spawn.child_result_delivery.parent_agent.v1")
        );
    }

    #[test]
    fn the_recorded_parent_agent_is_used_before_a_parent_session() {
        let session = AgentSpawnParentV1 {
            session_id: "parent-session".into(),
            workspace_id: "parent-workspace".into(),
        };
        let agent = AgentIdV1::new("agent-coordinator").unwrap();
        let request = |parent: Option<AgentSpawnParentV1>, parent_agent: Option<&AgentIdV1>| {
            let mut request: AgentSpawnPreviewRequestV1 = serde_json::from_value(json!({
                "schemaVersion": 1,
                "idempotencyKey": "child",
                "projectId": "project-1",
                "providerId": "codex",
                "agentName": "fix-12",
                "worktree": { "kind": "project_root" },
                "permissionMode": "default",
                "promptDigest": null,
            }))
            .unwrap();
            request.parent = parent;
            request.parent_agent = parent_agent.map(|agent_id| dure_app::AgentSpawnParentAgentV1 {
                agent_id: agent_id.clone(),
            });
            request
        };
        assert_eq!(ChildParent::of(&request(None, None)), None);
        assert_eq!(
            ChildParent::of(&request(Some(session.clone()), None)),
            Some(ChildParent::Session(session.clone()))
        );
        assert_eq!(
            ChildParent::of(&request(None, Some(&agent))),
            Some(ChildParent::Agent {
                agent_id: agent.clone(),
                session: None,
            })
        );
        assert_eq!(
            ChildParent::of(&request(Some(session.clone()), Some(&agent))),
            Some(ChildParent::Agent {
                agent_id: agent,
                session: Some(session),
            })
        );
    }

    #[test]
    fn pull_request_links_are_found_normalized_and_deduplicated() {
        let text = "Opened https://github.com/hebbianai/dure/pull/512. Review \
            (https://github.com/hebbianai/dure/pull/512#issuecomment-1) and \
            https://github.com/other/repo.rs/pull/7/files; not \
            https://github.com/hebbianai/dure/issues/421 or https://github.com/a/pull/9 \
            or https://github.com/hebbianai/dure/pull/";
        assert_eq!(
            pull_request_links(text),
            [
                "https://github.com/hebbianai/dure/pull/512",
                "https://github.com/other/repo.rs/pull/7",
            ]
        );
        let many: String = (0..20)
            .map(|number| format!("https://github.com/o/r/pull/{number} "))
            .collect();
        assert_eq!(pull_request_links(&many).len(), MAX_PULL_REQUESTS);
    }

    /// A parent of a chat child whose queued prompt waits on its own login
    /// hears that sending more won't run, why in the CLI's words, and what
    /// helps as the CLI says it for a Resume of that login (#2662).
    #[test]
    fn a_child_waiting_on_its_login_is_not_to_be_sent_more() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (title, body) = login_wait_message(
            "fix-12",
            &agent,
            &operation,
            "codex_app_server_credential_unavailable",
            None,
        );
        assert_eq!(
            title,
            "fix-12 is waiting for its account to be signed in again"
        );
        assert_eq!(
            body,
            "Your child Run **fix-12** is waiting for its account to be signed in again, with a prompt queued that it has not started. Sending it more won't run: what you send waits behind that prompt. The session's provider says nobody is signed in to its account.\n\
             \nRead its conversation with `dure transcript agent-1`. Once that account can be used again, it goes on with that prompt by itself.\n\
             Agent `agent-1` · Run `operation-1` · outcome `error`.\n"
        );
        assert!(!body.contains("dure send"));
        let next = |code| login_wait_message("fix-12", &agent, &operation, code, None).1;
        assert!(next("claude_conversation_credential_stale").contains(
            "The session's account was registered again since the session started, so the session no longer runs on the login it names.\n\
             \nRead its conversation with `dure transcript agent-1`. Switch it to that account again to resume with it: `dure runs switch-account agent-1 --account ACCOUNT --confirm-restart`.\n"
        ));
        assert!(
            next("codex_app_server_credential_stale")
                .contains("Ask the user to sign in to its account again.")
        );
        // A code the clients don't word says only that it waits.
        let unknown = next("provider_login_v9");
        assert!(unknown.contains("waits behind that prompt.\n"), "{unknown}");
        assert!(!unknown.contains("provider_login_v9"));
        assert_eq!(
            person_wait_summary(
                &agent,
                &crate::runtime_login_failures::PersonWait {
                    reason_code: "codex_app_server_credential_unavailable".into(),
                    check: None,
                    waits_for: WaitsFor::Login,
                    attention_id: String::new(),
                }
            ),
            "It is waiting for its account to be signed in again, with a prompt queued that it has not started. Sending it more won't run: what you send waits behind that prompt. The session's provider says nobody is signed in to its account."
        );
        // A login refused by a check of its account's folder names that
        // check and its fix, and a Resume as what tries the login again.
        let (_, linked) = login_wait_message(
            "fix-12",
            &agent,
            &operation,
            "managed_provider_credential_unavailable",
            Some("provider_account_login_untrusted"),
        );
        assert!(linked.contains(
            "The session's account can't be used on this backend: its sign-in is not a private file of this user, a link for example, so remove the account and add it again.\n\
             \nRead its conversation with `dure transcript agent-1`. Once that is fixed, resume it: `dure runs resume agent-1`.\n"
        ), "{linked}");
        assert!(!linked.contains("folder is missing"));
    }

    #[test]
    fn a_finished_turn_quotes_its_first_paragraph_and_names_its_pull_requests() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (title, body) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::TurnCompleted,
            AgentInterface::Terminal,
            Some(
                "Done: fixed the race.\nTests pass.\n\nPR: https://github.com/hebbianai/dure/pull/512\n",
            ),
            None,
        );
        assert_eq!(title, "fix-12 finished a turn");
        assert_eq!(
            body,
            "Your child Run **fix-12** finished a turn and is waiting for more work.\n\
             \nPull requests:\n- https://github.com/hebbianai/dure/pull/512\n\
             \nFinal response, first paragraph:\n\n> Done: fixed the race.\n> Tests pass.\n\
             \nRead the full response with `dure runs response agent-1`.\n\
             Read its terminal with `dure read fix-12`, or answer it with `dure send fix-12 <text>`.\n\
             Agent `agent-1` · Run `operation-1` · outcome `turn_completed`.\n"
        );
    }

    #[test]
    fn a_parent_hears_where_a_cloud_childs_changes_are_only_for_its_finished_turn() {
        use crate::agent_conversation_outcome::{CompletedTurn, ConversationActivity};
        use dure_app::AgentTimelineItemIdV1;

        let session = AgentInteractionSessionIdV1::new("chat-1").unwrap();
        let mut reading = ConversationOutcome {
            activity: ConversationActivity {
                working: false,
                attention: ConversationAttention::None,
                quiescent: true,
                last_activity_ms: 1,
                person_wait: None,
            },
            attention_id: None,
            turn_completed: Some(CompletedTurn {
                item_id: AgentTimelineItemIdV1::new("completed-3").unwrap(),
                final_response: Some("Done.".into()),
                cloud_result: Some("Its changes are in this project.".into()),
            }),
            latest_failure: Some(AgentTimelineItemIdV1::new("failed-4").unwrap()),
            provider_exit: None,
            client_exit: None,
            left_ended: false,
        };
        let told = chat_outcome(&session, &reading).unwrap().cloud_result;
        assert_eq!(told.unwrap(), "Its changes are in this project.");
        reading.activity.attention = ConversationAttention::Error;
        assert_eq!(chat_outcome(&session, &reading).unwrap().cloud_result, None);
    }

    #[test]
    fn a_short_answer_is_quoted_whole_without_a_pointer_to_the_rest() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (_, body) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::Exited,
            AgentInterface::Terminal,
            Some("  Done.\n"),
            None,
        );
        assert_eq!(
            body,
            "Your child Run **fix-12** exited.\n\
             \nFinal response:\n\n> Done.\n\
             \nRead its terminal with `dure read fix-12`.\n\
             Agent `agent-1` · Run `operation-1` · outcome `exited`.\n"
        );
    }

    #[test]
    fn other_outcomes_state_what_happened_without_a_response() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        for (outcome, title, state) in [
            (
                ChildOutcomeV1::InputRequired,
                "fix-12 needs input",
                "is waiting for input",
            ),
            (
                ChildOutcomeV1::DialogOpen,
                "fix-12 has a dialog open",
                "has a dialog open in its terminal, which is answered there",
            ),
            (
                ChildOutcomeV1::HeldPrompts,
                "fix-12 has an unsent draft",
                "has unsent text at its prompt that holds the tracked and inbox messages sent to it; only a person can send or clear it in its terminal",
            ),
            (
                ChildOutcomeV1::ApprovalRequired,
                "fix-12 needs approval",
                "is waiting for an approval",
            ),
            (
                ChildOutcomeV1::Error,
                "fix-12 stopped on an error",
                "stopped on an error and is waiting",
            ),
            (ChildOutcomeV1::Exited, "fix-12 exited", "exited"),
            (ChildOutcomeV1::Stopped, "fix-12 was stopped", "was stopped"),
        ] {
            let (shown, body) = result_message(
                "fix-12",
                &agent,
                &operation,
                outcome,
                AgentInterface::Terminal,
                None,
                None,
            );
            assert_eq!(shown, title);
            assert!(body.starts_with(&format!("Your child Run **fix-12** {state}.\n")));
            assert!(!body.contains("Final response"));
            assert!(body.contains(&format!("outcome `{}`", outcome.code())));
            assert_eq!(body.contains("dure send"), !outcome.ends_run());
        }
    }

    /// Only tracked and inbox messages are agent prompts the text holds; a
    /// plain guarded `dure send` is refused and kept nowhere, so the parent
    /// is told which to leave alone and which to send again.
    #[test]
    fn held_messages_say_which_sends_are_kept_and_which_to_send_again() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (_, body) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::HeldPrompts,
            AgentInterface::Terminal,
            None,
            None,
        );
        assert_eq!(
            body,
            "Your child Run **fix-12** has unsent text at its prompt that holds the tracked and inbox messages sent to it; only a person can send or clear it in its terminal.\n\
             \nRead its terminal with `dure read fix-12`. Tracked and inbox messages to it are held until a person sends or clears that text, so don't send those again; ask the user to send or clear it. The exception is a message you sent that still stands there: the agent never took it, and `dure enter fix-12 --ignore-draft` submits it once nothing else stands there. A plain `dure send fix-12` that failed with `hmux_input_draft_pending` was not kept: send it again once the text is cleared, or with `--track` to have it delivered then.\n\
             Agent `agent-1` · Run `operation-1` · outcome `held_prompts`.\n"
        );
    }

    /// Only what is known is said: a reset nothing named, or a recovery that
    /// has not decided, is never made up. What continues the child, and when
    /// work sent to it runs, follow what recovery does.
    #[test]
    fn a_limit_says_when_it_resets_and_what_continues_the_child() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let message = |resets_at_ms, recovery| {
            result_message(
                "fix-12",
                &agent,
                &operation,
                ChildOutcomeV1::Error,
                AgentInterface::Chat,
                None,
                Some(OutcomeDetail::Limit(&LimitStop {
                    resets_at_ms,
                    recovery,
                })),
            )
        };
        let reset = Some(1_800_000_000_000);
        let (title, body) = message(reset, LimitRecovery::LeavesStopped);
        assert_eq!(title, "fix-12 stopped at its provider's limit");
        assert_eq!(
            body,
            "Your child Run **fix-12** stopped at its provider's limit and is waiting. The limit resets at 2027-01-15 08:00 UTC. Account recovery does not continue it, and the reset alone does not start it again.\n\
             \nRead its conversation with `dure transcript agent-1`. Once the limit has reset, continue it with `dure send fix-12 <text>`. To go on sooner, move it to another account with `dure runs switch-account agent-1 --account ACCOUNT --confirm-restart`, then send it work.\n\
             Agent `agent-1` · Run `operation-1` · outcome `error`.\n"
        );
        let (_, body) = message(reset, LimitRecovery::ContinuesAt(1_800_000_120_000));
        assert!(body.contains("Account recovery continues it by itself at 2027-01-15 08:02 UTC."));
        assert!(body.contains("Input sent before then takes over and ends that wait."));
        assert!(body.contains("`dure ls` shows the wait under CONTINUES"));
        assert!(!body.contains("does not continue it"));
        let (_, body) = message(reset, LimitRecovery::AwaitsReading);
        assert!(body.contains("continues it by itself once a usage reading says so."));
        assert!(body.contains("If the child is still stopped well after the limit has reset"));
        assert!(!body.contains("Once the limit has reset, continue it"));
        // The old account's limit holds nobody back on another one.
        let (_, body) = message(None, LimitRecovery::OnAnotherAccount);
        assert!(body.contains("It runs on another account since, and waits for work there.\n"));
        assert!(body.contains("or answer it with `dure send fix-12 <text>`."));
        assert!(!body.contains("reset"), "{body}");
        for recovery in [LimitRecovery::Undecided, LimitRecovery::Underway] {
            let (_, body) = message(None, recovery);
            assert!(
                body.contains("is waiting. When the limit resets is not known here.\n"),
                "{body}"
            );
            assert!(!body.contains("recovery"), "{body}");
        }
    }

    /// Guarded input waits while a terminal child shows a question, an
    /// approval or a dialog, so the parent is told to ask the person first,
    /// and the one way past it when they say so.
    #[test]
    fn what_a_terminal_child_asks_is_not_answered_with_a_plain_send() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        for outcome in [
            ChildOutcomeV1::InputRequired,
            ChildOutcomeV1::DialogOpen,
            ChildOutcomeV1::ApprovalRequired,
        ] {
            let (_, body) = result_message(
                "fix-12",
                &agent,
                &operation,
                outcome,
                AgentInterface::Terminal,
                None,
                None,
            );
            assert!(
                body.contains(
                    "\nRead its terminal with `dure read fix-12`. `dure send` doesn't answer it: ask the user to answer it in its terminal. Only when the user asks you to, answer it with `dure send-keys fix-12 <key...> --ignore-draft`.\n"
                ),
                "{body}"
            );
        }
    }

    /// Claude's one-time question asks for the person's consent, so the
    /// parent hears what it is and no way to answer it itself.
    #[test]
    fn a_first_run_question_is_named_and_left_to_the_person() {
        let (title, body) = result_message(
            "fix-12",
            &AgentIdV1::new("agent-1").unwrap(),
            &OperationIdV1::new("operation-1").unwrap(),
            ChildOutcomeV1::InputRequired,
            AgentInterface::Terminal,
            None,
            Some(OutcomeDetail::Start(StartWait::FirstRunPrompt)),
        );
        assert_eq!(title, "fix-12 asks whether to turn on Code Mode");
        assert_eq!(
            body,
            "Your child Run **fix-12** is asking once whether to turn on Code Mode, and only a person decides that.\n\
             \nAsk the user to answer it in its terminal, and never answer it for them. `dure runs open agent-1 --space SPACE` shows them that terminal in the app. It does no work until then.\n\
             Agent `agent-1` · Run `operation-1` · outcome `input_required`.\n"
        );
    }

    /// A start that waits on a person says so, with the reason where it is
    /// known, and that a sign-in is the person's.
    #[test]
    fn a_start_that_waits_on_a_person_says_what_for() {
        let message = |wait| {
            result_message(
                "fix-12",
                &AgentIdV1::new("agent-1").unwrap(),
                &OperationIdV1::new("operation-1").unwrap(),
                ChildOutcomeV1::InputRequired,
                AgentInterface::Terminal,
                None,
                Some(OutcomeDetail::Start(wait)),
            )
        };
        let (title, body) = message(StartWait::SignIn);
        assert_eq!(title, "fix-12 needs a sign-in");
        assert_eq!(
            body,
            "Your child Run **fix-12** is waiting for its account to be signed in, and only a person signs it in.\n\
             \nAsk the user to sign in in its terminal. `dure runs open agent-1 --space SPACE` shows them that terminal in the app. It does no work until then.\n\
             Agent `agent-1` · Run `operation-1` · outcome `input_required`.\n"
        );
        let (title, body) = message(StartWait::Unnamed);
        assert_eq!(title, "fix-12 has not started");
        assert_eq!(
            body,
            "Your child Run **fix-12** has not reported a start. Even after folder trust, a new account may still ask the user to choose a theme and review the security notes.\n\
             \nRead what it shows with `dure read fix-12`, and ask the user to answer it in its terminal. `dure runs open agent-1 --space SPACE` shows them that terminal in the app. It does no work until then.\n\
             Agent `agent-1` · Run `operation-1` · outcome `input_required`.\n"
        );
    }

    /// A chat child's request stays open whatever `dure send` brings it, and
    /// no command answers it, so the parent is sent to the person (#2722).
    #[test]
    fn what_a_chat_child_asks_is_answered_by_a_person_in_the_app() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let message = |outcome| {
            result_message(
                "fix-12",
                &agent,
                &operation,
                outcome,
                AgentInterface::Chat,
                None,
                None,
            )
        };
        assert_eq!(
            message(ChildOutcomeV1::InputRequired).1,
            "Your child Run **fix-12** is waiting for input.\n\
             \nRead what it asks with `dure transcript agent-1`. `dure send` doesn't answer it: ask the user to answer it in the Dure app, in this agent's chat.\n\
             Agent `agent-1` · Run `operation-1` · outcome `input_required`.\n"
        );
        assert_eq!(
            message(ChildOutcomeV1::ApprovalRequired).1,
            "Your child Run **fix-12** is waiting for an approval.\n\
             \nRead what it asks with `dure transcript agent-1`. `dure send` doesn't answer it: ask the user to answer it in the Dure app, in this agent's chat. Without the app, the user can tell you to stop it and start the work again in a Run that asks for less: `dure run --help` says what each `--permission-override` allows. Don't choose that yourself.\n\
             Agent `agent-1` · Run `operation-1` · outcome `approval_required`.\n"
        );
    }

    #[test]
    fn a_chat_child_is_read_through_its_conversation() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (title, body) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::TurnCompleted,
            AgentInterface::Chat,
            Some("Done."),
            None,
        );
        assert_eq!(title, "fix-12 finished a turn");
        assert_eq!(
            body,
            "Your child Run **fix-12** finished a turn and is waiting for more work.\n\
             \nFinal response:\n\n> Done.\n\
             \nRead its conversation with `dure transcript agent-1`, or answer it with `dure send fix-12 <text>`.\n\
             Agent `agent-1` · Run `operation-1` · outcome `turn_completed`.\n"
        );
        let (_, stopped) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::Stopped,
            AgentInterface::Chat,
            None,
            None,
        );
        assert!(stopped.contains("\nRead its conversation with `dure transcript agent-1`.\n"));
    }

    #[test]
    fn chat_outcomes_are_known_by_the_fact_that_names_them() {
        use crate::agent_conversation_outcome::{CompletedTurn, ConversationActivity};
        use dure_app::{AgentInteractionRequestIdV1, AgentTimelineItemIdV1};
        let session = AgentInteractionSessionIdV1::new("interaction-1").unwrap();
        let reading =
            |attention, quiescent: bool, attention_id: Option<&str>| ConversationOutcome {
                activity: ConversationActivity {
                    working: !quiescent && attention == ConversationAttention::None,
                    attention,
                    quiescent,
                    last_activity_ms: 1,
                    person_wait: None,
                },
                attention_id: attention_id.map(|id| AgentInteractionRequestIdV1::new(id).unwrap()),
                turn_completed: Some(CompletedTurn {
                    item_id: AgentTimelineItemIdV1::new("completed-3").unwrap(),
                    final_response: Some("Done.".into()),
                    cloud_result: None,
                }),
                latest_failure: Some(AgentTimelineItemIdV1::new("failed-2").unwrap()),
                provider_exit: None,
                client_exit: None,
                left_ended: false,
            };
        let observed = |reading: &ConversationOutcome| {
            chat_outcome(&session, reading).map(|observed| (observed.outcome, observed.marker))
        };
        assert_eq!(
            observed(&reading(ConversationAttention::None, true, None)),
            Some((
                ChildOutcomeV1::TurnCompleted,
                "turn_completed:interaction-1:completed-3".into()
            ))
        );
        let finished = chat_outcome(&session, &reading(ConversationAttention::None, true, None));
        assert!(matches!(
            finished.unwrap().result,
            Some(AnswerSource::Timeline(response)) if response == "Done."
        ));
        // A running turn, queued input or active goal reports nothing.
        assert_eq!(
            observed(&reading(ConversationAttention::None, false, None)),
            None
        );
        assert_eq!(
            observed(&reading(
                ConversationAttention::ApprovalRequired,
                false,
                Some("permission-4")
            )),
            Some((
                ChildOutcomeV1::ApprovalRequired,
                "approval_required:interaction-1:permission-4".into()
            ))
        );
        assert_eq!(
            observed(&reading(
                ConversationAttention::InputRequired,
                false,
                Some("question-7")
            )),
            Some((
                ChildOutcomeV1::InputRequired,
                "input_required:interaction-1:question-7".into()
            ))
        );
        assert_eq!(
            observed(&reading(ConversationAttention::Error, true, None)),
            Some((ChildOutcomeV1::Error, "error:interaction-1:failed-2".into()))
        );
        // Queued input behind a login its runtime could not be reattached on
        // is known by the input queued first, not by an earlier failed turn. It needs
        // attention and ends nothing, and no limit stopped it (#2662).
        let mut login = reading(ConversationAttention::Error, false, None);
        login.activity.person_wait = Some(crate::runtime_login_failures::PersonWait {
            reason_code: "managed_provider_credential_stale".into(),
            check: None,
            waits_for: WaitsFor::Login,
            attention_id: "login:managed_provider_credential_stale:message-3".into(),
        });
        let waits = chat_outcome(&session, &login).unwrap();
        assert_eq!(
            (
                waits.outcome,
                waits.marker.as_str(),
                waits.wait.as_ref().map(|wait| wait.reason_code.as_str())
            ),
            (
                ChildOutcomeV1::Error,
                "error:interaction-1:login:managed_provider_credential_stale:message-3",
                Some("managed_provider_credential_stale")
            )
        );
        assert!(waits.outcome.needs_attention() && !waits.outcome.ends_run());
        assert_eq!(
            chat_outcome(&session, &reading(ConversationAttention::Error, true, None))
                .unwrap()
                .wait,
            None
        );
        // Input that waits for a Resume outranks the exit its park recorded,
        // which a login's wait does not.
        let mut parked = reading(ConversationAttention::Error, false, None);
        parked.provider_exit = Some(AgentTimelineItemIdV1::new("exited-4").unwrap());
        parked.activity.person_wait = Some(crate::runtime_login_failures::PersonWait {
            reason_code: "managed_provider_stop_failed".into(),
            check: None,
            waits_for: WaitsFor::Resume,
            attention_id: "resume:managed_provider_stop_failed:message-3".into(),
        });
        let waits = chat_outcome(&session, &parked).unwrap();
        assert_eq!(
            (
                waits.outcome,
                waits.marker.as_str(),
                waits.wait.map(|wait| wait.waits_for)
            ),
            (
                ChildOutcomeV1::Error,
                "error:interaction-1:resume:managed_provider_stop_failed:message-3",
                Some(WaitsFor::Resume)
            )
        );
        // The earlier cloud client only served one turn. A later prompt
        // blocked on sign-in or Resume needs the person now.
        for mut waiting in [login.clone(), parked.clone()] {
            waiting.provider_exit = None;
            waiting.client_exit = Some((
                AgentTimelineItemIdV1::new("client-2").unwrap(),
                "Lost contact".into(),
            ));
            let observed = chat_outcome(&session, &waiting).unwrap();
            assert_eq!(observed.outcome, ChildOutcomeV1::Error);
            assert_eq!(observed.wait, waiting.activity.person_wait);
            assert!(observed.diagnostic.is_none());
        }
        login.provider_exit = parked.provider_exit.clone();
        let ended = chat_outcome(&session, &login).unwrap();
        assert_eq!(
            (ended.outcome, ended.wait),
            (ChildOutcomeV1::SessionEnded, None)
        );
        // A conversation that never finished a turn has no result yet.
        let mut fresh = reading(ConversationAttention::None, true, None);
        fresh.turn_completed = None;
        assert_eq!(observed(&fresh), None);

        // An ended session is known by its exit, whatever the conversation
        // read before it: a running turn, queued input or a failure. It
        // carries the newest answer, as a terminal's exit does.
        for before in [
            reading(ConversationAttention::None, false, None),
            reading(ConversationAttention::Error, true, None),
            fresh,
        ] {
            let mut ended = before;
            ended.provider_exit = Some(AgentTimelineItemIdV1::new("exited-4").unwrap());
            let answered = ended.turn_completed.is_some();
            let outcome = chat_outcome(&session, &ended).unwrap();
            assert_eq!(outcome.outcome, ChildOutcomeV1::SessionEnded);
            assert_eq!(outcome.marker, "exited:interaction-1:exited-4");
            assert_eq!(outcome.result.is_some(), answered);
        }
        // A Chat a backend start left ended still reports its finished turn,
        // by the marker its parent already heard (#3248).
        let mut left = reading(ConversationAttention::None, true, None);
        left.provider_exit = Some(AgentTimelineItemIdV1::new("exited-4").unwrap());
        left.left_ended = true;
        assert_eq!(
            observed(&left),
            Some((
                ChildOutcomeV1::TurnCompleted,
                "turn_completed:interaction-1:completed-3".into()
            ))
        );
        // Clients read it as an exit, but it does not end the Run: a resume
        // starts the provider again.
        assert_eq!(ChildOutcomeV1::SessionEnded.code(), "exited");
        assert!(!ChildOutcomeV1::SessionEnded.ends_run());
        assert!(ChildOutcomeV1::SessionEnded.reported_under(ChildResultNotifyV1::Attention));
    }

    #[test]
    fn a_parked_child_names_the_step_that_starts_it_again_only_when_one_does() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let parked = |code: &str, waits_for| crate::runtime_login_failures::PersonWait {
            reason_code: code.into(),
            check: None,
            waits_for,
            attention_id: format!("park:{code}:message-1"),
        };
        let (title, body) = resume_wait_message(
            "fix-12",
            &agent,
            &operation,
            &parked("managed_provider_stop_failed", WaitsFor::Resume),
        );
        assert_eq!(title, "fix-12 is waiting for a person");
        assert_eq!(
            body,
            "Your child Run **fix-12** is waiting for a person: Dure couldn't start its runtime again (`managed_provider_stop_failed`), and it has a prompt queued that it has not started. Sending it more won't run: what you send waits behind that prompt.\n\
             \nRead its conversation with `dure transcript agent-1`. Start it again with `dure runs resume agent-1 --confirm-restart`.\n\
             Agent `agent-1` · Run `operation-1` · outcome `error`.\n"
        );
        // A computer's parent hears the same step, also for a recorded
        // failure, which a Resume starts again (#3870).
        assert_eq!(
            person_wait_summary(
                &agent,
                &parked("claude_conversation_host_attach_failed", WaitsFor::Resume)
            ),
            "It is waiting for a person: Dure couldn't start its runtime again (`claude_conversation_host_attach_failed`), and it has a prompt queued that it has not started. Sending it more won't run: what you send waits behind that prompt. Start it again with `dure runs resume agent-1 --confirm-restart`."
        );
        // What only a person can fix waits on that fix, and then on the same
        // Resume, as the app's composer says (#3475).
        let (_, body) = resume_wait_message(
            "fix-12",
            &agent,
            &operation,
            &parked("managed_provider_request_invalid", WaitsFor::Person),
        );
        assert!(
            body.contains(
                "It waits for a person to fix what keeps it from starting, then to start it again with `dure runs resume agent-1 --confirm-restart`.\n"
            ),
            "{body}"
        );
    }

    #[test]
    fn an_ended_chat_session_says_how_to_start_it_again() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (title, body) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::SessionEnded,
            AgentInterface::Chat,
            Some("Tests run in the background."),
            None,
        );
        assert_eq!(title, "fix-12 ended its session");
        assert_eq!(
            body,
            "Your child Run **fix-12** is not running: its session ended.\n\
             \nFinal response:\n\n> Tests run in the background.\n\
             \nRead why in its conversation with `dure transcript agent-1`. Start it again with `dure runs resume agent-1 --confirm-restart`, then send it work with `dure send fix-12 <text>`.\n\
             Agent `agent-1` · Run `operation-1` · outcome `exited`.\n"
        );
    }

    #[test]
    fn a_long_first_paragraph_is_cut_on_a_character_boundary() {
        // The cut falls inside the last two-byte character, so it ends before it.
        let (summary, more) = first_paragraph(
            &format!("x{}", "é".repeat(SUMMARY_BYTES / 2)),
            SUMMARY_BYTES,
        );
        assert!(more);
        assert_eq!(summary, format!("x{}…", "é".repeat(SUMMARY_BYTES / 2 - 1)));
        // A paragraph ends at the first blank line, even one with spaces.
        assert_eq!(
            first_paragraph("One\ntwo\n  \nthree", SUMMARY_BYTES),
            ("One\ntwo".to_owned(), true)
        );
        assert_eq!(
            first_paragraph("One\ntwo", SUMMARY_BYTES),
            ("One\ntwo".to_owned(), false)
        );
        let agent = AgentIdV1::new("agent-1").unwrap();
        let operation = OperationIdV1::new("operation-1").unwrap();
        let (_, body) = result_message(
            "fix-12",
            &agent,
            &operation,
            ChildOutcomeV1::TurnCompleted,
            AgentInterface::Chat,
            Some(&"word ".repeat(64 * 1024)),
            None,
        );
        assert!(body.len() < SUMMARY_BYTES + 1024);
        assert!(body.contains("Read the full response with `dure runs response agent-1`."));
    }

    #[test]
    fn a_policy_reports_only_the_outcomes_it_names() {
        let outcomes = [
            ChildOutcomeV1::TurnCompleted,
            ChildOutcomeV1::InputRequired,
            ChildOutcomeV1::ApprovalRequired,
            ChildOutcomeV1::Error,
            ChildOutcomeV1::Exited,
            ChildOutcomeV1::Stopped,
        ];
        let reported = |notify| {
            outcomes
                .iter()
                .filter(|outcome| outcome.reported_under(notify))
                .copied()
                .collect::<Vec<_>>()
        };
        assert_eq!(reported(ChildResultNotifyV1::All), outcomes);
        assert_eq!(reported(ChildResultNotifyV1::Attention), outcomes[1..]);
        assert!(reported(ChildResultNotifyV1::None).is_empty());
    }

    #[test]
    fn a_chat_conversation_is_read_again_only_after_it_changed() {
        use dure_app::AgentTimelineCursorV1;
        let session = |id: &str| AgentInteractionSessionIdV1::new(id).unwrap();
        let child = |id: &str| LinkedChild {
            agent_id: AgentIdV1::new(format!("agent-{id}")).unwrap(),
            name: id.into(),
            recorded: LinkedParent::Here(ChildParent::Session(AgentSpawnParentV1 {
                session_id: "parent-session".into(),
                workspace_id: "parent-workspace".into(),
            })),
            parent: LinkedParent::Here(ChildParent::Session(AgentSpawnParentV1 {
                session_id: "parent-session".into(),
                workspace_id: "parent-workspace".into(),
            })),
            created_at_ms: 0,
            prompt_failed: false,
            held_epoch: None,
            read: false,
            old_news: None,
            delivered: None,
            loss_told: false,
            check_requests: true,
            heard_turn: None,
            settling: None,
            waiting_in: None,
            failures: 0,
            retry_at_ms: 0,
            lead: None,
            paused: false,
            held_stop: None,
            settled: false,
            finished: false,
            conversation: Some(ConversationReading {
                interaction_session_id: session(id),
                observation: Observation::Working(None),
            }),
            repairs: false,
            terminal: None,
            episode_handled: None,
            quiet_retry_at_ms: 0,
            unfinished_checked_at_ms: 0,
            unfinished_checked_with_host: false,
        };
        let (sender, changes) = broadcast::channel(2);
        let mut deliveries = ChildResultDeliveries {
            children: ["a", "b"]
                .into_iter()
                .map(|id| (OperationIdV1::new(format!("run-{id}")).unwrap(), child(id)))
                .collect(),
            finished: BTreeSet::new(),
            seen_links: 0,
            changes,
            lead_changes: crate::agent_runtime_changes::topic().feed_with_coalesce(Duration::ZERO),
            ending_windows: EndingWindows::default(),
        };
        let change = |id: &str, kinds: Vec<AgentConversationNotificationKindV1>| {
            AgentConversationNotificationV1 {
                interaction_session_id: session(id),
                timeline_cursor: AgentTimelineCursorV1 {
                    epoch: dure_app::AgentTimelineEpochV1::new("timeline").unwrap(),
                    sequence: 1,
                },
                kinds,
            }
        };
        let read = |deliveries: &ChildResultDeliveries| {
            deliveries
                .children
                .values()
                .map(|child| child.conversation.is_some())
                .collect::<Vec<_>>()
        };

        // Streamed text alone changes no outcome.
        sender
            .send(change(
                "a",
                vec![AgentConversationNotificationKindV1::LiveText],
            ))
            .unwrap();
        deliveries.forget_changed_conversations();
        assert_eq!(read(&deliveries), [true, true]);

        // A committed change forgets only its own conversation.
        sender
            .send(change(
                "a",
                vec![
                    AgentConversationNotificationKindV1::Timeline,
                    AgentConversationNotificationKindV1::LiveText,
                ],
            ))
            .unwrap();
        deliveries.forget_changed_conversations();
        assert_eq!(read(&deliveries), [false, true]);

        // Dropped changes could name any conversation, so all are read again.
        for child in deliveries.children.values_mut() {
            child.conversation = Some(ConversationReading {
                interaction_session_id: session(&child.name),
                observation: Observation::Working(None),
            });
        }
        for _ in 0..3 {
            sender
                .send(change(
                    "c",
                    vec![AgentConversationNotificationKindV1::PendingRequests],
                ))
                .unwrap();
        }
        deliveries.forget_changed_conversations();
        assert_eq!(read(&deliveries), [false, false]);
    }

    #[test]
    fn failed_deliveries_back_off_up_to_five_minutes() {
        assert_eq!(retry_delay_ms(1, MAX_RETRY_MS), 5_000);
        assert_eq!(retry_delay_ms(2, MAX_RETRY_MS), 10_000);
        assert_eq!(retry_delay_ms(4, MAX_RETRY_MS), 40_000);
        assert_eq!(retry_delay_ms(7, MAX_RETRY_MS), MAX_RETRY_MS);
        assert_eq!(retry_delay_ms(u32::MAX, MAX_RETRY_MS), MAX_RETRY_MS);
        assert_eq!(retry_delay_ms(u32::MAX, PAUSE_RECHECK_MS), PAUSE_RECHECK_MS);
    }
}
