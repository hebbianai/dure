//! Finishes Hmux managed rehost operations that a client reserved but never
//! completed.
//!
//! The desktop client reserves a `managed_rehost_exact_fence_v1` operation in
//! the Hmux recovery journal and drives it to completion in the same process.
//! When that process dies first, or when continuation refuses
//! deterministically (after a host reboot the exact source Host's process
//! evidence can no longer be proven), the record stays `reserved`. Every
//! reader then fails closed with `hmux_managed_rehost_retry_required`, and
//! nothing else owns the record: journal GC protects pending operations and
//! agent recovery drives only this store's own transitions (hebbianai/dure#309).
//!
//! This task is the owner. It resumes each pending operation through the
//! runtime's `managed-rehost-reconcile` broker, which replays the journaled
//! intent without any client input, and expires an operation only when that
//! resumption refuses and the journal proves the operation never crossed its
//! destructive boundary. Expiry returns the source to `not_found` resolution,
//! so the pane's ordinary unavailable-Host recovery applies and the client can
//! admit the same operation again.
//!
//! An operation whose conversation went on in another session has lost its
//! reason to run, and it ends, also after its source stopped (#2958). Retrying
//! it until that other writer is gone would move the conversation into an
//! older record at the next crash, stop or update, and leave the session that
//! runs it without an Agent's name. It went on when this store has a newer
//! terminal binding of it in another session, and then the operation is not
//! resumed at all, or when resuming it is refused because another session
//! writes it. One whose replacement already reached the managed create ledger
//! is resumed as before, because that replacement holds the conversation
//! until it finishes. A session that a completed rehost created counts its
//! predecessors as itself: an Agent still bound to one of them holds the
//! conversation through it until that rehost is published.
//!
//! One whose Agent was stopped after it was admitted ends too (#3249): only
//! an explicit start brings a stopped Agent back, and a restart that was left
//! unfinished before the stop is not one. The stop itself finishes one whose
//! replacement already reached the ledger, and ends the session that created
//! (`before_stop`); one it could not finish stays as it is. One admitted after
//! the stop is an explicit start, and runs.
//!
//! One it finished is published to the Agent whose binding still names its
//! source, as `dure hmux rehost publish` would (#2958). Without that, the
//! client that admitted it is gone, and its session runs without the
//! Agent's name. An Agent bound elsewhere since is left as it is, and so is
//! one whose conversation went on: it was resumed only to release its
//! replacement, and publishing it would bind the conversation in an older
//! session than the one running it.
//!
//! A rehost that completed while nobody published it, because its client or
//! this backend ended first, is published the same way once it has been
//! complete for a while: to the one Agent whose binding still names its
//! source, at the session Hmux resolves its source to now. It is left alone
//! when its conversation went on, or when another Agent holds that session.
//! A final answer settles it for this backend's lifetime, so one that is
//! refused is not refused again every few minutes. One that Hmux or the store
//! could not answer for is tried at the next few sweeps.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{AgentIdV1, AgentSpawnParentV1, OperationIdV1, ProviderIdV1};
use dure_app_sqlite::SqliteDomainStore;
use futures_util::future::BoxFuture;
use hmux_client::recovery_journal::{
    CompletedManagedRehostOperation, ManagedRehostEdge, ManagedRehostExpiry,
    ManagedRehostExpiryCause, ManagedRehostResolutionLookup, PendingManagedRehostOperation,
    expire_pending_managed_rehost, managed_rehost_edges, managed_rehost_operations,
    resolve_managed_rehost_current,
};
use hmux_client::{ManagedSessionRehoster, refused_for_conversation_writer};
use hmux_runtime_contract::{
    MANAGED_CONVERSATION_WRITER_CONFLICT_CODE, ProviderConversationIdentitySeed,
};

use crate::agent_runtime_native_rehost::request::{publish_completed, publish_successor_of};
use crate::agent_runtime_session_lookup::session_owners;
use crate::backend_log::{
    self,
    event::{
        MoveCheckStep, MoveEnd, MoveUnpublished, move_check_failed, move_completed_late,
        move_given_up, move_not_published, move_published_late, moves_not_recovered,
    },
};
use crate::{BackendFailureDispositionV1, HmuxToolchainIdentity, ServiceState};

mod before_stop;
mod observation;
pub(crate) use observation::{PendingNativeRehost, RehostWatches, pending_native_rehost};
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests;

