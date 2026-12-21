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
//! until it finishes.
//!
//! One it finished is published to the Agent whose binding still names its
//! source, as `dure hmux rehost publish` would (#2958). Without that, the
//! client that admitted it is gone, and its session runs without the
//! Agent's name. An Agent bound elsewhere since is left as it is, and so is
//! one whose conversation went on: it was resumed only to release its
//! replacement, and publishing it would bind the conversation in an older
//! session than the one running it.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{AgentSpawnParentV1, OperationIdV1, ProviderIdV1};
use dure_app_sqlite::SqliteDomainStore;
use futures_util::future::BoxFuture;
use hmux_client::recovery_journal::{
    ManagedRehostExpiry, ManagedRehostExpiryCause, PendingManagedRehostOperation,
    expire_pending_managed_rehost, pending_managed_rehost_operations,
};
use hmux_client::{ManagedSessionRehoster, refused_for_conversation_writer};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE;

use crate::agent_runtime_native_rehost::request::publish_completed;
use crate::agent_runtime_session_lookup::session_owners;
use crate::{HmuxToolchainIdentity, ServiceState};

#[cfg(test)]
mod tests;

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
    loop {
        state.wait_for_mutation_authority().await;
        let resumer: Arc<dyn PendingRehostResumer> =
            Arc::new(RuntimeResumer::new(&state.hmux_identity));
        match sweep(
            state.hmux_identity.discovery_root.clone(),
            resumer,
            state.store.as_ref(),
            state.as_ref(),
            MINIMUM_PENDING_AGE,
        )
        .await
        {
            Ok(report) if report.changed() => {
                eprintln!("dure-control-plane: managed rehost recovery {report}");
            }
            Ok(_) => {}
            Err(code) => eprintln!("dure-control-plane: managed rehost recovery failed: {code}"),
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

/// What this backend recorded of a pending operation's conversation.
/// Production reads the store; tests script the answer.
pub(crate) trait ConversationRecords: Send + Sync {
    /// Whether the conversation went on in another session after the
    /// operation's source held it. An operation that names no conversation,
    /// or one the store doesn't know, did not.
    fn went_on<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<bool, String>>;
}

impl ConversationRecords for SqliteDomainStore {
    fn went_on<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let Some(conversation) = &operation.conversation else {
                return Ok(false);
            };
            let Ok(provider_id) = ProviderIdV1::new(conversation.provider_id()) else {
                return Ok(false);
            };
            let source = AgentSpawnParentV1 {
                session_id: operation.source_session_id.clone(),
                workspace_id: operation.source_workspace_id.clone(),
            };
            self.conversation_went_on_elsewhere(
                &provider_id,
                conversation.conversation_id(),
                &source,
            )
            .await
            .map_err(|error| error.to_string())
        })
    }
}

/// What became of publishing a finished operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Publication {
    /// The Agent bound to its source now runs in its replacement.
    Published,
    /// No Agent's binding names its source: nobody is moved.
    NoAgent,
}

/// Publishes an operation this sweep finished to the Agent its source
/// belongs to. Production asks this backend; tests script the answer.
pub(crate) trait RehostPublisher: Send + Sync {
    fn publish<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>>;
}

