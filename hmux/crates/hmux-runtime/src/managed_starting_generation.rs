use hmux_client::recovery_journal::managed_create_ledger::{
    self, ManagedStartingGeneration, ManagedStartingProviderContainment,
};
use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, probe_local_process_generation,
};
use hmux_host::local_discovery::{
    DiscoveryError, DiscoveryKey, DiscoveryManifest, DiscoveryRoot, ExitedManifest,
    ManifestCommon, ManifestGeneration, SessionClass, SessionDiscovery,
};
use hmux_host::local_protocol::{Exit, ProcessProof, SessionFence};
use hmux_host::provider_epoch::{ExitTombstone, ProviderExitKind};
use hmux_runtime_contract::ManagedCreateReconcileRequest;
use std::path::Path;

#[derive(Clone, Copy)]
pub(crate) enum AbandonedStartingRetirement {
    ManagedCreate,
    #[cfg(unix)]
    RehostReplacement,
}

/// How a checkpointed generation that no create completed came to its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartingRetirement {
    /// Live, Ready or locked by its owner, or without a record of its end:
    /// recovery stays pending.
    NotRetired,
    /// Its Host was lost before it published an exit.
    HostLost,
    /// Its provider ran and exited, and its Host published that exit.
    ProviderExited,
}

#[derive(Debug)]
pub(crate) enum AbandonedStartingRetirementError {
    Conflict(String),
    Unavailable(String),
    OutcomeUnknown(String),
}

impl std::fmt::Display for AbandonedStartingRetirementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Conflict(message) | Self::Unavailable(message) | Self::OutcomeUnknown(message) => {
                message
            }
        };
        formatter.write_str(message)
    }
}

impl AbandonedStartingRetirement {
    const fn reason(self) -> &'static str {
        match self {
            Self::ManagedCreate => "abandoned_managed_create",
            #[cfg(unix)]
            Self::RehostReplacement => "abandoned_rehost_replacement",
        }
    }
}

/// Retire a `Starting` manifest whose provider effect was still fenced by the
/// runtime-owned release barrier. A managed manifest is the durable proof for
/// a pre-checkpoint crash: every public managed Host holds its provider behind
/// that barrier, so the managed class implies
/// `managed_starting_provider_release_barrier_v1` (`IMPLIED_CAPABILITIES_V1`).
/// The exact Host generation and lifetime lock fence the only process that
/// could have published the provider checkpoint or released that barrier.
pub(crate) fn retire_provider_unreleased_if_abandoned(
    discovery_root: &Path,
    identity: &ManagedCreateReconcileRequest,
    host_process: &ProcessDescriptor,
) -> Result<bool, String> {
    identity
        .validate()
        .map_err(|error| format!("managed Starting identity is invalid: {error}"))?;
    let root = DiscoveryRoot::open(discovery_root)
        .map_err(|error| format!("managed Starting discovery is unavailable: {error}"))?;
    let found = match root
        .find_current_manifest_by_session(identity.workspace_id(), identity.session_id())
    {
        Ok(found) => found,
        Err(DiscoveryError::SessionNotFound)
        | Err(DiscoveryError::StaleDiscovery { .. }) => return Ok(false),
        Err(error) => {
            return Err(format!(
                "managed Starting discovery is unavailable: {error}"
            ));
        }
    };
    let DiscoveryManifest::Starting(starting) = found.manifest else {
        return Ok(false);
    };
    let common = &starting.common;
    if common.session_class != SessionClass::Managed
        || common.lifetime.workspace_id != identity.workspace_id()
        || common.lifetime.session_id != identity.session_id()
        || common.claim_linkage.kickoff_action_id.as_deref() != Some(identity.idempotency_key())
        || common.host_process.process_id != host_process.process_id
        || common.host_process.start_marker != host_process.start_marker
    {
        return Err("managed Starting manifest changed generation identity".to_string());
    }
    let discovery = root
        .open_session(found.key)
        .map_err(|error| format!("managed Starting discovery is unavailable: {error}"))?;
    let lifetime_lock = match discovery.acquire_lifetime_lock() {
        Ok(lock) => lock,
        Err(DiscoveryError::AlreadyLocked { .. }) => return Ok(false),
        Err(error) => {
            return Err(format!(
                "managed Starting lifetime authority is unavailable: {error}"
            ));
        }
    };
    let expected = DiscoveryManifest::Starting(starting);
    if discovery
        .read_manifest()
        .map_err(|error| format!("managed Starting manifest is unavailable: {error}"))?
        != expected
    {
        return Ok(false);
    }
    match probe_local_process_generation(host_process) {
        Ok(LocalProcessGenerationStatus::Absent) => {}
        Ok(LocalProcessGenerationStatus::Live) => return Ok(false),
        Err(error) => {
            return Err(format!(
                "managed Starting Host absence is unproven: {error}"
            ));
        }
    }
    // A Host may have checkpointed and released its provider after the caller
    // first inspected the ledger but before it acquired the lifetime lock.
    // Re-read after exact Host absence; only the no-checkpoint state authorizes
    // cleanup through the release barrier.
    if managed_create_ledger::starting_generation(
        discovery_root,
        identity.workspace_id(),
        identity.session_id(),
    )?
    .is_some()
    {
        return Ok(false);
    }
    discovery
        .cleanup_current(&lifetime_lock, &expected.generation())
        .map_err(|error| format!("retire provider-unreleased Starting failed: {error}"))?;
    Ok(true)
}

