use std::fs;
use std::path::{Path, PathBuf};

use dure_app::AgentInteractionBindingV1;
use hmux_client::{
    LocalProcessGenerationStatus, MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
    ManagedCreateAdvanceResolution, ManagedCreateChainResolution, ManagedCreateFailureDisposition,
    ManagedCreateIdentityResolution, ManagedCreateReconcileRequest, ManagedCreateRequest,
    ManagedSessionCreator, ManagedSessionStopper, ManagedStopOutcome, ManagedStopRequest,
    PermissionMode, ProviderConversationIdentitySeed, ProviderStateEnvironment, SessionDescriptor,
};
use tokio::time::{Duration, Instant};

use crate::backend_runtime_root::endpoint_in;
use crate::exact_path;
use crate::managed_launch_left::{LaunchLeft, left_by};
use crate::managed_stop::stop_until_known;
use crate::private_driver_socket::{Unfit, cleanup_socket, own_listener};
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    SourceDriver, StructuredProviderRuntimeErrorKindV1 as ErrorKind,
    StructuredProviderRuntimeErrorV1 as Error,
};

#[cfg(windows)]
use super::launch_name;
use super::managed_create_checkpoint::{
    ManagedCreateCheckpointResolution, cleanup_managed_create_checkpoint,
    cleanup_presentation_predecessor, persist_effective_managed_create_identity,
    prepare_managed_create_checkpoint, resolve_managed_create_checkpoint,
    resolve_presentation_predecessor,
};
use super::{
    ManagedStructuredRuntimeConfiguration, conflict, digest, error, invalid, launch_failed,
    recovery_pending, stop_failed, unavailable,
};

const SOCKET_READY_TIMEOUT: Duration = Duration::from_secs(5);
const SOCKET_READY_INTERVAL: Duration = Duration::from_millis(25);
#[derive(Clone, Debug)]
pub(super) struct RuntimeFiles {
    pub(super) directory: PathBuf,
    pub(super) endpoint: PathBuf,
    pub(super) upstream: PathBuf,
    pub(super) managed_create_identity: PathBuf,
    pub(super) session_id: String,
    pub(super) idempotency_key: String,
    #[cfg(windows)]
    pub(super) launch: String,
}

#[derive(Debug)]
pub(super) enum ManagedConnectionDriverCreateOutcome {
    Existing(Box<SessionDescriptor>),
    Live(
        Box<SessionDescriptor>,
        Option<hmux_client::ProcessDescriptor>,
    ),
}

#[derive(Debug)]
pub(super) enum ManagedConnectionDriverExistingOutcome {
    ReplayPrepared,
    Existing(Box<SessionDescriptor>),
    NotFound,
    Terminal,
    RetrySame,
}

impl ManagedConnectionDriverExistingOutcome {
    pub(super) fn source_driver(&self) -> SourceDriver {
        let descriptor = match self {
            Self::Existing(descriptor) => descriptor,
            Self::NotFound | Self::Terminal => return SourceDriver::Ended,
            Self::ReplayPrepared | Self::RetrySame => return SourceDriver::Unknown,
        };
        // A crash can leave a Ready manifest behind.
        let [host, provider] = [&descriptor.host_process, &descriptor.provider_process]
            .map(|process| hmux_client::probe_local_process_generation(process).ok());
        if provider == Some(LocalProcessGenerationStatus::Absent) {
            SourceDriver::Ended
        } else if descriptor.lifecycle == hmux_client::SessionLifecycle::Ready
            && [host, provider] == [Some(LocalProcessGenerationStatus::Live); 2]
        {
            SourceDriver::Running
        } else {
            SourceDriver::Unknown
        }
    }
}

#[derive(Debug)]
pub(super) enum ManagedConnectionDriverStopTargetOutcome {
    Existing(Box<SessionDescriptor>),
    NotFound,
    Terminal,
    RetrySame,
}

