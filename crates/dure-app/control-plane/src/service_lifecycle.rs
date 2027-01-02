use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dure_app::ProviderIdV1;
use dure_app_sqlite::SqliteDomainStore;
use fs2::FileExt as _;
use hebbian_bounded_process::launch_umask;
use tokio::sync::{Mutex, Notify, Semaphore, oneshot};
use tokio::task::JoinSet;

use crate::agent_runtime_transition_apply::deferred::idle;
use crate::backend_log::event::{BackgroundLoop, StartStep};
use crate::hub_run_record::{EndingSignals, HubLaunch, HubRun};
use crate::installation_identity::descriptor_records_installation;
use crate::{generation_lock, previous_backend, private_record, replacement, start_gate};

use crate::managed_structured_runtime;

use super::{
    BACKEND_ID, ControlPlaneError, MAX_ACTIVE_CONNECTIONS, MAX_ACTIVE_REQUESTS,
    MAX_ACTIVE_SUBSCRIPTIONS, MAX_ACTIVE_TURNS, SERVICE_DESCRIPTOR_SCHEMA_VERSION, ServeOptions,
    ServiceDescriptor, ServiceState, agent_conversation, agent_conversation_api,
    agent_operation_lock, agent_runtime_recovery, assert_owner_directory,
    assert_owner_regular_file, candidate_descriptor_path, control_plane_build_id,
    descriptor_hmux_identity, descriptor_socket_path_is_valid, ensure_backend_root,
    handle_connection, now_ms, owner_file, owner_store_file, provider_credential_profile,
    provider_extension, random_generation, read_descriptor, read_replacement_intent,
    resolve_control_plane_executable_identity, resolve_hmux_toolchain_identity, runtime_extension,
    schedule_runtime, structured_provider_composition, structured_provider_runtime,
    valid_generation, valid_replacement_direction, workflow_launch, workspace_git,
    write_descriptor,
};

mod bound_socket;
#[cfg(windows)]
mod closed_home;
pub(crate) mod start_steps;

use bound_socket::BoundSocket;
use start_steps::{GiveUpAtEnd, StartSteps};

/// How long a staged activation waits for another transition: less than the CLI
/// gives the whole command (`activateStagedTarget`).
const SWITCH_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a backend that starts waits for one. It holds the start gate, so
/// less than ending an older backend waits for that (`previous_backend`).
pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(10);

/// The request endpoint projected by the descriptor publication transition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ControlPlaneEndpoint {
    pub backend_id: String,
    pub generation: String,
    pub socket_path: PathBuf,
}