/// Retires one exact discovery generation that no create completed, only after
/// every process authority proves it absent. For a managed create that includes
/// one whose provider exited before its launch saw it Ready.
pub(crate) fn retire_if_abandoned(
    discovery_root: &Path,
    identity: &ManagedCreateReconcileRequest,
    generation: &ManagedStartingGeneration,
    expected_provider_id: Option<&str>,
    retirement: AbandonedStartingRetirement,
) -> Result<StartingRetirement, AbandonedStartingRetirementError> {
    identity
        .validate()
        .map_err(|error| {
            AbandonedStartingRetirementError::Conflict(format!(
                "managed Starting identity is invalid: {error}"
            ))
        })?;
    if generation.idempotency_key() != identity.idempotency_key() {
        return Err(AbandonedStartingRetirementError::Conflict(
            "managed Starting ledger identity changed".to_string(),
        ));
    }
    let fence = generation.generation_fence();
    let key = DiscoveryKey::new(
        identity.workspace_id(),
        identity.session_id(),
        fence.runner_instance(),
        fence.channel_epoch(),
    )
    .map_err(|error| {
        AbandonedStartingRetirementError::Conflict(format!(
            "managed Starting discovery identity is invalid: {error}"
        ))
    })?;
    let root = DiscoveryRoot::open(discovery_root).map_err(|error| {
        AbandonedStartingRetirementError::Unavailable(format!(
            "managed Starting discovery is unavailable: {error}"
        ))
    })?;
    let discovery = match root.open_session(key) {
        Ok(discovery) => discovery,
        Err(DiscoveryError::SessionNotFound) => return Ok(StartingRetirement::NotRetired),
        Err(error) => {
            return Err(AbandonedStartingRetirementError::Unavailable(format!(
                "managed Starting discovery is unavailable: {error}"
            )));
        }
    };
    let lifetime_lock = match discovery.acquire_lifetime_lock() {
        Ok(lock) => lock,
        Err(DiscoveryError::AlreadyLocked { .. }) => return Ok(StartingRetirement::NotRetired),
        Err(error) => {
            return Err(AbandonedStartingRetirementError::Unavailable(format!(
                "managed Starting lifetime authority is unavailable: {error}"
            )));
        }
    };
    let Some(current) = discovery
        .read_manifest_if_present()
        .map_err(|error| {
            AbandonedStartingRetirementError::Unavailable(format!(
                "managed Starting manifest is unavailable: {error}"
            ))
        })?
    else {
        return archived_retirement(
            &discovery,
            identity,
            generation,
            expected_provider_id,
            retirement,
        );
    };
    let common = current.common();
    if !common_matches_checkpoint(common, identity, generation, expected_provider_id) {
        return Err(AbandonedStartingRetirementError::Conflict(
            "managed Starting manifest changed generation identity".to_string(),
        ));
    }
    if matches!(current, DiscoveryManifest::Ready(_)) {
        return Ok(StartingRetirement::NotRetired);
    }
    inject_retirement_error("process_observation_unavailable", || {
        AbandonedStartingRetirementError::Unavailable(
            "managed Starting process observation is fault-injected unavailable".to_string(),
        )
    })?;
    if !exact_processes_are_absent(generation)? {
        return Ok(StartingRetirement::NotRetired);
    }
    let (exited, retired) = match current {
        DiscoveryManifest::Starting(starting) => {
            let now = super::unix_time_ms();
            let exited = ExitedManifest {
                common: starting.common,
                tombstone: Box::new(ExitTombstone {
                    provider_conversation_identity: None,
                    fence: SessionFence {
                        workspace_id: identity.workspace_id().to_string(),
                        session_id: identity.session_id().to_string(),
                        runner_principal: fence.runner_principal().to_string(),
                        runner_instance: fence.runner_instance().to_string(),
                        channel_epoch: fence.channel_epoch(),
                        host_instance_id: fence.host_instance_id().to_string(),
                        terminal_epoch: fence.terminal_epoch().to_string(),
                    },
                    provider_process: ProcessProof {
                        process_id: generation.provider_process().process_id,
                        start_marker: generation.provider_process().start_marker.clone(),
                    },
                    exit: Exit {
                        final_output_seq: 0,
                        exit_code: None,
                        platform_status: None,
                        reason: retirement.reason().to_string(),
                    },
                    exit_kind: ProviderExitKind::ProviderError,
                    created_unix_ms: now,
                    failure: None,
                }),
                endpoint: generation.endpoint().clone(),
                capability_token: generation.capability_token().to_string(),
                exited_unix_ms: now,
            };
            discovery
                .publish_exited(&lifetime_lock, exited.clone())
                .map_err(|error| {
                    AbandonedStartingRetirementError::OutcomeUnknown(format!(
                        "publish abandoned Starting exit failed: {error}"
                    ))
                })?;
            inject_retirement_error("publish_exited_outcome_unknown", || {
                AbandonedStartingRetirementError::OutcomeUnknown(
                    "publish abandoned Starting exit result is fault-injected unknown".to_string(),
                )
            })?;
            (exited, StartingRetirement::HostLost)
        }
        DiscoveryManifest::Exited(exited) => {
            let retired = exited_retirement(&exited, generation, retirement).ok_or_else(|| {
                AbandonedStartingRetirementError::Conflict(
                    "managed Starting exited tombstone changed".to_string(),
                )
            })?;
            (exited, retired)
        }
        DiscoveryManifest::Ready(_) => unreachable!("Ready returned before absence cleanup"),
    };
    discovery
        .retire_exited_current(
            &lifetime_lock,
            &DiscoveryManifest::Exited(exited).generation(),
        )
        .map_err(|error| {
            AbandonedStartingRetirementError::OutcomeUnknown(format!(
                "retire abandoned Starting discovery failed: {error}"
            ))
        })?;
    inject_retirement_error("retire_exited_outcome_unknown", || {
        AbandonedStartingRetirementError::OutcomeUnknown(
            "retire abandoned Starting discovery result is fault-injected unknown".to_string(),
        )
    })?;
    Ok(retired)
}

