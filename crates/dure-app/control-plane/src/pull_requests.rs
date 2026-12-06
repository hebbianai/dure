//! Pull requests the backend observes for the Runs it started.
//!
//! Each Run Dure gave its own branch is watched for 30 days, until its pull
//! request merges, or until its worktree is gone and no pull request was ever
//! seen ([`watch`]). Watched branches are asked about in one `gh` request per
//! repository ([`forge`]), up to 40 branches a request and in turns beyond
//! that, at a cadence that slows when nothing happens and backs off when the
//! host refuses ([`cadence`]). What the host shows becomes
//! `pr.opened` and `pr.merged` events ([`derive`]), recorded once each in the
//! store. A repository the observer can't ask about has a notice that
//! `dure runs list` shows ([`status`]); nothing reaches an agent's session.
//!
//! The observer runs only on the backend that holds mutation authority, with
//! the app open or not. A pass with no recent branch Run reads one index and
//! asks nobody.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AgentSpawnJournalReceiptV1, BranchRunV1, DomainStoreErrorV1, PullRequestEventV1,
    pull_request_facts,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_source_control::forge::{ForgeRefusal, HeadPullRequestQuery, MAX_HEAD_BRANCHES};
use serde_json::{Value, json};
use tokio::time::MissedTickBehavior;

use crate::ServiceState;

mod cadence;
mod derive;
mod forge;
mod status;
#[cfg(test)]
mod tests;
mod watch;

pub(crate) use forge::{GhPullRequestForge, PullRequestForge};
use status::Notice;
pub(crate) use status::PullRequestObservations;
use watch::{BranchWatch, RepositoryWatch};

const TICK: Duration = Duration::from_secs(30);
/// Runs older than this are not watched.
const WATCH_WINDOW_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Requests one pass may send.
const MAX_REQUESTS_PER_PASS: usize = 5;

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut observer = PullRequestObserver::default();
    loop {
        interval.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        let Ok(now_ms) = crate::now_ms() else {
            continue;
        };
        // A failed pass leaves its repositories due, so the next tick asks.
        let _ = observer.tick(&state, now_ms).await;
    }
}

/// What a pass reads from and writes to.
pub(super) struct PassIo<'a> {
    pub(super) store: &'a SqliteDomainStore,
    pub(super) forge: &'a dyn PullRequestForge,
    pub(super) observations: &'a PullRequestObservations,
    /// Whether a Run's worktree is still on disk.
    pub(super) exists: &'a (dyn Fn(&str) -> bool + Sync),
}

/// The observer's schedule, kept in memory: a new backend asks every watched
/// repository once, and the store keeps it from recording a fact twice.
#[derive(Debug, Default)]
pub(super) struct PullRequestObserver {
    schedules: BTreeMap<String, Schedule>,
    budget: cadence::HostBudget,
}

#[derive(Debug, Default)]
struct Schedule {
    next_at_ms: i64,
    failures: u32,
    /// Where the next request's branches start. A repository with more
    /// watched branches than one request holds is asked about in turns.
    rotation: usize,
}

impl PullRequestObserver {
    async fn tick(&mut self, state: &ServiceState, now_ms: i64) -> Result<(), DomainStoreErrorV1> {
        let runs = state
            .store
            .branch_runs_since(now_ms - WATCH_WINDOW_MS)
            .await?;
        let exists = |path: &str| Path::new(path).is_dir();
        let io = PassIo {
            store: &state.store,
            forge: state.pull_request_forge.as_ref(),
            observations: &state.pull_request_observations,
            exists: &exists,
        };
        self.pass(&io, runs, now_ms).await
    }

