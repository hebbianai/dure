use super::*;
use hmux_client::recovery_journal::{
    RecoveryCompletion, RecoveryOperationPayload, RecoveryReservation, RecoveryReservationState,
    managed_replacement::{ACTION, PreparedReplacement, identity, replay_request},
    reserve_prepared_observed,
};
use hmux_runtime_contract::{
    ManagedCreateGenerationFence, ManagedStopReceipt, ManagedStopReconcileRequest,
};
use std::path::Path;

/// Pending execution resumes its frozen launch. Completed replay uses the same
/// target identity with ordinary advance, including an exited target/new policy.
pub(super) fn resume(
    request: &ManagedCreateRequest,
) -> Result<Option<ManagedCreateAdvanceBrokerResponse>, String> {
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    let Some(request) = replay_request(catalog.discovery_root(), request)? else {
        return Ok(None);
    };
    let reserved = {
        #[cfg(unix)]
        let timing = broker_timing::phase(Phase::ReplacementReservation);
        reserve_prepared_observed(
            catalog.discovery_root(),
            identity(&request),
            None,
            |_step| {
                #[cfg(unix)]
                {
                    timing.reservation_step(_step)
                }
            },
        )
    }?;
    match reserved {
        RecoveryReservationState::Pending(mut reservation) => {
            // Before any effect of this replay, as a fresh request before it
            // reserves: another writer of the target conversation keeps both
            // live generations, and the refusal changes nothing.
            if !source_retired(&reservation) {
                let target =
                    replacement_root_request(&request).map_err(|error| error.to_string())?;
                if let Some(refused) = super::refuse_another_target_writer(&request, &target)? {
                    return Ok(Some(refused));
                }
            }
            replan(catalog.discovery_root(), &mut reservation, &request)?;
            continue_pending(catalog.discovery_root(), reservation).map(Some)
        }
        RecoveryReservationState::Completed(_) => {
            let target = replacement_root_request(&request).map_err(|error| error.to_string())?;
            Ok(Some(launch_target(&target, false)))
        }
    }
}

/// The replay asks for another launch than the frozen plan. The plan follows
/// the request once the frozen target's chain ends at a generation that never
/// runs again, or stays as it was when that generation is adopted
/// (`settle_frozen`). Only the source retirement carries over a new plan.
///
/// Finishing a retirement that was cut uncovers the successor recorded before
/// it, so the chain's end is looked up again until it stays the same: a
/// successor left behind would keep the old launch and refuse every later one.
fn replan(
    root: &Path,
    reservation: &mut RecoveryReservation,
    request: &ManagedCreateRequest,
) -> Result<(), String> {
    let payload = &reservation
        .operation_checkpoint()
        .ok_or("managed replacement has no prepared operation")?
        .canonical_payload;
    let prepared = PreparedReplacement::from_payload(payload, reservation.recovery_id())?;
    if prepared.request == *request {
        return Ok(());
    }
    let same_conversation =
        prepared.request.conversation_identity() == request.conversation_identity();
    let target = replacement_root_request(&prepared.request).map_err(|error| error.to_string())?;
    let mut tip = chain_tip(root, target.clone())?;
    loop {
        if settle_frozen(root, &tip, same_conversation)? == Frozen::Adopted {
            return Ok(());
        }
        let newest = chain_tip(root, target.clone())?;
        if newest.request.session_id() == tip.request.session_id() {
            break;
        }
        tip = newest;
    }
    let replanned = PreparedReplacement {
        request: request.clone(),
        stop: prepared.stop,
    };
    reservation.replan_operation_payload(RecoveryOperationPayload::new(
        serde_json::to_string(&replanned).map_err(|error| error.to_string())?,
    )?)
}

/// What became of a generation the frozen plan launched.
#[derive(Eq, PartialEq)]
enum Frozen {
    /// It runs, and the replay keeps it under the launch it started with.
    Adopted,
    /// It never runs again.
    Over,
}