fn archived_retirement(
    discovery: &SessionDiscovery,
    identity: &ManagedCreateReconcileRequest,
    generation: &ManagedStartingGeneration,
    expected_provider_id: Option<&str>,
    retirement: AbandonedStartingRetirement,
) -> Result<StartingRetirement, AbandonedStartingRetirementError> {
    let fence = generation.generation_fence();
    let expected = ManifestGeneration {
        host_instance_id: fence.host_instance_id().to_string(),
        host_process: ProcessProof {
            process_id: generation.host_process().process_id,
            start_marker: generation.host_process().start_marker.clone(),
        },
        terminal_epoch: Some(fence.terminal_epoch().to_string()),
    };
    let Some(exited) = discovery
        .find_retired_exited_generation(&expected)
        .map_err(|error| {
            AbandonedStartingRetirementError::Unavailable(format!(
                "managed Starting retirement proof is unavailable: {error}"
            ))
        })?
    else {
        return Ok(StartingRetirement::NotRetired);
    };
    common_matches_checkpoint(&exited.common, identity, generation, expected_provider_id)
        .then(|| exited_retirement(&exited, generation, retirement))
        .flatten()
        .ok_or_else(|| {
            AbandonedStartingRetirementError::Conflict(
                "managed Starting retired generation identity changed".to_string(),
            )
        })
}

