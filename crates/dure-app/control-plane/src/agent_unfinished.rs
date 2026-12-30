//! Notices when an Agent ended, stopped, or rested without finishing its work
//! (#4859). The backend is the one owner of both the reading and the person's
//! dismissal ("It's fine as it is").

mod git;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dure_app::{
    AGENT_UNFINISHED_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentGoalStatusV1,
    AgentGoalStore as _, AgentIdV1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseStateV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionStateV1,
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore as _,
    AgentSpawnWorktreePolicyV1, AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelinePageV1, AgentUnfinishedCauseV1,
    AgentUnfinishedDismissalV1, AgentUnfinishedTriggerV1, AgentUnfinishedV1,
    AgentUnfinishedWorktreeV1, DomainStore as _, DomainStoreErrorV1,
    MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1, PASSING_FAULT_DECIDED_WITHIN_MS, PullRequestStateV1,
    listed_pull_request_facts, valid_episode,
};
use dure_backend_client::local_stream::LocalStream;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::BufReader;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::agent_conversation_outcome::{
    ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS, read_tail,
};
use crate::agent_final_response::turn::{
    Source as TurnSource, native_provider_supports_auto_reply,
};
use crate::agent_final_response::{AnswerSource, chat_answer, cut, terminal_source};
use crate::agent_recovery::{
    self,
    passing_fault::{self, FaultCallV1},
};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::hmux_session_inspection::{
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeState, HmuxSessionInspection,
};
use crate::host_pass::HostReading;
use crate::limit_stop::{chat_reading, terminal_reading};
use crate::{BackendDispatchError, BackendRequest, ServiceState, now_ms};

pub(crate) const LIST_OPERATION: &str = "agent_unfinished.list";
pub(crate) const DISMISS_OPERATION: &str = "agent_unfinished.dismiss";
pub const SUBSCRIBE_OPERATION: &str = "agent_unfinished.changes.subscribe";
pub(crate) const MAX_AGENTS: usize = 128;
pub(crate) const REST_AFTER_MS: i64 = 60 * 60 * 1_000;
const MAX_CACHED_AGENTS: usize = 2048;
/// Interval after which a cached dedicated-worktree reading is eligible for a
/// background re-check. The last known reading is never expired on age alone:
/// a late or failed check leaves it in place until a fresh reading replaces it
/// (#4859).
const WORKTREE_REFRESH_AFTER: Duration = Duration::from_secs(300);
/// Whole-list wall-clock budget for synchronous desktop `agent_unfinished.list`
/// git worktree probes so a full 128-agent call finishes inside `REQUEST_DEADLINE`.
const LIST_WORKTREE_BUDGET: Duration = Duration::from_secs(4);
/// Per-worktree timeout for non-blocking background probes (`spawn_worktree_prober`).
/// Nobody waits on the request path for these checks, so slow worktrees (>2 s)
/// still obtain their first and refreshed readings (#4859).
const BACKGROUND_WORKTREE_TIMEOUT: Duration = Duration::from_secs(10);
/// Minimum remaining budget needed to start a fresh git probe.
const MIN_WORKTREE_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
/// Base exponential backoff after a single Agent's Git probe exceeds `GIT_TIMEOUT`
/// so a permanently slow worktree is not re-probed every 15 s (#4859).
const WORKTREE_TIMEOUT_BASE_BACKOFF: Duration = Duration::from_secs(30);
/// Upper bound on per-Agent Git timeout backoff (5 minutes).
const WORKTREE_TIMEOUT_MAX_BACKOFF: Duration = Duration::from_secs(300);

/// Live terminal snapshots (from the shared Host pass), last-seen active turn
/// counts per terminal Agent, scheduled rest-crossing deadlines, short-TTL
/// worktree readings, and the change announcement topic.
pub(crate) struct AgentUnfinished {
    changes: AgentChangeTopic,
    terminals: Mutex<BTreeMap<AgentIdV1, ObservedTerminal>>,
    /// Newest `(terminal_epoch, turn_completed_count)` with `turns > 0`
    /// observed for a native terminal Agent; survives hibernation and account
    /// moves in process when no provider transcript is on disk.
    last_terminal_turn: Mutex<BTreeMap<AgentIdV1, (String, u64)>>,
    /// Wall-clock ms at which a quiet Chat or hibernated Agent crosses `REST_AFTER_MS`.
    rest_deadlines: Mutex<BTreeMap<AgentIdV1, i64>>,
    /// Last observed dedicated-worktree readings keyed by Agent. Never expired
    /// on age; replaced only by a fresh observed Git reading or runtime change.
    worktrees: Mutex<BTreeMap<AgentIdV1, CachedWorktree>>,
    /// Dedicated worktrees queued for non-blocking background Git inspection
    /// (drained by a single-flight background task when someone reads the list).
    queued_worktree_probes: Mutex<BTreeMap<AgentIdV1, QueuedWorktreeProbe>>,
    /// True while the single-flight background worktree prober task is running.
    probing_worktrees: AtomicBool,
    /// Cold Agents whose worktree probe was deferred by `LIST_WORKTREE_BUDGET`;
    /// drained and announced on the existing shared `host_pass`.
    deferred_worktrees: Mutex<BTreeSet<AgentIdV1>>,
    /// Per-Agent generation bumped on `runtime_changed` / eviction so an
    /// in-flight background worktree probe never writes stale state back.
    worktree_generations: Mutex<BTreeMap<AgentIdV1, u64>>,
    /// Per-Agent exponential backoff after a Git probe timeout/failure so a
    /// permanently slow worktree is not re-probed on every 15 s pass.
    worktree_timeout_backoffs: Mutex<BTreeMap<AgentIdV1, WorktreeTimeoutBackoff>>,
    /// Last observed active-turn flag for Chat timeline notifications so
    /// mid-turn tool appends don't spam `agent_unfinished.changes`.
    chat_working: Mutex<BTreeMap<AgentIdV1, bool>>,
    /// Rotating start index for `agent_unfinished.list` so repeated calls never
    /// starve tail Agents when a slow batch spends `LIST_WORKTREE_BUDGET`.
    list_cursor: AtomicUsize,
    #[cfg(test)]
    test_probe: Mutex<Option<Arc<TestWorktreeProbe>>>,
}

#[cfg(test)]
type TestWorktreeProbe = dyn Fn(PathBuf, String, Duration) -> futures_util::future::BoxFuture<'static, git::WorktreeProbe>
    + Send
    + Sync;

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuedWorktreeProbe {
    root: PathBuf,
    base_commit_sha: String,
}

#[derive(Clone, Debug)]
struct WorktreeTimeoutBackoff {
    attempts: u32,
    retry_after: Instant,
    announced: bool,
}

#[derive(Clone, Debug)]
struct CachedWorktree {
    root: PathBuf,
    base_commit_sha: String,
    observed_at: Instant,
    worktree: Option<AgentUnfinishedWorktreeV1>,
}

#[derive(Clone, Copy)]
enum WorktreeRead {
    /// Always run Git now with its full per-probe timeout (used by
    /// `child_result_delivery` and `is_unfinished_with_host`) and record the
    /// reading in the shared cache.
    Fresh,
    /// Probe Git while the whole-list `deadline` leaves room, and reuse the
    /// last cached reading (regardless of age) when the list budget is
    /// exhausted or a probe times out / fails (used by desktop `list`).
    Bounded { deadline: Instant },
    /// Return the last cached reading immediately without starting Git on the
    /// request path; enqueue cold or stale worktrees for the single-flight
    /// background prober (used by phone catalog reads).
    CachedOnly,
}

#[derive(Clone, Debug)]
struct ObservedTerminal {
    epoch: String,
    exited: bool,
    runtime: Option<AgentRuntimeState>,
    since_ms: i64,
    announced: bool,
}

impl ObservedTerminal {
    fn same_state(&self, other: &Self) -> bool {
        self.epoch == other.epoch
            && self.exited == other.exited
            && match (&self.runtime, &other.runtime) {
                (Some(a), Some(b)) => {
                    a.lifecycle == b.lifecycle
                        && a.attention == b.attention
                        && a.attention_id() == b.attention_id()
                        && a.turn_completed_count() == b.turn_completed_count()
                        && (a.may_be_at_rest(&self.epoch) && !a.has_background_work())
                            == (b.may_be_at_rest(&other.epoch) && !b.has_background_work())
                }
                (None, None) => true,
                _ => false,
            }
    }

    fn is_exited(&self) -> bool {
        self.exited
            || self
                .runtime
                .as_ref()
                .is_some_and(|r| r.lifecycle == AgentRuntimeLifecycle::Exited)
    }

    fn is_at_rest(&self) -> bool {
        !self.exited
            && self
                .runtime
                .as_ref()
                .is_some_and(|r| r.may_be_at_rest(&self.epoch) && !r.has_background_work())
    }
}