impl RehostPublisher for ServiceState {
    fn publish<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>> {
        Box::pin(async move {
            let (session, workspace) =
                (&operation.source_session_id, &operation.source_workspace_id);
            let owners = session_owners(self, session, Some(workspace), 2)
                .await
                .ok_or("the store could not say which Agent is bound to its source")?;
            let agent_id = match <[_; 1]>::try_from(owners) {
                Ok([owner]) => owner.binding.agent_id,
                Err(owners) if owners.is_empty() => return Ok(Publication::NoAgent),
                Err(_) => return Err("more than one Agent is bound to its source".into()),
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
}

struct RuntimeResumer {
    runtime_executable: PathBuf,
    working_directory: PathBuf,
    discovery_root: PathBuf,
}

impl RuntimeResumer {
    fn new(identity: &HmuxToolchainIdentity) -> Self {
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
    /// Of those, the ones published to the Agent bound to their source.
    pub(crate) published: usize,
    /// Of those, the ones whose publication failed. The record is completed,
    /// so no later sweep tries again; `dure hmux rehost publish` can.
    pub(crate) unpublished: usize,
    /// Reserved records removed because resumption refused and nothing
    /// destructive had happened.
    pub(crate) expired: usize,
    /// Reserved records removed because their conversation went on in another
    /// session.
    pub(crate) ended: usize,
    /// Pending operations left for the next sweep or for reconciliation.
    pub(crate) retained: usize,
    /// Reservations still owned by the client that admitted them.
    pub(crate) deferred: usize,
}

impl SweepReport {
    fn changed(&self) -> bool {
        self.resumed > 0 || self.expired > 0 || self.ended > 0
    }

    /// Counts what became of publishing one finished operation.
    fn note_publication(
        &mut self,
        operation: &PendingManagedRehostOperation,
        published: Result<Publication, String>,
    ) {
        let id = &operation.operation_id;
        match published {
            Ok(Publication::Published) => self.published += 1,
            Ok(Publication::NoAgent) => eprintln!(
                "dure-control-plane: no Agent is bound to the source of managed rehost {id}; nothing was published"
            ),
            Err(error) => {
                self.unpublished += 1;
                eprintln!("dure-control-plane: could not publish managed rehost {id}: {error}");
            }
        }
    }

    /// Counts one retirement attempt for `cause`, and says why it happened.
    fn retire(
        &mut self,
        operation: &PendingManagedRehostOperation,
        expiry: ManagedRehostExpiry,
        cause: ManagedRehostExpiryCause,
        why: &str,
    ) {
        if expiry != ManagedRehostExpiry::Expired {
            self.retained += 1;
            return;
        }
        let id = &operation.operation_id;
        match cause {
            ManagedRehostExpiryCause::Refused => {
                self.expired += 1;
                eprintln!("dure-control-plane: expired stranded managed rehost {id} after {why}");
            }
            ManagedRehostExpiryCause::ConversationWentOn => {
                self.ended += 1;
                eprintln!(
                    "dure-control-plane: ended managed rehost {id}: its conversation went on in another session ({why})"
                );
            }
        }
    }
}

impl fmt::Display for SweepReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "resumed={} published={} unpublished={} expired={} ended={} retained={} deferred={}",
            self.resumed,
            self.published,
            self.unpublished,
            self.expired,
            self.ended,
            self.retained,
            self.deferred
        )
    }
}

/// One pass over every pending managed rehost in `discovery_root`.
///
/// Journal reads, the runtime broker and expiry all block, so each runs on
/// the blocking pool. Operations are handled one at a time: the journal's
/// operation lock already serializes executors, and a sweep must not launch
/// several providers at once on a machine that is still coming back. An
/// operation whose conversation `records` say went on ends without running,
/// unless its replacement already reached the managed create ledger. One it
/// runs to its receipt goes to `publisher`.
pub(crate) async fn sweep(
    discovery_root: PathBuf,
    resumer: Arc<dyn PendingRehostResumer>,
    records: &dyn ConversationRecords,
    publisher: &dyn RehostPublisher,
    minimum_age: Duration,
) -> Result<SweepReport, String> {
    let now_unix_ms: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis()
        .try_into()
        .map_err(|_| "clock is out of range".to_string())?;
    let pending = {
        let root = discovery_root.clone();
        tokio::task::spawn_blocking(move || pending_managed_rehost_operations(&root))
            .await
            .map_err(|error| error.to_string())??
    };
    let mut report = SweepReport::default();
    for operation in pending {
        if operation.age(now_unix_ms) < minimum_age {
            report.deferred += 1;
            continue;
        }
        let went_on = records.went_on(&operation).await;
        match went_on {
            Ok(false) => {}
            Ok(true) => {
                let expiry = expire(&discovery_root, &operation, minimum_age, WENT_ON).await?;
                // One that reserved or created its replacement is resumed as
                // before: only finishing it releases what it holds.
                if expiry != ManagedRehostExpiry::ProgressCheckpointed {
                    report.retire(&operation, expiry, WENT_ON, "a newer binding");
                    continue;
                }
            }
            // The store is a second opinion: without it the runtime still
            // refuses an operation whose conversation another session writes.
            Err(ref error) => eprintln!(
                "dure-control-plane: could not read where the conversation of managed rehost {} went: {error}",
                operation.operation_id
            ),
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
                report.resumed += 1;
                eprintln!(
                    "dure-control-plane: resumed stranded managed rehost {}",
                    operation.operation_id
                );
                // Only one this sweep ran: a vanished one was finished, and
                // published, by whoever ran it. One whose conversation went
                // on ran only to release its replacement.
                if outcome.is_ok() && went_on == Ok(true) {
                    eprintln!(
                        "dure-control-plane: left managed rehost {} unpublished: its conversation went on in another session",
                        operation.operation_id
                    );
                } else if outcome.is_ok() {
                    let published = publisher.publish(&operation).await;
                    report.note_publication(&operation, published);
                }
            }
            Disposition::Retry => report.retained += 1,
            Disposition::Retire(cause) => {
                let failure = outcome.expect_err("expiry follows a refused resumption");
                let expiry = expire(&discovery_root, &operation, minimum_age, cause).await?;
                report.retire(
                    &operation,
                    expiry,
                    cause,
                    &format!("{}: {}", failure.code, failure.message),
                );
            }
        }
    }
    Ok(report)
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
