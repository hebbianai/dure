//! Pull requests the backend observes for Runs and active work claims.
//!
//! A Run's own branch is watched for up to 30 days. A merge ends the watch,
//! as does a week with all pull requests closed or removal of a worktree
//! before any pull request was seen ([`watch`]). One `gh`
//! request per repository ([`forge`]) covers up to 40 branches at a time,
//! in turns beyond that, at a cadence that slows when nothing happens and backs
//! off when the host refuses ([`cadence`]). What the host shows becomes
//! observed events ([`derive`]), recorded once each in the store.
//! A repository the observer can't ask about has a notice that
//! `dure runs list` shows ([`status`]). [`follow`] hands failed checks and reviews to
//! the opening Agent's inbox when asked, independently of this observer.
//!
//! The observer runs only on the backend that holds mutation authority, with
//! the app open or not. It sleeps until its next scheduled ask, or until a Run
//! succeeds or a claim changes. Each wake refreshes claims and reads Runs changed
//! since it last looked. With nothing watched it wakes
//! a quarter of an hour later at the latest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AgentSpawnJournalReceiptV1, BranchRunV1, DomainStoreErrorV1, OperationIdV1,
    PullRequestEventKindV1, PullRequestEventV1, PullRequestSourceV1, PullRequestStateV1,
    listed_pull_request_facts,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_source_control::forge::{Forge, HeadPullRequestQuery, MAX_HEAD_BRANCHES};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::ServiceState;

/// How often the observer asks, and how it backs off.
///
/// | State | Next ask |
/// |---|---|
/// | Active (Run started, PR opened/reopened or still-running checks observed in 24 h) | 60 s |
/// | Otherwise | 10 min |
/// | Failed or timed out | doubles from 1 min up to 30 min |
/// | No GitHub remote | 6 h |
/// | `gh` missing or signed out | one probe every 5 min, for every repository |
/// | Rate limited | the host's reset time (15 min if unknown), for every repository |
/// | Under 10% of the hourly budget left | 10 min until the reset |
mod cadence;
mod claims;
/// The events one answer from the host shows for one watched branch.
///
/// What counts is a pull request whose head is in the same repository and
/// that was still open at or after the branch's first Run started, so an old
/// pull request on a reused branch name produces nothing. Lifecycle events carry
/// the host's own time, so one first seen late, after the backend was down,
/// is still recorded with when it happened. A fact belongs to the newest Run
/// that had started by then, or to the first Run when it happened earlier.
mod derive;
pub(crate) mod follow;
/// Where the observer asks the code host: `gh` in production, a script in
/// tests.
mod forge;
pub(crate) mod releases;
pub(crate) mod review;
mod status;
mod store;
#[cfg(test)]
pub(crate) mod tests;
/// Which repositories and branches the observer asks about.
///
/// The newest Run's pull requests keep a branch watched after its worktree
/// is gone. Its merge ends the watch. The pace also accounts for pull
/// requests still open when the newest Run took over the branch.
mod watch;

use cadence::host_time;
use forge::{GhPullRequestForge, PullRequestForge};
use status::Notice;
pub(crate) use status::PullRequestObservations;
use store::PullRequestStore;
use watch::{BranchWatch, Learned, Pace, RepositoryWatch};

/// How often a backend without mutation authority looks whether it has it.
const AUTHORITY_CHECK: Duration = Duration::from_secs(30);
/// The shortest sleep between scheduled asks.
const MIN_SLEEP_MS: i64 = 30 * 1000;
/// The longest sleep. A Run that changed without a signal is read by then.
const MAX_SLEEP_MS: i64 = 15 * 60 * 1000;
/// The sleep after the store failed.
const STORE_RETRY_MS: i64 = 60 * 1000;
/// A receipt is stamped before its write commits, so each read looks back
/// this far for one that committed after the last read.
const LATE_COMMIT_MS: i64 = 60 * 1000;
/// Runs older than this are not watched.
pub(crate) const WATCH_WINDOW_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Requests one wake may send.
const MAX_REQUESTS_PER_PASS: usize = 5;