impl AgentUnfinished {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            changes: AgentChangeTopic::new(
                "agent_unfinished.changes",
                "agent_unfinished_changes_request_invalid",
                "agent_unfinished_changes_closed",
            ),
            terminals: Mutex::default(),
            last_terminal_turn: Mutex::default(),
            rest_deadlines: Mutex::default(),
            worktrees: Mutex::default(),
            queued_worktree_probes: Mutex::default(),
            probing_worktrees: AtomicBool::new(false),
            deferred_worktrees: Mutex::default(),
            worktree_generations: Mutex::default(),
            worktree_timeout_backoffs: Mutex::default(),
            chat_working: Mutex::default(),
            list_cursor: AtomicUsize::new(0),
            #[cfg(test)]
            test_probe: Mutex::default(),
        })
    }

    /// Work can refresh its claim projection on the same feed as unfinished
    /// agents. A waiting start may not yet have an Agent ID.
    pub(crate) fn claims_changed(&self, agent: Option<&AgentIdV1>) {
        match agent {
            Some(id) => self.changes.announce(id),
            None => self.changes.announce_any(),
        }
    }

    fn worktree_generation(&self, agent_id: &AgentIdV1) -> u64 {
        self.worktree_generations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .copied()
            .unwrap_or(0)
    }

    fn bump_worktree_generation(&self, agent_id: &AgentIdV1) {
        let mut gens = self
            .worktree_generations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if gens.len() >= MAX_CACHED_AGENTS && !gens.contains_key(agent_id) {
            gens.pop_first();
        }
        let entry = gens.entry(agent_id.clone()).or_insert(0);
        *entry = entry.wrapping_add(1);
    }

    fn clear_worktree_cache(&self, agent_id: &AgentIdV1) {
        self.bump_worktree_generation(agent_id);
        self.worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        self.queued_worktree_probes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        self.deferred_worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        self.worktree_timeout_backoffs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
    }

    pub(crate) fn runtime_changed(&self, agent_id: &AgentIdV1) {
        self.rest_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        self.clear_worktree_cache(agent_id);
        self.changes.announce(agent_id);
    }

    /// Suppresses redundant `agent_unfinished.changes` announcements during
    /// routine mid-turn `Timeline` appends while an Agent stays actively working.
    pub(crate) fn chat_timeline_changed(&self, agent_id: &AgentIdV1, working: bool) {
        let already_working = {
            let mut map = self
                .chat_working
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map.len() >= MAX_CACHED_AGENTS && !map.contains_key(agent_id) {
                map.pop_first();
            }
            map.insert(agent_id.clone(), working) == Some(true)
        };
        if already_working && working {
            return;
        }
        self.runtime_changed(agent_id);
    }

    /// Announces any quiet Chat or hibernated Agents whose 1 h rest deadline
    /// has passed, any cold Agents deferred by `LIST_WORKTREE_BUDGET`, and any
    /// timed-out worktrees whose exponential backoff has elapsed. Never starts
    /// Git probes on its own: worktrees are probed only when someone reads the
    /// list (#4859). Called at the end of the shared 15 s Host pass (no extra
    /// loop).
    pub(crate) fn sweep_due_rests(&self) {
        self.sweep_due_rests_at(Instant::now());
    }

    fn sweep_due_rests_at(&self, now_instant: Instant) {
        let mut announce = BTreeSet::new();
        if let Ok(now) = now_ms() {
            let mut map = self
                .rest_deadlines
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let due: Vec<_> = map
                .iter()
                .filter(|&(_, &at)| at <= now)
                .map(|(id, _)| id.clone())
                .collect();
            for id in due {
                map.remove(&id);
                announce.insert(id);
            }
        }
        {
            let mut deferred = self
                .deferred_worktrees
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            announce.extend(std::mem::take(&mut *deferred));
        }
        {
            let mut backoffs = self
                .worktree_timeout_backoffs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (id, entry) in backoffs.iter_mut() {
                if !entry.announced && now_instant >= entry.retry_after {
                    entry.announced = true;
                    announce.insert(id.clone());
                }
            }
        }
        for id in &announce {
            self.changes.announce(id);
        }
    }

    fn schedule_rest_deadline(&self, agent_id: &AgentIdV1, due_at_ms: i64) {
        let mut map = self
            .rest_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.len() >= MAX_CACHED_AGENTS && !map.contains_key(agent_id) {
            return;
        }
        map.insert(agent_id.clone(), due_at_ms);
    }

    fn evict_agent(&self, agent_id: &AgentIdV1, drop_turn_history: bool) {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        if drop_turn_history {
            self.bump_worktree_generation(agent_id);
            self.last_terminal_turn
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
            self.worktrees
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
            self.queued_worktree_probes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
            self.deferred_worktrees
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
            self.worktree_timeout_backoffs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
            self.chat_working
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
        }
    }

    fn record_worktree_timeout(&self, agent_id: &AgentIdV1, now: Instant) -> Duration {
        let mut backoffs = self
            .worktree_timeout_backoffs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if backoffs.len() >= MAX_CACHED_AGENTS && !backoffs.contains_key(agent_id) {
            backoffs.pop_first();
        }
        let attempts = backoffs
            .get(agent_id)
            .map_or(1, |entry| entry.attempts.saturating_add(1));
        let factor = 1u32 << attempts.saturating_sub(1).min(4);
        let delay = WORKTREE_TIMEOUT_BASE_BACKOFF
            .saturating_mul(factor)
            .min(WORKTREE_TIMEOUT_MAX_BACKOFF);
        backoffs.insert(
            agent_id.clone(),
            WorktreeTimeoutBackoff {
                attempts,
                retry_after: now + delay,
                announced: false,
            },
        );
        delay
    }

    fn worktree_in_timeout_backoff(&self, agent_id: &AgentIdV1, now: Instant) -> bool {
        self.worktree_timeout_backoffs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .is_some_and(|entry| now < entry.retry_after)
    }

    fn clear_worktree_timeout(&self, agent_id: &AgentIdV1) {
        self.worktree_timeout_backoffs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
    }

    fn defer_worktree(&self, agent_id: &AgentIdV1) {
        let mut deferred = self
            .deferred_worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if deferred.len() < MAX_CACHED_AGENTS {
            deferred.insert(agent_id.clone());
        }
    }

    fn clear_deferred_worktree(&self, agent_id: &AgentIdV1) {
        self.deferred_worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
    }

    /// Returns the last observed dedicated-worktree reading for `(agent_id,
    /// root, base_commit_sha)` along with when it was observed. Never expires
    /// on age alone so a slow or failed re-check never drops a known line.
    fn cached_worktree_entry(
        &self,
        agent_id: &AgentIdV1,
        root: &Path,
        base_commit_sha: &str,
    ) -> Option<(Option<AgentUnfinishedWorktreeV1>, Instant)> {
        let map = self
            .worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = map.get(agent_id)?;
        (entry.root == root && entry.base_commit_sha == base_commit_sha)
            .then(|| (entry.worktree.clone(), entry.observed_at))
    }

    fn cached_worktree(
        &self,
        agent_id: &AgentIdV1,
        root: &Path,
        base_commit_sha: &str,
    ) -> Option<Option<AgentUnfinishedWorktreeV1>> {
        self.cached_worktree_entry(agent_id, root, base_commit_sha)
            .map(|(worktree, _)| worktree)
    }

    fn queue_worktree_probe(&self, agent_id: &AgentIdV1, root: PathBuf, base_commit_sha: String) {
        let mut queue = self
            .queued_worktree_probes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queue.len() >= MAX_CACHED_AGENTS && !queue.contains_key(agent_id) {
            return;
        }
        queue.insert(
            agent_id.clone(),
            QueuedWorktreeProbe {
                root,
                base_commit_sha,
            },
        );
    }

    fn next_queued_worktree_probe(&self) -> Option<(AgentIdV1, QueuedWorktreeProbe)> {
        self.queued_worktree_probes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_first()
    }

    fn has_queued_worktree_probes(&self) -> bool {
        !self
            .queued_worktree_probes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    fn spawn_worktree_prober(self: &Arc<Self>) {
        if !self.has_queued_worktree_probes() {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if self
            .probing_worktrees
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let unfinished = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                while let Some((agent_id, job)) = unfinished.next_queued_worktree_probe() {
                    if unfinished.worktree_in_timeout_backoff(&agent_id, Instant::now()) {
                        continue;
                    }
                    let generation = unfinished.worktree_generation(&agent_id);
                    let probe = run_worktree_probe(
                        &unfinished,
                        job.root.clone(),
                        job.base_commit_sha.clone(),
                        BACKGROUND_WORKTREE_TIMEOUT,
                    )
                    .await;
                    if unfinished.worktree_generation(&agent_id) != generation {
                        continue;
                    }
                    let mut deferred = false;
                    let changed = apply_worktree_probe(
                        &unfinished,
                        &agent_id,
                        job.root,
                        &job.base_commit_sha,
                        probe,
                        Instant::now(),
                        &mut deferred,
                    )
                    .1;
                    if changed {
                        unfinished.changes.announce(&agent_id);
                    }
                }
                unfinished.probing_worktrees.store(false, Ordering::Release);
                // Re-check once after releasing the flag so an enqueue racing
                // with our exit is never left waiting until the next pass.
                if !unfinished.has_queued_worktree_probes()
                    || unfinished
                        .probing_worktrees
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                {
                    break;
                }
            }
        });
    }

    /// Stores a fresh observed worktree reading and returns whether the
    /// reported unfinished worktree value changed from the previous entry.
    fn cache_worktree(
        &self,
        agent_id: &AgentIdV1,
        root: PathBuf,
        base_commit_sha: String,
        worktree: Option<AgentUnfinishedWorktreeV1>,
        now: Instant,
    ) -> bool {
        let mut map = self
            .worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let changed = match map.get(agent_id) {
            Some(prev) if prev.root == root && prev.base_commit_sha == base_commit_sha => {
                prev.worktree != worktree
            }
            _ => worktree.is_some(),
        };
        if map.len() >= MAX_CACHED_AGENTS && !map.contains_key(agent_id) {
            map.pop_first();
        }
        map.insert(
            agent_id.clone(),
            CachedWorktree {
                root,
                base_commit_sha,
                observed_at: now,
                worktree,
            },
        );
        changed
    }

    fn last_active_turn(&self, agent_id: &AgentIdV1) -> Option<(String, u64)> {
        self.last_terminal_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .cloned()
    }

    pub(crate) fn observe_terminal(&self, reading: &HostReading) {
        if let Ok(now) = now_ms() {
            self.record_terminal_state(
                &reading.agent_id,
                reading.terminal_epoch(),
                &reading.runtime,
                now,
            );
        }
    }

    /// Feeds a direct `HmuxSessionInspection` (e.g. from child delivery) into
    /// the same single terminal cache, using Host semantic idle age when known.
    pub(crate) fn observe_inspection(
        &self,
        agent_id: &AgentIdV1,
        host: &HmuxSessionInspection,
        now: i64,
    ) {
        let exited = crate::run_links::terminal_exited(host);
        let runtime = host
            .agent_runtime_state
            .as_ref()
            .filter(|r| r.is_well_formed(&host.terminal_epoch))
            .cloned();
        if !exited && runtime.is_none() {
            return;
        }
        let idle_since = (!exited)
            .then(|| {
                host.semantic_idle_age()
                    .ok()
                    .and_then(|age| i64::try_from(age.as_millis()).ok())
                    .map(|age| now.saturating_sub(age))
            })
            .flatten();
        self.store_terminal(
            agent_id,
            &host.terminal_epoch,
            exited,
            runtime,
            idle_since,
            now,
        );
    }

    fn record_terminal_state(
        &self,
        agent_id: &AgentIdV1,
        epoch: &str,
        runtime: &AgentRuntimeState,
        now: i64,
    ) {
        if !runtime.is_well_formed(epoch) {
            return;
        }
        self.store_terminal(
            agent_id,
            epoch,
            runtime.lifecycle == AgentRuntimeLifecycle::Exited,
            Some(runtime.clone()),
            None,
            now,
        );
    }

    fn store_terminal(
        &self,
        agent_id: &AgentIdV1,
        epoch: &str,
        exited: bool,
        runtime: Option<AgentRuntimeState>,
        idle_since: Option<i64>,
        now: i64,
    ) {
        if let Some(turns) = runtime
            .as_ref()
            .map(AgentRuntimeState::turn_completed_count)
            .filter(|&turns| turns > 0)
        {
            let mut last = self
                .last_terminal_turn
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if last.len() >= MAX_CACHED_AGENTS && !last.contains_key(agent_id) {
                last.pop_first();
            }
            last.insert(agent_id.clone(), (epoch.to_owned(), turns));
        }
        let initial_since = match &runtime {
            Some(r) if r.attention == AgentRuntimeAttention::Error => r
                .attention_since_unix_ms()
                .and_then(|ts| i64::try_from(ts).ok())
                .map_or(now, |ts| ts.min(now)),
            Some(r) if !exited && r.may_be_at_rest(epoch) && !r.has_background_work() => {
                idle_since.unwrap_or(now)
            }
            _ => now,
        };
        let next = ObservedTerminal {
            epoch: epoch.to_owned(),
            exited,
            runtime,
            since_ms: initial_since,
            announced: exited,
        };
        let mut terminals = self
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let announce = match terminals.get_mut(agent_id) {
            Some(cur) if cur.same_state(&next) => {
                cur.runtime = next.runtime;
                if initial_since < cur.since_ms {
                    cur.since_ms = initial_since;
                }
                let wait = match cur.runtime.as_ref().map(|r| r.attention) {
                    Some(AgentRuntimeAttention::None) if cur.is_at_rest() => Some(REST_AFTER_MS),
                    Some(AgentRuntimeAttention::Error) => Some(PASSING_FAULT_DECIDED_WITHIN_MS),
                    _ => None,
                };
                if !cur.announced && wait.is_some_and(|w| now.saturating_sub(cur.since_ms) >= w) {
                    cur.announced = true;
                    true
                } else {
                    false
                }
            }
            prev => {
                let was_announced = prev.as_ref().is_some_and(|obs| obs.announced);
                let announced = next.is_exited();
                if terminals.len() >= MAX_CACHED_AGENTS && !terminals.contains_key(agent_id) {
                    terminals.pop_first();
                }
                terminals.insert(agent_id.clone(), next);
                was_announced || announced
            }
        };
        drop(terminals);
        if announce {
            self.changes.announce(agent_id);
        }
    }

    fn snapshot(&self, agent_id: &AgentIdV1, epoch: &str) -> Option<ObservedTerminal> {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .filter(|obs| obs.epoch == epoch)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn feed(&self) -> agent_change_feed::AgentChangeFeed {
        self.changes.feed_with_coalesce(std::time::Duration::ZERO)
    }
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |s| &s.agent_unfinished.changes)
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBodyV1 {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DismissBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    episode: String,
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_activity_unavailable")
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_activity_request_invalid")
}

pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: ListBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let agent_ids: Vec<_> = body
        .agent_ids
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if body.schema_version != AGENT_UNFINISHED_SCHEMA_VERSION_V1
        || agent_ids.is_empty()
        || agent_ids.len() > MAX_AGENTS
    {
        return Err(request_invalid());
    }
    let unfinished = list_for_agents(state, &agent_ids, LIST_WORKTREE_BUDGET).await?;
    Ok(json!({ "schemaVersion": 1, "unfinished": unfinished }))
}

/// Evaluates unfinished-agent notices for up to `MAX_AGENTS` unique agents
/// using ONLY already-known worktree readings without starting Git on the
/// request path. Cold or stale worktrees are queued for the single-flight
/// background prober, which updates the cache and announces changes (#4859).
pub(crate) async fn list_cached(
    state: &ServiceState,
    agent_ids: &[AgentIdV1],
) -> Result<Vec<AgentUnfinishedV1>, BackendDispatchError> {
    let entries = list_for_agents_with(state, agent_ids, WorktreeRead::CachedOnly).await?;
    state.agent_unfinished.spawn_worktree_prober();
    Ok(entries)
}

/// Evaluates unfinished-agent notices for up to `MAX_AGENTS` unique agents
/// within a whole-list Git worktree budget.
pub(crate) async fn list_for_agents(
    state: &ServiceState,
    agent_ids: &[AgentIdV1],
    worktree_budget: Duration,
) -> Result<Vec<AgentUnfinishedV1>, BackendDispatchError> {
    let entries = list_for_agents_with(
        state,
        agent_ids,
        WorktreeRead::Bounded {
            deadline: Instant::now() + worktree_budget,
        },
    )
    .await?;
    state.agent_unfinished.spawn_worktree_prober();
    Ok(entries)
}

async fn list_for_agents_with(
    state: &ServiceState,
    agent_ids: &[AgentIdV1],
    worktree_read: WorktreeRead,
) -> Result<Vec<AgentUnfinishedV1>, BackendDispatchError> {
    if agent_ids.is_empty() {
        return Ok(Vec::new());
    }
    let now = now_ms().map_err(|_| unavailable())?;
    let scheduled = state
        .store
        .scheduled_agents()
        .await
        .map_err(|_| unavailable())?;
    let dismissals: BTreeMap<_, _> = state
        .store
        .agent_unfinished_dismissals_of(agent_ids)
        .await
        .map_err(|_| unavailable())?
        .into_iter()
        .map(|row| (row.agent_id, row.episode))
        .collect();
    let len = agent_ids.len();
    let start = if matches!(worktree_read, WorktreeRead::Bounded { .. }) {
        state.agent_unfinished.list_cursor.load(Ordering::Relaxed) % len
    } else {
        0
    };
    let mut first_deferred_offset = None;
    let mut unfinished = Vec::new();
    for offset in 0..len {
        let agent_id = &agent_ids[(start + offset) % len];
        if scheduled.contains(agent_id) {
            continue;
        }
        let dismissed = dismissals.get(agent_id).map(String::as_str);
        let mut deferred = false;
        if let Some(entry) = evaluate_with(
            state,
            agent_id,
            dismissed,
            None,
            now,
            worktree_read,
            &mut deferred,
        )
        .await?
        {
            unfinished.push(entry);
        }
        if deferred && first_deferred_offset.is_none() {
            first_deferred_offset = Some(offset);
        }
    }
    if matches!(worktree_read, WorktreeRead::Bounded { .. }) {
        let next_cursor = match first_deferred_offset {
            Some(offset) => (start + offset) % len,
            None => 0,
        };
        state
            .agent_unfinished
            .list_cursor
            .store(next_cursor, Ordering::Relaxed);
    }
    unfinished.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
    Ok(unfinished)
}

pub(crate) async fn dismiss(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: DismissBodyV1 =
        serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_UNFINISHED_SCHEMA_VERSION_V1 || !valid_episode(&body.episode) {
        return Err(request_invalid());
    }
    let (dismissal, changed) = dismiss_episode(state, body.agent_id, body.episode).await?;
    Ok(json!({ "schemaVersion": 1, "dismissal": dismissal, "changed": changed }))
}