    /// Ask about the due repositories among these Runs' branches and record
    /// what the host shows.
    pub(super) async fn pass(
        &mut self,
        io: &PassIo<'_>,
        runs: Vec<BranchRunV1>,
        now_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        if runs.is_empty() {
            self.schedules.clear();
            io.observations.retain(|_| false);
            return Ok(());
        }
        let ids: Vec<_> = runs.iter().map(|run| run.run.clone()).collect();
        let events: Vec<PullRequestEventV1> = io
            .store
            .pull_request_events_of_runs(&ids)
            .await?
            .into_iter()
            .map(|record| record.event)
            .collect();
        let watches = watch::watches(runs, &events, now_ms, io.exists);
        let watched = |repository: &str| {
            watches
                .iter()
                .any(|watch| watch.git_common_dir == repository)
        };
        self.schedules.retain(|repository, _| watched(repository));
        io.observations.retain(watched);
        let mut due: Vec<&RepositoryWatch> = watches
            .iter()
            .filter(|watch| self.next_at_ms(watch) <= now_ms)
            .collect();
        due.sort_by_key(|watch| self.next_at_ms(watch));
        for watch in due.into_iter().take(MAX_REQUESTS_PER_PASS) {
            if self.budget.holds(now_ms) {
                break;
            }
            self.ask(io, watch, now_ms).await?;
        }
        Ok(())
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
        now_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        let rotation = self
            .schedules
            .get(&watch.git_common_dir)
            .map_or(0, |schedule| schedule.rotation)
            % watch.branches.len().max(1);
        let asked: Vec<&BranchWatch> = watch
            .branches
            .iter()
            .cycle()
            .skip(rotation)
            .take(watch.branches.len().min(MAX_HEAD_BRANCHES))
            .collect();
        let query = HeadPullRequestQuery::new(asked.iter().map(|watched| watched.branch.as_str()));
        let answer = io
            .forge
            .head_pull_requests(Path::new(&watch.git_common_dir), &query)
            .await;
        let notice = match answer {
            Ok(answer) => {
                let events: Vec<PullRequestEventV1> = answer
                    .branches
                    .iter()
                    .flat_map(|(branch, pull_requests)| {
                        asked
                            .iter()
                            .filter(move |watched| &watched.branch == branch)
                            .flat_map(|watched| {
                                derive::events(&answer.repository, watched, pull_requests, now_ms)
                            })
                    })
                    .collect();
                io.store.record_pull_request_events(&events).await?;
                self.budget.answered(answer.rate_limit.as_ref(), now_ms);
                let schedule = self
                    .schedules
                    .entry(watch.git_common_dir.clone())
                    .or_default();
                schedule.failures = 0;
                schedule.rotation = rotation + asked.len();
                schedule.next_at_ms = cadence::after_answer(watch.active, &self.budget, now_ms);
                None
            }
            Err(refusal) => {
                if refusal == ForgeRefusal::RateLimited {
                    self.budget.rate_limited(now_ms);
                }
                let schedule = self
                    .schedules
                    .entry(watch.git_common_dir.clone())
                    .or_default();
                schedule.failures = schedule.failures.saturating_add(1);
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

/// Add each Run's observed pull requests to its listing entry, as
/// `pullRequests: [{ number, url, openedAtMs, mergedAtMs }]`.
pub(crate) async fn attach_to_runs(
    store: &SqliteDomainStore,
    receipts: &[AgentSpawnJournalReceiptV1],
    runs: &mut [Value],
) -> Result<(), String> {
    let ids: Vec<_> = receipts
        .iter()
        .map(|receipt| receipt.operation_id.clone())
        .collect();
    let events = store
        .pull_request_events_of_runs(&ids)
        .await
        .map_err(|_| "pull_request_events_unavailable".to_owned())?;
    for (receipt, run) in receipts.iter().zip(runs.iter_mut()) {
        let facts = pull_request_facts(
            events
                .iter()
                .map(|record| &record.event)
                .filter(|event| event.subject.run == receipt.operation_id),
        );
        if !facts.is_empty() {
            run["pullRequests"] = json!(facts);
        }
    }
    Ok(())
}

/// The observer's notices, as the Run listing carries them.
pub(crate) fn observation_json(observations: &PullRequestObservations) -> Option<Value> {
    let notices = observations.to_json();
    (!notices.is_empty()).then_some(Value::Array(notices))
}

/// An RFC 3339 time from the host, in milliseconds.
fn host_time(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
        .filter(|ms| *ms >= 0)
}
