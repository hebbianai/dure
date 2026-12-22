use super::super::{
    launch_managed, managed_create_failure, managed_create_intent, managed_create_reconcile,
    reconcile_managed_stop, stop_managed_provider,
};
use super::*;
use hmux_client::managed_replacement_root_request as replacement_root_request;
use hmux_host::local_discovery::{DiscoveryError, DiscoveryRoot, StaleDiscoveryReason};

#[path = "replacement/retirement.rs"]
mod retirement;

/// Exact Resume and Refresh replace the current generation. A running source
/// retires before its replacement starts, so a conversation never has two
/// writers and a stop that is refused leaves no target behind. The target
/// identity is derived by Hmux and launched as an independent root, so a
/// source that is definitely gone cannot reject the attempt; one Hmux cannot
/// read yet is retried, never left running beside its replacement.
pub(super) fn execute(source_request: ManagedCreateRequest) -> ManagedCreateAdvanceBrokerResponse {
    let replay = {
        #[cfg(unix)]
        let _phase = broker_timing::phase(Phase::ReplacementReplay);
        retirement::resume(&source_request)
    };
    match replay {
        Ok(Some(response)) => return response,
        Ok(None) => {}
        Err(error) => return retirement_failure(error),
    }
    let target_request = match replacement_root_request(&source_request) {
        Ok(request) => request,
        Err(error) => return admission_failure(error, false),
    };
    match source_retirement(&source_request) {
        // A refusal before the replacement is reserved changed nothing and
        // leaves no launch for a later request to replay.
        Ok(Some(stop)) => match refuse_another_target_writer(&source_request, &target_request) {
            Ok(None) => {
                retirement::execute(source_request, stop).unwrap_or_else(retirement_failure)
            }
            Ok(Some(refused)) => refused,
            Err(error) => retirement_failure(error),
        },
        Ok(None) => launch_without_source(&source_request, &target_request),
        Err(error) => retirement_failure(error),
    }
}

/// Retiring the source releases only its own writer claim. Another writer of
/// the target conversation keeps both live generations, so nothing is stopped.
fn refuse_another_target_writer(
    source_request: &ManagedCreateRequest,
    target_request: &ManagedCreateRequest,
) -> Result<Option<ManagedCreateAdvanceBrokerResponse>, String> {
    Ok(
        other_target_writer(source_request, target_request)?.map(|holder| {
            ManagedCreateAdvanceBrokerResponse::refused(
                MANAGED_CONVERSATION_WRITER_CONFLICT_CODE,
                format!(
                    "the target conversation is written by session {} in workspace {}",
                    holder.session_id(),
                    holder.workspace_id()
                ),
            )
        }),
    )
}

/// The independently admitted target needs no current source to stop. Close
/// only already-finalized history; absence alone never retires it or follows
/// an edge.
fn launch_without_source(
    source_request: &ManagedCreateRequest,
    target_request: &ManagedCreateRequest,
) -> ManagedCreateAdvanceBrokerResponse {
    let launched = launch_target(target_request, false);
    if matches!(launched, ManagedCreateAdvanceBrokerResponse::Advanced(_)) {
        if let (Ok(catalog), Ok(identity)) = (
            LocalSessionCatalog::from_environment(),
            reconcile_identity(source_request),
        ) {
            let _ = managed_create_ledger::close_finalized_create(catalog.discovery_root(), &identity);
        }
    }
    launched
}

/// The live generation, other than this source and its target, that writes
/// the conversation the target resumes.
fn other_target_writer(
    source_request: &ManagedCreateRequest,
    target_request: &ManagedCreateRequest,
) -> Result<Option<ManagedCreateReconcileRequest>, String> {
    let Some(conversation) = target_request.conversation_identity() else {
        return Ok(None);
    };
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    managed_create_ledger::conversation_writer_holder(
        catalog.discovery_root(),
        conversation,
        &[
            &reconcile_identity(source_request)?,
            &reconcile_identity(target_request)?,
        ],
    )
}