/// Persists a durable per-episode unfinished dismissal and broadcasts the
/// change to desktop and phone subscribers (#4859).
pub(crate) async fn dismiss_episode(
    state: &ServiceState,
    agent_id: AgentIdV1,
    episode: String,
) -> Result<(AgentUnfinishedDismissalV1, bool), BackendDispatchError> {
    if !valid_episode(&episode) {
        return Err(request_invalid());
    }
    let dismissal = AgentUnfinishedDismissalV1 {
        agent_id,
        episode,
        dismissed_at_ms: now_ms().map_err(|_| unavailable())?,
    };
    let (store, unfinished, write) = (
        Arc::clone(&state.store),
        Arc::clone(&state.agent_unfinished),
        dismissal.clone(),
    );
    let changed = tokio::spawn(async move {
        let changed = store.dismiss_agent_unfinished(&write).await?;
        if changed {
            unfinished.clear_worktree_cache(&write.agent_id);
            unfinished.changes.announce(&write.agent_id);
        }
        Ok::<bool, DomainStoreErrorV1>(changed)
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|error| match error {
        DomainStoreErrorV1::NotFound { .. } => {
            BackendDispatchError::terminal("agent_unfinished_agent_not_found")
        }
        DomainStoreErrorV1::InvalidRecord { .. } => request_invalid(),
        _ => unavailable(),
    })?;
    Ok((dismissal, changed))
}

/// Returns whether `agent_id` currently has an active, undismissed unfinished
/// notice using its already-inspected Host snapshot (#4859).
pub(crate) async fn is_unfinished_with_host(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: &HmuxSessionInspection,
) -> bool {
    let Ok(now) = now_ms() else {
        return false;
    };
    matches!(
        evaluate(state, agent_id, Some(host), now).await,
        Ok(Some(_))
    )
}

pub(crate) async fn evaluate(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<AgentUnfinishedV1>, BackendDispatchError> {
    if let Some(host) = host {
        state
            .agent_unfinished
            .observe_inspection(agent_id, host, now);
    }
    if state
        .store
        .scheduled_spawn_for_agent(agent_id)
        .await
        .map_err(|_| unavailable())?
        .is_some()
    {
        return Ok(None);
    }
    let dismissal = state
        .store
        .agent_unfinished_dismissal(agent_id)
        .await
        .map_err(|_| unavailable())?;
    let mut deferred = false;
    evaluate_with(
        state,
        agent_id,
        dismissal.as_ref().map(|r| r.episode.as_str()),
        host,
        now,
        WorktreeRead::Fresh,
        &mut deferred,
    )
    .await
}

/// Uncommitted or unpushed work left in `agent_id`'s dedicated worktree (when
/// its spawn succeeded and no PR merged). Enriches existing parent notices in place.
pub(crate) async fn worktree_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Option<AgentUnfinishedWorktreeV1> {
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(agent_id)
        .await
        .ok()
        .flatten()?;
    if receipt.state != AgentSpawnJournalStateV1::Succeeded
        || has_merged_pr(state, agent_id).await.unwrap_or(true)
    {
        return None;
    }
    let mut deferred = false;
    inspect_dedicated_worktree(
        state,
        agent_id,
        &receipt,
        WorktreeRead::Fresh,
        &mut deferred,
    )
    .await
}

/// True when `dismissed` already covers `episode`. For a terminal without a
fn parse_terminal_episode(episode: &str) -> Option<(Option<&str>, &str)> {
    if let Some(rest) = episode.strip_prefix("rest:turn:") {
        let (hash, base) = rest.split_once(':')?;
        return (!hash.is_empty() && !base.is_empty()).then_some((Some(hash), base));
    }
    if let Some(base) = episode.strip_prefix("rest:term:") {
        return (!base.is_empty()).then_some((None, base));
    }
    None
}

fn has_numeric_turn_suffix(base: &str) -> bool {
    base.rsplit_once(':')
        .is_some_and(|(_, tail)| !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()))
}

fn terminal_base_matches(dismissed_base: &str, current_base: &str) -> bool {
    if dismissed_base == current_base {
        return true;
    }
    // A bare `<epoch>` fallback (after hibernation, stop, archive, or move +
    // restart) covers `<epoch>:<turns>` recorded before that transition.
    !has_numeric_turn_suffix(current_base)
        && dismissed_base
            .strip_prefix(current_base)
            .is_some_and(|rest| rest.starts_with(':'))
}

/// True when `dismissed` already covers `episode` without a new turn running
/// (including across hibernation, exit, archive, explicit stop, account move,
/// backend restart, or a transcript file disappearing).
pub(crate) fn episode_matches_dismissal(dismissed: &str, episode: &str) -> bool {
    if dismissed == episode {
        return true;
    }
    if let (Some((d_hash, d_base)), Some((c_hash, c_base))) = (
        parse_terminal_episode(dismissed),
        parse_terminal_episode(episode),
    ) {
        return match (d_hash, c_hash) {
            (Some(dh), Some(ch)) => dh == ch,
            _ => terminal_base_matches(d_base, c_base),
        };
    }
    false
}

/// Stable episode key hashed into parent notice IDs. For a readable transcript
/// (`rest:turn:<hash>:<base>`), hashes only `rest:turn:<hash>` so moves and
/// hibernation keep the same notice ID while the transcript stays readable.
pub(crate) fn notice_episode_key(episode: &str) -> &str {
    if let Some((Some(hash), _)) = parse_terminal_episode(episode) {
        let end = "rest:turn:".len() + hash.len();
        return &episode[..end];
    }
    episode
}

/// True when a terminal episode has no readable transcript (`rest:term:...`),
/// so parent delivery must also check durable Run-scoped unfinished notices to
/// avoid duplicates when a transcript disappears or after a restart.
pub(crate) fn needs_run_unfinished_dedup(episode: &str) -> bool {
    episode.starts_with("rest:term:")
}

enum AnswerRef {
    Ready(AnswerSource),
    Chat(Box<AgentInteractionBindingV1>),
}

struct Candidate {
    episode: String,
    trigger: AgentUnfinishedTriggerV1,
    cause: Option<AgentUnfinishedCauseV1>,
    observed_at_ms: i64,
    answer: Option<AnswerRef>,
}

async fn evaluate_with(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    dismissed: Option<&str>,
    host: Option<&HmuxSessionInspection>,
    now: i64,
    worktree_read: WorktreeRead,
    deferred: &mut bool,
) -> Result<Option<AgentUnfinishedV1>, BackendDispatchError> {
    let observed = read_from(&state.store, agent_id)
        .await
        .map_err(|_| unavailable())?;
    if matches!(observed, AgentRuntimeObservedV1::Unmanaged) || observed.is_removed() {
        state.agent_unfinished.evict_agent(agent_id, true);
        return Ok(None);
    }
    if matches!(observed, AgentRuntimeObservedV1::Closed { .. })
        || matches!(
            &observed,
            AgentRuntimeObservedV1::Stable { authority, .. }
                if matches!(
                    authority.as_ref(),
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
                )
        )
    {
        state.agent_unfinished.evict_agent(agent_id, false);
    }
    // Centralized exclusions across all runtime states (Stable, Transitioning, Closed).
    if state
        .store
        .agent_goal(agent_id)
        .await
        .map_err(|_| unavailable())?
        .is_some_and(|goal| goal.status == AgentGoalStatusV1::Active)
    {
        return Ok(None);
    }
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(agent_id)
        .await
        .map_err(|_| unavailable())?;
    if receipt
        .as_ref()
        .is_some_and(|r| r.state != AgentSpawnJournalStateV1::Succeeded)
    {
        return Ok(None);
    }
    let Some(cand) =
        classify_runtime(state, agent_id, observed, receipt.as_ref(), host, now).await?
    else {
        return Ok(None);
    };
    if dismissed.is_some_and(|d| episode_matches_dismissal(d, &cand.episode))
        || has_merged_pr(state, agent_id).await?
    {
        return Ok(None);
    }
    let worktree = match receipt.as_ref() {
        Some(receipt) => {
            inspect_dedicated_worktree(state, agent_id, receipt, worktree_read, deferred).await
        }
        None => None,
    };
    let qualifies = match cand.trigger {
        AgentUnfinishedTriggerV1::Stopped => worktree.is_some(),
        AgentUnfinishedTriggerV1::Ended | AgentUnfinishedTriggerV1::Rested => {
            cand.cause.is_some() || worktree.is_some()
        }
    };
    if !qualifies {
        return Ok(None);
    }
    let last_sentence = match cand.answer {
        Some(AnswerRef::Ready(source)) => {
            source.read(state).await.as_deref().and_then(last_sentence)
        }
        Some(AnswerRef::Chat(binding)) => read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
            .await
            .ok()
            .flatten()
            .and_then(|page| chat_tail_text(&page))
            .as_deref()
            .and_then(last_sentence),
        None => None,
    };
    Ok(Some(AgentUnfinishedV1 {
        agent_id: agent_id.clone(),
        episode: cand.episode,
        trigger: cand.trigger,
        cause: cand.cause,
        worktree,
        last_sentence,
        observed_at_ms: cand.observed_at_ms,
    }))
}

async fn classify_runtime(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed: AgentRuntimeObservedV1,
    receipt: Option<&AgentSpawnJournalReceiptV1>,
    host: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let has_spawn_prompt = receipt.is_some_and(|r| r.plan.request.prompt_digest.is_some());
    let resumed_conversation = receipt.is_some_and(|r| {
        r.plan
            .request
            .provider_conversation_ref
            .as_option()
            .is_some()
    });
    match observed {
        AgentRuntimeObservedV1::Unmanaged => Ok(None),
        AgentRuntimeObservedV1::Closed { close, owner } => {
            let dedicated = matches!(
                receipt.map(|r| &r.plan.request.worktree),
                Some(AgentSpawnWorktreePolicyV1::Dedicated { .. })
            );
            if close.state != AgentRuntimeCloseStateV1::Stopped
                || !owner.admits_successor()
                || !dedicated
            {
                return Ok(None);
            }
            let episode = match &close.intent.source_authority {
                AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                    terminal_rest_episode(
                        state,
                        agent_id,
                        &close.intent.source,
                        authority,
                        None,
                        None,
                    )
                    .await?
                    .0
                }
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                    let summary = state
                        .store
                        .agent_chat_turn_summary(&binding.interaction_session_id)
                        .await
                        .map_err(|_| unavailable())?;
                    chat_rest_episode(&summary)
                }
            };
            let answer = answer_ref(&close.intent.source, &close.intent.source_authority, None);
            Ok(Some(Candidate {
                episode,
                trigger: AgentUnfinishedTriggerV1::Stopped,
                cause: None,
                observed_at_ms: close.updated_at_ms,
                answer,
            }))
        }
        AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close,
        } => {
            let (op, rev) = (
                transition.intent.operation_id.as_str(),
                transition.journal_revision,
            );
            if transition.state == AgentRuntimeTransitionStateV1::RepairRequired {
                let answer = answer_ref(
                    &transition.intent.source,
                    &transition.intent.source_authority,
                    None,
                );
                return Ok(Some(Candidate {
                    episode: format!("repair:{op}:{rev}"),
                    trigger: AgentUnfinishedTriggerV1::Ended,
                    cause: Some(AgentUnfinishedCauseV1::CutOff),
                    observed_at_ms: transition.updated_at_ms,
                    answer,
                }));
            }
            if source_close.is_some() || !transition.is_resting() {
                return Ok(None);
            }
            if now.saturating_sub(transition.updated_at_ms) < REST_AFTER_MS {
                state
                    .agent_unfinished
                    .schedule_rest_deadline(agent_id, transition.updated_at_ms + REST_AFTER_MS);
                return Ok(None);
            }
            let dormant_page = match transition.dormant_conversation() {
                Some(binding) => read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
                    .await
                    .map_err(|_| unavailable())?,
                None => None,
            };
            if let Some(page) = &dormant_page
                && (!page.pending_requests.is_empty() || chat_repairing(page, now))
            {
                return Ok(None);
            }
            let (episode, cause, answer) = if let Some(page) = &dormant_page {
                let summary = state
                    .store
                    .agent_chat_turn_summary(&page.binding.interaction_session_id)
                    .await
                    .map_err(|_| unavailable())?;
                let episode = chat_rest_episode(&summary);
                let cause = if transition.resting_failure().is_some() {
                    if agent_recovery::holds_turn(state, agent_id)
                        .await
                        .unwrap_or(true)
                    {
                        return Ok(None);
                    }
                    Some(AgentUnfinishedCauseV1::Error)
                } else {
                    chat_quiet_cause(
                        page,
                        &summary,
                        &transition.intent.source,
                        has_spawn_prompt,
                        resumed_conversation,
                    )
                };
                let answer = chat_tail_text(page)
                    .map(AnswerSource::Timeline)
                    .map(AnswerRef::Ready);
                (episode, cause, answer)
            } else {
                // Hibernated native terminal: compute the exact same turn-tied
                // rest episode as before hibernation so dismissals and parent
                // notices never reset across rest -> hibernate.
                let cause = if transition.resting_failure().is_some() {
                    if agent_recovery::holds_turn(state, agent_id)
                        .await
                        .unwrap_or(true)
                    {
                        return Ok(None);
                    }
                    Some(AgentUnfinishedCauseV1::Error)
                } else {
                    None
                };
                let episode = match &transition.intent.source_authority {
                    AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                        terminal_rest_episode(
                            state,
                            agent_id,
                            &transition.intent.source,
                            authority,
                            None,
                            None,
                        )
                        .await?
                        .0
                    }
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                        let summary = state
                            .store
                            .agent_chat_turn_summary(&binding.interaction_session_id)
                            .await
                            .map_err(|_| unavailable())?;
                        chat_rest_episode(&summary)
                    }
                };
                let answer = answer_ref(
                    &transition.intent.source,
                    &transition.intent.source_authority,
                    None,
                );
                (episode, cause, answer)
            };
            Ok(Some(Candidate {
                episode,
                trigger: AgentUnfinishedTriggerV1::Rested,
                cause,
                observed_at_ms: transition.updated_at_ms,
                answer,
            }))
        }
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                classify_chat(
                    state,
                    agent_id,
                    &selection,
                    binding,
                    has_spawn_prompt,
                    resumed_conversation,
                    now,
                )
                .await
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                classify_terminal(
                    state,
                    agent_id,
                    *selection,
                    authority,
                    host,
                    has_spawn_prompt,
                    resumed_conversation,
                    now,
                )
                .await
            }
        },
    }
}