pub(super) fn cleanup_runtime_files(files: &RuntimeFiles) {
    cleanup_socket(&files.endpoint);
    cleanup_socket(&files.upstream);
    cleanup_managed_create_checkpoint(files);
    cleanup_presentation_predecessor(files);
    #[cfg(windows)]
    launch_name::forget(&files.directory);
    let _ = fs::remove_dir(&files.directory);
}

pub(super) fn runtime_files(
    configuration: &ManagedStructuredRuntimeConfiguration,
    binding: &AgentInteractionBindingV1,
) -> Result<RuntimeFiles, Error> {
    // Preserve the v1 session identity and public app.sock endpoint so a live
    // pre-driver generation remains recoverable through capability negotiation.
    let provider = configuration.provider.kind.id();
    let namespace = configuration.provider.kind.process_namespace();
    let identity = digest(&format!(
        "{namespace}/v1\0{}\0{}\0{}",
        binding.interaction_session_id,
        binding.runtime.runtime_generation,
        binding.runtime.provider_epoch,
    ));
    let identity = &identity[..24];
    let directory = configuration.state_root.join(format!("r.{identity}"));
    #[cfg(unix)]
    let names = format!("r.{identity}");
    #[cfg(windows)]
    let launch = launch_name::of(&directory)?;
    #[cfg(windows)]
    let names = format!("r.{identity}.{launch}");
    let address = |name| endpoint_in(&configuration.address_root, &names, name);
    let (endpoint, upstream) = (address("app.sock"), address("provider.sock"));
    if endpoint.as_os_str().len() >= 100 || upstream.as_os_str().len() >= 100 {
        return Err(error(
            ErrorKind::RuntimeUnavailable,
            "managed_provider_socket_path_unavailable",
        ));
    }
    Ok(RuntimeFiles {
        directory,
        endpoint,
        upstream,
        managed_create_identity: configuration
            .state_root
            .join(format!("r.{identity}"))
            .join("managed-create-identity.json"),
        session_id: format!("{provider}-chat-{identity}"),
        idempotency_key: format!("{namespace}-create-{identity}"),
        #[cfg(windows)]
        launch,
    })
}

/// A failed create has only its request identity. After create we can check
/// the exact Host generation. Missing diagnostics never change the outcome.
pub(super) fn codex_driver_detail(
    configuration: &ManagedStructuredRuntimeConfiguration,
    workspace_id: &str,
    session_id: &str,
    matches_launch: impl FnOnce(&hmux_client::LocalSession) -> bool,
) -> Option<String> {
    if configuration.provider.kind != super::ManagedProviderKind::Codex {
        return None;
    }
    let selector = hmux_client::SessionSelector::new(session_id, Some(workspace_id.to_owned()));
    let session = hmux_client::LocalSessionCatalog::new(&configuration.discovery_root)
        .open(&selector)
        .ok()?;
    if session.descriptor().provider_id != configuration.provider.kind.id()
        || !matches_launch(&session)
    {
        return None;
    }
    let diagnostic = session.exact_descriptor().failure?.provider_diagnostic?;
    crate::codex_connection_driver::CodexConnectionDriverError::launch_detail(&diagnostic)
}

