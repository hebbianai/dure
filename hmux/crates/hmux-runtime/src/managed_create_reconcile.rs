use hmux_client::recovery_journal::managed_create_ledger::{
    self, ManagedCreateReconcileLedgerState,
};
use hmux_client::{
    LocalProcessGenerationStatus, LocalSessionCatalog, ProcessDescriptor,
    probe_local_process_generation,
};
use hmux_host::local_discovery::{
    DiscoveryError, DiscoveryManifest, DiscoveryRoot, SessionClass, StaleDiscoveryReason,
};
use hmux_runtime_contract::{
    ManagedCreateReceipt, ManagedCreateReconcileBrokerResponse, ManagedCreateReconcileRequest,
    ManagedCreateRequest, ManagedStopReceipt, ManagedStopReconcileRequest,
    read_managed_create_reconcile_request, write_managed_create_reconcile_response,
};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

const RESERVED_HOST_EXIT_TIMEOUT: Duration = Duration::from_secs(1);

const AUTHORITY_UNAVAILABLE_CODE: &str = "hmux_managed_create_reconcile_authority_unavailable";
const REQUEST_INVALID_CODE: &str = "hmux_managed_create_reconcile_request_invalid";

#[cfg(debug_assertions)]
fn inject_reconcile_fault(point: &str) {
    if std::env::var("HMUX_TEST_MANAGED_CREATE_FAULT").as_deref() == Ok(point) {
        std::process::exit(86);
    }
}

#[cfg(not(debug_assertions))]
fn inject_reconcile_fault(_point: &str) {}

pub(crate) enum ManagedCreateRetryReconcile {
    NotFound,
    Completed(Box<ManagedCreateReceipt>),
    Reopened,
    Pending,
    Retired,
}

#[derive(Clone, Copy)]
enum AbandonedCreateTransition {
    Terminalize,
    Reopen,
}

enum StartedReconcileResolution {
    NotFound,
    Completed(Box<ManagedCreateReceipt>),
    Reopened,
    Pending,
    AbandonedBeforeCompletion,
    Retired,
}

pub(crate) fn broker() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let response = match read_managed_create_reconcile_request(&mut io::stdin()) {
        Ok(request) => match LocalSessionCatalog::from_environment() {
            Ok(catalog) => {
                let root = catalog.discovery_root();
                answer(reconcile_inner(root, &request, |host| {
                    super::managed_starting_generation::ready_receipt(root, &request, host)
                }))
            }
            Err(error) => ManagedCreateReconcileBrokerResponse::authority_unavailable(
                AUTHORITY_UNAVAILABLE_CODE,
                error.to_string(),
            ),
        },
        Err(error) => ManagedCreateReconcileBrokerResponse::authority_unavailable(
            REQUEST_INVALID_CODE,
            error.to_string(),
        ),
    };
    #[cfg(debug_assertions)]
    if matches!(
        response,
        ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion
    ) && std::env::var("HMUX_TEST_MANAGED_CREATE_RECONCILE_FAULT").as_deref()
        == Ok("after_ledger_terminal_before_broker_receipt")
    {
        std::process::exit(86);
    }
    write_managed_create_reconcile_response(&mut io::stdout(), &response)?;
    Ok(())
}