/// What the backend keeps for the observer: where it asks, the notices the
/// Run listing shows, and the signal a succeeded Run sends.
pub(crate) struct PullRequestService {
    forge: Arc<dyn PullRequestForge>,
    observations: PullRequestObservations,
    runs_changed: Notify,
    review_changed: Notify,
    #[cfg(test)]
    pub(crate) comparisons: std::sync::atomic::AtomicUsize,
}

impl PullRequestService {
    /// Observes through the `gh` on this backend's `PATH`.
    pub(crate) fn on_path() -> Self {
        Self {
            forge: Arc::new(GhPullRequestForge::new(Forge::on_path())),
            observations: PullRequestObservations::default(),
            runs_changed: Notify::new(),
            review_changed: Notify::new(),
            #[cfg(test)]
            comparisons: Default::default(),
        }
    }

    /// A Run succeeded: the observer reads changed Runs now rather than at
    /// its next scheduled wake.
    pub(crate) fn run_changed(&self) {
        self.runs_changed.notify_one();
    }

    pub(crate) fn observations(&self) -> &PullRequestObservations {
        &self.observations
    }
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let service = &state.pull_requests;
    let mut observer: Option<PullRequestObserver> = None;
    loop {
        let sleep = if state.is_mutation_authority() {
            let observer = observer.get_or_insert_with(PullRequestObserver::default);
            wake(&state, observer).await
        } else {
            // Another backend observes now; this one starts afresh if it
            // takes over.
            if observer.take().is_some() {
                service.observations.retain(|_| false);
                *service.observations.learned() = Learned::default();
                service.observations.failures.retain(|_, _, _| false);
            }
            AUTHORITY_CHECK
        };
        tokio::select! {
            () = tokio::time::sleep(sleep) => {}
            () = service.runs_changed.notified() => {}
        }
    }
}

/// One wake of the production observer, and how long to sleep after it.
async fn wake(state: &ServiceState, observer: &mut PullRequestObserver) -> Duration {
    let sleep_ms = match crate::now_ms() {
        Ok(now_ms) => {
            let exists = |path: &str| Path::new(path).is_dir();
            let io = PassIo {
                reviews: Some(state),
                store: state.store.as_ref(),
                forge: state.pull_requests.forge.as_ref(),
                observations: &state.pull_requests.observations,
                exists: &exists,
            };
            let before = observer.events.len();
            match observer.wake(&io, now_ms).await {
                Ok(next_at_ms) => {
                    for event in &observer.events[before..] {
                        if event.kind == dure_app::PullRequestEventKindV1::Merged {
                            state
                                .agent_unfinished
                                .runtime_changed(&event.subject.agent_id);
                        }
                    }
                    next_at_ms
                        .map_or(MAX_SLEEP_MS, |at| at - now_ms)
                        .clamp(MIN_SLEEP_MS, MAX_SLEEP_MS)
                }
                Err(_) => {
                    crate::backend_log::record(crate::backend_log::event::pull_requests_not_read(
                        crate::backend_log::event::PullRequestStep::Look,
                    ));
                    STORE_RETRY_MS
                }
            }
        }
        Err(_) => STORE_RETRY_MS,
    };
    Duration::from_millis(sleep_ms.unsigned_abs())
}

/// What a wake reads from and writes to.
pub(super) struct PassIo<'a> {
    pub(super) reviews: Option<&'a ServiceState>,
    pub(super) store: &'a dyn PullRequestStore,
    pub(super) forge: &'a dyn PullRequestForge,
    pub(super) observations: &'a PullRequestObservations,
    /// Whether a Run's worktree is still on disk.
    pub(super) exists: &'a (dyn Fn(&str) -> bool + Sync),
}

/// What the observer knows between wakes, kept in memory: a new backend
/// reads the Runs and their events once, then only what changes, and the
/// store keeps it from recording a fact twice.
#[derive(Debug, Default)]
pub(super) struct PullRequestObserver {
    /// The watch window's branch Runs, by Run.
    runs: BTreeMap<OperationIdV1, BranchRunV1>,
    removed: BTreeSet<String>,
    claims: Vec<BranchRunV1>,
    review_heads: BTreeMap<String, review::automatic::Seen>,
    /// Lifecycle history and the last checks per pull request.
    events: Vec<PullRequestEventV1>,
    /// Where the next Run read starts; `None` before the first.
    next_read_ms: Option<i64>,
    schedules: BTreeMap<String, Schedule>,
    budget: cadence::HostBudget,
    /// The earliest scheduled ask, as of the last time the observer looked.
    next_ask_ms: Option<i64>,
}