pub(super) async fn create_managed_connection_driver(
    configuration: &ManagedStructuredRuntimeConfiguration,
    binding: &AgentInteractionBindingV1,
    (workspace_id, cwd): (&str, &Path),
    files: &RuntimeFiles,
    environment: ProviderStateEnvironment,
    settings: &ProviderTurnSettings,
    mode: super::ManagedLaunchMode,
) -> Result<ManagedConnectionDriverCreateOutcome, Error> {
    let waking = matches!(
        mode,
        super::ManagedLaunchMode::TransitionEnsure { waking: true }
    );
    let command = configuration.provider.command(
        &configuration.provider_launcher_executable,
        files,
        binding,
        settings,
    )?;
    let checkpoint = resolve_managed_create_checkpoint(files, workspace_id)?;
    // On a replay the source may still carry the exit of an earlier attempt.
    let first_attempt = matches!(checkpoint, ManagedCreateCheckpointResolution::Missing);
    let (source_session_id, source_idempotency_key) = match checkpoint {
        ManagedCreateCheckpointResolution::Prepared {
            session_id,
            idempotency_key,
        }
        | ManagedCreateCheckpointResolution::Effective {
            session_id,
            idempotency_key,
        } if !waking => (session_id, idempotency_key),
        // Wake follows the whole chain. Hmux admits the first hop as a root.
        _ => (files.session_id.clone(), files.idempotency_key.clone()),
    };
    let mut request = ManagedCreateRequest::new(
        &source_idempotency_key,
        &source_session_id,
        workspace_id,
        configuration.provider.kind.id(),
        if settings.bypasses_approvals() {
            PermissionMode::BypassApprovals
        } else {
            PermissionMode::Default
        },
        cwd,
        command,
        24,
        80,
    )
    .map_err(|_| invalid())?;
    if let Some(conversation_id) = binding.provider_conversation_ref.as_deref() {
        request = request
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new(
                    configuration.provider.kind.id(),
                    conversation_id,
                )
                .map_err(|_| invalid())?,
            )
            .map_err(|_| invalid())?;
    }
    if let Some(predecessor) = resolve_presentation_predecessor(files)? {
        request = request
            .with_presentation_predecessor(predecessor)
            .map_err(|_| invalid())?;
    }
    request = request
        .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
        .map_err(|_| invalid())?;
    if !environment.is_empty() {
        request = request
            .with_provider_state_environment(environment)
            .map_err(|_| invalid())?;
    }
    let request_digest = digest(
        &request
            .canonical_create_identity_json()
            .map_err(|_| invalid())?,
    );
    if waking
        && !first_attempt
        && let Some(descriptor) = super::managed_create_checkpoint::recover_wake(
            configuration,
            workspace_id,
            files,
            &request,
            &request_digest,
        )
        .await?
    {
        return Ok(ManagedConnectionDriverCreateOutcome::Existing(Box::new(
            descriptor,
        )));
    }
    prepare_managed_create_checkpoint(
        files,
        workspace_id,
        &source_session_id,
        &source_idempotency_key,
        &request_digest,
    )
    .map_err(|_| recovery_pending())?;
    let creator = ManagedSessionCreator::new(&configuration.hmux_runtime)
        .with_discovery_root(&configuration.discovery_root);
    let created =
        match tokio::task::spawn_blocking(move || creator.create_or_reconcile_and_advance(request))
            .await
        {
            Ok(Ok(
                ManagedCreateAdvanceResolution::Current(created)
                | ManagedCreateAdvanceResolution::Advanced(created),
            )) => created,
            Ok(Ok(
                ManagedCreateAdvanceResolution::Pending
                | ManagedCreateAdvanceResolution::AuthorityUnavailable(_),
            ))
            | Err(_) => return Err(super::recovery_pending()),
            Ok(Err(create_error))
                if waking
                    && create_error.code()
                        == hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE =>
            {
                return Err(error(
                    ErrorKind::RuntimeUnavailable,
                    hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE,
                ));
            }
            Ok(Err(create_error)) => {
                return Err(match create_error.disposition() {
                    ManagedCreateFailureDisposition::Rejected => {
                        error(ErrorKind::ExplicitRecoveryRequired, super::CREATE_REJECTED)
                    }
                    ManagedCreateFailureDisposition::Retryable => {
                        launch_failed().with_detail(codex_driver_detail(
                            configuration,
                            workspace_id,
                            &source_session_id,
                            |session| {
                                first_attempt
                                    && session.create_idempotency_key()
                                        == Some(source_idempotency_key.as_str())
                            },
                        ))
                    }
                });
            }
        };
    let descriptor = created.session().descriptor().clone();
    if descriptor.provider_id != binding.provider_id.as_str() {
        // The successor edge is immutable once Hmux answers. Preserve the
        // target and the Prepared checkpoint: destroying it here would make
        // an exact replay return a permanently retired successor.
        return Err(conflict());
    }
    persist_effective_managed_create_identity(
        files,
        workspace_id,
        &request_digest,
        created.receipt().session_id(),
        created.receipt().idempotency_key(),
    )
    .map_err(|_| recovery_pending())?;
    Ok(ManagedConnectionDriverCreateOutcome::Live(
        Box::new(descriptor),
        created.spawned_host().cloned(),
    ))
}