pub(crate) use before_stop::settle_restart_before_stop;

/// A reservation younger than this still belongs to the client that admitted
/// it: that client finishes it, or reports its refusal and retries itself.
const MINIMUM_PENDING_AGE: Duration = Duration::from_secs(5 * 60);
/// A pane that keeps hitting `retry_required` has no hub request of its own,
/// so a bounded rescan, not only a wake, limits how long it stays stranded.
const RESCAN_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(5 * 60)
};

/// Runs for the service lifetime: one sweep at startup and after every wake
/// or rescan interval, only while this process is the mutation authority.
pub(crate) async fn run(state: Arc<ServiceState>) {
    let mut completed = CompletedRehosts::default();
    loop {
        state.wait_for_mutation_authority().await;
        let resumer: Arc<dyn PendingRehostResumer> =
            Arc::new(RuntimeResumer::new(&state.hmux_identity));
        let swept = sweep(
            state.hmux_identity.discovery_root.clone(),
            resumer,
            state.store.as_ref(),
            state.as_ref(),
            &mut completed,
            MINIMUM_PENDING_AGE,
        );
        if swept.await.is_err() {
            backend_log::record(moves_not_recovered());
        }
        tokio::select! {
            () = state.managed_rehost_recovery_wake.notified() => {}
            () = tokio::time::sleep(RESCAN_INTERVAL) => {}
        }
    }
}

/// Resumes one pending operation from its journaled intent. Production spawns
/// the Hmux runtime broker; tests script the outcome.
pub(crate) trait PendingRehostResumer: Send + Sync {
    fn resume(&self, operation: &PendingManagedRehostOperation) -> Result<(), ResumeFailure>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResumeFailure {
    /// The refusal's code; a refusal because another session writes the
    /// conversation carries `MANAGED_CONVERSATION_WRITER_CONFLICT_CODE`.
    pub(crate) code: String,
    pub(crate) message: String,
}

/// What the store is asked about a journaled rehost, pending or completed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RehostSource<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) workspace_id: &'a str,
    pub(crate) conversation: Option<&'a ProviderConversationIdentitySeed>,
    /// When its client admitted it.
    pub(crate) created_unix_ms: u64,
    /// The sessions its source was rehosted from, nearest first.
    pub(crate) predecessors: &'a [AgentSpawnParentV1],
}

impl RehostSource<'_> {
    /// Its source, then the sessions that one was rehosted from.
    fn lineage(&self) -> Vec<AgentSpawnParentV1> {
        let source = AgentSpawnParentV1 {
            session_id: self.session_id.to_owned(),
            workspace_id: self.workspace_id.to_owned(),
        };
        std::iter::once(source)
            .chain(self.predecessors.iter().cloned())
            .collect()
    }
}

impl<'a> From<&'a PendingManagedRehostOperation> for RehostSource<'a> {
    fn from(operation: &'a PendingManagedRehostOperation) -> Self {
        Self {
            session_id: &operation.source_session_id,
            workspace_id: &operation.source_workspace_id,
            conversation: operation.conversation.as_ref(),
            created_unix_ms: operation.created_unix_ms,
            predecessors: &[],
        }
    }
}

impl<'a> From<&'a CompletedManagedRehostOperation> for RehostSource<'a> {
    fn from(operation: &'a CompletedManagedRehostOperation) -> Self {
        Self {
            session_id: &operation.source_session_id,
            workspace_id: &operation.source_workspace_id,
            conversation: operation.conversation.as_ref(),
            created_unix_ms: operation.created_unix_ms,
            predecessors: &[],
        }
    }
}

/// What this backend recorded of a rehost's conversation and Agent. Production
/// reads the store; tests script the answer.
pub(crate) trait RehostRecords: Send + Sync {
    /// Whether the conversation went on in another session after the
    /// rehost's source held it. A rehost that names no conversation, or one
    /// the store doesn't know, did not.
    fn went_on<'a>(&'a self, rehost: RehostSource<'a>) -> BoxFuture<'a, Result<bool, String>>;

    /// Whether the Agent the rehost restarts was stopped after its client
    /// admitted it, and not started since.
    fn agent_stopped<'a>(&'a self, rehost: RehostSource<'a>)
    -> BoxFuture<'a, Result<bool, String>>;
}