fn reconcile_identity(request: &ManagedCreateRequest) -> Result<ManagedCreateReconcileRequest, String> {
    ManagedCreateReconcileRequest::new(
        request.idempotency_key(),
        request.session_id(),
        request.workspace_id(),
    )
    .map_err(|error| error.to_string())
}

fn retirement_failure(error: String) -> ManagedCreateAdvanceBrokerResponse {
    ManagedCreateAdvanceBrokerResponse::authority_unavailable(AUTHORITY_UNAVAILABLE_CODE, error)
}

/// A replacement root is durable too: retries after its exit must follow the
/// existing ledger successor, never invent another root or reuse a tombstone.
fn launch_target(
    target_request: &ManagedCreateRequest,
    durable_effect: bool,
) -> ManagedCreateAdvanceBrokerResponse {
    #[cfg(unix)]
    let _phase = broker_timing::phase(Phase::TargetLaunch);
    let launched = launch_managed(target_request.clone()).or_else(|error| {
        if managed_create_failure::canonical_source_changed(error.as_ref()) {
            if let Some(receipt) = completed_replacement_root_receipt(target_request) {
                return managed_create_intent::replay_completed_receipt(
                    receipt.discovery_root(),
                    receipt.clone(),
                );
            }
        }
        Err(error)
    });
    let error = match launched {
        Ok(receipt) => return ManagedCreateAdvanceBrokerResponse::Advanced(Box::new(receipt)),
        Err(error) => error,
    };
    if managed_create_failure::admission_code(error.as_ref())
        == Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
    {
        let prepared = match target_is_prepared(target_request) {
            Ok(prepared) => prepared,
            Err(error) => return admission_failure(error, durable_effect),
        };
        // A resource-prepared target has not attempted execution. Preserve its
        // identity and return the writer conflict to the target-first executor;
        // absence reconciliation here would abandon the target before the
        // executor can retire its exact source and retry this same root.
        if prepared {
            return ManagedCreateAdvanceBrokerResponse::refused(
                MANAGED_CONVERSATION_WRITER_CONFLICT_CODE,
                error.to_string(),
            );
        }
    }
    // A living successor can own the writer claim while this root is retired.
    // The existing advance authority distinguishes that replay from an unrelated writer.
    // A root recorded under an earlier launch policy (its request digest or
    // rehost recipe) advances to a successor under the corrected one.
    if managed_create_failure::exact_exited_generation(error.as_ref()).is_some()
        || managed_create_failure::canonical_source_changed(error.as_ref())
        || matches!(
            managed_create_failure::admission_code(error.as_ref()),
            Some(MANAGED_CREATE_RETIRED_EXACT_CODE | MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
        )
    {
        return match execute_advance(target_request.clone()) {
            ManagedCreateAdvanceBrokerResponse::Current(receipt) => {
                ManagedCreateAdvanceBrokerResponse::Advanced(receipt)
            }
            other => other,
        };
    }
    if let Some(code) = managed_create_failure::admission_code(error.as_ref()) {
        admission_launch_failure(durable_effect, code, error.to_string())
    } else {
        transient_launch_failure(
            durable_effect,
            managed_create_failure::failure_code(error.as_ref())
                .unwrap_or("hmux_managed_launch_failed"),
            error.to_string(),
        )
    }
}

fn target_is_prepared(target: &ManagedCreateRequest) -> Result<bool, ManagedCreateAdmissionError> {
    use managed_create_ledger::ManagedCreateReconcileLedgerState;
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    let identity = ManagedCreateReconcileRequest::new(
        target.idempotency_key(),
        target.session_id(),
        target.workspace_id(),
    )
    .map_err(|error| error.to_string())?;
    Ok(matches!(
        managed_create_ledger::reconcile_identity(catalog.discovery_root(), &identity)?,
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_)
            | ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(_)
    ))
}