pub(super) async fn wait_for_socket(path: &Path) -> Result<(), Error> {
    let deadline = Instant::now() + SOCKET_READY_TIMEOUT;
    loop {
        match own_listener(path) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(Unfit::Taken) => return Err(conflict()),
            Err(Unfit::Unusable) => return Err(launch_failed()),
        }
        if Instant::now() >= deadline {
            return Err(error(
                ErrorKind::LaunchFailed,
                "managed_provider_readiness_failed",
            ));
        }
        tokio::time::sleep(SOCKET_READY_INTERVAL).await;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExactStopDisposition {
    Retired(ManagedStopOutcome),
    DefinitivePreEffectRefusal,
}

async fn request_exact_stop(
    configuration: &ManagedStructuredRuntimeConfiguration,
    descriptor: &SessionDescriptor,
) -> Result<ExactStopDisposition, Error> {
    let Ok(channel_epoch) = descriptor.channel_epoch.parse() else {
        return Ok(ExactStopDisposition::DefinitivePreEffectRefusal);
    };
    let request = ManagedStopRequest::new(
        format!(
            "{}-stop-{}",
            configuration.provider.kind.process_namespace(),
            &digest(&descriptor.session_id)[..24]
        ),
        &descriptor.session_id,
        &descriptor.workspace_id,
    )
    .and_then(|request| {
        request.with_expected_fence(
            &descriptor.runner_principal,
            &descriptor.runner_instance,
            channel_epoch,
            &descriptor.host_instance_id,
            &descriptor.terminal_epoch,
        )
    });
    let Ok(request) = request else {
        return Ok(ExactStopDisposition::DefinitivePreEffectRefusal);
    };
    let stopper =
        ManagedSessionStopper::new(&configuration.hmux_runtime, &configuration.state_root)
            .with_discovery_root(&configuration.discovery_root);
    match stop_until_known(stopper, request).await {
        Ok(Ok(receipt)) => Ok(ExactStopDisposition::Retired(receipt.outcome())),
        Ok(Err(error)) if error.is_definitive_managed_stop_refusal() => {
            Ok(ExactStopDisposition::DefinitivePreEffectRefusal)
        }
        _ => Err(stop_failed()),
    }
}

pub(super) async fn stop_exact(
    configuration: &ManagedStructuredRuntimeConfiguration,
    descriptor: &SessionDescriptor,
) -> Result<(), Error> {
    stop_exact_found(configuration, descriptor)
        .await
        .map(|_| ())
}

/// [`stop_exact`], and whether the provider still ran.
pub(super) async fn stop_exact_found(
    configuration: &ManagedStructuredRuntimeConfiguration,
    descriptor: &SessionDescriptor,
) -> Result<ManagedStopOutcome, Error> {
    match request_exact_stop(configuration, descriptor).await? {
        ExactStopDisposition::Retired(outcome) => Ok(outcome),
        ExactStopDisposition::DefinitivePreEffectRefusal => Err(stop_failed()),
    }
}

pub(super) async fn stop_selected_source_exact(
    configuration: &ManagedStructuredRuntimeConfiguration,
    descriptor: &SessionDescriptor,
) -> Result<ManagedStopOutcome, Error> {
    match request_exact_stop(configuration, descriptor).await? {
        ExactStopDisposition::Retired(outcome) => Ok(outcome),
        ExactStopDisposition::DefinitivePreEffectRefusal => Err(conflict()),
    }
}

pub(super) async fn reconcile_existing_managed_connection_driver(
    configuration: &ManagedStructuredRuntimeConfiguration,
    workspace_id: &str,
    files: &RuntimeFiles,
) -> ManagedConnectionDriverExistingOutcome {
    let workspace_id = workspace_id.to_owned();
    let checkpoint = match resolve_managed_create_checkpoint(files, &workspace_id) {
        Ok(checkpoint) => checkpoint,
        Err(_) => return ManagedConnectionDriverExistingOutcome::RetrySame,
    };
    let (session_id, idempotency_key) = match checkpoint {
        ManagedCreateCheckpointResolution::Prepared { .. } => {
            return ManagedConnectionDriverExistingOutcome::ReplayPrepared;
        }
        ManagedCreateCheckpointResolution::Effective {
            session_id,
            idempotency_key,
        } => (session_id, idempotency_key),
        ManagedCreateCheckpointResolution::Missing => {
            (files.session_id.clone(), files.idempotency_key.clone())
        }
    };
    let creator = ManagedSessionCreator::new(&configuration.hmux_runtime)
        .with_discovery_root(&configuration.discovery_root);
    let request =
        match ManagedCreateReconcileRequest::new(idempotency_key, session_id, workspace_id) {
            Ok(request) => request,
            Err(_) => return ManagedConnectionDriverExistingOutcome::RetrySame,
        };
    match tokio::task::spawn_blocking(move || creator.reconcile_identity(request)).await {
        Ok(Ok(ManagedCreateIdentityResolution::Existing(existing))) => {
            let descriptor = existing.session().descriptor();
            if descriptor.provider_id == configuration.provider.kind.id() {
                ManagedConnectionDriverExistingOutcome::Existing(Box::new(descriptor.clone()))
            } else {
                ManagedConnectionDriverExistingOutcome::RetrySame
            }
        }
        Ok(Ok(ManagedCreateIdentityResolution::NotFound)) => {
            ManagedConnectionDriverExistingOutcome::NotFound
        }
        Ok(Ok(
            ManagedCreateIdentityResolution::AbandonedBeforeCompletion
            | ManagedCreateIdentityResolution::Retired,
        )) => ManagedConnectionDriverExistingOutcome::Terminal,
        Ok(Ok(
            ManagedCreateIdentityResolution::Pending
            | ManagedCreateIdentityResolution::AuthorityUnavailable(_),
        ))
        | Ok(Err(_))
        | Err(_) => ManagedConnectionDriverExistingOutcome::RetrySame,
    }
}

/// What the launch of `files`' provider left, without claiming its cleanup:
/// a claim on an unfinished launch would keep a retry from starting it.
pub(super) async fn managed_connection_driver_left(
    configuration: &ManagedStructuredRuntimeConfiguration,
    workspace_id: &str,
    files: &RuntimeFiles,
) -> LaunchLeft {
    let (session_id, idempotency_key) = match resolve_managed_create_checkpoint(files, workspace_id)
    {
        Ok(ManagedCreateCheckpointResolution::Missing) => {
            (files.session_id.clone(), files.idempotency_key.clone())
        }
        Ok(
            ManagedCreateCheckpointResolution::Prepared {
                session_id,
                idempotency_key,
            }
            | ManagedCreateCheckpointResolution::Effective {
                session_id,
                idempotency_key,
            },
        ) => (session_id, idempotency_key),
        Err(_) => return LaunchLeft::Unknown,
    };
    match ManagedCreateReconcileRequest::new(idempotency_key, session_id, workspace_id) {
        Ok(launch) => {
            left_by(
                &configuration.hmux_runtime,
                &configuration.discovery_root,
                launch,
            )
            .await
        }
        Err(_) => LaunchLeft::Unknown,
    }
}

/// Claims the canonical managed-create successor slot before an unattached
/// stop. A Prepared checkpoint may already have an immutable successor edge
/// even though the control plane lost the advance response, so identity-only
/// reconciliation cannot safely choose the source generation here.
pub(super) async fn claim_managed_connection_driver_for_stop(
    configuration: &ManagedStructuredRuntimeConfiguration,
    workspace_id: &str,
    files: &RuntimeFiles,
) -> ManagedConnectionDriverStopTargetOutcome {
    let (session_id, idempotency_key) = match resolve_managed_create_checkpoint(files, workspace_id)
    {
        Ok(ManagedCreateCheckpointResolution::Missing) => {
            (files.session_id.clone(), files.idempotency_key.clone())
        }
        Ok(
            ManagedCreateCheckpointResolution::Prepared {
                session_id,
                idempotency_key,
            }
            | ManagedCreateCheckpointResolution::Effective {
                session_id,
                idempotency_key,
            },
        ) => (session_id, idempotency_key),
        Err(_) => return ManagedConnectionDriverStopTargetOutcome::RetrySame,
    };
    let request =
        match ManagedCreateReconcileRequest::new(idempotency_key, session_id, workspace_id) {
            Ok(request) => request,
            Err(_) => return ManagedConnectionDriverStopTargetOutcome::RetrySame,
        };
    let creator = ManagedSessionCreator::new(&configuration.hmux_runtime)
        .with_discovery_root(&configuration.discovery_root);
    match tokio::task::spawn_blocking(move || creator.claim_successor_chain_cleanup(request)).await
    {
        Ok(Ok(ManagedCreateChainResolution::Existing(existing))) => {
            let descriptor = existing.session().descriptor();
            if descriptor.provider_id == configuration.provider.kind.id() {
                ManagedConnectionDriverStopTargetOutcome::Existing(Box::new(descriptor.clone()))
            } else {
                ManagedConnectionDriverStopTargetOutcome::RetrySame
            }
        }
        Ok(Ok(ManagedCreateChainResolution::NotFound)) => {
            ManagedConnectionDriverStopTargetOutcome::NotFound
        }
        Ok(Ok(ManagedCreateChainResolution::TerminalWithoutSuccessor)) => {
            ManagedConnectionDriverStopTargetOutcome::Terminal
        }
        Ok(Ok(ManagedCreateChainResolution::Pending)) | Ok(Err(_)) | Err(_) => {
            ManagedConnectionDriverStopTargetOutcome::RetrySame
        }
    }
}

/// The folder of a launch, before anything of it runs.
pub(super) fn make_launch_folder(files: &RuntimeFiles) -> Result<(), Error> {
    ensure_runtime_directory(&files.directory)?;
    #[cfg(windows)]
    launch_name::keep(&files.directory, &files.launch)?;
    Ok(())
}

pub(super) fn ensure_runtime_directory(path: &Path) -> Result<(), Error> {
    match dure_private_files::create_private_directory(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            exact_owner_directory(path).map(|_| ())
        }
        Err(_) => Err(unavailable()),
    }
}