fn chat_repairing(page: &AgentTimelinePageV1, now: i64) -> bool {
    page.latest_failure
        .as_ref()
        .and_then(|f| f.held_until_ms)
        .is_some_and(|until| now < until)
}

fn chat_rest_episode(summary: &dure_app_sqlite::AgentChatTurnSummaryV1) -> String {
    format!(
        "rest:chat:{}",
        summary.latest_turn_item_id.as_deref().unwrap_or("0")
    )
}

async fn classify_chat(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    binding: AgentInteractionBindingV1,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let Some(page) = read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
        .await
        .map_err(|_| unavailable())?
    else {
        return Ok(None);
    };
    if !page.pending_requests.is_empty() || chat_repairing(&page, now) {
        return Ok(None);
    }
    let outcome = ConversationOutcome::read(&page, &state.agent_conversation_runtimes);
    if outcome.activity.person_wait.is_some() {
        return Ok(None);
    }
    let answer = chat_answer(&outcome)
        .or_else(|| chat_tail_text(&page).map(AnswerSource::Timeline))
        .map(AnswerRef::Ready);
    let sid = binding.interaction_session_id.as_str();
    let (episode, trigger, cause, observed_at_ms) = if let Some((id, _)) = &outcome.client_exit {
        (
            format!("chat-lost:{sid}:{}", id.as_str()),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::CutOff),
            outcome.activity.last_activity_ms,
        )
    } else if outcome.exit_to_report().is_some() {
        let summary = state
            .store
            .agent_chat_turn_summary(&page.binding.interaction_session_id)
            .await
            .map_err(|_| unavailable())?;
        let cause = if outcome.activity.attention == ConversationAttention::Error {
            if chat_error_settling(
                state,
                agent_id,
                &page,
                outcome.activity.last_activity_ms,
                now,
            )
            .await
            {
                return Ok(None);
            }
            Some(AgentUnfinishedCauseV1::Error)
        } else if page.active_turn.is_some() {
            Some(AgentUnfinishedCauseV1::CutOff)
        } else {
            chat_quiet_cause(
                &page,
                &summary,
                selection,
                has_spawn_prompt,
                resumed_conversation,
            )
        };
        (
            chat_rest_episode(&summary),
            AgentUnfinishedTriggerV1::Ended,
            cause,
            outcome.activity.last_activity_ms,
        )
    } else if outcome.activity.working || !outcome.activity.quiescent {
        return Ok(None);
    } else if outcome.activity.attention == ConversationAttention::Error {
        let fail_at = page
            .latest_failure
            .as_ref()
            .map_or(outcome.activity.last_activity_ms, |f| f.created_at_ms);
        if chat_error_settling(state, agent_id, &page, fail_at, now).await {
            return Ok(None);
        }
        let summary = state
            .store
            .agent_chat_turn_summary(&page.binding.interaction_session_id)
            .await
            .map_err(|_| unavailable())?;
        (
            chat_rest_episode(&summary),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
            fail_at,
        )
    } else {
        if now.saturating_sub(outcome.activity.last_activity_ms) < REST_AFTER_MS {
            state.agent_unfinished.schedule_rest_deadline(
                agent_id,
                outcome.activity.last_activity_ms + REST_AFTER_MS,
            );
            return Ok(None);
        }
        let summary = state
            .store
            .agent_chat_turn_summary(&page.binding.interaction_session_id)
            .await
            .map_err(|_| unavailable())?;
        let cause = chat_quiet_cause(
            &page,
            &summary,
            selection,
            has_spawn_prompt,
            resumed_conversation,
        );
        (
            chat_rest_episode(&summary),
            AgentUnfinishedTriggerV1::Rested,
            cause,
            outcome.activity.last_activity_ms,
        )
    };
    Ok(Some(Candidate {
        episode,
        trigger,
        cause,
        observed_at_ms,
        answer,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn classify_terminal(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: AgentRuntimeSelectionV1,
    authority: AgentCheckpointBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let epoch = authority.terminal_epoch.as_str();
    let host = host.filter(|h| h.terminal_epoch == epoch);
    let cached = state.agent_unfinished.snapshot(agent_id, epoch);
    if state.host_absences.archives(&authority) {
        let (episode, cause) = terminal_ended_episode_and_cause(
            state,
            agent_id,
            &selection,
            &authority,
            cached.as_ref().and_then(|obs| obs.runtime.as_ref()),
            host,
            has_spawn_prompt,
            resumed_conversation,
        )
        .await?;
        let observed_at_ms = cached.map_or(selection.updated_at_ms, |obs| obs.since_ms);
        return Ok(Some(Candidate {
            episode,
            trigger: AgentUnfinishedTriggerV1::Ended,
            cause,
            observed_at_ms,
            answer: terminal_source(&selection, &authority, None).map(AnswerRef::Ready),
        }));
    }
    let Some(obs) = cached else {
        return Ok(None);
    };
    let (episode, trigger, cause) = if obs.is_exited() {
        let (episode, cause) = terminal_ended_episode_and_cause(
            state,
            agent_id,
            &selection,
            &authority,
            obs.runtime.as_ref(),
            host,
            has_spawn_prompt,
            resumed_conversation,
        )
        .await?;
        (episode, AgentUnfinishedTriggerV1::Ended, cause)
    } else if let Some(runtime) = &obs.runtime
        && runtime.attention == AgentRuntimeAttention::Error
    {
        if terminal_error_held(state, &selection, epoch, runtime, obs.since_ms, now).await {
            return Ok(None);
        }
        let att = runtime.attention_id().unwrap_or("err");
        (
            format!("term-err:{epoch}:{}:{att}", runtime.turn_completed_count()),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
        )
    } else if let Some(runtime) = &obs.runtime
        && obs.is_at_rest()
        && runtime.attention == AgentRuntimeAttention::None
    {
        if now.saturating_sub(obs.since_ms) < REST_AFTER_MS {
            return Ok(None);
        }
        let turns = runtime.turn_completed_count();
        let (episode, had_prior_turn) =
            terminal_rest_episode(state, agent_id, &selection, &authority, Some(turns), host)
                .await?;
        let cause = (turns == 0)
            .then(|| {
                terminal_no_completed_turn(
                    &selection,
                    &authority,
                    has_spawn_prompt,
                    resumed_conversation,
                    had_prior_turn,
                )
            })
            .flatten();
        (episode, AgentUnfinishedTriggerV1::Rested, cause)
    } else {
        return Ok(None);
    };
    Ok(Some(Candidate {
        episode,
        trigger,
        cause,
        observed_at_ms: obs.since_ms,
        answer: terminal_source(&selection, &authority, host).map(AnswerRef::Ready),
    }))
}

#[allow(clippy::too_many_arguments)]
async fn terminal_ended_episode_and_cause(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    runtime: Option<&AgentRuntimeState>,
    host: Option<&HmuxSessionInspection>,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
) -> Result<(String, Option<AgentUnfinishedCauseV1>), BackendDispatchError> {
    if let Some(runtime) = runtime
        && runtime.attention == AgentRuntimeAttention::Error
    {
        let att = runtime.attention_id().unwrap_or("err");
        return Ok((
            format!(
                "term-err:{}:{}:{att}",
                authority.terminal_epoch,
                runtime.turn_completed_count()
            ),
            Some(AgentUnfinishedCauseV1::Error),
        ));
    }
    let live_turns = runtime.map(AgentRuntimeState::turn_completed_count);
    let (episode, had_prior_turn) =
        terminal_rest_episode(state, agent_id, selection, authority, live_turns, host).await?;
    let cause = (live_turns == Some(0))
        .then(|| {
            terminal_no_completed_turn(
                selection,
                authority,
                has_spawn_prompt,
                resumed_conversation,
                had_prior_turn,
            )
        })
        .flatten();
    Ok((episode, cause))
}

fn terminal_no_completed_turn(
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
    had_prior_turn: bool,
) -> Option<AgentUnfinishedCauseV1> {
    let is_fresh_host = selection.revision <= 1
        && authority.binding.binding_generation <= 1
        && !resumed_conversation
        && !had_prior_turn;
    (has_spawn_prompt && is_fresh_host).then_some(AgentUnfinishedCauseV1::NoCompletedTurn)
}

/// Computes a turn-tied episode for a native terminal Agent so that resting,
/// hibernating, exiting, archiving, stopping, and moving/resuming without a
/// new turn share one episode, and returns whether a completed turn is known
/// from history or a prior Host generation (#4859).
async fn terminal_rest_episode(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    live_turns: Option<u64>,
    host: Option<&HmuxSessionInspection>,
) -> Result<(String, bool), BackendDispatchError> {
    let epoch = authority.terminal_epoch.as_str();
    // Always compute the runtime-anchored base token first so that if a
    // provider transcript later disappears, `rest:term:<base>` still matches a
    // prior `rest:turn:<hash>:<base>` dismissal (#4859).
    let (base, mut had_prior_turn) = if let Some(turns) = live_turns.filter(|&t| t > 0) {
        (format!("{epoch}:{turns}"), true)
    } else if let Some((prev_epoch, prev_turns)) = state.agent_unfinished.last_active_turn(agent_id)
    {
        (format!("{prev_epoch}:{prev_turns}"), true)
    } else if live_turns == Some(0) {
        if let Some(origin) = state
            .store
            .terminal_origin_epoch(agent_id, epoch)
            .await
            .map_err(|_| unavailable())?
        {
            (origin, true)
        } else {
            (format!("{epoch}:0"), false)
        }
    } else {
        (epoch.to_owned(), false)
    };
    // Prefer the provider transcript's newest completed turn key when readable,
    // embedding `base` so disappearance of the transcript never creates a new
    // episode.
    if native_provider_supports_auto_reply(selection.provider_id.as_str())
        && let Some(AnswerSource::Native { conversation, .. }) =
            terminal_source(selection, authority, host)
        && let Ok(history) = (TurnSource::Native {
            selection: Box::new(selection.clone()),
            conversation,
        })
        .read(state, None, i64::MAX)
        .await
        && let Some(turn) = history.turns.last()
    {
        let digest: String = Sha256::digest(turn.key.as_bytes())[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        had_prior_turn = true;
        return Ok((format!("rest:turn:{digest}:{base}"), had_prior_turn));
    }
    Ok((format!("rest:term:{base}"), had_prior_turn))
}

/// Structural cause for a quiet Chat conversation. `NoCompletedTurn` applies
/// ONLY when Dure holds complete history on the initial runtime, a first
/// message was actually given, and no turn ever finished across any epoch.
fn chat_quiet_cause(
    page: &AgentTimelinePageV1,
    summary: &dure_app_sqlite::AgentChatTurnSummaryV1,
    selection: &AgentRuntimeSelectionV1,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
) -> Option<AgentUnfinishedCauseV1> {
    let canceled = page
        .rows
        .iter()
        .rev()
        .find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle { state, .. } => match state {
                AgentTimelineLifecycleStateV1::TurnCanceled => Some(true),
                AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnStarted => Some(false),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or(false);
    if canceled {
        return Some(AgentUnfinishedCauseV1::CutOff);
    }
    if summary.has_completed_turn
        || !page.binding.history_complete
        || selection.revision > 1
        || resumed_conversation
    {
        return None;
    }
    (summary.has_user_input || has_spawn_prompt).then_some(AgentUnfinishedCauseV1::NoCompletedTurn)
}

async fn chat_error_settling(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    page: &AgentTimelinePageV1,
    since_ms: i64,
    now: i64,
) -> bool {
    if agent_recovery::holds_turn(state, agent_id)
        .await
        .unwrap_or(true)
    {
        return true;
    }
    match chat_reading(state, page, now).await {
        Ok(Some(reading)) => reading.stop.is_settling(since_ms, now),
        Ok(None) => false,
        Err(_) => true,
    }
}

async fn terminal_error_held(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    epoch: &str,
    runtime: &AgentRuntimeState,
    since_ms: i64,
    now: i64,
) -> bool {
    let agent_id = &selection.agent_id;
    let age_ms = u64::try_from(now.saturating_sub(since_ms).max(0)).unwrap_or(0);
    if let Some(attention_id) = runtime.attention_id()
        && !matches!(
            passing_fault::calls_person(state, agent_id, epoch, attention_id, age_ms, now).await,
            Ok(FaultCallV1::Now)
        )
    {
        return true;
    }
    if agent_recovery::holds_turn(state, agent_id)
        .await
        .unwrap_or(true)
    {
        return true;
    }
    match terminal_reading(state, selection, epoch, runtime, now).await {
        Ok(Some(reading)) => reading.stop.is_settling(since_ms, now),
        Ok(None) => false,
        Err(_) => true,
    }
}

async fn inspect_dedicated_worktree(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    receipt: &AgentSpawnJournalReceiptV1,
    mode: WorktreeRead,
    deferred: &mut bool,
) -> Option<AgentUnfinishedWorktreeV1> {
    let AgentSpawnWorktreePolicyV1::Dedicated {
        base_commit_sha, ..
    } = &receipt.plan.request.worktree
    else {
        return None;
    };
    let workspace = state
        .store
        .workspace(&receipt.plan.workspace_id)
        .await
        .ok()
        .flatten()?;
    let root = PathBuf::from(workspace.root_path);
    inspect_worktree_with_cache(
        &state.agent_unfinished,
        agent_id,
        root,
        base_commit_sha,
        mode,
        deferred,
    )
    .await
}

async fn run_worktree_probe(
    unfinished: &AgentUnfinished,
    root: PathBuf,
    base_commit_sha: String,
    timeout: Duration,
) -> git::WorktreeProbe {
    #[cfg(test)]
    {
        let hook = unfinished
            .test_probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            return hook(root, base_commit_sha, timeout).await;
        }
    }
    let _ = unfinished;
    git::inspect_worktree_probe_within(root, Some(base_commit_sha), timeout).await
}

fn apply_worktree_probe(
    unfinished: &AgentUnfinished,
    agent_id: &AgentIdV1,
    root: PathBuf,
    base_commit_sha: &str,
    probe: git::WorktreeProbe,
    now: Instant,
    deferred: &mut bool,
) -> (Option<AgentUnfinishedWorktreeV1>, bool) {
    match probe {
        git::WorktreeProbe::Observed(result) => {
            let changed = unfinished.cache_worktree(
                agent_id,
                root,
                base_commit_sha.to_owned(),
                result.clone(),
                now,
            );
            unfinished.clear_deferred_worktree(agent_id);
            unfinished.clear_worktree_timeout(agent_id);
            (result, changed)
        }
        git::WorktreeProbe::TimedOut | git::WorktreeProbe::Failed => {
            *deferred = true;
            unfinished.clear_deferred_worktree(agent_id);
            unfinished.record_worktree_timeout(agent_id, now);
            (
                unfinished
                    .cached_worktree(agent_id, &root, base_commit_sha)
                    .flatten(),
                false,
            )
        }
    }
}

async fn inspect_worktree_with_cache(
    unfinished: &AgentUnfinished,
    agent_id: &AgentIdV1,
    root: PathBuf,
    base_commit_sha: &str,
    mode: WorktreeRead,
    deferred: &mut bool,
) -> Option<AgentUnfinishedWorktreeV1> {
    inspect_worktree_with_cache_at(
        unfinished,
        agent_id,
        root,
        base_commit_sha,
        mode,
        Instant::now(),
        deferred,
    )
    .await
}

async fn inspect_worktree_with_cache_at(
    unfinished: &AgentUnfinished,
    agent_id: &AgentIdV1,
    root: PathBuf,
    base_commit_sha: &str,
    mode: WorktreeRead,
    now: Instant,
    deferred: &mut bool,
) -> Option<AgentUnfinishedWorktreeV1> {
    match mode {
        WorktreeRead::Fresh => {
            let probe = run_worktree_probe(
                unfinished,
                root.clone(),
                base_commit_sha.to_owned(),
                git::GIT_TIMEOUT,
            )
            .await;
            let mut ignored = false;
            apply_worktree_probe(
                unfinished,
                agent_id,
                root,
                base_commit_sha,
                probe,
                Instant::now(),
                &mut ignored,
            )
            .0
        }
        WorktreeRead::CachedOnly => {
            let cached = unfinished.cached_worktree_entry(agent_id, &root, base_commit_sha);
            let needs_refresh = match &cached {
                None => true,
                Some((_, observed_at)) => {
                    now.saturating_duration_since(*observed_at) >= WORKTREE_REFRESH_AFTER
                }
            };
            if needs_refresh && !unfinished.worktree_in_timeout_backoff(agent_id, now) {
                unfinished.queue_worktree_probe(agent_id, root, base_commit_sha.to_owned());
            }
            cached.and_then(|(worktree, _)| worktree)
        }
        WorktreeRead::Bounded { deadline } => {
            if unfinished.worktree_in_timeout_backoff(agent_id, now) {
                return unfinished
                    .cached_worktree(agent_id, &root, base_commit_sha)
                    .flatten();
            }
            let remaining = deadline.saturating_duration_since(now);
            if remaining < MIN_WORKTREE_PROBE_TIMEOUT {
                *deferred = true;
                unfinished.queue_worktree_probe(agent_id, root.clone(), base_commit_sha.to_owned());
                return match unfinished.cached_worktree(agent_id, &root, base_commit_sha) {
                    Some(hit) => hit,
                    None => {
                        unfinished.defer_worktree(agent_id);
                        None
                    }
                };
            }
            let probe_timeout = git::GIT_TIMEOUT.min(remaining);
            let probe = run_worktree_probe(
                unfinished,
                root.clone(),
                base_commit_sha.to_owned(),
                probe_timeout,
            )
            .await;
            apply_worktree_probe(
                unfinished,
                agent_id,
                root,
                base_commit_sha,
                probe,
                Instant::now(),
                deferred,
            )
            .0
        }
    }
}

async fn has_merged_pr(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    let events = state
        .store
        .pull_request_events_of_agent(agent_id)
        .await
        .map_err(|_| unavailable())?;
    let facts = listed_pull_request_facts(&events, |s| &s.agent_id == agent_id);
    Ok(facts.iter().any(|f| f.state == PullRequestStateV1::Merged)
        && !facts.iter().any(|f| {
            matches!(
                f.state,
                PullRequestStateV1::Opened | PullRequestStateV1::Reopened
            )
        }))
}

fn answer_ref(
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
) -> Option<AnswerRef> {
    match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            terminal_source(selection, authority, host).map(AnswerRef::Ready)
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            Some(AnswerRef::Chat(Box::new(binding.clone())))
        }
    }
}

fn chat_tail_text(page: &AgentTimelinePageV1) -> Option<String> {
    page.rows.iter().rev().find_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown,
        } if !markdown.trim().is_empty() => Some(markdown.clone()),
        _ => None,
    })
}