impl RehostRecords for SqliteDomainStore {
    fn went_on<'a>(&'a self, rehost: RehostSource<'a>) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let Some(conversation) = rehost.conversation else {
                return Ok(false);
            };
            let Ok(provider_id) = ProviderIdV1::new(conversation.provider_id()) else {
                return Ok(false);
            };
            self.conversation_went_on_elsewhere(
                &provider_id,
                conversation.conversation_id(),
                &rehost.lineage(),
            )
            .await
            .map_err(|error| error.to_string())
        })
    }

    fn agent_stopped<'a>(
        &'a self,
        rehost: RehostSource<'a>,
    ) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let admitted_at_ms =
                i64::try_from(rehost.created_unix_ms).map_err(|error| error.to_string())?;
            self.session_agent_stopped_since(&rehost.lineage(), admitted_at_ms)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

/// What became of publishing a finished operation. An `Err` is an answer
/// Hmux or the store could not give, and may change by itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Publication {
    /// The Agent bound to its source now runs in its replacement.
    Published,
    /// No Agent's binding names its source: nobody is moved.
    NoAgent,
    /// A later rehost of its source is still pending; ask again once that
    /// one is done.
    Later,
    /// It is not published, for this reason, and asking again would give
    /// the same answer.
    Declined(String),
}

/// What the sweep remembers of completed rehosts for this backend's
/// lifetime.
#[derive(Debug, Default)]
pub(crate) struct CompletedRehosts {
    /// Published, nobody's, or declined: not offered again.
    settled: HashSet<String>,
    /// The attempts that got no answer, of those not settled yet.
    unanswered: HashMap<String, u32>,
}

/// How many sweeps in a row may get no answer for a completed rehost before
/// the sweep stops asking.
const UNANSWERED_ATTEMPTS: u32 = 3;

impl CompletedRehosts {
    fn settle(&mut self, operation_id: &str) {
        self.unanswered.remove(operation_id);
        self.settled.insert(operation_id.to_owned());
    }

    /// Counts one attempt that got no answer; true once it was the last.
    fn unanswered(&mut self, operation_id: &str) -> bool {
        let attempts = self.unanswered.entry(operation_id.to_owned()).or_default();
        *attempts += 1;
        let last = *attempts >= UNANSWERED_ATTEMPTS;
        if last {
            self.settle(operation_id);
        }
        last
    }
}

/// Publishes a rehost to the Agent its source belongs to. Production asks
/// this backend; tests script the answer.
pub(crate) trait RehostPublisher: Send + Sync {
    /// A sweep can release readers without a journal read per Agent.
    fn still_pending(&self, _pending: &HashSet<&str>) {}

    /// One this sweep ran to its receipt.
    fn publish<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>>;

    /// One that completed while nobody published it: the session Hmux
    /// resolves its source to now goes to the Agent still bound to that
    /// source, unless its conversation went on or another Agent holds that
    /// session. A refusal of the publication itself is `Declined` when it is
    /// final.
    fn publish_successor<'a>(
        &'a self,
        operation: &'a CompletedManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>>;
}

/// Whose current binding names a rehost's source.
enum SourceOwner {
    Nobody,
    One(AgentIdV1),
    /// More than one Agent: none of them to publish to.
    Several,
}

async fn source_owner(
    state: &ServiceState,
    session_id: &str,
    workspace_id: &str,
) -> Result<SourceOwner, String> {
    let owners = session_owners(state, session_id, Some(workspace_id), 2)
        .await
        .ok_or("the store could not say which Agent is bound to its source")?;
    Ok(match <[_; 1]>::try_from(owners) {
        Ok([owner]) => SourceOwner::One(owner.binding.agent_id),
        Err(owners) if owners.is_empty() => SourceOwner::Nobody,
        Err(_) => SourceOwner::Several,
    })
}

const SEVERAL_OWNERS: &str = "more than one Agent is bound to its source";

impl RehostPublisher for ServiceState {
    fn still_pending(&self, pending: &HashSet<&str>) {
        self.rehost_watches.after_sweep(self, pending);
    }