impl From<&ServiceDescriptor> for ControlPlaneEndpoint {
    fn from(descriptor: &ServiceDescriptor) -> Self {
        Self {
            backend_id: descriptor.backend_id.clone(),
            generation: descriptor.generation.clone(),
            socket_path: descriptor.socket_path.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ActivateStagedOptions {
    pub home: PathBuf,
    pub source_generation: String,
    pub target_generation: String,
    /// The source did not answer, so it can't be handed over once the staged
    /// generation is in its place: the activation goes ahead only if the
    /// source's process is gone (#1995).
    pub require_source_stopped: bool,
}

pub(crate) fn with_descriptor_transition<T>(
    root: &Path,
    transition: impl FnOnce(&Path) -> Result<T, ControlPlaneError>,
) -> Result<T, ControlPlaneError> {
    let lock = owner_file(&root.join("descriptor.transition.lock"))?;
    lock.lock_exclusive()?;
    under_descriptor_transition(root, lock, transition)
}

/// [`with_descriptor_transition`] that gives up after `timeout`. A backend that
/// hung inside a transition holds this lock until its process ends, and
/// whoever waits without a limit may keep that process from being ended
/// (`start_gate`).
pub(crate) fn with_descriptor_transition_within<T>(
    root: &Path,
    timeout: Duration,
    transition: impl FnOnce(&Path) -> Result<T, ControlPlaneError>,
) -> Result<T, ControlPlaneError> {
    let lock = owner_file(&root.join("descriptor.transition.lock"))?;
    let deadline = Instant::now() + timeout;
    while let Err(error) = lock.try_lock_exclusive() {
        if error.raw_os_error() != fs2::lock_contended_error().raw_os_error() {
            return Err(error.into());
        }
        if Instant::now() >= deadline {
            return Err(ControlPlaneError::TransitionBusy);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    under_descriptor_transition(root, lock, transition)
}

fn under_descriptor_transition<T>(
    root: &Path,
    lock: File,
    transition: impl FnOnce(&Path) -> Result<T, ControlPlaneError>,
) -> Result<T, ControlPlaneError> {
    let result = transition(&root.join("control-plane.json"));
    drop(lock);
    result
}

pub fn activate_staged(
    options: ActivateStagedOptions,
) -> Result<ControlPlaneEndpoint, ControlPlaneError> {
    if !valid_generation(&options.source_generation)
        || !valid_generation(&options.target_generation)
        || options.source_generation == options.target_generation
    {
        return Err(ControlPlaneError::Invalid(
            "staged activation generation is invalid",
        ));
    }
    let backend_root = ensure_backend_root(&options.home)?;
    let root = backend_root.durable().to_path_buf();
    let candidate_path = candidate_descriptor_path(&root, &options.target_generation);
    let switched = with_descriptor_transition_within(&root, SWITCH_TIMEOUT, |canonical_path| {
        let _starting = start_gate::start(&root)?;
        let current = read_descriptor(canonical_path)?.ok_or(ControlPlaneError::Invalid(
            "control-plane descriptor generation conflicts",
        ))?;
        if current.generation == options.target_generation {
            if current.activation_source_generation.as_deref()
                != Some(options.source_generation.as_str())
            {
                return Err(ControlPlaneError::Invalid(
                    "control-plane descriptor generation conflicts",
                ));
            }
            private_record::sync_directory(&root)?;
            return Ok(ControlPlaneEndpoint::from(&current));
        }
        if current.generation != options.source_generation {
            return Err(ControlPlaneError::Invalid(
                "control-plane descriptor generation conflicts",
            ));
        }
        let intent = read_replacement_intent(&root, &options.source_generation)
            .map_err(|_| ControlPlaneError::Invalid("staged replacement intent is invalid"))?;
        let candidate = read_descriptor(&candidate_path)?.ok_or(ControlPlaneError::Invalid(
            "staged control-plane descriptor is unavailable",
        ))?;
        if intent.source.build_id != current.build_id
            || intent.source.hmux_identity != descriptor_hmux_identity(&current)
            || !valid_replacement_direction(current.build_id.as_deref(), &intent.target.build_id)
            || intent.target.generation != options.target_generation
            || candidate.schema_version != SERVICE_DESCRIPTOR_SCHEMA_VERSION
            || candidate.backend_id != BACKEND_ID
            || candidate.generation != intent.target.generation
            || candidate.build_id.as_deref() != Some(intent.target.build_id.as_str())
            || candidate.control_plane_identity.as_ref()
                != Some(&intent.target.control_plane_identity)
            || descriptor_hmux_identity(&candidate).as_ref() != Some(&intent.target.hmux_identity)
            || candidate.activation_source_generation.as_deref()
                != Some(options.source_generation.as_str())
            || !descriptor_socket_path_is_valid(&root, &candidate)
        {
            return Err(ControlPlaneError::Invalid(
                "staged control-plane descriptor is invalid",
            ));
        }
        // Held across the rename: no process serves the source, and none can
        // start serving it before the staged generation is in its place.
        let _stopped_source = if options.require_source_stopped {
            generation_lock::hold_stopped(&root, &options.source_generation)?
        } else {
            None
        };
        // The switch overwrites what the source recorded about itself. The
        // staged backend needs it to ask the source to stop, a person to end
        // one that hung, and while it is kept, the source's end is waited for.
        private_record::write(
            &replacement::kept_descriptor_path(&root, &options.source_generation),
            &current,
        )?;
        dure_private_files::replace_file(&candidate_path, canonical_path)?;
        private_record::sync_directory(&root)?;
        Ok(ControlPlaneEndpoint::from(&candidate))
    });
    match switched {
        // The source may have hung inside a transition of its own.
        Err(ControlPlaneError::TransitionBusy)
            if !generation_lock::released(&root, &options.source_generation) =>
        {
            Err(ControlPlaneError::GenerationRunning)
        }
        switched => switched,
    }
}

/// How long a backend that is told to go waits for its Chat providers'
/// connections to let go. A handover waits 10 s for the generation lock.
const SHUTDOWN_DETACH_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

enum DescriptorTarget {
    Canonical {
        root: PathBuf,
        expected_generation: Option<String>,
    },
    Staged(PathBuf),
}

impl DescriptorTarget {
    fn publish(
        &self,
        descriptor: &ServiceDescriptor,
    ) -> Result<Option<StagedDescriptorPublication>, ControlPlaneError> {
        match self {
            Self::Canonical {
                root,
                expected_generation,
            } => {
                with_descriptor_transition_within(root, START_TIMEOUT, |canonical_path| {
                    let current = read_descriptor(canonical_path)?;
                    let matches = match (current.as_ref(), expected_generation.as_deref()) {
                        (None, None) => true,
                        (Some(current), Some(expected)) => current.generation == expected,
                        _ => false,
                    };
                    if !matches {
                        return Err(ControlPlaneError::Invalid(
                            "control-plane descriptor generation conflicts",
                        ));
                    }
                    write_descriptor(canonical_path, descriptor)
                })?;
                Ok(None)
            }
            Self::Staged(path) => {
                if read_descriptor(path)?
                    .is_some_and(|current| current.generation != descriptor.generation)
                {
                    return Err(ControlPlaneError::Invalid(
                        "control-plane descriptor generation conflicts",
                    ));
                }
                write_descriptor(path, descriptor)?;
                Ok(Some(StagedDescriptorPublication {
                    path: Some(path.clone()),
                    descriptor: descriptor.clone(),
                }))
            }
        }
    }
}

struct StagedDescriptorPublication {
    path: Option<PathBuf>,
    descriptor: ServiceDescriptor,
}

impl StagedDescriptorPublication {
    fn cleanup(&mut self) -> Result<(), ControlPlaneError> {
        let Some(path) = self.path.take() else {
            return Ok(());
        };
        let result = (|| {
            if read_descriptor(&path)?.is_some_and(|descriptor| descriptor == self.descriptor) {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Ok(())
        })();
        if result.is_err() {
            self.path = Some(path);
        }
        result
    }
}

impl Drop for StagedDescriptorPublication {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

/// What starts and serves a backend. It is boxed so that this library compiles the
/// whole service once: each program that awaits an `async fn` compiles its body,
/// and all it awaits, again.
pub type ServiceFuture<T> = Pin<Box<dyn Future<Output = Result<T, ControlPlaneError>> + Send>>;

struct ControlPlaneRuntime {
    socket: BoundSocket,
    state: Arc<ServiceState>,
    _generation_lock: File,
}

#[must_use = "a prepared control plane must be served to become discoverable"]
/// A bound control plane whose fallible runtime preparation has completed.
pub struct PreparedControlPlane {
    runtime: ControlPlaneRuntime,
    descriptor_target: DescriptorTarget,
    /// Until it is published, so that no older backend is ended meanwhile.
    starting: File,
    start: StartSteps,
}

impl PreparedControlPlane {
    /// Publishes the descriptor and serves requests until shutdown.
    pub fn serve(self) -> ServiceFuture<()> {
        Box::pin(self.serve_observed(|_| {}))
    }

    /// Serves requests and emits the endpoint after descriptor publication.
    pub fn serve_with_publication(
        self,
        published: oneshot::Sender<ControlPlaneEndpoint>,
    ) -> ServiceFuture<()> {
        Box::pin(self.serve_observed(move |endpoint| {
            let _ = published.send(endpoint);
        }))
    }

    async fn serve_observed(
        self,
        on_published: impl FnOnce(ControlPlaneEndpoint),
    ) -> Result<(), ControlPlaneError> {
        let Self {
            mut runtime,
            descriptor_target,
            starting,
            start,
        } = self;
        start.enter(StartStep::PublishDescriptor);
        let mut staged_publication = descriptor_target.publish(&runtime.state.descriptor)?;
        let_go_of_start_report();
        drop(starting);
        on_published(ControlPlaneEndpoint::from(&runtime.state.descriptor));
        start.leave();

        let state = Arc::clone(&runtime.state);
        let mut background_tasks = background_loops(&state);
        // These finish once the work left by the previous backend is done.
        background_tasks.spawn(crate::chat_host_move::run_loop(Arc::clone(&state)));
        background_tasks.spawn(replacement::finish(Arc::clone(&state)));
        let held = Arc::clone(&state);
        background_tasks.spawn(async move {
            // What stays is forgotten when an app next lists the questions.
            let _ = crate::folder_questions::forget_ended(&held).await;
        });
        // Not among the background tasks: it is told to close and runs to its
        // end, so a hand-over it has begun is never cut off.
        let mut phone_hub = JoinSet::new();
        phone_hub.spawn(crate::phone_hub::host_when_active(Arc::clone(&state)));
        // The same for the account usage check: told to close, it drops a
        // read under way and ends once a login renewal under way has, so a
        // renewal it began is never cut.
        let (close_account_usage, account_usage_closing) = tokio::sync::watch::channel(false);
        let mut account_usage = JoinSet::new();
        account_usage.spawn(crate::account_usage::check_when_active(
            Arc::clone(&state),
            account_usage_closing,
        ));
        let mut connections = JoinSet::new();
        let mut listener_error = None;
        start.ready();
        loop {
            let permit = tokio::select! {
                permit = Arc::clone(&state.connection_slots).acquire_owned() => {
                    let Ok(permit) = permit else {
                        break;
                    };
                    permit
                }
                () = state.shutdown.notified() => break,
                _ = connections.join_next(), if !connections.is_empty() => continue,
            };
            tokio::select! {
                accepted = runtime.socket.listener().accept() => {
                    let stream = match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => {
                            listener_error = Some(error);
                            break;
                        }
                    };
                    let state = Arc::clone(&state);
                    connections.spawn(async move {
                        let _permit = permit;
                        let _ = handle_connection(state, stream).await;
                    });
                }
                () = state.shutdown.notified() => break,
            }
        }
        // Before anything stops, a Chat provider whose connection ends is no
        // longer this backend's to stop (#2467).
        state.structured_runtimes.begin_ending();
        close_account_usage.send_replace(true);
        // Requests stop first. A request under way ends as before, with its
        // connection.
        runtime.socket.close();
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        background_tasks.shutdown().await;
        // The relay link stops and is joined before the host lock goes, so a
        // replacement's registration is the relay's route. The shutdown after
        // it finds nothing hosted, unless the task ended without letting go.
        state.phone_hub.close();
        while phone_hub.join_next().await.is_some() {}
        state.phone_hub.shutdown().await;
        // Its catalog reads the store, which closes below.
        while account_usage.join_next().await.is_some() {}
        let browser_retirement = state.browser.shutdown().await;
        state.credential_profiles.sign_ins().shutdown().await;
        // A backend told to go lets go of its Chat providers last, before its
        // store closes and its generation lock goes: what reached it is
        // stored, and the providers run on for the next backend, which can't
        // attach them before this one is gone (#2467). A signal ends the
        // process without coming here.
        state
            .structured_runtimes
            .detach_for_shutdown(tokio::time::Instant::now() + SHUTDOWN_DETACH_LIMIT)
            .await;
        state.store.close().await;

        runtime.socket.cleanup()?;
        if let Some(publication) = staged_publication.as_mut() {
            publication.cleanup()?;
        }
        if let Some(error) = listener_error {
            return Err(error.into());
        }
        browser_retirement?;
        Ok(())
    }
}

/// The CLI that starts a backend reads why it could not start from its stderr,
/// a file it has already unlinked (`local-backend-service-wait.mjs`). Nobody
/// reads that file once the backend is published, so nothing more may go there.
/// Any other stderr stays.
#[cfg(unix)]
fn let_go_of_start_report() {
    use std::os::fd::{AsFd, AsRawFd};
    use std::os::unix::fs::MetadataExt as _;
    let stderr = std::io::stderr();
    let unlinked = stderr
        .as_fd()
        .try_clone_to_owned()
        .and_then(|report| File::from(report).metadata())
        .is_ok_and(|report| report.is_file() && report.nlink() == 0);
    if !unlinked {
        return;
    }
    if let Ok(nowhere) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
        // SAFETY: both descriptors are open; `dup2` replaces stderr's alone.
        unsafe { libc::dup2(nowhere.as_raw_fd(), stderr.as_raw_fd()) };
    }
}

/// The CLI removes the report by its name once the backend answers. What is
/// written to it after that goes nowhere, as to `/dev/null` elsewhere.
#[cfg(windows)]
fn let_go_of_start_report() {}

/// Serves this process as the hub and keeps its durable run record.
pub fn serve(options: ServeOptions, launch: HubLaunch) -> ServiceFuture<()> {
    Box::pin(serve_hub(options, launch))
}

async fn serve_hub(options: ServeOptions, launch: HubLaunch) -> Result<(), ControlPlaneError> {
    let start = StartSteps::begin();
    start.enter(StartStep::OpenLogs);
    let backend_root = options.home.join("backend");
    // The checks below ask for folders that nobody else may open.
    #[cfg(windows)]
    let left_open = closed_home::prepare(&options.home);
    #[cfg(windows)]
    let dure_home = options.home.clone();
    // Before anything else, so that a crash while preparing leaves its line.
    // The very first start has no folder for it yet.
    let has_folder = backend_root.is_dir();
    if has_folder {
        let _ = crate::backend_log::install(&backend_root);
    }
    let _flush_at_end = crate::backend_log::FlushAtEnd;
    #[cfg(windows)]
    closed_home::record_and_go_on(left_open, options.home.clone());
    let _give_up_at_end = GiveUpAtEnd(start.clone());
    let signals = EndingSignals::observe(start.clone());
    crate::phone_hub::record_library_troubles();
    crate::account_sharing_log::record_left_undone();
    // Room for the phone hub's links, which this process may host.
    dure_phone_hub::open_files::raise_at_startup();
    let prepared = prepare_control_plane(
        options,
        Arc::new(agent_conversation_api::AgentConversationRuntimeRegistry::default()),
        start.clone(),
    )
    .await?;
    start.enter(StartStep::OpenLogs);
    // The store's slow statements, in this backend's own directory, which
    // `prepare` made owner-only.
    if let Err(error) = crate::slow_statement_log::install(&backend_root) {
        use crate::backend_log::event::{FileStep, OwnFile, SystemRefusal as _, own_file_failed};
        crate::backend_log::record_once_open(own_file_failed(
            OwnFile::SlowStatementLog,
            FileStep::Create,
            error.system_code(),
        ));
    }
    if !has_folder {
        let _ = crate::backend_log::install(&backend_root);
    }
    crate::backend_log::runs_as(&prepared.runtime.state.descriptor.generation);
    tokio::spawn(crate::refusal_record::expire_daily(backend_root.clone()));
    // What a Dure process that ended left of its backend connections.
    let _ = std::thread::Builder::new()
        .name("ssh-folders".into())
        .spawn(move || {
            let count = dure_backend_client::remove_left_ssh_folders();
            #[cfg(windows)]
            let count = count + dure_backend_client::remove_ssh_folders_left_in(&dure_home);
            if count > 0 {
                crate::backend_log::record(crate::backend_log::event::ssh_folders_removed(
                    crate::backend_log::event::Count::of(count),
                ));
            }
        });
    let descriptor = &prepared.runtime.state.descriptor;
    start.enter(StartStep::RecordRun);
    let run = HubRun::begin(
        &backend_root,
        &descriptor.generation,
        descriptor
            .build_id
            .as_deref()
            .unwrap_or(control_plane_build_id()),
        launch,
        &signals,
    );
    let state = Arc::clone(&prepared.runtime.state);
    if descriptor.activation_source_generation.is_some() {
        let state = Arc::clone(&state);
        tokio::spawn(run.record_ended_previous(async move {
            state.wait_for_mutation_authority().await;
            replacement::forget(&backend_root, &state.descriptor)
                .iter()
                .filter_map(|generation| previous_backend::take_ended(&backend_root, generation))
                .next()
        }));
    }
    let result = prepared.serve_observed(|_| {}).await;
    run.finish(&result, replacement::ended_unused(&state));
    result
}

/// Holds the start gate and `generation` for this process, which decided to
/// start while the backend `current` was in place. Before it has the lock,
/// another process of this generation may take that place and end, which frees
/// the lock for a start that nothing needs any more. Refused here, that start
/// lets go of it at once (#3831).
fn take_generation(
    root: &Path,
    generation: &str,
    current: Option<&str>,
) -> Result<(File, File), ControlPlaneError> {
    let starting = start_gate::start(root)?;
    let lock = generation_lock::acquire(root, generation)?;
    let now = read_descriptor(&root.join("control-plane.json"))?;
    if now.map(|descriptor| descriptor.generation).as_deref() != current {
        return Err(ControlPlaneError::Invalid(
            "control-plane descriptor generation conflicts",
        ));
    }
    Ok((starting, lock))
}

pub fn prepare_with_agent_conversation_runtimes(
    options: ServeOptions,
    agent_conversation_runtimes: Arc<agent_conversation_api::AgentConversationRuntimeRegistry>,
) -> ServiceFuture<PreparedControlPlane> {
    Box::pin(prepare_control_plane(
        options,
        agent_conversation_runtimes,
        StartSteps::begin(),
    ))
}

async fn prepare_control_plane(
    options: ServeOptions,
    agent_conversation_runtimes: Arc<agent_conversation_api::AgentConversationRuntimeRegistry>,
    start: StartSteps,
) -> Result<PreparedControlPlane, ControlPlaneError> {
    start.enter(StartStep::PrepareFolder);
    launch_umask::keep_own_files_private();
    let projects_catalog_path = options.home.join("backend-projects.json");
    let backend_root = ensure_backend_root(&options.home)?;
    let root = backend_root.durable().to_path_buf();
    let descriptor_path = root.join("control-plane.json");
    let current_descriptor = read_descriptor(&descriptor_path)?;
    start.enter(StartStep::HashPrograms);
    let hmux_identity = resolve_hmux_toolchain_identity(
        &options.hmux_bin,
        &options.hmux_runtime_bin,
        &options.hmux_discovery_root,
    )?;
    let launch_executable = match options.launch_executable.as_deref() {
        Some(executable) => executable.to_path_buf(),
        None => std::env::current_exe()?,
    };
    let control_plane_identity = resolve_control_plane_executable_identity(&launch_executable)?;
    start.enter(StartStep::TakeGeneration);
    let control_plane_executable = control_plane_identity.executable_path.clone();
    let database_path = root.join("application-state.sqlite3");
    let generation = match current_descriptor.as_ref() {
        Some(_) => match options.expected_generation {
            Some(generation) if valid_generation(&generation) => generation,
            Some(_) => {
                return Err(ControlPlaneError::Invalid("expected generation is invalid"));
            }
            None => {
                return Err(ControlPlaneError::Invalid(
                    "an existing control plane requires an expected generation",
                ));
            }
        },
        None => match options.expected_generation {
            Some(generation) if valid_generation(&generation) => generation,
            Some(_) => {
                return Err(ControlPlaneError::Invalid("expected generation is invalid"));
            }
            None => random_generation()?,
        },
    };
    let activation_source = options.activation_source_generation.as_deref();
    let invalid_activation =
        activation_source.is_some_and(|source| !valid_generation(source) || source == generation);
    let invalid_transition = match current_descriptor.as_ref() {
        None => options.staged || activation_source.is_some(),
        Some(current) if options.staged => {
            activation_source != Some(current.generation.as_str())
                || generation == current.generation
        }
        // The generation lock below refuses a running owner, so this restart
        // compares the recorded installation without its mount device numbers.
        Some(current) => {
            generation != current.generation
                || current.schema_version != SERVICE_DESCRIPTOR_SCHEMA_VERSION
                || current.build_id.as_deref() != Some(control_plane_build_id())
                || activation_source != current.activation_source_generation.as_deref()
                || !descriptor_records_installation(
                    current,
                    &control_plane_identity,
                    &hmux_identity,
                )
        }
    };
    if invalid_activation || invalid_transition {
        return Err(ControlPlaneError::Invalid(
            "activation source generation is invalid",
        ));
    }
    if options.staged {
        let source = activation_source.ok_or(ControlPlaneError::Invalid(
            "activation source generation is invalid",
        ))?;
        let intent_directory = root.join("replacement-intents");
        assert_owner_directory(&intent_directory)?;
        assert_owner_regular_file(&intent_directory.join(format!("{source}.json")))?;
    }

    let (starting, generation_lock) = take_generation(
        &root,
        &generation,
        current_descriptor
            .as_ref()
            .map(|current| current.generation.as_str()),
    )?;
    // It serves again, so how an earlier process of it was ended is no longer
    // what makes way for the next backend.
    previous_backend::forget_ended(&root, &generation);
    let descriptor_target = if options.staged {
        DescriptorTarget::Staged(candidate_descriptor_path(&root, &generation))
    } else {
        DescriptorTarget::Canonical {
            root: root.clone(),
            expected_generation: current_descriptor
                .as_ref()
                .map(|descriptor| descriptor.generation.clone()),
        }
    };
    let socket = BoundSocket::bind(backend_root.socket_to_serve(&generation)?)?;
    // The backend a staged one replaces is proven now, while every client
    // still reaches it at the socket of its generation: the only process the
    // new one takes its agents' Hosts from (#2843).
    let replaced = match current_descriptor.as_ref().filter(|_| options.staged) {
        Some(current) => {
            start.enter(StartStep::IdentifyPrevious);
            if backend_root.may_serve_at(
                current.schema_version,
                &current.generation,
                &current.socket_path,
            ) {
                let own = &control_plane_identity.executable_path;
                replacement::handover::prove(&current.socket_path, current, own).await
            } else {
                None
            }
        }
        None => None,
    };
    start.enter(StartStep::InspectStore);
    drop(owner_store_file(&database_path)?);
    let store = Arc::new(
        SqliteDomainStore::open_observed(&database_path, &|step| start.store_opens(step))
            .await
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?,
    );
    start.enter(StartStep::PrepareChats);
    assert_owner_regular_file(&database_path)?;
    let descriptor = ServiceDescriptor {
        schema_version: SERVICE_DESCRIPTOR_SCHEMA_VERSION,
        backend_id: BACKEND_ID.into(),
        build_id: Some(control_plane_build_id().into()),
        generation,
        activation_source_generation: options.activation_source_generation.clone(),
        socket_path: socket.path().to_path_buf(),
        database_path: database_path.clone(),
        control_plane_identity: Some(control_plane_identity),
        hmux_executable_path: Some(hmux_identity.executable_path.clone()),
        hmux_executable_device: Some(hmux_identity.executable_device.clone()),
        hmux_executable_inode: Some(hmux_identity.executable_inode.clone()),
        hmux_executable_size: Some(hmux_identity.executable_size.clone()),
        hmux_executable_modified: Some(hmux_identity.executable_modified.clone()),
        hmux_executable_sha256: Some(hmux_identity.executable_sha256.clone()),
        hmux_runtime_executable_path: Some(hmux_identity.runtime_executable_path.clone()),
        hmux_runtime_executable_device: Some(hmux_identity.runtime_executable_device.clone()),
        hmux_runtime_executable_inode: Some(hmux_identity.runtime_executable_inode.clone()),
        hmux_runtime_executable_size: Some(hmux_identity.runtime_executable_size.clone()),
        hmux_runtime_executable_modified: Some(hmux_identity.runtime_executable_modified.clone()),
        hmux_runtime_executable_sha256: Some(hmux_identity.runtime_executable_sha256.clone()),
        hmux_discovery_root: Some(hmux_identity.discovery_root.clone()),
        hmux_discovery_device: Some(hmux_identity.discovery_device.clone()),
        hmux_discovery_inode: Some(hmux_identity.discovery_inode.clone()),
        process_id: std::process::id(),
        observed_at_ms: now_ms()?,
    };
    let agent_conversation_service = Arc::new(
        agent_conversation::AgentConversationService::new(Arc::clone(&store))
            .with_backend_home(options.home.clone()),
    );
    let platform_home = std::env::var_os(crate::person_home::VARIABLE)
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    let credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_platform_home(
            options.home.clone(),
            platform_home,
            Arc::clone(&store),
        ),
    );
    let launcher = workflow_launch::HmuxWorkflowSessionLauncher::new(
        hmux_identity.runtime_executable_path.clone(),
        hmux_identity.discovery_root.clone(),
    );
    let claude_runtime = match options.claude_structured_runtime.as_ref() {
        Some(runtime) => Some(
            structured_provider_composition::prepare_claude_structured_runtime(
                structured_provider_composition::ClaudeStructuredRuntimePreparation {
                    options: runtime,
                    backend_root: &backend_root,
                    descriptor: &descriptor,
                    hmux_identity: &hmux_identity,
                    started_hosts: Arc::clone(launcher.started_hosts()),
                    credential_profiles: Arc::clone(&credential_profiles),
                    store: Arc::clone(&store),
                    conversation_service: Arc::clone(&agent_conversation_service),
                    runtime_registry: Arc::clone(&agent_conversation_runtimes),
                },
            )?,
        ),
        None => None,
    };
    let managed_runtimes = {
        let mut runtimes = Vec::new();
        for provider in [
            managed_structured_runtime::ManagedProviderKind::Codex,
            managed_structured_runtime::ManagedProviderKind::OpenCode,
            managed_structured_runtime::ManagedProviderKind::Pi,
            managed_structured_runtime::ManagedProviderKind::Antigravity,
        ] {
            let runtime = structured_provider_composition::prepare_managed_structured_runtime(
                structured_provider_composition::ManagedStructuredRuntimePreparation {
                    provider,
                    backend_root: &backend_root,
                    descriptor: &descriptor,
                    provider_launcher_executable: &launch_executable,
                    hmux_identity: &hmux_identity,
                    started_hosts: Arc::clone(launcher.started_hosts()),
                    credential_profiles: Arc::clone(&credential_profiles),
                    store: Arc::clone(&store),
                    conversation_service: Arc::clone(&agent_conversation_service),
                    runtime_registry: Arc::clone(&agent_conversation_runtimes),
                },
            )?;
            runtimes.push((provider, runtime));
        }
        runtimes
    };
    let agent_conversations = Arc::new(agent_conversation_api::AgentConversationApi::new(
        agent_conversation_service,
        Arc::clone(&agent_conversation_runtimes),
    ));
    let structured_runtimes = {
        let mut registry =
            structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
        if let Some(runtime) = claude_runtime {
            registry
                .register(
                    ProviderIdV1::new("claude").expect("static provider ID is valid"),
                    runtime as Arc<dyn structured_provider_runtime::StructuredProviderRuntime>,
                )
                .expect("bundled structured provider IDs are unique");
        }
        for (provider, runtime) in managed_runtimes {
            registry
                .register(
                    ProviderIdV1::new(provider.id()).expect("static provider ID is valid"),
                    runtime as Arc<dyn structured_provider_runtime::StructuredProviderRuntime>,
                )
                .expect("bundled structured provider IDs are unique");
        }
        Arc::new(registry)
    };
    // On a host without a Dure app, the backend publishes the providers'
    // terminal integrations itself. Chat Runs and every route work without
    // them; `dure doctor` names the check a failed publication leaves unmet
    // for Claude and Codex, the backend's log names a provider it left out,
    // and that provider's refused start names the file.
    start.enter(StartStep::ProviderIntegrations);
    let mut left_out = provider_extension::LeftOutProviders::new();
    match provider_extension::publish_backend_integrations(
        &options.home,
        &control_plane_executable,
        &hmux_identity.runtime_executable_path,
        &mut left_out,
    ) {
        Ok(provider_extension::BackendIntegration::Unavailable(requirement)) => {
            crate::backend_log::record_once_open(crate::backend_log::event::integrations_kept(
                crate::backend_log::event::Reason::of(requirement.as_str()),
            ));
        }
        Ok(_) => {}
        Err(error) => {
            use crate::backend_log::event::{LeftOut, SystemRefusal as _, provider_left_out};
            crate::backend_log::record_once_open(provider_left_out(
                LeftOut::All,
                error.system_code(),
            ));
        }
    }
    start.enter(StartStep::AssembleServices);
    let agent_providers = Arc::new(provider_extension::local_agent_provider_registry(
        &options.home,
        Arc::clone(&structured_runtimes) as Arc<dyn provider_extension::StructuredSessionSource>,
    ));
    let profile_dialing = crate::client_link::profile_dialing(&hmux_identity.executable_path);
    // Before any answer can come in.
    crate::phone_hub::answer_files::started_at_ms();
    let state = Arc::new(ServiceState {
        scope_id: crate::backend_scope::load_or_create(backend_root.durable())?,
        // Whose own Claude login the usage check reads, and the `HOME` it
        // reads and renews every account with.
        account_usage: crate::account_usage::AccountUsage::new(
            &options.home,
            options.person_home.clone(),
        ),
        browser: crate::browser_service::BrowserService::new(
            backend_root.clone(),
            &descriptor.generation,
            &options.home,
        ),
        mail: Default::default(),
        server_apps: Default::default(),
        phone_hub: crate::phone_hub::PhoneHubService::new(
            &options.home,
            hmux_identity.clone(),
            dure_agent_transcripts::TranscriptLocations::from_environment(),
            dure_phone_hub::push::PushService::of_dure_home(&options.home),
            backend_root,
            &descriptor.generation,
        ),
        descriptor,
        canonical_descriptor_path: descriptor_path,
        agent_providers: Arc::clone(&agent_providers),
        provider_runtime_integrations: provider_extension::local_provider_runtime_integrations(
            &options.home,
            left_out,
        ),
        runtime_adapters: Arc::new(runtime_extension::local_hmux_runtime_registry(
            hmux_identity.clone(),
        )),
        credential_aware_workflow_launcher: Arc::new(launcher),
        workflow_prompt_deliverer: Arc::new(workflow_launch::HmuxWorkflowPromptDeliverer::new(
            hmux_identity.discovery_root.clone(),
            agent_providers,
        )),
        typed_messages: crate::agent_inbox::TypedMessages::default(),
        first_prompts: crate::first_prompt::FirstPrompts::default(),
        workflow_prompt_activity_observer: Arc::new(
            workflow_launch::HmuxWorkflowPromptActivityObserver::new(
                hmux_identity.discovery_root.clone(),
            ),
        ),
        workspace_acquirer: Arc::new(workspace_git::GitWorkspaceAcquirer::with_creation_owners(
            store.clone(),
        )),
        pull_requests: crate::pull_requests::PullRequestService::on_path(),
        hmux_identity,
        projects_catalog_path,
        home: options.home.clone(),
        consent_asking: crate::client_link::ConsentAsking::of_this_platform(),
        consent_keys: crate::client_link::ConsentKeys::of_this_build(&root),
        client_links: Arc::new(crate::client_link::Links::new(
            crate::client_link::LinkTiming::STANDARD,
            crate::client_link::Rates::STANDARD,
        )),
        remote_outboxes: Arc::new(crate::client_link::SshOutboxes {
            config: profile_dialing.clone(),
        }),
        remote_inboxes: Arc::new(crate::client_link::SshInboxes {
            config: profile_dialing,
        }),
        agent_mutes: crate::agent_mute::AgentMutes::new(Arc::clone(&store)),
        agent_unfinished: crate::agent_unfinished::AgentUnfinished::new(),
        folder_questions: Default::default(),
        store,
        credential_profiles,
        structured_runtimes,
        agent_conversation_runtimes,
        agent_conversations,
        agent_operations: agent_operation_lock::AgentOperationLocks::default(),
        agent_start_names: tokio::sync::Mutex::new(()),
        cloud_tasks: Default::default(),
        provider_suggestions: Default::default(),
        schedule_review: Default::default(),
        start_queue: Default::default(),
        resume_choices: Default::default(),
        agent_directory_root: std::env::var_os(crate::person_home::VARIABLE)
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or(ControlPlaneError::Invalid(
                "the execution home is unavailable",
            ))?
            .join("Dure")
            .join("Agents"),
        run_links: Default::default(),
        child_hosts: Default::default(),
        child_result_retries: Default::default(),
        wake_watch: Default::default(),
        at_rest: Default::default(),
        agent_runtime_changes: crate::agent_runtime_changes::topic(),
        agent_manager_changes: crate::agent_manager::changes_topic(),
        agent_read_changes: crate::agent_read::changes_topic(),
        client_outbox: crate::client_outbox::OutboxRuntime::default(),
        agent_runtime_recovery_wake: Notify::new(),
        native_recovery_watches: Default::default(),
        host_absences: Default::default(),
        native_limits: Default::default(),
        other_resets: Default::default(),
        left_work: Default::default(),
        turn_models: Default::default(),
        compactions: Default::default(),
        limit_moves: Default::default(),
        held_wakes: Default::default(),
        stable_runtime_requests: Default::default(),
        rehost_watches: Default::default(),
        managed_rehost_recovery_wake: Notify::new(),
        goal_wakeup: Notify::new(),
        runtime_idle: idle::IdleRuntime::from_environment(),
        project_catalog_lock: Mutex::new(()),
        workflow_lock: Mutex::new(()),
        agent_manager_lock: tokio::sync::RwLock::new(()),
        request_slots: Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS)),
        // One that was frozen finds every request that waited at once, and only
        // the last still has someone to hear the answer.
        stop_slots: Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS)),
        subscription_slots: Arc::new(Semaphore::new(MAX_ACTIVE_SUBSCRIPTIONS)),
        turn_slots: Arc::new(Semaphore::new(MAX_ACTIVE_TURNS)),
        connection_slots: Arc::new(Semaphore::new(MAX_ACTIVE_CONNECTIONS)),
        heavy_turns: Arc::new(crate::heavy_turn::HeavyTurns::load(&root)),
        storage_inspection: Default::default(),
        replacement: replacement::Replacement::of(replaced),
        stop_patience: crate::managed_stop::OUTCOME_TIMEOUT,
        shutdown: Notify::new(),
    });

