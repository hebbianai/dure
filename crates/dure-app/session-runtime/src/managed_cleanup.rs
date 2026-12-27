use std::path::{Path, PathBuf};

use dure_app_sqlite::SqliteDomainStore;
use hmux_client::recovery_journal::managed_create_ledger::{
    ManagedCreateAdmissionError, ManagedCreateReconcileLedgerState, ManagedCreateSuccessorChain,
    ManagedCreateSuccessorChainResolution, close_abandoned_create, closed_retired_chain,
    closed_retired_chain_receipt, reconcile_identity, resolve_successor_chain,
};
use hmux_client::{ManagedCreateReconcileRequest, ManagedSessionCreateReconciler};
use hmux_host::local_discovery::{DiscoveryError, DiscoveryRoot, StaleDiscoveryReason};

use crate::{
    SessionCheckoutError,
    cleanup::{finish_checkout_cleanup, finish_retired_checkout},
    managed_identity,
};

/// Resume only an already completed logical stop. No executable, manifest GC,
/// or new process-stop admission is needed to finish its retained resources.
pub async fn reconcile_managed_close(
    store: SqliteDomainStore,
    catalog: hmux_client::LocalSessionCatalog,
    request: ManagedCreateReconcileRequest,
) -> Result<Option<hmux_client::ManagedCreateChainStopReceiptV2>, SessionCheckoutError> {
    let namespace = crate::runtime_namespace(catalog.discovery_root())?;
    let discovery = PathBuf::from(&namespace);
    let receipt =
        tokio::task::spawn_blocking(move || closed_retired_chain_receipt(&discovery, &request))
            .await??;
    if let Some(receipt) = &receipt {
        crate::cleanup::finish_managed_close(&store, &namespace, receipt).await?;
    }
    Ok(receipt)
}

/// How much of a creation that never completed its cleanup may close.
#[derive(Clone)]
pub(super) enum AbandonedCreation {
    /// Only this identity, never a successor admitted from it.
    Close,
    /// Its checkout is being removed. Failed Refreshes can have left successors
    /// that never completed either, so the newest one closes: then nothing of
    /// the chain launches again.
    CloseChain,
    /// The failed Refresh target of this source: its chain, also while it was
    /// only prepared. The next Refresh passes a closed target, which it may do
    /// only once the source is gone, so until then the target stays open.
    CloseReplacementOf(ManagedCreateReconcileRequest),
}

pub(super) enum Cleanup {
    None,
    OwnClaim,
    Retired(ManagedCreateSuccessorChain),
}