/// Extracts a bounded, single-line last sentence from an Agent's message.
pub(crate) fn last_sentence(text: &str) -> Option<String> {
    let (mut in_fence, mut prose, mut fallback) = (false, None, None);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        fallback = Some(line);
        if !in_fence {
            prose = Some(line);
        }
    }
    let collapsed = prose
        .or(fallback)?
        .trim_start_matches(['>', '#', '-', '*', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let sentence = collapsed
        .char_indices()
        .filter_map(|(i, ch)| {
            let next = i + ch.len_utf8();
            let boundary = match ch {
                '.' | '!' | '?' => collapsed
                    .as_bytes()
                    .get(next)
                    .is_some_and(u8::is_ascii_whitespace),
                '。' | '！' | '？' => true,
                _ => false,
            };
            let tail = boundary.then(|| collapsed[next..].trim_start())?;
            (tail.chars().count() >= 4).then_some(tail)
        })
        .next_back()
        .unwrap_or(&collapsed);
    let (shown, truncated) = cut(
        sentence,
        MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1 - '…'.len_utf8(),
    );
    Some(if truncated {
        format!("{}…", shown.trim_end())
    } else {
        sentence.to_owned()
    })
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_sentence_strips_fences_picks_final_sentence_and_bounds_utf8() {
        let text = "First sentence here. Second sentence explains what blocked.\n\n```rust\nlet x = 1;\n```\n";
        assert_eq!(
            last_sentence(text).as_deref(),
            Some("Second sentence explains what blocked.")
        );
        assert_eq!(
            last_sentence("- Blocked on missing credentials. Need approval to proceed.").as_deref(),
            Some("Need approval to proceed.")
        );
        assert_eq!(last_sentence("   \n\n  "), None);
        let bounded = last_sentence(&"한".repeat(100)).unwrap();
        assert!(bounded.len() <= MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1);
        assert!(bounded.ends_with('…'));
    }

    #[test]
    fn fallback_rest_episode_matches_pre_hibernation_and_deleted_transcript_dismissals() {
        assert!(episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep1:2"
        ));
        assert!(episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep1"
        ));
        assert!(!episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep1:3"
        ));
        assert!(!episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep2"
        ));
        assert!(!episode_matches_dismissal(
            "rest:term:ep10:1",
            "rest:term:ep1"
        ));
        assert!(episode_matches_dismissal(
            "rest:turn:aaaa:ep1:1",
            "rest:term:ep1:1"
        ));
        assert!(episode_matches_dismissal(
            "rest:turn:aaaa:ep1:1",
            "rest:term:ep1"
        ));
        assert!(!episode_matches_dismissal(
            "rest:turn:aaaa:ep1:1",
            "rest:term:ep1:2"
        ));
        assert!(!episode_matches_dismissal(
            "rest:turn:aaaa:ep1:1",
            "rest:term:ep2:1"
        ));
        assert!(episode_matches_dismissal(
            "rest:turn:aaaa:ep1:1",
            "rest:turn:aaaa:ep1"
        ));
        assert!(!episode_matches_dismissal(
            "rest:turn:aaaa:ep1:1",
            "rest:turn:bbbb:ep1:2"
        ));
        assert_eq!(notice_episode_key("rest:turn:aaaa:ep1:1"), "rest:turn:aaaa");
        assert_eq!(notice_episode_key("rest:term:ep1:1"), "rest:term:ep1:1");
    }

    #[tokio::test]
    async fn sweep_due_rests_announces_past_deadline_once() {
        let unfinished = AgentUnfinished::new();
        let mut feed = unfinished.feed();
        let due = AgentIdV1::new("agent-due").unwrap();
        let future = AgentIdV1::new("agent-future").unwrap();
        let now = now_ms().unwrap();
        unfinished.schedule_rest_deadline(&due, now - 1_000);
        unfinished.schedule_rest_deadline(&future, now + 60_000);

        unfinished.sweep_due_rests();
        assert_eq!(
            feed.next().await.unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![due])
        );
        // Sweeping again after removal does not announce the same agent again.
        unfinished.sweep_due_rests();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), feed.next())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn worktree_cache_respects_ttl_timeout_deferral_and_timeline_filter() {
        let unfinished = AgentUnfinished::new();
        let mut feed = unfinished.feed();
        let agent = AgentIdV1::new("agent-wt").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let sha = "a".repeat(40);
        let sample = AgentUnfinishedWorktreeV1 {
            uncommitted_files: 2,
            unpushed_commits: 0,
            branch: None,
        };
        let now = Instant::now();
        unfinished.cache_worktree(&agent, root.clone(), sha.clone(), Some(sample.clone()), now);

        // Within TTL, cached fallback succeeds when the whole-list budget is already expired.
        let expired = WorktreeRead::Bounded {
            deadline: now.checked_sub(Duration::from_secs(1)).unwrap_or(now),
        };
        let mut deferred = false;
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                expired,
                &mut deferred,
            )
            .await,
            Some(sample.clone())
        );
        assert!(deferred);

        // A timed-out or failed Git probe never overwrites a cached dirty reading with None,
        // enters exponential backoff instead of immediate 15 s retry, skips Git
        // while in backoff, and announces once backoff elapses.
        let mut timed_out_deferred = false;
        assert_eq!(
            apply_worktree_probe(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                git::WorktreeProbe::TimedOut,
                now,
                &mut timed_out_deferred,
            )
            .0,
            Some(sample.clone())
        );
        assert!(timed_out_deferred);
        assert_eq!(
            unfinished.cached_worktree(&agent, &root, &sha),
            Some(Some(sample.clone()))
        );
        let mut failed_deferred = false;
        assert_eq!(
            apply_worktree_probe(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                git::WorktreeProbe::Failed,
                now + WORKTREE_REFRESH_AFTER + Duration::from_secs(60),
                &mut failed_deferred,
            )
            .0,
            Some(sample.clone())
        );
        assert!(failed_deferred);
        assert_eq!(
            unfinished.cached_worktree(&agent, &root, &sha),
            Some(Some(sample.clone()))
        );
        // Reset backoff to single timeout attempt for the backoff progression check below.
        unfinished.clear_worktree_timeout(&agent);
        unfinished.record_worktree_timeout(&agent, now);
        assert!(unfinished.worktree_in_timeout_backoff(&agent, now));
        // Sweeping before the 30 s backoff elapses does NOT announce prematurely.
        unfinished.sweep_due_rests_at(now + Duration::from_secs(15));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), feed.next())
                .await
                .is_err()
        );
        // Active budget still skips Git during backoff and returns the cached reading.
        let active_budget = WorktreeRead::Bounded {
            deadline: Instant::now() + LIST_WORKTREE_BUDGET,
        };
        let mut during_backoff_deferred = false;
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                active_budget,
                &mut during_backoff_deferred,
            )
            .await,
            Some(sample.clone())
        );
        assert!(!during_backoff_deferred);
        // Consecutive timeouts double backoff up to WORKTREE_TIMEOUT_MAX_BACKOFF (5 min).
        assert_eq!(
            unfinished.record_worktree_timeout(&agent, now),
            Duration::from_secs(60)
        );
        assert_eq!(
            unfinished.record_worktree_timeout(&agent, now),
            Duration::from_secs(120)
        );
        assert_eq!(
            unfinished.record_worktree_timeout(&agent, now),
            Duration::from_secs(240)
        );
        assert_eq!(
            unfinished.record_worktree_timeout(&agent, now),
            WORKTREE_TIMEOUT_MAX_BACKOFF
        );
        assert_eq!(
            unfinished.record_worktree_timeout(&agent, now),
            WORKTREE_TIMEOUT_MAX_BACKOFF
        );
        // Once backoff elapses, sweep announces the agent once (and not twice).
        unfinished.sweep_due_rests_at(now + WORKTREE_TIMEOUT_MAX_BACKOFF);
        assert_eq!(
            feed.next().await.unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );
        unfinished.sweep_due_rests_at(now + WORKTREE_TIMEOUT_MAX_BACKOFF + Duration::from_secs(15));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), feed.next())
                .await
                .is_err()
        );

        // Clearing backoff (via Observed probe) allows a fresh probe within budget.
        let mut obs_deferred = false;
        assert_eq!(
            apply_worktree_probe(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                git::WorktreeProbe::Observed(Some(sample.clone())),
                now,
                &mut obs_deferred,
            )
            .0,
            Some(sample.clone())
        );
        assert!(!unfinished.worktree_in_timeout_backoff(&agent, now));
        let mut fresh_deferred = false;
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                active_budget,
                &mut fresh_deferred,
            )
            .await,
            None
        );
        assert!(!fresh_deferred);

        // Re-populate cache: reading stays past 5 minutes when a check times out
        // and clears only on runtime_changed or a fresh Observed reading.
        unfinished.cache_worktree(&agent, root.clone(), sha.clone(), Some(sample.clone()), now);
        assert_eq!(
            apply_worktree_probe(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                git::WorktreeProbe::TimedOut,
                now + WORKTREE_REFRESH_AFTER + Duration::from_secs(120),
                &mut timed_out_deferred,
            )
            .0,
            Some(sample)
        );
        assert!(
            unfinished
                .cached_worktree(&agent, &root, &sha)
                .flatten()
                .is_some()
        );
        unfinished.runtime_changed(&agent);
        assert_eq!(
            feed.next().await.unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );
        assert_eq!(unfinished.cached_worktree(&agent, &root, &sha), None);

        let mut cold_deferred = false;
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root,
                &sha,
                expired,
                &mut cold_deferred
            )
            .await,
            None
        );
        assert!(cold_deferred);
        unfinished.sweep_due_rests();
        assert_eq!(
            feed.next().await.unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );

        // Routine mid-turn Timeline appends while working=true suppress spam,
        // while turn-start and turn-end transitions announce once.
        unfinished.chat_timeline_changed(&agent, true);
        assert_eq!(
            feed.next().await.unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );
        unfinished.chat_timeline_changed(&agent, true);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), feed.next())
                .await
                .is_err()
        );
        unfinished.chat_timeline_changed(&agent, false);
        assert_eq!(
            feed.next().await.unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent])
        );
    }

    #[tokio::test]
    async fn cached_list_does_not_wait_for_slow_git_and_preserves_reading_past_five_minutes() {
        let unfinished = AgentUnfinished::new();
        let mut feed = unfinished.feed();
        let agent = AgentIdV1::new("agent-slow-wt").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let sha = "b".repeat(40);
        let sample = AgentUnfinishedWorktreeV1 {
            uncommitted_files: 3,
            unpushed_commits: 1,
            branch: Some("agent/slow".into()),
        };

        // Install a slow background probe gated on a oneshot channel.
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<git::WorktreeProbe>();
        let gate = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
        *unfinished
            .test_probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(move |_, _, _| {
            let gate = Arc::clone(&gate);
            Box::pin(async move {
                let rx = gate.lock().await.take();
                match rx {
                    Some(rx) => rx.await.unwrap_or(git::WorktreeProbe::TimedOut),
                    None => git::WorktreeProbe::TimedOut,
                }
            })
        }));

        // CachedOnly returns immediately without waiting for the slow Git probe,
        // while queueing the background prober beside the list.
        let started = Instant::now();
        let mut deferred = false;
        let first = inspect_worktree_with_cache(
            &unfinished,
            &agent,
            root.clone(),
            &sha,
            WorktreeRead::CachedOnly,
            &mut deferred,
        )
        .await;
        unfinished.spawn_worktree_prober();
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "CachedOnly must not wait for slow Git probe"
        );
        assert_eq!(first, None);

        // Once the slow background probe finishes, the reading is cached and announced.
        release_tx
            .send(git::WorktreeProbe::Observed(Some(sample.clone())))
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), feed.next())
                .await
                .unwrap()
                .unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                &mut deferred,
            )
            .await,
            Some(sample.clone())
        );

        // With nobody reading the list, sweeps over >5 minutes start NO Git checks.
        let probe_calls = Arc::new(AtomicUsize::new(0));
        let next_probe = Arc::new(Mutex::new(git::WorktreeProbe::TimedOut));
        {
            let probe_calls = Arc::clone(&probe_calls);
            let next_probe = Arc::clone(&next_probe);
            *unfinished
                .test_probe
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(move |_, _, _| {
                probe_calls.fetch_add(1, Ordering::SeqCst);
                let probe = next_probe
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Box::pin(async move { probe })
            }));
        }
        let base = Instant::now();
        let past_five_minutes = base + WORKTREE_REFRESH_AFTER + Duration::from_secs(60);
        unfinished.cache_worktree(
            &agent,
            root.clone(),
            sha.clone(),
            Some(sample.clone()),
            base,
        );
        for elapsed in [
            Duration::from_secs(15),
            WORKTREE_REFRESH_AFTER,
            WORKTREE_REFRESH_AFTER + Duration::from_secs(60),
            WORKTREE_REFRESH_AFTER + Duration::from_secs(300),
        ] {
            unfinished.sweep_due_rests_at(base + elapsed);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
        assert!(!unfinished.has_queued_worktree_probes());

        // The next list read after >5 minutes immediately returns the last reading
        // AND starts a background check. When that check times out, the reading stays.
        assert_eq!(
            inspect_worktree_with_cache_at(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                past_five_minutes,
                &mut deferred,
            )
            .await,
            Some(sample.clone())
        );
        unfinished.spawn_worktree_prober();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
        assert!(unfinished.worktree_in_timeout_backoff(&agent, Instant::now()));
        assert_eq!(
            inspect_worktree_with_cache_at(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                past_five_minutes,
                &mut deferred,
            )
            .await,
            Some(sample.clone())
        );

        // Failed re-check past 5 minutes also leaves the known reading untouched.
        unfinished.clear_worktree_timeout(&agent);
        *next_probe.lock().unwrap_or_else(PoisonError::into_inner) = git::WorktreeProbe::Failed;
        assert_eq!(
            inspect_worktree_with_cache_at(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                past_five_minutes,
                &mut deferred,
            )
            .await,
            Some(sample.clone())
        );
        unfinished.spawn_worktree_prober();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(probe_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            unfinished.cached_worktree(&agent, &root, &sha),
            Some(Some(sample.clone()))
        );

        // Once a fresh Observed reading arrives on a later list read, it replaces the
        // cached value and announces the change.
        unfinished.clear_worktree_timeout(&agent);
        *next_probe.lock().unwrap_or_else(PoisonError::into_inner) =
            git::WorktreeProbe::Observed(None);
        assert_eq!(
            inspect_worktree_with_cache_at(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                past_five_minutes,
                &mut deferred,
            )
            .await,
            Some(sample)
        );
        unfinished.spawn_worktree_prober();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), feed.next())
                .await
                .unwrap()
                .unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );
        assert_eq!(probe_calls.load(Ordering::SeqCst), 3);
        assert_eq!(unfinished.cached_worktree(&agent, &root, &sha), Some(None));
    }

    #[tokio::test(start_paused = true)]
    async fn background_worktree_probe_allows_checks_longer_than_two_seconds() {
        let unfinished = AgentUnfinished::new();
        let mut feed = unfinished.feed();
        let agent = AgentIdV1::new("agent-slow-bg").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let sha = "c".repeat(40);
        let sample = AgentUnfinishedWorktreeV1 {
            uncommitted_files: 2,
            unpushed_commits: 1,
            branch: Some("agent/slow-bg".into()),
        };

        let sample_for_probe = sample.clone();
        *unfinished
            .test_probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(move |_, _, timeout| {
            let sample_for_probe = sample_for_probe.clone();
            Box::pin(async move {
                assert!(
                    timeout >= BACKGROUND_WORKTREE_TIMEOUT && timeout > git::GIT_TIMEOUT,
                    "background probe must allow >2s checks (got {timeout:?})"
                );
                // Simulates a 3-second Git check bounded by the caller-supplied timeout:
                // fails under the old 2 s GIT_TIMEOUT and succeeds under 10 s.
                tokio::time::timeout(timeout, async move {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    git::WorktreeProbe::Observed(Some(sample_for_probe))
                })
                .await
                .unwrap_or(git::WorktreeProbe::TimedOut)
            })
        }));

        let mut deferred = false;
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                &mut deferred,
            )
            .await,
            None
        );
        unfinished.spawn_worktree_prober();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), feed.next())
                .await
                .unwrap()
                .unwrap(),
            agent_change_feed::AgentChangeEvent::Changed(vec![agent.clone()])
        );
        assert_eq!(
            inspect_worktree_with_cache(
                &unfinished,
                &agent,
                root.clone(),
                &sha,
                WorktreeRead::CachedOnly,
                &mut deferred,
            )
            .await,
            Some(sample)
        );
    }
}