/// A launch-policy change may race a response-loss retry after the target is
/// already Ready. Only after the real launch attempt reports an identity-local
/// digest conflict may the broker recover that exact target. Conversation and
/// provider evidence prevent an identity collision from becoming adoption.
fn completed_replacement_root_receipt(
    target_request: &ManagedCreateRequest,
) -> Option<hmux_runtime_contract::ManagedCreateReceipt> {
    let catalog = LocalSessionCatalog::from_environment().ok()?;
    let target_identity = ManagedCreateReconcileRequest::new(
        target_request.idempotency_key(),
        target_request.session_id(),
        target_request.workspace_id(),
    )
    .ok()?;
    let evidence = managed_create_ledger::completed_generation_evidence(
        catalog.discovery_root(),
        &target_identity,
    )
    .ok()??;
    let receipt = evidence.receipt();
    if receipt.provider_id() != target_request.provider_id()
        || receipt.discovery_root() != catalog.discovery_root()
        || receipt.generation_fence().is_none()
        || evidence.conversation_identity() != target_request.conversation_identity()
    {
        return None;
    }
    Some(receipt.clone())
}

/// Refresh and exact Resume retire the exact source generation they replace,
/// whatever conversation its provider continued into since it was created.
fn source_retirement(
    source_request: &ManagedCreateRequest,
) -> Result<Option<ManagedStopRequest>, String> {
    #[cfg(unix)]
    let _phase = broker_timing::phase(Phase::SourceLookup);
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    // Without a discovery root no source was ever published here.
    if !catalog
        .discovery_root()
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return Ok(None);
    }
    let discovery =
        DiscoveryRoot::open(catalog.discovery_root()).map_err(|error| error.to_string())?;
    match discovery
        .find_manifest_by_session(source_request.workspace_id(), source_request.session_id())
    {
        // A create receipt can outlive its current manifest. Absence does not
        // authorize stopping or retiring that historical source. The caller
        // can still return an independently admitted target that is Ready;
        // the target's writer admission still decides whether it may start.
        Err(
            DiscoveryError::SessionNotFound
            | DiscoveryError::StaleDiscovery {
                reason: StaleDiscoveryReason::MissingManifest,
                ..
            },
        ) => {
            // A Refresh cut after it archived the exit of an unfinished launch
            // left the create ledger to settle. Until then that source keeps
            // the writer claim of its conversation.
            let unfinished = managed_create_ledger::starting_generation(
                catalog.discovery_root(),
                source_request.workspace_id(),
                source_request.session_id(),
            )?;
            if unfinished.is_some() {
                let identity = reconcile_identity(source_request)?;
                let _ = managed_create_reconcile::reconcile(catalog.discovery_root(), &identity);
            }
            return Ok(None);
        }
        // A source not Ready yet still names its generation. Its create
        // reconciliation retires it once its Host and provider are gone, and
        // asks for a retry only while it still starts.
        Ok(_)
        | Err(DiscoveryError::StaleDiscovery {
            reason: StaleDiscoveryReason::NotReady,
            ..
        }) => {}
        Err(error) => return Err(error.to_string()),
    }
    let source_identity = reconcile_identity(source_request)?;
    let reconciled =
        managed_create_reconcile::reconcile(catalog.discovery_root(), &source_identity);
    exact_generation_retirement(catalog.discovery_root(), &source_identity, reconciled)
}

/// The stop that retires the exact generation `identity` names, from its
/// create reconciliation: `None` once it was abandoned before completion or
/// retired, a retry while it still starts.
fn exact_generation_retirement(
    discovery_root: &std::path::Path,
    identity: &ManagedCreateReconcileRequest,
    reconciled: ManagedCreateReconcileBrokerResponse,
) -> Result<Option<ManagedStopRequest>, String> {
    match reconciled {
        ManagedCreateReconcileBrokerResponse::Completed(receipt) => {
            let evidence = completed_source_evidence(discovery_root, identity, receipt.as_ref())?;
            managed_create_failure::exact_generation_stop_request(&evidence)
                .map(Some)
                .map_err(|error| error.to_string())
        }
        ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion
        | ManagedCreateReconcileBrokerResponse::Retired => Ok(None),
        ManagedCreateReconcileBrokerResponse::Pending => {
            Err("the managed generation is still starting".into())
        }
        ManagedCreateReconcileBrokerResponse::NotFound => {
            Err("the managed generation has no create record".into())
        }
        ManagedCreateReconcileBrokerResponse::AuthorityUnavailable(authority) => {
            Err(authority.message)
        }
    }
}