pub(super) fn exact_executable(path: &Path) -> Result<PathBuf, Error> {
    let canonical = dunce::canonicalize(path).map_err(|_| unavailable())?;
    exact_path::program(&canonical).ok_or_else(unavailable)?;
    Ok(canonical)
}

pub(super) fn exact_owner_directory(path: &Path) -> Result<PathBuf, Error> {
    exact_path::owner_directory(path).ok_or_else(unavailable)
}

pub(super) fn exact_directory(path: &Path) -> Result<PathBuf, Error> {
    let canonical = dunce::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            // The Chat's folder is gone, so nothing can start there (#2639).
            super::error(
                ErrorKind::RequestInvalid,
                "agent_runtime_workspace_unavailable",
            )
        } else {
            invalid()
        }
    })?;
    if !path.is_absolute() || !canonical.is_dir() {
        return Err(invalid());
    }
    Ok(canonical)
}

#[cfg(test)]
mod workspace_folder_tests {
    use super::*;

    /// A Codex launch into a folder that is gone says so (#2639).
    #[test]
    fn a_missing_folder_is_a_workspace_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let error = exact_directory(&root.path().join("worktree-removed")).unwrap_err();
        assert_eq!(error.code, "agent_runtime_workspace_unavailable");
        assert!(exact_directory(root.path()).is_ok());
    }
}