    Ok(PreparedControlPlane {
        runtime: ControlPlaneRuntime {
            socket,
            state,
            _generation_lock: generation_lock,
        },
        descriptor_target,
        starting,
        start,
    })
}

fn background_loops(state: &Arc<ServiceState>) -> JoinSet<()> {
    let mut tasks = JoinSet::new();
    macro_rules! start {
        ($name:ident, $run:path) => {{
            let state = Arc::clone(state);
            tasks.spawn(supervise(BackgroundLoop::$name, async move || {
                $run(Arc::clone(&state)).await
            }));
        }};
    }
    start!(DispatchDeadlines, crate::dispatch_deadlines::run_loop);
    start!(InteractionWake, crate::interaction_wake::retry_loop);
    start!(AgentRuntimeAtRest, crate::agent_runtime_at_rest::run_loop);
    start!(AgentCompaction, crate::agent_compaction::run_loop);
    start!(ChildResultDelivery, crate::child_result_delivery::run_loop);
    start!(StorageWarning, crate::storage_warning::run_loop);
    start!(FirstPrompt, crate::first_prompt::run_loop);
    start!(PullRequests, crate::pull_requests::run_loop);
    start!(PullRequestFollow, crate::pull_requests::follow::run_loop);
    start!(PullRequestReview, crate::pull_requests::review::run_loop);
    start!(AgentLifecycle, crate::agent_lifecycle::run_loop);
    start!(Schedules, schedule_runtime::run_loop);
    start!(AgentStartQueue, crate::agent_start_queue::run_loop);
    start!(ScheduleLifecycle, schedule_runtime::lifecycle::run_loop);
    start!(WorkflowGraph, crate::workflow_graph::runtime::run_loop);
    start!(AgentRuntimeRecovery, agent_runtime_recovery::run);
    start!(ManagedRehostRecovery, crate::managed_rehost_recovery::run);
    start!(Idle, idle::run);
    start!(ClientLinks, crate::client_link::keep_links);
    start!(WorktreeTrust, prune_worktree_trust_hourly);
    start!(ChatContinuation, agent_conversation::continuation::run);
    tasks
}