#[derive(Debug, Default)]
struct Schedule {
    next_at_ms: i64,
    failures: u32,
    /// Where the next request's branches start. A repository with more
    /// watched branches than one request holds is asked about in turns.
    rotation: usize,
    /// In an active repository an idle branch skips the faster polls.
    idle_until: BTreeMap<(OperationIdV1, String), i64>,
}

impl PullRequestObserver {
    /// Read what changed, ask the repositories that are due, and say when
    /// the next ask is due: `None` when nothing is watched.
    pub(super) async fn wake(
        &mut self,
        io: &PassIo<'_>,
        now_ms: i64,
    ) -> Result<Option<i64>, DomainStoreErrorV1> {
        let changed = self.read_changed_runs(io, now_ms).await?;
        if !changed && self.next_ask_ms.is_none_or(|at| at > now_ms) {
            return Ok(self.next_ask_ms);
        }
        // A removed agent's Run keeps its branch, and the merge on it, until
        // another agent claims that branch.
        let taken_over = |run: &BranchRunV1| {
            self.removed.contains(run.agent_id.as_str())
                && self.claims.iter().any(|claim| {
                    claim.git_common_dir == run.git_common_dir && claim.branch == run.branch
                })
        };
        let watches = watch::watches(
            self.runs
                .values()
                .filter(|run| !taken_over(run))
                .chain(&self.claims),
            &self.events,
            &io.observations.learned(),
            now_ms,
            io.exists,
        );
        let watched = |repository: &str| {
            watches
                .iter()
                .any(|watch| watch.git_common_dir == repository)
        };
        self.schedules.retain(|repository, _| watched(repository));
        io.observations.retain(watched);
        io.observations.failures.retain(|dir, branch, owner| {
            watches.iter().any(|watch| {
                watch.git_common_dir == dir
                    && watch
                        .branches
                        .iter()
                        .any(|b| b.branch == branch && b.claim_owner() == owner)
            })
        });
        if self.budget.held(now_ms).is_none() {
            let mut due: Vec<&RepositoryWatch> = watches
                .iter()
                .filter(|watch| self.next_at_ms(watch) <= now_ms)
                .collect();
            due.sort_by_key(|watch| self.next_at_ms(watch));
            let followers = if due.is_empty() {
                BTreeSet::new()
            } else {
                io.store.following_agents().await?
            };
            for watch in due.into_iter().take(MAX_REQUESTS_PER_PASS) {
                self.ask(io, watch, &followers, now_ms).await?;
                if self.budget.held(now_ms).is_some() {
                    break;
                }
            }
        }
        if let Some(refusal) = self.budget.held(now_ms) {
            // The host as a whole refused: every repository says so.
            for watch in &watches {
                let notice = Notice {
                    reason: refusal.into(),
                    retry_at_ms: self.budget.hold_until_ms(),
                };
                io.observations
                    .set(&watch.git_common_dir, Some(notice), now_ms);
            }
        }
        self.next_ask_ms = watches
            .iter()
            .map(|watch| self.next_at_ms(watch))
            .min()
            .map(|at| at.max(self.budget.hold_until_ms()));
        Ok(self.next_ask_ms)
    }