    fn publish<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>> {
        Box::pin(async move {
            let (session, workspace) =
                (&operation.source_session_id, &operation.source_workspace_id);
            let agent_id = match source_owner(self, session, workspace).await? {
                SourceOwner::Nobody => return Ok(Publication::NoAgent),
                SourceOwner::One(agent_id) => agent_id,
                SourceOwner::Several => return Err(SEVERAL_OWNERS.into()),
            };
            let operation_id = OperationIdV1::new(operation.operation_id.as_str())
                .map_err(|error| error.to_string())?;
            // Authority can pass to a staged backend while the runtime runs
            // the operation; only the authority writes the store.
            if !self.is_mutation_authority() {
                return Err("runtime_idle_authority_unavailable".into());
            }
            publish_completed(
                self,
                agent_id,
                operation_id,
                session.clone(),
                workspace.clone(),
            )
            .await
            .map(|_| Publication::Published)
            .map_err(|error| format!("{}: {}", error.code, error.message))
        })
    }

    fn publish_successor<'a>(
        &'a self,
        operation: &'a CompletedManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>> {
        Box::pin(async move {
            let (session, workspace) =
                (&operation.source_session_id, &operation.source_workspace_id);
            // Its client, or an earlier sweep, published it already: the
            // Agent's binding moved on.
            let agent_id = match source_owner(self, session, workspace).await? {
                SourceOwner::Nobody => return Ok(Publication::NoAgent),
                SourceOwner::One(agent_id) => agent_id,
                SourceOwner::Several => return Ok(Publication::Declined(SEVERAL_OWNERS.into())),
            };
            // These checks run before the publication takes the Agent's lock.
            // A refusal is said only of an Agent still bound to the source: one
            // published meanwhile would count its own new binding against it.
            let decline = async |reason: &str| -> Result<Publication, String> {
                Ok(match source_owner(self, session, workspace).await? {
                    SourceOwner::One(owner) if owner == agent_id => {
                        Publication::Declined(reason.to_owned())
                    }
                    _ => Publication::NoAgent,
                })
            };
            if self.store.went_on(RehostSource::from(operation)).await? {
                return decline("its conversation went on in another session").await;
            }
            let lookup = {
                let root = self.hmux_identity.discovery_root.clone();
                let (session, workspace) = (session.clone(), workspace.clone());
                tokio::task::spawn_blocking(move || {
                    resolve_managed_rehost_current(&root, &workspace, &session)
                })
                .await
                .map_err(|error| error.to_string())??
            };
            let resolution = match lookup {
                ManagedRehostResolutionLookup::NotFound => return Ok(Publication::NoAgent),
                ManagedRehostResolutionLookup::RetryRequired { .. } => {
                    return Ok(Publication::Later);
                }
                ManagedRehostResolutionLookup::Resolved(resolution) => resolution,
            };
            let current = resolution.current_generation();
            let holders =
                session_owners(self, current.session_id(), Some(current.workspace_id()), 2)
                    .await
                    .ok_or("the store could not say which Agent holds the session it runs in")?;
            if holders
                .iter()
                .any(|holder| holder.binding.agent_id != agent_id)
            {
                return decline("another Agent holds the session it runs in").await;
            }
            let provider_id =
                ProviderIdV1::new(resolution.provider_id()).map_err(|error| error.to_string())?;
            publish_successor_of(self, &agent_id, &provider_id, session, workspace)
                .await
                .map(|published| {
                    if published {
                        Publication::Published
                    } else {
                        Publication::NoAgent
                    }
                })
                .or_else(|error| {
                    let reason = format!("{}: {}", error.code, error.message);
                    if error.disposition == BackendFailureDispositionV1::Terminal {
                        Ok(Publication::Declined(reason))
                    } else {
                        Err(reason)
                    }
                })
        })
    }
}

pub(crate) struct RuntimeResumer {
    runtime_executable: PathBuf,
    working_directory: PathBuf,
    discovery_root: PathBuf,
}

impl RuntimeResumer {
    pub(crate) fn new(identity: &HmuxToolchainIdentity) -> Self {
        Self {
            runtime_executable: identity.runtime_executable_path.clone(),
            working_directory: identity
                .runtime_executable_path
                .parent()
                .map_or_else(|| identity.discovery_root.clone(), Path::to_path_buf),
            discovery_root: identity.discovery_root.clone(),
        }
    }
}