/// What the exit published for this exact generation says about its end.
/// `None` when the exit is not this generation's, or not one that
/// `retirement` may settle: a rehost keeps a replacement whose provider exited
/// as a conflict, since it would launch the same identity again.
fn exited_retirement(
    exited: &ExitedManifest,
    generation: &ManagedStartingGeneration,
    retirement: AbandonedStartingRetirement,
) -> Option<StartingRetirement> {
    if abandoned_retirement_matches_checkpoint(exited, generation, retirement) {
        return Some(StartingRetirement::HostLost);
    }
    match retirement {
        AbandonedStartingRetirement::ManagedCreate => {
            exited_matches_checkpoint(exited, generation)
                .then_some(StartingRetirement::ProviderExited)
        }
        #[cfg(unix)]
        AbandonedStartingRetirement::RehostReplacement => None,
    }
}

/// A late broker and a reconciler can both finish the launch. The ledger
/// accepts only the first receipt for the same generation. Never infer its
/// permissions or required capabilities from the new launcher's request.
pub(crate) fn ready_receipt(
    root: &Path,
    identity: &ManagedCreateReconcileRequest,
    host: &ProcessDescriptor,
) -> Result<Option<hmux_runtime_contract::ManagedCreateReceipt>, String> {
    use hmux_host::local_protocol::lists_capability;
    use hmux_runtime_contract::{ManagedCreateOutcome, ManagedCreateReceipt};

    let Some(launch) = managed_create_ledger::launched_generation_evidence(root, identity)? else {
        return Ok(None);
    };
    let (Some(generation), Some(policy)) = (launch.starting_generation(), &launch.receipt_policy)
    else {
        return Ok(None);
    };
    let discovery = DiscoveryRoot::open(root).map_err(|error| error.to_string())?;
    let ready = match discovery
        .find_current_manifest_by_session(identity.workspace_id(), identity.session_id())
    {
        Ok(found) => match found.manifest {
            DiscoveryManifest::Ready(ready) => ready,
            _ => return Ok(None),
        },
        Err(DiscoveryError::SessionNotFound | DiscoveryError::StaleDiscovery { .. }) => {
            return Ok(None);
        }
        Err(error) => return Err(error.to_string()),
    };
    let common = &ready.common;
    if launch.host_process() != host
        || generation.idempotency_key() != identity.idempotency_key()
        || generation.conversation_identity() != launch.conversation_identity()
        || !common_matches_checkpoint(common, identity, generation, Some(&policy.provider_id))
        || ready.terminal_epoch != generation.generation_fence().terminal_epoch()
        || ready.provider_process.process_id != generation.provider_process().process_id
        || ready.provider_process.start_marker != generation.provider_process().start_marker
        || ready.endpoint != *generation.endpoint()
        || ready.capability_token != generation.capability_token()
        || !policy.required_host_capabilities.iter().all(|capability| {
            lists_capability(SessionClass::Managed, &common.capabilities, capability)
        })
    {
        return Err("managed create Ready generation differs from the released launch".into());
    }
    ManagedCreateReceipt::new(
        identity.idempotency_key(),
        identity.session_id(),
        identity.workspace_id(),
        &policy.provider_id,
        policy.permission_mode,
        root,
        ManagedCreateOutcome::Reused,
    )
    .and_then(|receipt| receipt.with_generation_fence(generation.generation_fence().clone()))
    .map(Some)
    .map_err(|error| error.to_string())
}

fn common_matches_checkpoint(
    common: &ManifestCommon,
    identity: &ManagedCreateReconcileRequest,
    generation: &ManagedStartingGeneration,
    expected_provider_id: Option<&str>,
) -> bool {
    let fence = generation.generation_fence();
    common.session_class == SessionClass::Managed
        && common.lifetime.workspace_id == identity.workspace_id()
        && common.lifetime.session_id == identity.session_id()
        && common.lifetime.runner_principal == fence.runner_principal()
        && common.lifetime.runner_instance == fence.runner_instance()
        && common.lifetime.channel_epoch == fence.channel_epoch()
        && common.host_instance_id == fence.host_instance_id()
        && common.host_process.process_id == generation.host_process().process_id
        && common.host_process.start_marker == generation.host_process().start_marker
        && common.claim_linkage.kickoff_action_id.as_deref()
            == Some(generation.idempotency_key())
        && expected_provider_id.is_none_or(|expected| common.provider_id == expected)
        && generation
            .conversation_identity()
            .is_none_or(|conversation| conversation.provider_id() == common.provider_id)
}