    /// Take in the branch Runs whose receipts changed since the last read,
    /// with the events of Runs not known before, and drop Runs that left the
    /// watch window. Says whether anything changed.
    async fn read_changed_runs(
        &mut self,
        io: &PassIo<'_>,
        now_ms: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        let window_start = now_ms - WATCH_WINDOW_MS;
        let since = self.next_read_ms.unwrap_or(window_start);
        let changes = io
            .store
            .branch_runs_changed_since(since, window_start)
            .await?;
        // Removal need not change a receipt. Check both cached and new Runs
        // before deciding which claims to skip without asking Git.
        let runs = self
            .runs
            .values()
            .chain(&changes.runs)
            .filter(|run| run.started_at_ms >= window_start);
        let agents: Vec<_> = runs.clone().map(|run| run.agent_id.as_str()).collect();
        let removed = io.store.removed_branch_agents(&agents).await?;
        io.observations.learned().run_branches = runs
            .filter(|run| !removed.contains(run.agent_id.as_str()))
            .map(|run| (run.git_common_dir.clone(), run.branch.clone()))
            .collect();
        let candidates = io
            .observations
            .failures
            .claims
            .active(io.store, now_ms, None)
            .await?;
        io.observations.learned().claims =
            candidates.iter().map(|(claim, _)| claim.clone()).collect();
        let mut new: BTreeSet<OperationIdV1> = changes
            .runs
            .iter()
            .filter(|run| !self.runs.contains_key(&run.run))
            .map(|run| run.run.clone())
            .collect();
        for (claim, _) in &candidates {
            if !self.claims.iter().any(|old| {
                old.run == claim.run
                    && old.git_common_dir == claim.git_common_dir
                    && old.branch == claim.branch
            }) {
                new.insert(claim.run.clone());
            }
        }
        let new: Vec<_> = new.into_iter().collect();
        for ids in new.chunks(2048) {
            let records = io.store.pull_request_events_of_runs(ids).await?;
            self.remember(records.into_iter().map(|record| record.event));
        }
        let mut claims = Vec::with_capacity(candidates.len());
        for (mut claim, first) in candidates {
            // A refresh extends the window without moving the start. When
            // restarting, an observation on this branch is evidence it was
            // already watched before a later refresh of the same row.
            // Several issues can share the same Run. Prefer this branch's
            // watch. A different branch alone still means a fresh start.
            if let Some(previous) = self
                .claims
                .iter()
                .filter(|old| old.run == claim.run && old.git_common_dir == claim.git_common_dir)
                .max_by_key(|old| old.branch == claim.branch)
            {
                if previous.branch == claim.branch && first <= previous.started_at_ms {
                    claim.started_at_ms = previous.started_at_ms;
                }
            } else {
                let prior = self.events.iter().filter(|event| {
                    event.source == PullRequestSourceV1::Claim
                        && event.subject.run == claim.run
                        && event.subject.agent_id == claim.agent_id
                        && event.observed_at_ms >= first
                });
                if let Some(start) = prior
                    .clone()
                    .filter(|e| e.pull_request.head_branch == claim.branch)
                    .map(|e| e.observed_at_ms)
                    .min()
                {
                    claim.started_at_ms = claim.started_at_ms.min(start);
                } else if prior.count() == 0 {
                    claim.started_at_ms = first;
                }
            }
            claims.push(claim);
        }
        let mut changed = !new.is_empty() || self.removed != removed;
        self.removed = removed;
        for run in changes.runs {
            if self.runs.get(&run.run) != Some(&run) {
                changed = true;
                self.runs.insert(run.run.clone(), run);
            }
        }
        let known = self.runs.len();
        self.runs.retain(|_, run| run.started_at_ms >= window_start);
        if self.runs.len() != known || self.claims != claims {
            self.claims = claims;
            changed = true;
            // Keep the whole history of each URL a Run in the watch window owns.
            // Checks alone own none: the opening is then derived again, for a
            // Run that is still watched.
            let urls: std::collections::BTreeSet<_> = self
                .events
                .iter()
                .filter(|event| {
                    event.kind != PullRequestEventKindV1::Checks
                        && (self.runs.contains_key(&event.subject.run)
                            || self
                                .claims
                                .iter()
                                .any(|claim| claim.run == event.subject.run))
                })
                .map(|event| event.pull_request.url.clone())
                .collect();
            self.events
                .retain(|event| urls.contains(&event.pull_request.url));
            let openings: BTreeSet<_> = self.events.iter().map(|e| &e.event_id).collect();
            self.review_heads.retain(|id, _| openings.contains(id));
        }
        // Everything committed up to the newest change has been read; a
        // receipt stamped earlier may still be committing.
        self.next_read_ms = Some(
            changes
                .through_ms
                .map_or(i64::MAX, |through| through.saturating_add(1))
                .min(now_ms - LATE_COMMIT_MS),
        );
        Ok(changed)
    }