impl PendingRehostResumer for RuntimeResumer {
    fn resume(&self, operation: &PendingManagedRehostOperation) -> Result<(), ResumeFailure> {
        let request = operation
            .reconcile_request()
            .map_err(|message| ResumeFailure {
                code: "hmux_recovery_journal_invalid".into(),
                message,
            })?;
        ManagedSessionRehoster::new(&self.runtime_executable, &self.working_directory)
            .with_discovery_root(&self.discovery_root)
            .reconcile(request)
            .map(|_| ())
            .map_err(|error| ResumeFailure {
                code: if refused_for_conversation_writer(&error) {
                    MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
                } else {
                    error.code()
                }
                .to_owned(),
                message: error.to_string(),
            })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Disposition {
    /// The operation has its receipt, or no longer exists.
    Finished,
    /// This attempt failed for a reason that describes the attempt, not the
    /// operation; the next sweep tries again.
    Retry,
    /// The runtime refused the journaled intent; it will not change on its
    /// own. A refusal because another session writes the conversation retires
    /// it as one whose conversation went on: it could run only once that
    /// writer is gone, and then it would take the conversation.
    Retire(ManagedRehostExpiryCause),
}

fn disposition(outcome: &Result<(), ResumeFailure>) -> Disposition {
    match outcome {
        Ok(()) => Disposition::Finished,
        Err(failure) => match failure.code.as_str() {
            "hmux_managed_rehost_intent_not_found" => Disposition::Finished,
            MANAGED_CONVERSATION_WRITER_CONFLICT_CODE => Disposition::Retire(WENT_ON),
            // A held operation lock, a runtime that could not start or answer,
            // and an unknown outcome may all hide a live or partly completed
            // operation whose receipt the journal has not recorded yet.
            "hmux_recovery_busy"
            | "hmux_managed_runtime_failed"
            | "hmux_managed_rehost_protocol"
            | "hmux_managed_rehost_outcome_unknown"
            | "hmux_recovery_journal_invalid" => Disposition::Retry,
            _ => Disposition::Retire(ManagedRehostExpiryCause::Refused),
        },
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SweepReport {
    /// Operations whose receipt now exists.
    pub(crate) resumed: usize,
    /// Rehosts published to the Agent bound to their source: ones this sweep
    /// ran, and completed ones nobody had published.
    pub(crate) published: usize,
    /// Rehosts left unpublished, each with its reason logged. A completed one
    /// declined for good, or one nobody answered for at a few sweeps in a row,
    /// is tried again only by the next backend; `dure hmux rehost publish` can
    /// at any time.
    pub(crate) unpublished: usize,
    /// Reserved records removed because resumption refused and nothing
    /// destructive had happened.
    pub(crate) expired: usize,
    /// Reserved records removed because their conversation went on in another
    /// session, or their Agent was stopped after they were admitted.
    pub(crate) ended: usize,
    /// Pending operations left for the next sweep or for reconciliation.
    pub(crate) retained: usize,
    /// Reservations still owned by the client that admitted them.
    pub(crate) deferred: usize,
}

impl SweepReport {
    /// Counts what became of publishing one rehost this sweep ran.
    fn note_publication(&mut self, published: Result<Publication, String>) {
        match published {
            Ok(Publication::Published) => self.published += 1,
            Ok(Publication::NoAgent | Publication::Later) => {
                backend_log::record(move_not_published(MoveUnpublished::NoAgent));
            }
            Ok(Publication::Declined(_)) | Err(_) => {
                self.unpublished += 1;
                backend_log::record(move_not_published(MoveUnpublished::Failed));
            }
        }
    }

    /// Counts what became of publishing one completed rehost. One that was
    /// published already, or that nobody is bound to, is said nothing of.
    fn note_successor(&mut self, published: Result<Publication, String>) {
        match published {
            Ok(Publication::Published) => {
                self.published += 1;
                backend_log::record(move_published_late());
            }
            Ok(Publication::NoAgent | Publication::Later) => {}
            Ok(Publication::Declined(_)) | Err(_) => {
                self.unpublished += 1;
                backend_log::record(move_not_published(MoveUnpublished::CompletedFailed));
            }
        }
    }

    /// Counts one retirement attempt for `cause`.
    fn retire(&mut self, expiry: ManagedRehostExpiry, cause: ManagedRehostExpiryCause) {
        if expiry != ManagedRehostExpiry::Expired {
            self.retained += 1;
            return;
        }
        match cause {
            ManagedRehostExpiryCause::Refused => {
                self.expired += 1;
                backend_log::record(move_given_up(MoveEnd::Refused));
            }
            ManagedRehostExpiryCause::ConversationWentOn => {
                self.ended += 1;
                backend_log::record(move_given_up(MoveEnd::ConversationWentOn));
            }
            ManagedRehostExpiryCause::AgentStopped => {
                self.ended += 1;
                backend_log::record(move_given_up(MoveEnd::AgentStopped));
            }
        }
    }
}

/// Release completed watches on every exit after the scan, even on error.
struct SweepWatches<'a> {
    publisher: &'a dyn RehostPublisher,
    pending: HashSet<&'a str>,
}

impl Drop for SweepWatches<'_> {
    fn drop(&mut self) {
        self.publisher.still_pending(&self.pending);
    }
}

/// One pass over every pending managed rehost in `discovery_root`.
///
/// Journal reads, the runtime broker and expiry all block, so each runs on
/// the blocking pool. Operations are handled one at a time: the journal's
/// operation lock already serializes executors, and a sweep must not launch
/// several providers at once on a machine that is still coming back. An
/// operation whose conversation `records` say went on ends without running,
/// unless its replacement already reached the managed create ledger, and one
/// whose Agent was stopped since never runs. One it runs to its receipt goes
/// to `publisher`, and so does a completed one `minimum_age` after its
/// completion, unless `completed` settled it already.
pub(crate) async fn sweep(
    discovery_root: PathBuf,
    resumer: Arc<dyn PendingRehostResumer>,
    records: &dyn RehostRecords,
    publisher: &dyn RehostPublisher,
    completed: &mut CompletedRehosts,
    minimum_age: Duration,
) -> Result<SweepReport, String> {
    let now_unix_ms: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis()
        .try_into()
        .map_err(|_| "clock is out of range".to_string())?;
    let root = discovery_root.clone();
    let operations = tokio::task::spawn_blocking(move || managed_rehost_operations(&root))
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
        // An unreadable scan cannot justify keeping recovery parked.
        .inspect_err(|_| publisher.still_pending(&HashSet::new()))?;
    // Include unvisited operations if expiry or resumption fails partway through.
    let mut watches = SweepWatches {
        publisher,
        pending: operations
            .pending
            .iter()
            .map(|op| op.operation_id.as_str())
            .collect(),
    };
    let pending = &mut watches.pending;
    let mut report = SweepReport::default();
    // Read only when an operation is old enough to ask about: it is a cold
    // scan of every edge this machine's rehosts ever made.
    let edges = if operations
        .pending
        .iter()
        .any(|operation| operation.age(now_unix_ms) >= minimum_age)
    {
        let root = discovery_root.clone();
        tokio::task::spawn_blocking(move || managed_rehost_edges(&root))
            .await
            .map_err(|error| error.to_string())?
    } else {
        Ok(Vec::new())
    };
    // Without the edges every source counts only itself, as before they were
    // read: a predecessor's binding then reads as another session's, which
    // can end an operation that would have run, but never runs one whose
    // conversation went on.
    let created_by = match edges.as_deref() {
        Ok(edges) => replacements(edges),
        Err(_) => {
            backend_log::record(move_check_failed(MoveCheckStep::Edges));
            HashMap::new()
        }
    };
    for operation in &operations.pending {
        let mut retire = |expiry, cause| {
            if matches!(
                expiry,
                ManagedRehostExpiry::Expired | ManagedRehostExpiry::NotPending
            ) {
                pending.remove(operation.operation_id.as_str());
            }
            report.retire(expiry, cause);
        };
        if operation.age(now_unix_ms) < minimum_age {
            report.deferred += 1;
            continue;
        }
        let predecessors = predecessors(&created_by, operation);
        let rehost = RehostSource {
            predecessors: &predecessors,
            ..RehostSource::from(operation)
        };
        match records.agent_stopped(rehost).await {
            Ok(false) => {}
            Ok(true) => {
                let cause = ManagedRehostExpiryCause::AgentStopped;
                let expiry = expire(&discovery_root, operation, minimum_age, cause).await?;
                retire(expiry, cause);
                continue;
            }
            // Nothing else would refuse to start a stopped Agent, so an
            // unanswered question waits for the next sweep.
            Err(_) => {
                backend_log::record(move_check_failed(MoveCheckStep::AgentStop));
                report.retained += 1;
                continue;
            }
        }
        let went_on = records.went_on(rehost).await;
        match went_on {
            Ok(false) => {}
            Ok(true) => {
                let expiry = expire(&discovery_root, operation, minimum_age, WENT_ON).await?;
                // One that reserved or created its replacement is resumed as
                // before: only finishing it releases what it holds.
                if expiry != ManagedRehostExpiry::ProgressCheckpointed {
                    retire(expiry, WENT_ON);
                    continue;
                }
            }
            // The store is a second opinion: without it the runtime still
            // refuses an operation whose conversation another session writes.
            Err(_) => backend_log::record(move_check_failed(MoveCheckStep::Conversation)),
        }
        let outcome = {
            let resumer = Arc::clone(&resumer);
            let operation = operation.clone();
            tokio::task::spawn_blocking(move || resumer.resume(&operation))
                .await
                .map_err(|error| error.to_string())?
        };
        match disposition(&outcome) {
            Disposition::Finished => {
                pending.remove(operation.operation_id.as_str());
                report.resumed += 1;
                backend_log::record(move_completed_late());
                // Only one this sweep ran: a vanished one was finished, and
                // published, by whoever ran it. One whose conversation went
                // on ran only to release its replacement.
                if outcome.is_ok() && went_on == Ok(true) {
                    backend_log::record(move_not_published(MoveUnpublished::ConversationWentOn));
                    completed.settle(&operation.operation_id);
                } else if outcome.is_ok() {
                    let published = publisher.publish(operation).await;
                    report.note_publication(published);
                }
            }
            Disposition::Retry => report.retained += 1,
            Disposition::Retire(cause) => {
                let expiry = expire(&discovery_root, operation, minimum_age, cause).await?;
                retire(expiry, cause);
            }
        }
    }
    for operation in operations.completed {
        let id = &operation.operation_id;
        // Its client publishes it right after its receipt.
        if completed.settled.contains(id) || operation.age(now_unix_ms) < minimum_age {
            continue;
        }
        match publisher.publish_successor(&operation).await {
            Ok(Publication::Later) => {}
            // Asked again at the next sweep, and said only once it gives up.
            Err(error) => {
                if completed.unanswered(id) {
                    report.note_successor(Err(error));
                }
            }
            published => {
                completed.settle(id);
                report.note_successor(published);
            }
        }
    }
    Ok(report)
}

/// The source of the completed rehost that created each session.
fn replacements(edges: &[ManagedRehostEdge]) -> HashMap<(&str, &str), AgentSpawnParentV1> {
    edges
        .iter()
        .map(|edge| {
            let target = (
                edge.target_session_id.as_str(),
                edge.target_workspace_id.as_str(),
            );
            let source = AgentSpawnParentV1 {
                session_id: edge.source_session_id.clone(),
                workspace_id: edge.source_workspace_id.clone(),
            };
            (target, source)
        })
        .collect()
}

/// The sessions a pending operation's source was rehosted from, nearest
/// first. Each edge is one step, so the walk ends within as many steps, also
/// on a cycle.
fn predecessors(
    created_by: &HashMap<(&str, &str), AgentSpawnParentV1>,
    operation: &PendingManagedRehostOperation,
) -> Vec<AgentSpawnParentV1> {
    let mut lineage: Vec<AgentSpawnParentV1> = Vec::new();
    let (mut session, mut workspace) = (
        operation.source_session_id.as_str(),
        operation.source_workspace_id.as_str(),
    );
    while lineage.len() < created_by.len()
        && let Some(source) = created_by.get(&(session, workspace))
    {
        let returns = source.session_id == operation.source_session_id
            && source.workspace_id == operation.source_workspace_id;
        if returns || lineage.contains(source) {
            break;
        }
        lineage.push(source.clone());
        (session, workspace) = (source.session_id.as_str(), source.workspace_id.as_str());
    }
    lineage
}

const WENT_ON: ManagedRehostExpiryCause = ManagedRehostExpiryCause::ConversationWentOn;

/// Retire one pending operation for `cause`. The journal decides under the
/// operation's lock whether the progress it recorded allows that.
async fn expire(
    discovery_root: &Path,
    operation: &PendingManagedRehostOperation,
    minimum_age: Duration,
    cause: ManagedRehostExpiryCause,
) -> Result<ManagedRehostExpiry, String> {
    let request = operation.reconcile_request()?;
    let root = discovery_root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        expire_pending_managed_rehost(&root, &request, minimum_age, cause)
    })
    .await
    .map_err(|error| error.to_string())?
}