fn exited_matches_checkpoint(
    exited: &ExitedManifest,
    generation: &ManagedStartingGeneration,
) -> bool {
    let fence = generation.generation_fence();
    fence.matches_generation(
        &exited.common.lifetime.runner_principal,
        &exited.common.lifetime.runner_instance,
        &exited.common.lifetime.channel_epoch.to_string(),
        &exited.common.host_instance_id,
        &exited.tombstone.fence.terminal_epoch,
    ) && exited.tombstone.provider_process.process_id
        == generation.provider_process().process_id
        && exited.tombstone.provider_process.start_marker
            == generation.provider_process().start_marker
        && exited.endpoint == *generation.endpoint()
        && exited.capability_token == generation.capability_token()
}

fn abandoned_retirement_matches_checkpoint(
    exited: &ExitedManifest,
    generation: &ManagedStartingGeneration,
    retirement: AbandonedStartingRetirement,
) -> bool {
    exited_matches_checkpoint(exited, generation)
        && exited.tombstone.exit_kind == ProviderExitKind::ProviderError
        && exited.tombstone.exit.final_output_seq == 0
        && exited.tombstone.exit.exit_code.is_none()
        && exited.tombstone.exit.platform_status.is_none()
        && exited.tombstone.exit.reason == retirement.reason()
        && exited.tombstone.failure.is_none()
        && exited.tombstone.created_unix_ms == exited.exited_unix_ms
}

fn exact_processes_are_absent(
    generation: &ManagedStartingGeneration,
) -> Result<bool, AbandonedStartingRetirementError> {
    match probe_local_process_generation(generation.host_process()) {
        Ok(LocalProcessGenerationStatus::Absent) => {}
        Ok(LocalProcessGenerationStatus::Live) => return Ok(false),
        Err(error) => {
            return Err(AbandonedStartingRetirementError::Unavailable(format!(
                "managed Starting Host absence is unproven: {error}"
            )));
        }
    }
    #[cfg(unix)]
    {
        if generation.provider_containment()
            == Some(ManagedStartingProviderContainment::WindowsKillOnJobCloseV1)
        {
            return Err(AbandonedStartingRetirementError::Conflict(
                "managed Starting provider containment changed platform authority".to_string(),
            ));
        }
        match hmux_client::provider_process_session_census(generation.provider_process()) {
            Ok(hmux_client::ProviderSessionCensus::Empty) => Ok(true),
            Ok(
                hmux_client::ProviderSessionCensus::ProviderLive
                | hmux_client::ProviderSessionCensus::MemberLive(_),
            ) => Ok(false),
            Err(error) => Err(AbandonedStartingRetirementError::Unavailable(format!(
                "managed Starting provider session absence is unproven: {error}"
            ))),
        }
    }
    #[cfg(windows)]
    {
        match probe_local_process_generation(generation.provider_process()) {
            Ok(LocalProcessGenerationStatus::Absent) => {}
            Ok(LocalProcessGenerationStatus::Live) => return Ok(false),
            Err(error) => {
                return Err(AbandonedStartingRetirementError::Unavailable(format!(
                    "managed Starting provider absence is unproven: {error}"
                )));
            }
        }
        if generation.provider_containment()
            != Some(ManagedStartingProviderContainment::WindowsKillOnJobCloseV1)
        {
            return Ok(false);
        }
        // The provider was checkpointed only after CreateProcessW returned a
        // suspended primary process assigned to a KILL_ON_JOB_CLOSE Job. Exact
        // Host absence closes the sole Job handle, so exact leader absence now
        // proves the contained generation has drained.
        Ok(true)
    }
}

#[cfg(debug_assertions)]
fn inject_retirement_error(
    point: &str,
    error: impl FnOnce() -> AbandonedStartingRetirementError,
) -> Result<(), AbandonedStartingRetirementError> {
    if std::env::var("HMUX_TEST_MANAGED_STARTING_RETIREMENT_ERROR").as_deref() == Ok(point) {
        return Err(error());
    }
    Ok(())
}

#[cfg(not(debug_assertions))]
fn inject_retirement_error(
    _point: &str,
    _error: impl FnOnce() -> AbandonedStartingRetirementError,
) -> Result<(), AbandonedStartingRetirementError> {
    Ok(())
}