    fn remember(&mut self, events: impl IntoIterator<Item = PullRequestEventV1>) {
        for event in events {
            if event.checks.is_some() {
                self.events.retain(|known| {
                    known.checks.is_none() || known.pull_request.url != event.pull_request.url
                });
            }
            if !self
                .events
                .iter()
                .any(|known| known.event_id == event.event_id)
            {
                self.events.push(event);
            }
        }
    }

    fn next_at_ms(&self, watch: &RepositoryWatch) -> i64 {
        self.schedules
            .get(&watch.git_common_dir)
            .map_or(0, |schedule| schedule.next_at_ms)
    }

    async fn ask(
        &mut self,
        io: &PassIo<'_>,
        watch: &RepositoryWatch,
        followers: &BTreeSet<String>,
        now_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        let schedule = self
            .schedules
            .entry(watch.git_common_dir.clone())
            .or_default();
        schedule.idle_until.retain(|_, until| *until > now_ms);
        let rotation = schedule.rotation % watch.branches.len();
        let mut visited = 0;
        let asked: Vec<&BranchWatch> = watch
            .branches
            .iter()
            .cycle()
            .skip(rotation)
            .take(watch.branches.len())
            .inspect(|_| visited += 1)
            .filter(|branch| !schedule.idle_until.contains_key(&branch.key()))
            .take(MAX_HEAD_BRANCHES)
            .collect();
        let mut query =
            HeadPullRequestQuery::new(asked.iter().map(|watched| watched.branch.as_str()));
        if let Some(state) = io.reviews
            && state.store.observes_reviews().await.unwrap_or(false)
        {
            query = query.with_revision();
        }
        for branch in &asked {
            if branch
                .runs
                .iter()
                .any(|run| followers.contains(run.agent_id.as_str()))
            {
                query.follow(&branch.branch);
            }
        }
        if query.branches().is_empty() {
            // No safe branch is due.
            schedule.next_at_ms = schedule
                .idle_until
                .values()
                .copied()
                .min()
                .unwrap_or_else(|| cadence::after_answer(false, &self.budget, now_ms));
            return Ok(());
        }
        let answer = io
            .forge
            .head_pull_requests(Path::new(&watch.git_common_dir), &query)
            .await;
        let notice = match answer {
            Ok(answer) => {
                // Compare the local switch time with submittedAt on the host's clock.
                let offset_ms = answer
                    .date
                    .as_deref()
                    .and_then(|date| chrono::DateTime::parse_from_rfc2822(date).ok())
                    .zip(crate::now_ms().ok())
                    .map_or(0, |(date, now)| date.timestamp_millis() - now);
                if let Some(default) = &answer.default_branch {
                    io.observations
                        .learned()
                        .default_branches
                        .insert(watch.git_common_dir.clone(), default.clone());
                }
                let mut events = Vec::new();
                for (branch, pull_requests) in &answer.branches {
                    if answer.default_branch.as_ref() == Some(branch) {
                        continue;
                    }
                    for pr in pull_requests {
                        if !pr.is_cross_repository
                            && let Some(commit) = &pr.merge_commit
                            && io.observations.observe_merge(&pr.url, commit)
                            && let Some(state) = io.reviews
                        {
                            state.agent_unfinished.claims_changed(None);
                        }
                    }
                    for watched in asked.iter().filter(|watched| &watched.branch == branch) {
                        events.extend(derive::events(
                            &answer.repository,
                            watched,
                            pull_requests,
                            now_ms,
                            &self.events,
                        ));
                    }
                }
                io.observations.failures.prefer_runs(&mut events);
                let recorded = io.store.record_pull_request_events(&events).await;
                // Use this answer, including repeated rollups and branches
                // without checks. Neither is in the appended events.
                io.observations.failures.observe(
                    &watch.git_common_dir,
                    query.branches(),
                    &events,
                    &answer.branches,
                    offset_ms,
                );
                // Even a failed write must invalidate an obsolete head.
                let recorded = recorded?;
                if let Some(state) = io.reviews {
                    for event in &recorded {
                        if event.checks.is_none() {
                            state
                                .agent_unfinished
                                .claims_changed(Some(&event.subject.agent_id));
                        }
                    }
                    review::automatic::observed(
                        state,
                        &events,
                        &answer.branches,
                        &mut self.review_heads,
                        now_ms,
                    )
                    .await;
                }
                // An expired Run may already own an opening in the store.
                // Keep this Run's lifecycle evidence for the watch, but only
                // update checks when the store accepted a change.
                self.remember(
                    events
                        .iter()
                        .filter(|event| event.checks.is_none())
                        .chain(recorded.into_iter().filter(|event| event.checks.is_some()))
                        .cloned(),
                );
                self.budget.answered(answer.rate_limit.as_ref(), now_ms);
                io.observations.clear_host_wide();
                let schedule = self
                    .schedules
                    .entry(watch.git_common_dir.clone())
                    .or_default();
                schedule.failures = 0;
                schedule.rotation = (rotation + visited) % watch.branches.len();
                // Schedule from the facts just recorded, including a close or
                // reopening in this answer, even on the first poll.
                let mut active = false;
                for branch in &watch.branches {
                    if answer.default_branch.as_ref() == Some(&branch.branch) {
                        continue;
                    }
                    match branch.pace(&self.events, now_ms) {
                        Pace::Active => active = true,
                        Pace::Closed if query.branches().contains(&branch.branch) => {
                            schedule
                                .idle_until
                                .insert(branch.key(), now_ms + cadence::IDLE_INTERVAL_MS);
                        }
                        _ => {}
                    }
                }
                schedule.next_at_ms = cadence::after_answer(active, &self.budget, now_ms);
                None
            }
            Err(refusal) => {
                let host_wide = self.budget.refused(refusal, now_ms);
                io.observations.failures.refused(
                    &watch.git_common_dir,
                    query.branches(),
                    host_wide,
                );
                let schedule = self
                    .schedules
                    .entry(watch.git_common_dir.clone())
                    .or_default();
                if !host_wide {
                    schedule.failures = schedule.failures.saturating_add(1);
                }
                schedule.next_at_ms =
                    cadence::after_refusal(refusal, schedule.failures, &self.budget, now_ms);
                Some(Notice {
                    reason: refusal.into(),
                    retry_at_ms: schedule.next_at_ms,
                })
            }
        };
        io.observations.set(&watch.git_common_dir, notice, now_ms);
        Ok(())
    }
}