fn ledger_state(
    root: &Path,
    identity: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateReconcileLedgerState, SessionCheckoutError> {
    Ok(reconcile_identity(root, identity).map_err(ManagedCreateAdmissionError::Ledger)?)
}

/// Whether a Refresh source can no longer run, by the rule the runtime uses
/// before it launches a target without stopping one: the ledger ended it, or
/// no manifest names it. Anything unreadable counts as a source that may run.
pub(super) fn source_is_gone(
    root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<bool, SessionCheckoutError> {
    if matches!(
        ledger_state(root, source)?,
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion
            | ManagedCreateReconcileLedgerState::Retired
    ) {
        return Ok(true);
    }
    let found = DiscoveryRoot::open(root).and_then(|discovery| {
        discovery.find_manifest_by_session(source.workspace_id(), source.session_id())
    });
    Ok(matches!(
        found,
        Err(DiscoveryError::SessionNotFound
            | DiscoveryError::StaleDiscovery {
                reason: StaleDiscoveryReason::MissingManifest,
                ..
            })
    ))
}

/// The newest successor of an abandoned creation that has not completed.
fn newest_unfinished_successor(
    root: &Path,
    reconcile: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateReconcileRequest>, SessionCheckoutError> {
    let (ManagedCreateSuccessorChainResolution::Pending { chain }
    | ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor { chain, .. }) =
        resolve_successor_chain(root, reconcile).map_err(ManagedCreateAdmissionError::Ledger)?
    else {
        return Ok(None);
    };
    let newest = chain.effective();
    Ok((newest != reconcile).then(|| newest.clone()))
}

/// Close a creation once the ledger proves that nothing of it runs or can
/// still launch, and return what may then be released.
pub(super) fn settle_creation(
    root: &Path,
    reconcile: &ManagedCreateReconcileRequest,
    abandoned: &AbandonedCreation,
    reconciler: impl FnOnce() -> Result<ManagedSessionCreateReconciler, SessionCheckoutError>,
) -> Result<Cleanup, SessionCheckoutError> {
    use ManagedCreateReconcileLedgerState as State;
    let replacement = match abandoned {
        AbandonedCreation::CloseReplacementOf(source) => {
            if !source_is_gone(root, source)? {
                return Ok(Cleanup::None);
            }
            true
        }
        AbandonedCreation::Close | AbandonedCreation::CloseChain => false,
    };
    let mut closing = reconcile.clone();
    // The ledger, not which caller failed or survived, owns the outcome.
    let mut state = ledger_state(root, reconcile)?;
    if matches!(state, State::AbandonedBeforeCompletion)
        && !matches!(abandoned, AbandonedCreation::Close)
        && let Some(newest) = newest_unfinished_successor(root, reconcile)?
    {
        state = ledger_state(root, &newest)?;
        closing = newest;
    }
    // A root's checkout claim may cover a successor. Follow only existing
    // lineage to finish an already-approved stop, never admit another stop.
    let pending = match state {
        State::Retired | State::Retiring(_) => {
            match resolve_successor_chain(root, reconcile)
                .map_err(ManagedCreateAdmissionError::Ledger)?
            {
                ManagedCreateSuccessorChainResolution::Retiring { chain, .. } => {
                    Some(chain.effective().clone())
                }
                _ => None,
            }
        }
        State::SpawnReserved { .. } | State::LaunchReleased { .. } => Some(closing.clone()),
        // Reconciliation abandons a prepared create under the ledger's lock,
        // so a launch of it still in progress cannot start its provider. An
        // ordinary create keeps that chance.
        State::PreSpawnAbsenceUnverified(_) | State::PreSpawnAbsenceCheckpointed(_)
            if replacement || closing != *reconcile =>
        {
            Some(closing.clone())
        }
        State::AbandonedBeforeCompletion => None,
        State::NotFound
        | State::PreSpawnAbsenceUnverified(_)
        | State::PreSpawnAbsenceCheckpointed(_)
        | State::Pending
        | State::Completed(_) => return Ok(Cleanup::None),
    };
    if let Some(pending) = pending {
        reconciler()?.reconcile(pending)?;
    }
    // Final retirement releases resources only when the runtime has also
    // closed successor admission. A generation-only stop stays resumable.
    if let Some(chain) = closed_retired_chain(root, reconcile)? {
        return Ok(Cleanup::Retired(chain));
    }
    // Reconciliation owns process-absence proof. Only exact abandoned-slot
    // closure grants compensation, never an already-admitted successor that
    // may still run.
    Ok(if close_abandoned_create(root, &closing)? {
        Cleanup::OwnClaim
    } else {
        Cleanup::None
    })
}

pub(super) async fn reconcile_creation(
    store: SqliteDomainStore,
    namespace: String,
    reconcile: ManagedCreateReconcileRequest,
    abandoned: AbandonedCreation,
    reconciler: impl FnOnce() -> Result<ManagedSessionCreateReconciler, SessionCheckoutError>
    + Send
    + 'static,
) -> Result<(), SessionCheckoutError> {
    let identity = managed_identity(
        &namespace,
        reconcile.idempotency_key(),
        reconcile.session_id(),
        reconcile.workspace_id(),
    );
    let root = PathBuf::from(&namespace);
    let cleanup = tokio::task::spawn_blocking(move || {
        settle_creation(&root, &reconcile, &abandoned, reconciler)
    })
    .await??;
    match cleanup {
        Cleanup::None => {}
        Cleanup::OwnClaim => {
            // A failed create owns only its original claim. Transferred
            // resources remain retained for recovery or explicit logical close.
            if let Some(record) = store
                .begin_session_checkout_claim_close(&identity, &identity.owner_id())
                .await?
            {
                finish_checkout_cleanup(&store, record).await?;
            }
        }
        Cleanup::Retired(chain) => {
            for retired in chain.identities() {
                finish_retired_checkout(
                    &store,
                    managed_identity(
                        &namespace,
                        retired.idempotency_key(),
                        retired.session_id(),
                        retired.workspace_id(),
                    ),
                )
                .await?;
            }
        }
    }
    Ok(())
}