pub(crate) fn reconcile(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> ManagedCreateReconcileBrokerResponse {
    answer(reconcile_inner(discovery_root, request, |_| Ok(None)))
}

/// Reconcile a create whose complete request the caller holds. A released
/// generation that got Ready completes, as a retry of the same create would
/// complete it. Nothing is reopened or launched: one found dead is abandoned.
pub(crate) fn reconcile_request(
    discovery_root: &Path,
    request: &ManagedCreateRequest,
) -> ManagedCreateReconcileBrokerResponse {
    let identity = match ManagedCreateReconcileRequest::new(
        request.idempotency_key(),
        request.session_id(),
        request.workspace_id(),
    ) {
        Ok(identity) => identity,
        Err(error) => return answer(Err(error.to_string())),
    };
    answer(reconcile_inner(discovery_root, &identity, |host_process| {
        super::released_ready_receipt(discovery_root, request, host_process)
    }))
}

fn answer(
    reconciled: Result<ManagedCreateReconcileBrokerResponse, String>,
) -> ManagedCreateReconcileBrokerResponse {
    match reconciled {
        Ok(response) => response,
        Err(message) => ManagedCreateReconcileBrokerResponse::authority_unavailable(
            AUTHORITY_UNAVAILABLE_CODE,
            message,
        ),
    }
}

fn reconcile_inner<F>(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
    recover_ready: F,
) -> Result<ManagedCreateReconcileBrokerResponse, String>
where
    F: FnMut(&ProcessDescriptor) -> Result<Option<ManagedCreateReceipt>, String>,
{
    let state = managed_create_ledger::reconcile_identity(discovery_root, request)?;
    match state {
        ManagedCreateReconcileLedgerState::NotFound => {
            Ok(ManagedCreateReconcileBrokerResponse::NotFound)
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_) => {
            reconcile_unverified(discovery_root, request)
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut reservation) => {
            reservation.abandon_before_completion()?;
            Ok(ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion)
        }
        ManagedCreateReconcileLedgerState::SpawnReserved { .. }
        | ManagedCreateReconcileLedgerState::LaunchReleased { .. } => {
            reconcile_started(discovery_root, request, recover_ready)
        }
        ManagedCreateReconcileLedgerState::Completed(receipt) => Ok(
            ManagedCreateReconcileBrokerResponse::Completed(Box::new(receipt)),
        ),
        ManagedCreateReconcileLedgerState::Pending => {
            Ok(ManagedCreateReconcileBrokerResponse::Pending)
        }
        ManagedCreateReconcileLedgerState::Retiring(receipt) => {
            reconcile_stop_receipt(&receipt).map_err(|error| error.to_string())?;
            match managed_create_ledger::reconcile_identity(discovery_root, request)? {
                ManagedCreateReconcileLedgerState::Retiring(_) => Err(
                    "managed create reconcile stop journal did not finalize retirement".to_string(),
                ),
                state => project_changed_state(state),
            }
        }
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion => {
            Ok(ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion)
        }
        ManagedCreateReconcileLedgerState::Retired => {
            Ok(ManagedCreateReconcileBrokerResponse::Retired)
        }
    }
}

#[derive(Debug)]
pub(crate) enum ManagedCreateStopReconcileError {
    Inconsistent(String),
    Unavailable(String),
}

impl ManagedCreateStopReconcileError {
    #[must_use]
    pub(crate) fn inconsistent(&self) -> bool {
        matches!(self, Self::Inconsistent(_))
    }
}

impl std::fmt::Display for ManagedCreateStopReconcileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inconsistent(message) | Self::Unavailable(message) => {
                formatter.write_str(message)
            }
        }
    }
}

pub(crate) fn reconcile_stop_receipt(
    expected: &ManagedStopReceipt,
) -> Result<(), ManagedCreateStopReconcileError> {
    let request = ManagedStopReconcileRequest::from_stop_receipt(expected)
        .map_err(|error| ManagedCreateStopReconcileError::Inconsistent(error.to_string()))?;
    let actual = super::reconcile_managed_stop(&request)
        .map_err(|error| ManagedCreateStopReconcileError::Unavailable(error.to_string()))?;
    if actual != *expected {
        return Err(ManagedCreateStopReconcileError::Inconsistent(
            "managed stop reconciliation changed the durable receipt".to_string(),
        ));
    }
    Ok(())
}