/// Attach each Run's pull requests with their states, times, checks and reviews.
/// Omit the field if the events cannot be read.
pub(crate) async fn attach_to_runs(
    store: &SqliteDomainStore,
    receipts: &[AgentSpawnJournalReceiptV1],
    runs: &mut [Value],
) {
    let ids: Vec<_> = receipts
        .iter()
        .map(|receipt| receipt.operation_id.clone())
        .collect();
    let events = match store.pull_request_events_of_runs(&ids).await {
        Ok(events) => events,
        Err(_) => {
            crate::backend_log::record(crate::backend_log::event::pull_requests_not_read(
                crate::backend_log::event::PullRequestStep::List,
            ));
            return;
        }
    };
    let openings: Vec<_> = events
        .iter()
        .filter(|record| record.event.kind == PullRequestEventKindV1::Opened)
        .map(|record| record.event.event_id.as_str())
        .collect();
    let reviews = store.listed_reviews(&openings).await.unwrap_or_default();
    for (receipt, run) in receipts.iter().zip(runs.iter_mut()) {
        let facts =
            listed_pull_request_facts(&events, |subject| subject.run == receipt.operation_id);
        if !facts.is_empty() {
            run["pullRequests"] = json!(facts);
            for (index, fact) in facts.iter().enumerate() {
                if matches!(
                    fact.state,
                    PullRequestStateV1::Opened | PullRequestStateV1::Reopened
                ) && let Some((question, reader)) = reviews.get(&fact.url)
                {
                    run["pullRequests"][index]["review"] = json!({
                        "state": question.state, "reader": reader, "head": question.head,
                        "reason": question.details.reason.as_deref().unwrap_or_default(),
                    });
                    if question.by_person {
                        run["pullRequests"][index]["review"]["answeredBy"] = json!("person");
                    }
                }
            }
        }
    }
}

/// The observer's notices, as the Run listing carries them.
pub(crate) fn observation_json(observations: &PullRequestObservations) -> Option<Value> {
    let notices = observations.to_json();
    (!notices.is_empty()).then_some(Value::Array(notices))
}