/// Keep the loop and its wait in the same task so shutdown cancels either.
/// Only a panic retries. A normal return ends the task.
async fn supervise(task: BackgroundLoop, mut run: impl AsyncFnMut()) {
    use futures_util::FutureExt;
    use std::panic::AssertUnwindSafe;

    const FIRST: Duration = Duration::from_secs(1);
    const MAX: Duration = Duration::from_secs(60);
    let mut delay = FIRST;
    loop {
        let started = tokio::time::Instant::now();
        if AssertUnwindSafe(run()).catch_unwind().await.is_ok() {
            return;
        }
        if started.elapsed() >= MAX {
            delay = FIRST;
        }
        crate::backend_log::record(crate::backend_log::event::background_loop_panicked(
            task, delay,
        ));
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(MAX);
    }
}

/// Takes back the trust of worktrees removed outside Dure, and what the person
/// took back in agy, at the backend's start and hourly.
async fn prune_worktree_trust_hourly(state: Arc<ServiceState>) {
    let mut hourly = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
    hourly.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        hourly.tick().await;
        state.credential_profiles.prune_worktree_trust().await;
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_panicked_loop_restarts_and_stops_with_the_backend() {
        for stop_during_backoff in [true, false] {
            let mut tasks = JoinSet::new();
            let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
            let mut first = true;
            tasks.spawn(supervise(BackgroundLoop::PullRequests, async move || {
                started.send(()).unwrap();
                assert!(!std::mem::take(&mut first), "first attempt failed");
                std::future::pending::<()>().await;
            }));
            starts.recv().await.unwrap();
            if !stop_during_backoff {
                starts.recv().await.expect("loop did not restart");
            }
            tasks.shutdown().await;
            assert_eq!(starts.recv().await, None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retries_back_off_to_a_minute_and_reset_after_a_healthy_minute() {
        let mut waits = Vec::new();
        let mut since = tokio::time::Instant::now();
        supervise(BackgroundLoop::Schedules, async || {
            waits.push(since.elapsed().as_secs());
            if waits.len() == 8 {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            since = tokio::time::Instant::now();
            assert!(waits.len() >= 9, "retry");
        })
        .await;
        assert_eq!(waits, [0, 1, 2, 4, 8, 16, 32, 60, 1]);
    }

    fn descriptor(
        root: &Path,
        generation: &str,
        activation_source_generation: Option<&str>,
        process_id: u32,
    ) -> ServiceDescriptor {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": SERVICE_DESCRIPTOR_SCHEMA_VERSION,
            "backendId": BACKEND_ID,
            "buildId": "dure-control-plane/v1-test",
            "generation": generation,
            "activationSourceGeneration": activation_source_generation,
            "socketPath": crate::backend_runtime_root::from_durable(root)
                .unwrap()
                .socket_to_serve(generation)
                .unwrap(),
            "databasePath": root.join("application-state.sqlite3"),
            "controlPlaneIdentity": {
                "executablePath": root.join("control-plane"),
                "executableDevice": "1",
                "executableInode": "2",
                "executableSize": "3",
                "executableModified": "4:5",
                "executableSha256": "a".repeat(64)
            },
            "hmuxExecutablePath": root.join("hmux"),
            "hmuxExecutableDevice": "6",
            "hmuxExecutableInode": "7",
            "hmuxExecutableSize": "8",
            "hmuxExecutableModified": "9:10",
            "hmuxExecutableSha256": "b".repeat(64),
            "hmuxRuntimeExecutablePath": root.join("hmux-runtime"),
            "hmuxRuntimeExecutableDevice": "11",
            "hmuxRuntimeExecutableInode": "12",
            "hmuxRuntimeExecutableSize": "13",
            "hmuxRuntimeExecutableModified": "14:15",
            "hmuxRuntimeExecutableSha256": "c".repeat(64),
            "hmuxDiscoveryRoot": root.join("hmux-discovery"),
            "hmuxDiscoveryDevice": "16",
            "hmuxDiscoveryInode": "17",
            "processId": process_id,
            "observedAtMs": i64::from(process_id)
        }))
        .unwrap()
    }

    fn write_replacement_intent(
        root: &Path,
        source: &ServiceDescriptor,
        target: &ServiceDescriptor,
    ) {
        let directory = root.join("replacement-intents");
        dure_private_files::create_private_folders(&directory).unwrap();
        let path = directory.join(format!("{}.json", source.generation));
        crate::private_record::write(
            &path,
            &serde_json::json!({
                "schemaVersion": 1,
                "kind": "dure.local_backend_replacement_intent",
                "source": {
                    "generation": source.generation,
                    "buildId": source.build_id,
                    "hmuxIdentity": descriptor_hmux_identity(source)
                },
                "target": {
                    "generation": target.generation,
                    "buildId": target.build_id,
                    "controlPlaneIdentity": target.control_plane_identity,
                    "hmuxIdentity": descriptor_hmux_identity(target).unwrap()
                },
                "createdAtMs": 1
            }),
        )
        .unwrap();
    }

    #[test]
    fn descriptor_transition_lock_covers_the_transition_closure() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first_root = root.clone();
        let first = std::thread::spawn(move || {
            with_descriptor_transition(&first_root, |_| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();

        let (second_tx, second_rx) = std::sync::mpsc::channel();
        let second = std::thread::spawn(move || {
            with_descriptor_transition(&root, |_| {
                second_tx.send(()).unwrap();
                Ok(())
            })
            .unwrap();
        });
        assert_eq!(
            second_rx.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        release_tx.send(()).unwrap();
        second_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
        first.join().unwrap();
        second.join().unwrap();
    }

    // A newer backend may take the place of one that still waits. It then waits
    // for both, so that no two ever change the same store.
    #[test]
    fn a_backend_waits_for_the_one_it_replaced_and_for_those_that_one_waited_for() {
        // Of the first one, an older CLI dropped the intent of one that only
        // hung, or a switch by an older release kept no descriptor, or both.
        for (intent, kept) in [(false, true), (true, false), (false, false)] {
            waits_for_both(intent, kept);
        }
    }

    fn waits_for_both(intent: bool, kept: bool) {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let canonical_path = root.join("control-plane.json");
        let generations = ["a", "b", "c"].map(|name| format!("local-v1-{}", name.repeat(32)));
        let [first, second, third] = generations.each_ref().map(String::as_str);
        let switch = |current: &ServiceDescriptor, next: &ServiceDescriptor| {
            write_descriptor(&candidate_descriptor_path(&root, &next.generation), next).unwrap();
            write_replacement_intent(&root, current, next);
            activate_staged(ActivateStagedOptions {
                home: home.path().into(),
                source_generation: current.generation.clone(),
                target_generation: next.generation.clone(),
                require_source_stopped: false,
            })
            .unwrap();
        };
        let a = descriptor(&root, first, None, 1);
        let b = descriptor(&root, second, Some(first), 2);
        let c = descriptor(&root, third, Some(second), 3);
        write_descriptor(&canonical_path, &a).unwrap();
        let a_runs = generation_lock::acquire(&root, first).unwrap();
        let b_runs = generation_lock::acquire(&root, second).unwrap();
        switch(&a, &b);
        assert_eq!(replacement::waits_for(&root, &b).as_deref(), Some(first));
        if !intent {
            fs::remove_file(root.join(format!("replacement-intents/{first}.json"))).unwrap();
        }
        if !kept {
            fs::remove_file(replacement::kept_descriptor_path(&root, first)).unwrap();
        }
        switch(&b, &c);

        // A test that starts a process now holds a lock on for a moment.
        let until = |expected: Option<&str>| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while replacement::waits_for(&root, &c).as_deref() != expected {
                assert!(std::time::Instant::now() < deadline, "{expected:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        until(Some(second));
        drop(b_runs);
        until(Some(first));
        // While C checks that B stopped, end-previous must still find A.
        let checking_b = generation_lock::hold_stopped(&root, second)
            .unwrap()
            .expect("B left its generation lock");
        assert_eq!(
            previous_backend::waits_for(&root).unwrap(),
            Some((first.to_owned(), kept.then_some(a)))
        );
        drop(checking_b);
        // The lock decides: B's intent is still there.
        drop(a_runs);
        until(None);
        let mut gone = replacement::forget(&root, &c);
        gone.sort_unstable();
        assert_eq!(gone, [first, second]);
        for generation in [first, second] {
            assert!(!replacement::has_intent(&root, generation));
            assert!(replacement::kept_descriptor(&root, generation).is_none());
        }
    }

    // One that still works on what it took on refuses, and can be slow to.
    #[tokio::test]
    async fn a_refused_stop_is_no_end_and_a_broken_intent_is_mended_for_it() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let generations = ["a", "b"].map(|name| format!("local-v1-{}", name.repeat(32)));
        let [source, own] = generations.each_ref().map(String::as_str);
        let a = descriptor(&root, source, None, 1);
        let b = descriptor(&root, own, Some(source), 2);
        write_descriptor(&replacement::kept_descriptor_path(&root, source), &a).unwrap();
        write_replacement_intent(&root, &a, &b);
        let intent = root.join(format!("replacement-intents/{source}.json"));
        fs::write(&intent, b"{").unwrap();
        let _a_runs = generation_lock::acquire(&root, source).unwrap();
        let listener =
            dure_backend_client::local_stream::LocalListener::bind(&a.socket_path).unwrap();
        let old = tokio::spawn(async move {
            let mut stream = crate::fixture_stream::accepted(&listener).await;
            let mut request = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut request)
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(3_500)).await;
            let refusal = serde_json::json!({ "error": { "code": "backend_busy" } });
            stream
                .write_all(refusal.to_string().as_bytes())
                .await
                .unwrap();
            serde_json::from_str::<serde_json::Value>(&request).unwrap()
        });

        let (refusal, carried) = replacement::ask_to_stop(&b, &root, source, None).await;
        assert_eq!(refusal.as_deref(), Some("backend_busy"));
        assert!(carried.is_empty());
        let asked = old.await.unwrap();
        assert_eq!(asked["operation"], "backend.shutdown");
        assert_eq!(asked["body"]["target"]["generation"], own);
        let mended = crate::read_replacement_intent(&root, source).ok().unwrap();
        assert_eq!(mended.target.generation, own);
        assert_eq!(replacement::waits_for(&root, &b).as_deref(), Some(source));
    }

    #[test]
    fn a_staged_backend_ends_only_once_nothing_can_switch_to_it_any_more() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let canonical_path = root.join("control-plane.json");
        let generations = ["a", "b", "c"].map(|name| format!("local-v1-{}", name.repeat(32)));
        let [source, own, newer] = generations.each_ref().map(String::as_str);
        let a = descriptor(&root, source, None, 1);
        let b = descriptor(&root, own, Some(source), 2);
        let c = descriptor(&root, newer, Some(source), 3);
        let candidate = candidate_descriptor_path(&root, own);
        write_descriptor(&canonical_path, &a).unwrap();
        let staged = || write_descriptor(&candidate, &b).unwrap();
        let ends = |late| replacement::ends_unused(&root, source, &b, late);

        staged();
        write_replacement_intent(&root, &a, &b);
        assert_eq!(ends(false), None);
        assert!(candidate.exists());
        let late = ends(true).unwrap();
        assert!(late.contains("nothing switched to it"), "{late}");
        assert!(!candidate.exists());

        // The intent is another one's now, but a switch to this one is under
        // way: it read the intent before.
        staged();
        write_replacement_intent(&root, &a, &c);
        let switching = with_descriptor_transition(&root, |_| Ok(ends(true))).unwrap();
        assert_eq!(switching, None);
        assert!(candidate.exists());
        let overtaken = format!("{newer} overtook it");
        assert_eq!(ends(false), Some(overtaken.clone()));
        assert!(!candidate.exists());

        // In its place it stays, however late, until another one is there.
        write_descriptor(&canonical_path, &b).unwrap();
        assert_eq!(ends(true), None);
        // Not when what is there is an earlier process of its generation, which
        // ended just before the switch to it (#3831).
        write_descriptor(&canonical_path, &descriptor(&root, own, Some(source), 4)).unwrap();
        let switched = "an earlier process of it was switched to".to_owned();
        assert_eq!(ends(false), Some(switched));
        write_descriptor(&canonical_path, &c).unwrap();
        assert_eq!(ends(false), Some(overtaken));
    }

    // One from before the generation locks left no lock file.
    #[test]
    fn without_a_lock_file_the_intent_says_whether_the_replaced_backend_is_gone() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let generations = ["a", "b"].map(|name| format!("local-v1-{}", name.repeat(32)));
        let a = descriptor(&root, &generations[0], None, 1);
        let b = descriptor(&root, &generations[1], Some(&generations[0]), 2);
        assert!(replacement::waits_for(&root, &b).is_none());
        write_replacement_intent(&root, &a, &b);
        assert_eq!(
            replacement::waits_for(&root, &b).as_deref(),
            Some(a.generation.as_str())
        );
    }

    #[test]
    fn staged_activation_requires_the_current_exact_intent() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let canonical_path = root.join("control-plane.json");
        let source_generation = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let target_generation = "local-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let stale_generation = "local-v1-cccccccccccccccccccccccccccccccc";
        let source = descriptor(&root, source_generation, None, 1);
        let target = descriptor(&root, target_generation, Some(source_generation), 2);
        let stale_target = descriptor(&root, stale_generation, Some(source_generation), 3);
        write_descriptor(&canonical_path, &source).unwrap();
        write_descriptor(
            &candidate_descriptor_path(&root, target_generation),
            &target,
        )
        .unwrap();
        write_replacement_intent(&root, &source, &stale_target);

        let options = ActivateStagedOptions {
            home: home.path().into(),
            source_generation: source_generation.into(),
            target_generation: target_generation.into(),
            require_source_stopped: false,
        };
        assert!(activate_staged(options.clone()).is_err());
        assert_eq!(
            read_descriptor(&canonical_path).unwrap(),
            Some(source.clone())
        );
        write_replacement_intent(&root, &source, &target);
        activate_staged(options.clone()).unwrap();
        activate_staged(options).unwrap();
        assert_eq!(read_descriptor(&canonical_path).unwrap(), Some(target));
    }

    #[test]
    fn staged_activation_over_a_source_that_did_not_answer_waits_until_it_stopped() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let canonical_path = root.join("control-plane.json");
        let source_generation = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let target_generation = "local-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let source = descriptor(&root, source_generation, None, 1);
        let target = descriptor(&root, target_generation, Some(source_generation), 2);
        write_descriptor(&canonical_path, &source).unwrap();
        write_descriptor(
            &candidate_descriptor_path(&root, target_generation),
            &target,
        )
        .unwrap();
        write_replacement_intent(&root, &source, &target);
        let options = ActivateStagedOptions {
            home: home.path().into(),
            source_generation: source_generation.into(),
            target_generation: target_generation.into(),
            require_source_stopped: true,
        };

        let source_process = generation_lock::acquire(&root, source_generation).unwrap();
        assert!(matches!(
            activate_staged(options.clone()),
            Err(ControlPlaneError::GenerationRunning)
        ));
        assert_eq!(
            read_descriptor(&canonical_path).unwrap(),
            Some(source.clone())
        );
        assert_eq!(
            read_descriptor(&candidate_descriptor_path(&root, target_generation)).unwrap(),
            Some(target.clone())
        );

        drop(source_process);
        // A child forked by another test can still hold the source lock
        // when activation tries to take it again.
        crate::await_generation_stopped(crate::AwaitGenerationStoppedOptions {
            home: options.home.clone(),
            generation: options.source_generation.clone(),
            timeout: Duration::from_secs(10),
        })
        .unwrap();
        activate_staged(options).unwrap();
        assert_eq!(read_descriptor(&canonical_path).unwrap(), Some(target));
        assert!(generation_lock::released(&root, source_generation));
    }

    // The app's helper made the file with the umask's mode on a host whose
    // backend came later (#4085).
    #[cfg(unix)]
    #[test]
    fn a_store_file_of_this_account_becomes_owner_only_and_others_are_refused() {
        let home = tempfile::tempdir().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let store = home.path().join("application-state.sqlite3");
        fs::write(&store, b"kept").unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();
        owner_store_file(&store).unwrap();
        assert_eq!(mode(&store), 0o600);
        assert_eq!(fs::read(&store).unwrap(), b"kept");

        let created = home.path().join("created");
        owner_store_file(&created).unwrap();
        assert_eq!(mode(&created), 0o600);

        let target = home.path().join("target");
        fs::write(&target, b"").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        let link = home.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let refused = owner_store_file(&link).unwrap_err().to_string();
        assert!(refused.contains("is a link"), "{refused}");
        assert_eq!(mode(&target), 0o644);

        let socket = home.path().join("socket");
        let _socket = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        owner_store_file(&socket).unwrap_err();
    }

    // A second start of a staged backend is still on its way when the first
    // one takes the place of its source and ends (#3831).
    #[test]
    fn a_start_decided_before_its_generation_was_switched_to_lets_go_of_the_lock() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let canonical_path = root.join("control-plane.json");
        let generations = ["a", "b"].map(|name| format!("local-v1-{}", name.repeat(32)));
        let [source, target] = generations.each_ref().map(String::as_str);
        write_descriptor(&canonical_path, &descriptor(&root, source, None, 1)).unwrap();
        let (_starting, first) = take_generation(&root, target, Some(source)).unwrap();
        assert!(matches!(
            take_generation(&root, target, Some(source)),
            Err(ControlPlaneError::GenerationRunning)
        ));

        let switched = descriptor(&root, target, Some(source), 2);
        write_descriptor(&canonical_path, &switched).unwrap();
        drop(first);
        // A process that another test starts may hold the freed lock on for a
        // moment, so only that answer is asked again.
        let deadline = Instant::now() + Duration::from_secs(10);
        let late = loop {
            match take_generation(&root, target, Some(source)) {
                Err(ControlPlaneError::GenerationRunning) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                late => break late,
            }
        };
        assert!(matches!(late, Err(ControlPlaneError::Invalid(_))));
        while !generation_lock::released(&root, target) {
            assert!(Instant::now() < deadline, "the late start keeps the lock");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn canonical_generation_transition_never_reverts_an_activated_target() {
        let home = tempfile::tempdir().unwrap();
        let backend_root = ensure_backend_root(home.path()).unwrap();
        let root = backend_root.durable().to_path_buf();
        let canonical_path = root.join("control-plane.json");
        let source_generation = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let target_generation = "local-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let source = descriptor(&root, source_generation, None, 1);
        let restarted_source = descriptor(&root, source_generation, None, 2);
        let target = descriptor(&root, target_generation, Some(source_generation), 3);
        let stale_restart = DescriptorTarget::Canonical {
            root: root.clone(),
            expected_generation: Some(source_generation.into()),
        };

        write_descriptor(&canonical_path, &source).unwrap();
        write_descriptor(
            &candidate_descriptor_path(&root, target_generation),
            &target,
        )
        .unwrap();
        write_replacement_intent(&root, &source, &target);
        activate_staged(ActivateStagedOptions {
            home: home.path().into(),
            source_generation: source_generation.into(),
            target_generation: target_generation.into(),
            require_source_stopped: false,
        })
        .unwrap();
        assert!(stale_restart.publish(&restarted_source).is_err());
        assert_eq!(
            read_descriptor(&canonical_path).unwrap(),
            Some(target.clone())
        );

        write_descriptor(&canonical_path, &source).unwrap();
        write_descriptor(
            &candidate_descriptor_path(&root, target_generation),
            &target,
        )
        .unwrap();
        stale_restart.publish(&restarted_source).unwrap();
        activate_staged(ActivateStagedOptions {
            home: home.path().into(),
            source_generation: source_generation.into(),
            target_generation: target_generation.into(),
            require_source_stopped: false,
        })
        .unwrap();
        assert_eq!(read_descriptor(&canonical_path).unwrap(), Some(target));
    }
}