fn reconcile_unverified(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateReconcileBrokerResponse, String> {
    let discovery = DiscoveryRoot::open(discovery_root)
        .map_err(|error| format!("managed create reconcile discovery is unavailable: {error}"))?;
    let _maintenance = discovery.acquire_maintenance_shared().map_err(|error| {
        format!("managed create reconcile maintenance authority is unavailable: {error}")
    })?;
    let state = managed_create_ledger::reconcile_identity(discovery_root, request)?;
    let mut reservation = match state {
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(reservation) => reservation,
        other => return project_changed_state(other),
    };
    match discovery.find_manifest_by_session(request.workspace_id(), request.session_id()) {
        Err(DiscoveryError::SessionNotFound) => {}
        Ok(_) | Err(DiscoveryError::StaleDiscovery { .. }) => {
            return Ok(ManagedCreateReconcileBrokerResponse::Pending);
        }
        Err(error) => {
            return Err(format!(
                "managed create reconcile discovery is unavailable: {error}"
            ));
        }
    }
    reservation.checkpoint_pre_spawn_absence()?;
    reservation.abandon_before_completion()?;
    Ok(ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion)
}

fn project_changed_state(
    state: ManagedCreateReconcileLedgerState,
) -> Result<ManagedCreateReconcileBrokerResponse, String> {
    match state {
        ManagedCreateReconcileLedgerState::NotFound => {
            Ok(ManagedCreateReconcileBrokerResponse::NotFound)
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_) => {
            Ok(ManagedCreateReconcileBrokerResponse::Pending)
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut reservation) => {
            reservation.abandon_before_completion()?;
            Ok(ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion)
        }
        ManagedCreateReconcileLedgerState::SpawnReserved { .. }
        | ManagedCreateReconcileLedgerState::LaunchReleased { .. } => {
            Ok(ManagedCreateReconcileBrokerResponse::Pending)
        }
        ManagedCreateReconcileLedgerState::Completed(receipt) => Ok(
            ManagedCreateReconcileBrokerResponse::Completed(Box::new(receipt)),
        ),
        ManagedCreateReconcileLedgerState::Pending
        | ManagedCreateReconcileLedgerState::Retiring(_) => {
            Ok(ManagedCreateReconcileBrokerResponse::Pending)
        }
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion => {
            Ok(ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion)
        }
        ManagedCreateReconcileLedgerState::Retired => {
            Ok(ManagedCreateReconcileBrokerResponse::Retired)
        }
    }
}

/// Reconciles an already-observed started intent after its caller has dropped
/// every stale reservation and discovery-maintenance guard. This function
/// re-reads both authorities and is the only path allowed to reopen the exact
/// same create attempt.
pub(crate) fn reconcile_for_same_create_retry<F>(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
    recover_ready: F,
) -> Result<ManagedCreateRetryReconcile, String>
where
    F: FnMut(&ProcessDescriptor) -> Result<Option<ManagedCreateReceipt>, String>,
{
    match reconcile_started_with(
        discovery_root,
        request,
        AbandonedCreateTransition::Reopen,
        recover_ready,
        probe_local_process_generation,
    )? {
        StartedReconcileResolution::NotFound => Ok(ManagedCreateRetryReconcile::NotFound),
        StartedReconcileResolution::Completed(receipt) => {
            Ok(ManagedCreateRetryReconcile::Completed(receipt))
        }
        StartedReconcileResolution::Reopened => Ok(ManagedCreateRetryReconcile::Reopened),
        StartedReconcileResolution::Pending => Ok(ManagedCreateRetryReconcile::Pending),
        StartedReconcileResolution::AbandonedBeforeCompletion
        | StartedReconcileResolution::Retired => Ok(ManagedCreateRetryReconcile::Retired),
    }
}

fn reconcile_started<F>(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
    recover_ready: F,
) -> Result<ManagedCreateReconcileBrokerResponse, String>
where
    F: FnMut(&ProcessDescriptor) -> Result<Option<ManagedCreateReceipt>, String>,
{
    match reconcile_started_with(
        discovery_root,
        request,
        AbandonedCreateTransition::Terminalize,
        recover_ready,
        probe_local_process_generation,
    )? {
        StartedReconcileResolution::NotFound => Ok(ManagedCreateReconcileBrokerResponse::NotFound),
        StartedReconcileResolution::Completed(receipt) => {
            Ok(ManagedCreateReconcileBrokerResponse::Completed(receipt))
        }
        StartedReconcileResolution::Pending => Ok(ManagedCreateReconcileBrokerResponse::Pending),
        StartedReconcileResolution::AbandonedBeforeCompletion => {
            Ok(ManagedCreateReconcileBrokerResponse::AbandonedBeforeCompletion)
        }
        StartedReconcileResolution::Retired => Ok(ManagedCreateReconcileBrokerResponse::Retired),
        StartedReconcileResolution::Reopened => {
            Err("managed create reconcile unexpectedly reopened a public identity".to_string())
        }
    }
}

fn reconcile_started_with<F>(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
    abandoned_transition: AbandonedCreateTransition,
    recover_ready: F,
    probe_host: impl FnMut(
        &ProcessDescriptor,
    ) -> Result<LocalProcessGenerationStatus, hmux_client::ClientError>,
) -> Result<StartedReconcileResolution, String>
where
    F: FnMut(&ProcessDescriptor) -> Result<Option<ManagedCreateReceipt>, String>,
{
    reconcile_started_with_timeout(
        discovery_root,
        request,
        abandoned_transition,
        RESERVED_HOST_EXIT_TIMEOUT,
        recover_ready,
        probe_host,
    )
}

fn reconcile_started_with_timeout<F>(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
    abandoned_transition: AbandonedCreateTransition,
    exit_timeout: Duration,
    mut recover_ready: F,
    mut probe_host: impl FnMut(
        &ProcessDescriptor,
    ) -> Result<LocalProcessGenerationStatus, hmux_client::ClientError>,
) -> Result<StartedReconcileResolution, String>
where
    F: FnMut(&ProcessDescriptor) -> Result<Option<ManagedCreateReceipt>, String>,
{
    let discovery = DiscoveryRoot::open(discovery_root)
        .map_err(|error| format!("managed create reconcile discovery is unavailable: {error}"))?;
    let acquire_maintenance = || {
        discovery.acquire_maintenance_shared().map_err(|error| {
            format!("managed create reconcile maintenance authority is unavailable: {error}")
        })
    };
    let mut maintenance = acquire_maintenance()?;
    let state = managed_create_ledger::reconcile_identity(discovery_root, request)?;
    let (
        mut reservation,
        host_process,
        starting_generation,
        provider_release_is_unproven,
        launch_released,
    ) = match state {
        ManagedCreateReconcileLedgerState::SpawnReserved {
            reservation,
            host_process,
        } => (reservation, host_process, None, false, false),
        ManagedCreateReconcileLedgerState::LaunchReleased {
            reservation,
            host_process,
            starting_generation,
            provider_release_guard,
        } => (
            reservation,
            host_process,
            starting_generation,
            !provider_release_guard,
            true,
        ),
        ManagedCreateReconcileLedgerState::NotFound => {
            return Ok(StartedReconcileResolution::NotFound);
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_) => {
            return Ok(StartedReconcileResolution::Pending);
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut reservation) => {
            if matches!(abandoned_transition, AbandonedCreateTransition::Terminalize) {
                reservation.abandon_before_completion()?;
                return Ok(StartedReconcileResolution::AbandonedBeforeCompletion);
            }
            return Ok(StartedReconcileResolution::Pending);
        }
        ManagedCreateReconcileLedgerState::Completed(receipt) => {
            return Ok(StartedReconcileResolution::Completed(Box::new(receipt)));
        }
        ManagedCreateReconcileLedgerState::Pending
        | ManagedCreateReconcileLedgerState::Retiring(_) => {
            return Ok(StartedReconcileResolution::Pending);
        }
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion => {
            return Ok(StartedReconcileResolution::AbandonedBeforeCompletion);
        }
        ManagedCreateReconcileLedgerState::Retired => {
            return Ok(StartedReconcileResolution::Retired);
        }
    };
    if launch_released {
        if let Some(receipt) = recover_ready(&host_process)? {
            let completed = super::managed_create_intent::complete_reserved_receipt(
                &mut reservation,
                &receipt,
            )?;
            return Ok(StartedReconcileResolution::Completed(Box::new(completed)));
        }
    }
    if let Some(starting_generation) = starting_generation {
        use super::managed_starting_generation::StartingRetirement;
        let transition = match super::managed_starting_generation::retire_if_abandoned(
            discovery_root,
            request,
            &starting_generation,
            None,
            super::managed_starting_generation::AbandonedStartingRetirement::ManagedCreate,
        )
        .map_err(|error| error.to_string())?
        {
            StartingRetirement::NotRetired => return Ok(StartedReconcileResolution::Pending),
            StartingRetirement::HostLost => abandoned_transition,
            // The provider ran to its own end. A retry of the same create must
            // not run it again; only an advance or a Refresh starts a successor.
            StartingRetirement::ProviderExited => AbandonedCreateTransition::Terminalize,
        };
        inject_reconcile_fault(
            "after_checkpointed_starting_retirement_before_create_ledger_transition",
        );
        return finish_abandoned_create(reservation, Some(&starting_generation), transition);
    }
    if super::managed_starting_generation::retire_provider_unreleased_if_abandoned(
        discovery_root,
        request,
        &host_process,
    )? {
        return finish_abandoned_create(reservation, None, abandoned_transition);
    }
    // A guardless `LaunchReleased` record may come from an older Host that
    // executed provider effects before it disappeared. A matching sibling
    // guard proves the current broker used the pre-exec barrier; SpawnReserved
    // is inherently inert because its launch packet was never released.
    if provider_release_is_unproven {
        return Ok(StartedReconcileResolution::Pending);
    }
    // The broker can exit before its blocked Host runs again to see EOF.
    // Only a retry of this unreleased reservation can wait for that exit.
    let deadline = Instant::now() + exit_timeout;
    while exact_manifest_is_absent(&discovery, request, &host_process)? {
        let status = probe_host(&host_process).map_err(|error| {
            format!("managed create reconcile process authority is unavailable: {error}")
        })?;
        if status == LocalProcessGenerationStatus::Absent {
            return finish_abandoned_create(reservation, None, abandoned_transition);
        }
        if launch_released || !matches!(abandoned_transition, AbandonedCreateTransition::Reopen) {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }

        // Let maintenance proceed between probes. A concurrent broker may
        // have released the Host or settled the reservation in the meantime.
        drop(maintenance);
        std::thread::sleep(super::READY_POLL.min(remaining));
        maintenance = acquire_maintenance()?;
        match managed_create_ledger::reconcile_identity(discovery_root, request)? {
            ManagedCreateReconcileLedgerState::SpawnReserved {
                host_process: current,
                ..
            } if current == host_process => {}
            ManagedCreateReconcileLedgerState::LaunchReleased {
                mut reservation,
                host_process: current,
                ..
            } => {
                if let Some(receipt) = recover_ready(&current)? {
                    let completed = super::managed_create_intent::complete_reserved_receipt(
                        &mut reservation,
                        &receipt,
                    )?;
                    return Ok(StartedReconcileResolution::Completed(Box::new(completed)));
                }
                break;
            }
            ManagedCreateReconcileLedgerState::Completed(receipt) => {
                return Ok(StartedReconcileResolution::Completed(Box::new(receipt)));
            }
            ManagedCreateReconcileLedgerState::NotFound => {
                return Ok(StartedReconcileResolution::NotFound);
            }
            ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion => {
                return Ok(StartedReconcileResolution::AbandonedBeforeCompletion);
            }
            ManagedCreateReconcileLedgerState::Retired => {
                return Ok(StartedReconcileResolution::Retired);
            }
            ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_)
            | ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(_)
            | ManagedCreateReconcileLedgerState::SpawnReserved { .. }
            | ManagedCreateReconcileLedgerState::Pending
            | ManagedCreateReconcileLedgerState::Retiring(_) => break,
        }
    }
    Ok(StartedReconcileResolution::Pending)
}