/// Settles the generation a frozen target's chain ends at. One never started
/// or found dead is abandoned, which releases its writer claim. One that got
/// Ready runs exactly once: the replay adopts it for the `same_conversation`.
/// For another conversation it is stopped exactly first; no one holds it,
/// since the replacement completes only with it. While it still starts, this
/// fails and the replay is retried.
fn settle_frozen(root: &Path, tip: &ChainTip, same_conversation: bool) -> Result<Frozen, String> {
    let identity = reconcile_identity(&tip.request)?;
    // A target admitted but never reserved for launch (a successor edge
    // without its create record, or a record only prepared) never ran.
    // Reserving it under the frozen launch, as that launch would have, lets
    // reconciliation abandon it like any target that never started.
    let never_reserved = match managed_create_ledger::reconcile_identity(root, &identity)? {
        managed_create_ledger::ManagedCreateReconcileLedgerState::Pending => true,
        managed_create_ledger::ManagedCreateReconcileLedgerState::NotFound => tip.unborn,
        _ => false,
    };
    if never_reserved {
        managed_create_ledger::reserve_request(root, &tip.request, tip.lineage)
            .map_err(|error| error.to_string())?;
    }
    match managed_create_reconcile::reconcile_request(root, &tip.request) {
        ManagedCreateReconcileBrokerResponse::NotFound => {}
        ManagedCreateReconcileBrokerResponse::Completed(_) if same_conversation => {
            return Ok(Frozen::Adopted);
        }
        reconciled => {
            if let Some(stop) = super::exact_generation_retirement(root, &identity, reconciled)? {
                stop_managed_provider(&stop).map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(Frozen::Over)
}

/// The generation a target's successor chain ends at: the target itself, or
/// the newest successor a later launch advanced to.
struct ChainTip {
    request: ManagedCreateRequest,
    lineage: managed_create_ledger::ManagedCreateLineageAdmission,
    /// Its successor edge exists without its create record.
    unborn: bool,
}

fn chain_tip(root: &Path, target: ManagedCreateRequest) -> Result<ChainTip, String> {
    use managed_create_ledger::{
        ManagedCreateLineageAdmission as Lineage, ManagedCreateSuccessorChainResolution as Chain,
    };
    let identity = reconcile_identity(&target)?;
    let (chain, unborn) = match managed_create_ledger::resolve_successor_chain(root, &identity)? {
        Chain::NotFound => {
            return Ok(ChainTip {
                request: target,
                lineage: Lineage::Root,
                unborn: false,
            });
        }
        Chain::UnbornSuccessor { chain, .. } => (chain, true),
        Chain::Completed { chain, .. }
        | Chain::Pending { chain }
        | Chain::Retiring { chain, .. }
        | Chain::TerminalWithoutSuccessor { chain, .. } => (chain, false),
    };
    let tip = chain.effective();
    if tip == &identity {
        return Ok(ChainTip {
            request: target,
            lineage: Lineage::Root,
            unborn,
        });
    }
    Ok(ChainTip {
        request: target
            .retarget_identity(tip.idempotency_key(), tip.session_id())
            .map_err(|error| error.to_string())?,
        lineage: Lineage::Successor,
        unborn,
    })
}

pub(super) fn execute(
    request: ManagedCreateRequest,
    stop: ManagedStopRequest,
) -> Result<ManagedCreateAdvanceBrokerResponse, String> {
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    let identity = identity(&request);
    let prepared = PreparedReplacement { request, stop };
    let payload = serde_json::to_string(&prepared).map_err(|error| error.to_string())?;
    let reserved = {
        #[cfg(unix)]
        let timing = broker_timing::phase(Phase::ReplacementReservation);
        reserve_prepared_observed(catalog.discovery_root(), identity, Some(payload), |_step| {
            #[cfg(unix)]
            {
                timing.reservation_step(_step)
            }
        })
    }?;
    match reserved {
        RecoveryReservationState::Pending(reservation) => {
            continue_pending(catalog.discovery_root(), reservation)
        }
        RecoveryReservationState::Completed(_) => {
            let target =
                replacement_root_request(&prepared.request).map_err(|error| error.to_string())?;
            Ok(launch_target(&target, false))
        }
    }
}

/// Stops the frozen source. Ledger retirement is exact to one stop, so a stop
/// the create ledger already names (a re-planned one cut short, or another
/// caller's) finishes it first. A frozen stop refused before termination
/// changed nothing, so a replacement frozen with an older retirement fence
/// stops the exact generation its create ledger names now, instead of
/// replaying that refusal. `None` means nothing is left to retire.
fn retire_source(prepared: &PreparedReplacement) -> Result<Option<ManagedStopReceipt>, String> {
    if let Some(owner) = retirement_owner(&prepared.stop)? {
        return reconcile_managed_stop(&owner)
            .map(Some)
            .map_err(|error| error.to_string());
    }
    let refusal = match stop_managed_provider(&prepared.stop) {
        Ok(receipt) => return Ok(Some(receipt)),
        Err(error) if error.changed_nothing() => error.to_string(),
        Err(error) => return Err(error.to_string()),
    };
    match super::source_retirement(&prepared.request)? {
        None => Ok(None),
        Some(current) if current != prepared.stop => stop_managed_provider(&current)
            .map(Some)
            .map_err(|error| error.to_string()),
        Some(_) => Err(refusal),
    }
}

/// Another stop that the source's create ledger names as its retirement owner.
fn retirement_owner(stop: &ManagedStopRequest) -> Result<Option<ManagedStopReconcileRequest>, String> {
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    let Some(owner) = managed_create_ledger::retiring_stop_receipt(
        catalog.discovery_root(),
        stop.workspace_id(),
        stop.session_id(),
    )?
    .filter(|owner| owner.stop_id() != stop.stop_id()) else {
        return Ok(None);
    };
    let request = ManagedStopRequest::new(owner.stop_id(), owner.session_id(), owner.workspace_id())
        .and_then(|request| {
            request.with_expected_fence(
                owner.runner_principal(),
                owner.runner_instance(),
                owner.channel_epoch(),
                owner.host_instance_id(),
                owner.terminal_epoch(),
            )
        })
        .and_then(|request| ManagedStopReconcileRequest::from_stop_request(&request))
        .map_err(|error| error.to_string())?;
    Ok(Some(request))
}

fn source_retired(reservation: &RecoveryReservation) -> bool {
    reservation
        .operation_checkpoint()
        .is_some_and(|checkpoint| checkpoint.source_stop_receipt.is_some())
}

fn continue_pending(
    root: &Path,
    mut reservation: RecoveryReservation,
) -> Result<ManagedCreateAdvanceBrokerResponse, String> {
    let payload = &reservation
        .operation_checkpoint()
        .ok_or("managed replacement has no prepared operation")?
        .canonical_payload;
    let prepared = PreparedReplacement::from_payload(payload, reservation.recovery_id())?;
    let source = ManagedCreateReconcileRequest::new(
        prepared.request.idempotency_key(),
        prepared.request.session_id(),
        prepared.request.workspace_id(),
    )
    .map_err(|error| error.to_string())?;
    let stop = &prepared.stop;
    let expected = ManagedCreateGenerationFence::new(
        stop.expected_runner_principal()
            .expect("validated complete fence"),
        stop.expected_runner_instance()
            .expect("validated complete fence"),
        stop.expected_channel_epoch()
            .expect("validated complete fence"),
        stop.expected_host_instance_id()
            .expect("validated complete fence"),
        stop.expected_terminal_epoch()
            .expect("validated complete fence"),
    )
    .map_err(|error| error.to_string())?;
    // A checkpointed receipt proves the source already retired, so a replay
    // never asks for a second stop.
    let retired = source_retired(&reservation);
    let target = replacement_root_request(&prepared.request).map_err(|error| error.to_string())?;
    // Persist the complete launch before closing source admission or stopping
    // its process. Reconnects consume this journal, never new client hints.
    let closed = {
        #[cfg(unix)]
        let _phase = broker_timing::phase(Phase::SourceClose);
        managed_create_ledger::close_exact_create(root, &source, &expected)
    }
    .map_err(|error| error.to_string())?;
    if !closed {
        return Err("managed replacement source has a competing successor or generation".into());
    }
    if !retired {
        let stopped = {
            #[cfg(unix)]
            let _phase = broker_timing::phase(Phase::SourceStop);
            retire_source(&prepared)
        }?;
        if let Some(stopped) = stopped {
            reservation.checkpoint_source_stop_receipt(
                serde_json::to_string(&stopped).map_err(|error| error.to_string())?,
            )?;
        }
    }
    let result = launch_target(&target, true);
    if let ManagedCreateAdvanceBrokerResponse::Advanced(receipt) = &result {
        #[cfg(unix)]
        let _phase = broker_timing::phase(Phase::ReplacementCompletion);
        inject_advance_fault("replacement_after_target_ready_before_completion");
        // Publish the receipt and completion together. A separate pending
        // receipt could conflict with the same target's Reused replay outcome.
        let mut checkpoint = reservation
            .operation_checkpoint()
            .cloned()
            .expect("prepared replacement retains its operation checkpoint");
        // The checkpoint, a file, never names the Host.
        checkpoint.replacement_receipt = Some(
            serde_json::to_string(&receipt.without_spawned_host())
                .map_err(|error| error.to_string())?,
        );
        reservation.complete(RecoveryCompletion {
            target_session_id: receipt.session_id().into(),
            target_workspace_id: receipt.workspace_id().into(),
            target_build_id: crate::HOST_BUILD_ID.into(),
            action: ACTION.into(),
            outcome: "replaced".into(),
            resume_checkpoint: None,
            operation_checkpoint: Some(checkpoint),
        })?;
    }
    Ok(result)
}