fn finish_abandoned_create(
    mut reservation: managed_create_ledger::ManagedCreateLedgerReservation,
    starting_generation: Option<&managed_create_ledger::ManagedStartingGeneration>,
    transition: AbandonedCreateTransition,
) -> Result<StartedReconcileResolution, String> {
    match transition {
        AbandonedCreateTransition::Terminalize => {
            if let Some(starting_generation) = starting_generation {
                reservation.abandon_starting_before_completion(starting_generation)?;
            } else {
                reservation.abandon_before_completion()?;
            }
            Ok(StartedReconcileResolution::AbandonedBeforeCompletion)
        }
        AbandonedCreateTransition::Reopen => {
            reservation.reset_after_definite_pre_ready_failure()?;
            Ok(StartedReconcileResolution::Reopened)
        }
    }
}

fn exact_manifest_is_absent(
    discovery: &DiscoveryRoot,
    request: &ManagedCreateReconcileRequest,
    host_process: &ProcessDescriptor,
) -> Result<bool, String> {
    match discovery.find_manifest_by_session(request.workspace_id(), request.session_id()) {
        Ok(found) => {
            let common = found.manifest.common();
            if common.session_class != SessionClass::Managed
                || common.claim_linkage.kickoff_action_id.as_deref()
                    != Some(request.idempotency_key())
                || common.host_process.process_id != host_process.process_id
                || common.host_process.start_marker != host_process.start_marker
            {
                return Err(
                    "managed create reconcile discovery changed generation identity".to_string(),
                );
            }
            match found.manifest {
                DiscoveryManifest::Starting(_)
                | DiscoveryManifest::Ready(_)
                | DiscoveryManifest::Exited(_) => return Ok(false),
            }
        }
        Err(DiscoveryError::SessionNotFound)
        | Err(DiscoveryError::StaleDiscovery {
            reason: StaleDiscoveryReason::MissingManifest,
            ..
        }) => {}
        Err(DiscoveryError::StaleDiscovery {
            reason: StaleDiscoveryReason::NotReady,
            ..
        }) => return Ok(false),
        Err(error) => {
            return Err(format!(
                "managed create reconcile discovery is unavailable: {error}"
            ));
        }
    }
    Ok(true)
}

#[cfg(all(test, unix))]
#[test]
fn same_create_retry_observes_reserved_host_exit_after_first_live_probe() {
    use std::process::{Command, Stdio};

    let state = tempfile::tempdir().unwrap();
    let root = DiscoveryRoot::create(state.path().join("discovery")).unwrap();
    let request = ManagedCreateReconcileRequest::new("create", "session", "workspace").unwrap();
    let managed_create_ledger::ManagedCreateLedgerState::Prepared(mut reservation) =
        managed_create_ledger::reserve(
            root.path(),
            "workspace",
            "session",
            "create",
            &"11".repeat(32),
        )
        .unwrap()
    else {
        panic!("expected a new create reservation")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();

    // Like the inert Host, this child cannot finish until its launch pipe closes.
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let host = hmux_client::exact_local_process_generation(child.id()).unwrap();
    reservation.mark_spawn_reserved(host.clone()).unwrap();
    drop(reservation);

    let mut observed = Vec::new();
    let result = reconcile_started_with(
        root.path(),
        &request,
        AbandonedCreateTransition::Reopen,
        |_| panic!("the launch packet was never released"),
        |process| {
            assert_eq!(process, &host);
            let status = probe_local_process_generation(process)?;
            observed.push(status);
            // Deliver EOF only after the retry observed the exact live child.
            drop(child.stdin.take());
            Ok(status)
        },
    );
    assert!(child.wait().unwrap().success());
    let result = result.unwrap();
    assert_eq!(observed.first(), Some(&LocalProcessGenerationStatus::Live));
    assert!(matches!(result, StartedReconcileResolution::Reopened));
    assert_eq!(observed.last(), Some(&LocalProcessGenerationStatus::Absent));
    assert!(matches!(
        managed_create_ledger::reconcile_identity(root.path(), &request).unwrap(),
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_)
    ));
}

#[cfg(test)]
fn reserve_spawn_reserved_for_test(
    root: &DiscoveryRoot,
    host: &ProcessDescriptor,
) -> ManagedCreateReconcileRequest {
    let request = ManagedCreateReconcileRequest::new("create", "session", "workspace").unwrap();
    let managed_create_ledger::ManagedCreateLedgerState::Prepared(mut reservation) =
        managed_create_ledger::reserve(
            root.path(),
            "workspace",
            "session",
            "create",
            &"11".repeat(32),
        )
        .unwrap()
    else {
        panic!("expected a new create reservation")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.mark_spawn_reserved(host.clone()).unwrap();
    request
}

#[cfg(test)]
#[test]
fn same_create_retry_keeps_pending_when_reserved_host_stays_live() {
    let state = tempfile::tempdir().unwrap();
    let root = DiscoveryRoot::create(state.path().join("discovery")).unwrap();
    let host = ProcessDescriptor {
        process_id: 4242,
        start_marker: "host-start-marker".to_string(),
    };
    let request = reserve_spawn_reserved_for_test(&root, &host);

    let mut probes = 0usize;
    let result = reconcile_started_with_timeout(
        root.path(),
        &request,
        AbandonedCreateTransition::Reopen,
        Duration::from_millis(60),
        |_| panic!("the launch packet was never released"),
        |process| {
            assert_eq!(process, &host);
            probes += 1;
            Ok(LocalProcessGenerationStatus::Live)
        },
    )
    .unwrap();
    assert!(probes >= 2, "expected multiple probes before deadline");
    assert!(matches!(result, StartedReconcileResolution::Pending));
    assert!(matches!(
        managed_create_ledger::reconcile_identity(root.path(), &request).unwrap(),
        ManagedCreateReconcileLedgerState::SpawnReserved { host_process, .. }
            if host_process == host
    ));
}

#[cfg(test)]
#[test]
fn same_create_retry_returns_mid_wait_settled_ledger_transition() {
    let state = tempfile::tempdir().unwrap();
    let root = DiscoveryRoot::create(state.path().join("discovery")).unwrap();
    let host = ProcessDescriptor {
        process_id: 4243,
        start_marker: "host-start-marker-settled".to_string(),
    };
    let request = reserve_spawn_reserved_for_test(&root, &host);

    let mut probes = 0usize;
    let result = reconcile_started_with_timeout(
        root.path(),
        &request,
        AbandonedCreateTransition::Reopen,
        Duration::from_secs(1),
        |_| panic!("the launch packet was never released"),
        |_| {
            probes += 1;
            if probes == 1 {
                let ManagedCreateReconcileLedgerState::SpawnReserved {
                    mut reservation, ..
                } = managed_create_ledger::reconcile_identity(root.path(), &request).unwrap()
                else {
                    panic!("expected SpawnReserved ledger state")
                };
                reservation.abandon_before_completion().unwrap();
            }
            Ok(LocalProcessGenerationStatus::Live)
        },
    )
    .unwrap();
    assert_eq!(probes, 1);
    assert!(matches!(
        result,
        StartedReconcileResolution::AbandonedBeforeCompletion
    ));
}

#[cfg(test)]
#[test]
fn same_create_retry_fails_closed_when_host_probe_errors() {
    let state = tempfile::tempdir().unwrap();
    let root = DiscoveryRoot::create(state.path().join("discovery")).unwrap();
    let host = ProcessDescriptor {
        process_id: 4244,
        start_marker: "host-start-marker-error".to_string(),
    };
    let request = reserve_spawn_reserved_for_test(&root, &host);

    let Err(error) = reconcile_started_with_timeout(
        root.path(),
        &request,
        AbandonedCreateTransition::Reopen,
        Duration::from_millis(60),
        |_| panic!("the launch packet was never released"),
        |_| {
            Err(hmux_client::ClientError::Transport {
                code: "hmux_process_probe_failed",
                message: "probe unavailable".to_string(),
            })
        },
    ) else {
        panic!("expected probe error");
    };
    assert!(error.contains("managed create reconcile process authority is unavailable"));
    assert!(matches!(
        managed_create_ledger::reconcile_identity(root.path(), &request).unwrap(),
        ManagedCreateReconcileLedgerState::SpawnReserved { host_process, .. }
            if host_process == host
    ));
}
