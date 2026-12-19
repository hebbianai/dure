use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

mod download;
mod lease;
use hebbian_bounded_process::person_launch;
use hmux_client::{ProcessDescriptor, exact_local_process_generation};
pub use lease::{
    ClaudeSdkHostLease, ClaudeSdkHostPredecessor, ClaudeSdkHostPredecessors,
    ClaudeSdkHostSupervisorError,
};
use lease::{HostLaunchLock, PublishedHost, process_is_live};
use sha2::{Digest, Sha256};

use crate::backend_log;
use crate::backend_log::event::{HelperEnd, HelperStage, SystemCode, chat_helper_gone};
use crate::structured_provider_runtime::StructuredProviderWaitV1;

const HOST_READY_TIMEOUT: Duration = Duration::from_secs(5);
const HOST_MARKER_MAX_BYTES: u64 = 64 * 1024;
/// The pinned SDK's manifest, where the host resolves the SDK from its
/// entrypoint's directory.
const SDK_MANIFEST: &str = "node_modules/@anthropic-ai/claude-agent-sdk/package.json";
const SDK_MANIFEST_MAX_BYTES: u64 = 64 * 1024;

pub struct ClaudeSdkHostSupervisorConfiguration {
    environment: Vec<(String, String)>,
    host_generation: String,
    /// The build this configuration launches. It names the lease the host is
    /// published under, so only the same build ever adopts that host.
    launch_identity: String,
    node: PathBuf,
    runtime_root: PathBuf,
    state_root: PathBuf,
    address_root: PathBuf,
    entrypoint: PathBuf,
}

impl fmt::Debug for ClaudeSdkHostSupervisorConfiguration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaudeSdkHostSupervisorConfiguration")
            .field(
                "environment_keys",
                &self
                    .environment
                    .iter()
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>(),
            )
            .field("host_generation", &self.host_generation)
            .field("launch_identity", &self.launch_identity)
            .field("node", &self.node)
            .field("runtime_root", &self.runtime_root)
            .field("state_root", &self.state_root)
            .field("address_root", &self.address_root)
            .field("entrypoint", &self.entrypoint)
            .finish()
    }
}

impl ClaudeSdkHostSupervisorConfiguration {
    pub fn new(
        node: impl Into<PathBuf>,
        entrypoint: impl Into<PathBuf>,
        state_root: impl Into<PathBuf>,
        runtime_root: impl Into<PathBuf>,
        host_generation: impl Into<String>,
        environment: Vec<(String, String)>,
    ) -> Result<Self, ClaudeSdkHostSupervisorError> {
        let state_root = state_root.into();
        let mut configuration = Self::new_with_address_root(
            node,
            entrypoint,
            state_root.clone(),
            state_root,
            runtime_root,
            host_generation,
            environment,
        )?;
        configuration.address_root = configuration.state_root.clone();
        Ok(configuration)
    }

    pub(crate) fn new_with_address_root(
        node: impl Into<PathBuf>,
        entrypoint: impl Into<PathBuf>,
        state_root: impl Into<PathBuf>,
        address_root: impl Into<PathBuf>,
        runtime_root: impl Into<PathBuf>,
        host_generation: impl Into<String>,
        environment: Vec<(String, String)>,
    ) -> Result<Self, ClaudeSdkHostSupervisorError> {
        let node = exact_regular_file(&node.into(), true, "node_invalid")?;
        let entrypoint = exact_regular_file(&entrypoint.into(), false, "entrypoint_invalid")?;
        let state_root = exact_owner_directory(&state_root.into(), "state_root_unsafe")?;
        let address_root = address_root.into();
        let runtime_root = exact_owner_directory(&runtime_root.into(), "runtime_root_unsafe")?;
        if state_root.to_str().is_none()
            || !address_root.is_absolute()
            || address_root.to_str().is_none()
        {
            return Err(ClaudeSdkHostSupervisorError::contract("state_root_unsafe"));
        }
        if runtime_root.to_str().is_none() {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "runtime_root_unsafe",
            ));
        }
        let host_generation = host_generation.into();
        if !safe_token(&host_generation) {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "host_generation_invalid",
            ));
        }
        let mut environment_keys = BTreeSet::new();
        if environment.iter().any(|(key, value)| {
            !environment_keys.insert(key)
                || key.is_empty()
                || !key.bytes().enumerate().all(|(index, byte)| {
                    byte == b'_'
                        || byte.is_ascii_alphanumeric() && (index > 0 || !byte.is_ascii_digit())
                })
                || value.contains('\0')
        }) {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "environment_invalid",
            ));
        }
        Ok(Self {
            environment,
            host_generation,
            launch_identity: launch_identity(&node, &entrypoint, &runtime_root),
            node,
            runtime_root,
            state_root,
            address_root,
            entrypoint,
        })
    }

    /// The Claude Code version this host provisions for every Chat turn: the
    /// pinned SDK's `claudeCodeVersion`. `None` when the manifest is unreadable.
    pub(crate) fn pinned_claude_code_version(&self) -> Option<String> {
        let manifest = read_json(
            &self.entrypoint.parent()?.join(SDK_MANIFEST),
            SDK_MANIFEST_MAX_BYTES,
        )?;
        manifest["claudeCodeVersion"].as_str().map(str::to_owned)
    }
}

fn read_json(path: &Path, max_bytes: u64) -> Option<serde_json::Value> {
    let file = fs::File::open(path).ok()?;
    serde_json::from_reader(std::io::Read::take(file, max_bytes)).ok()
}

/// Which build a host runs: the interpreter, the entrypoint, the runtime root
/// it provisions Claude Code into, and the driver manifest beside the
/// entrypoint, which pins the Claude Agent SDK. Installed bundles already
/// differ by path; the manifest also tells apart a pin changed in place.
fn launch_identity(node: &Path, entrypoint: &Path, runtime_root: &Path) -> String {
    let mut digest = Sha256::new();
    for path in [node, entrypoint, runtime_root] {
        digest.update(path.as_os_str().as_bytes());
        digest.update([0]);
    }
    if let Some(manifest) = entrypoint
        .parent()
        .and_then(|directory| fs::read(directory.join("package.json")).ok())
    {
        digest.update(manifest);
    }
    digest.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Debug)]
enum SupervisorState {
    Empty,
    Running {
        child: Option<Child>,
        process: ProcessDescriptor,
        lease: ClaudeSdkHostLease,
        _owner_lifetime: Option<ChildStdin>,
        runtime_directory: PathBuf,
    },
    Failed {
        observed_at: std::time::Instant,
        /// Why the last spawn died, replayed to every caller the cooldown
        /// absorbs. Without it only the first caller in each 10s window ever
        /// learned the cause and the rest got a bare `host_exited` — which is
        /// how a capability-boundary crash looked causeless for a day
        /// (2026-08-31).
        detail: Option<String>,
    },
}

/// A failed host spawn must not wedge every Claude conversation forever: the
/// old permanent Failed latch turned one bad spawn into a day-long global
/// chat outage (2026-08-31). The latch still absorbs spawn storms, but after
/// the cooldown the next caller attempts a fresh spawn.
const HOST_RESPAWN_COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub struct ClaudeSdkHostSupervisor {
    configuration: ClaudeSdkHostSupervisorConfiguration,
    launch_count: u32,
    state: SupervisorState,
    /// How long a failed spawn stays latched. Tests set it per case; a short
    /// test-only window made the latch race the scheduler on loaded runners.
    respawn_cooldown: Duration,
}

impl ClaudeSdkHostSupervisor {
    #[must_use]
    pub fn new(configuration: ClaudeSdkHostSupervisorConfiguration) -> Self {
        Self {
            configuration,
            launch_count: 0,
            state: SupervisorState::Empty,
            respawn_cooldown: HOST_RESPAWN_COOLDOWN,
        }
    }

    #[must_use]
    pub fn launch_count(&self) -> u32 {
        self.launch_count
    }

    #[must_use]
    pub fn is_started(&self) -> bool {
        matches!(self.state, SupervisorState::Running { .. })
    }

    pub fn ensure_started(&mut self) -> Result<ClaudeSdkHostLease, ClaudeSdkHostSupervisorError> {
        self.retire_observed_host()?;
        match &self.state {
            SupervisorState::Running { lease, .. } => return Ok(lease.clone()),
            SupervisorState::Failed {
                observed_at,
                detail,
            } => {
                if observed_at.elapsed() < self.respawn_cooldown {
                    // The reason stays `host_exited` — callers match on it to
                    // know they are inside the latch rather than looking at a
                    // fresh attempt. The detail says what actually died.
                    return Err(ClaudeSdkHostSupervisorError::contract("host_exited")
                        .with_detail(detail.clone()));
                }
                self.state = SupervisorState::Empty;
            }
            SupervisorState::Empty => {}
        }

        let launch_lock = HostLaunchLock::acquire(&self.configuration.state_root)?;
        let record = lease::record_name(&self.configuration.launch_identity);
        if let Some(published) = launch_lock.read(&record, &self.configuration.address_root)? {
            if published.live()? {
                let lease = published.lease();
                self.state = SupervisorState::Running {
                    child: None,
                    process: published.process,
                    lease: lease.clone(),
                    _owner_lifetime: None,
                    runtime_directory: published.runtime_directory,
                };
                return Ok(lease);
            }
            // What it left is in nobody's way when it can't be removed.
            let _ = drop_gone_host(&launch_lock, &record, &published);
        }

        let runtime_token = random_hex::<8>()?;
        let capability = random_hex::<32>()?;
        let runtime_directory = self
            .configuration
            .state_root
            .join(format!("ch.{runtime_token}"));
        // The host argv must name the capability file and the endpoint with one
        // lexical parent: the host's boundary check compares `path.dirname`
        // strings without resolving symlinks, so a durable-path capability next
        // to an aliased-address endpoint dies instantly with
        // capability_boundary_mismatch (2026-08-31: every Claude host spawn
        // failed this way after the address indirection landed, silently under
        // the then-discarded stderr). The address directory is an alias of the
        // state directory by construction, so the file is written once through
        // the durable path and read through the alias.
        let address_directory = self
            .configuration
            .address_root
            .join(format!("ch.{runtime_token}"));
        let endpoint = address_directory.join("host.sock");
        if endpoint.as_os_str().as_bytes().len() >= 100 {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "endpoint_path_too_long",
            ));
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&runtime_directory)
            .map_err(|_| {
                ClaudeSdkHostSupervisorError::contract("runtime_directory_create_failed")
            })?;
        let capability_file = runtime_directory.join("host-capability");
        let capability_argument = address_directory.join("host-capability");
        if let Err(error) = write_owner_file(&capability_file, capability.as_bytes()) {
            let _ = cleanup_runtime_directory(&runtime_directory);
            return Err(error);
        }

        // Capture the host's stderr instead of discarding it: `Stdio::null()`
        // here turned two 2026-08-31 spawn-failure incidents into blind
        // debugging — `supervisor_host_exited` carried no cause at all. The
        // file lives in state_root (not the per-launch runtime directory) so
        // failure cleanup cannot delete the evidence, and is truncated per
        // spawn attempt so it always shows the latest failure.
        let stderr_log_path = self.configuration.state_root.join("host-stderr.log");
        keep_previous_stderr(
            &stderr_log_path,
            &self.configuration.state_root.join(PREVIOUS_STDERR_LOG),
        );
        let stderr_sink = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&stderr_log_path)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null());
        let mut command = Command::new(&self.configuration.node);
        // Before its own environment replaces the inherited one.
        person_launch::restore(&mut command);
        command
            .arg(&self.configuration.entrypoint)
            .args([
                "--capability-file",
                capability_argument.to_str().ok_or_else(|| {
                    ClaudeSdkHostSupervisorError::contract("runtime_path_invalid")
                })?,
                "--endpoint",
                endpoint.to_str().ok_or_else(|| {
                    ClaudeSdkHostSupervisorError::contract("runtime_path_invalid")
                })?,
                "--host-generation",
                &self.configuration.host_generation,
                "--owner-lifetime",
                "stdin",
                "--runtime-root",
                self.configuration.runtime_root.to_str().ok_or_else(|| {
                    ClaudeSdkHostSupervisorError::contract("runtime_path_invalid")
                })?,
                "--state-dir",
                runtime_directory.to_str().ok_or_else(|| {
                    ClaudeSdkHostSupervisorError::contract("runtime_path_invalid")
                })?,
            ])
            .current_dir(&self.configuration.state_root)
            .env_clear()
            .envs(self.configuration.environment.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(stderr_sink);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                cleanup_runtime_directory(&runtime_directory)?;
                return Err(ClaudeSdkHostSupervisorError::contract("host_spawn_failed"));
            }
        };
        let Some(owner_lifetime) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            cleanup_runtime_directory(&runtime_directory)?;
            return Err(ClaudeSdkHostSupervisorError::contract(
                "host_owner_lifetime_unavailable",
            ));
        };
        let process_id = child.id();
        if let Err(error) = wait_until_ready(
            &mut child,
            &endpoint,
            &capability_file,
            &runtime_directory.join("host.json"),
            &self.configuration.host_generation,
        ) {
            let ended = child.try_wait().ok().flatten();
            let (end, code) = ended.map_or((HelperEnd::NotReady, None), helper_end);
            backend_log::record(chat_helper_gone(HelperStage::Starting, end, code));
            let _ = child.kill();
            let _ = child.wait();
            let stderr_tail = read_stderr_tail(&stderr_log_path);
            // The stderr log is truncated by the next spawn, so the tail is
            // copied into the latch here — this is the only moment it exists.
            let latched_detail = Some(match &stderr_tail {
                Some(tail) => format!("{}: {tail}", error.reason()),
                None => error.reason().to_string(),
            });
            self.state = SupervisorState::Failed {
                observed_at: std::time::Instant::now(),
                detail: latched_detail,
            };
            cleanup_runtime_directory(&runtime_directory)?;
            if let Some(tail) = &stderr_tail {
                eprintln!(
                    "dure_claude_sdk_host_supervisor: host {} failed before ready ({}); stderr tail: {tail}",
                    self.configuration.host_generation,
                    error.reason(),
                );
            }
            return Err(error.with_detail(stderr_tail));
        }
        let lease = ClaudeSdkHostLease {
            capability,
            endpoint,
            host_generation: self.configuration.host_generation.clone(),
            process_id,
        };
        let process = match exact_local_process_generation(process_id) {
            Ok(process) => process,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                cleanup_runtime_directory(&runtime_directory)?;
                return Err(ClaudeSdkHostSupervisorError::contract(
                    "host_observe_failed",
                ));
            }
        };
        let published =
            PublishedHost::new(lease.clone(), process.clone(), runtime_directory.clone());
        if let Err(error) = launch_lock.publish(&record, &published) {
            let _ = child.kill();
            let _ = child.wait();
            cleanup_runtime_directory(&runtime_directory)?;
            return Err(error);
        }
        self.launch_count += 1;
        self.state = SupervisorState::Running {
            child: Some(child),
            process,
            lease: lease.clone(),
            _owner_lifetime: Some(owner_lifetime),
            runtime_directory,
        };
        Ok(lease)
    }

    /// The hosts other builds launched and published here, including a host
    /// a build from before keyed leases published under the legacy name. This
    /// build binds no new Query on them; a controller only reaches the Queries
    /// they already run. A lease whose host is gone is removed, so each
    /// release leaves no record behind. This build never writes the legacy
    /// name: an older build adopts whatever it names for every Query.
    pub fn predecessors(&self) -> Result<ClaudeSdkHostPredecessors, ClaudeSdkHostSupervisorError> {
        let launch_lock = HostLaunchLock::acquire(&self.configuration.state_root)?;
        let address_root = &self.configuration.address_root;
        let own = lease::record_name(&self.configuration.launch_identity);
        // Each host is listed once, and this build's own host never.
        let mut seen = BTreeSet::new();
        if let Some(published) = launch_lock.read(&own, address_root)? {
            // How a host of this supervisor ended is for its own watch to say.
            if self.watches(&published) || published.live()? {
                seen.insert(published.runtime_directory);
            } else {
                let _ = drop_gone_host(&launch_lock, &own, &published);
            }
        }
        let mut predecessors = ClaudeSdkHostPredecessors::default();
        for record in launch_lock.records()? {
            if record == own {
                continue;
            }
            let published = match launch_lock.read(&record, address_root) {
                Ok(Some(published)) => published,
                Ok(None) => continue,
                // Its host may still run Queries no other host can answer for.
                Err(_) => {
                    predecessors.unreadable += 1;
                    continue;
                }
            };
            if !seen.insert(published.runtime_directory.clone()) {
                continue;
            }
            if published.live()? {
                predecessors.live.push(published.predecessor());
            } else {
                drop_gone_host(&launch_lock, &record, &published)?;
            }
        }
        Ok(predecessors)
    }

    fn watches(&self, published: &PublishedHost) -> bool {
        matches!(
            &self.state,
            SupervisorState::Running { runtime_directory, .. }
                if *runtime_directory == published.runtime_directory
        )
    }

    pub fn observe_exit(&mut self) -> Result<bool, ClaudeSdkHostSupervisorError> {
        if self.retire_observed_host()? {
            return Ok(true);
        }
        match self.state {
            SupervisorState::Running { .. } => Ok(false),
            SupervisorState::Failed { .. } => Ok(true),
            SupervisorState::Empty => Ok(false),
        }
    }

    /// What the running host downloads before its Queries can run. `None`
    /// when it downloads nothing, and for a host that is gone or can't be
    /// told to live: no number may stand still and look alive.
    pub(crate) fn waiting_for(&self) -> Option<StructuredProviderWaitV1> {
        let SupervisorState::Running { process, .. } = &self.state else {
            return None;
        };
        let configuration = &self.configuration;
        let received_bytes =
            download::arrived_bytes(&configuration.runtime_root, process.process_id)?;
        process_is_live(process).unwrap_or(false).then(|| {
            StructuredProviderWaitV1::ClaudeChatRuntime {
                received_bytes,
                total_bytes: download::pinned_bytes(&configuration.entrypoint),
            }
        })
    }

    pub(crate) fn owns_live_process(
        &mut self,
        expected_process_id: u32,
    ) -> Result<bool, ClaudeSdkHostSupervisorError> {
        self.retire_observed_host()?;
        Ok(matches!(
            &self.state,
            SupervisorState::Running { lease, .. } if lease.process_id() == expected_process_id
        ))
    }

    fn retire_observed_host(&mut self) -> Result<bool, ClaudeSdkHostSupervisorError> {
        let runtime_directory = match &mut self.state {
            SupervisorState::Running {
                child,
                process,
                runtime_directory,
                ..
            } => {
                let (end, code) = if let Some(child) = child {
                    match child.try_wait().map_err(|_| {
                        ClaudeSdkHostSupervisorError::contract("host_observe_failed")
                    })? {
                        Some(status) => helper_end(status),
                        None => return Ok(false),
                    }
                } else if process_is_live(process)? {
                    return Ok(false);
                } else {
                    (HelperEnd::Unseen, None)
                };
                // Nobody asks a watched one to end, so any end is news.
                if end != HelperEnd::Unseen || was_lost(runtime_directory) {
                    backend_log::record(chat_helper_gone(HelperStage::Running, end, code));
                }
                runtime_directory.clone()
            }
            SupervisorState::Empty | SupervisorState::Failed { .. } => return Ok(false),
        };
        cleanup_runtime_directory(&runtime_directory)?;
        self.state = SupervisorState::Empty;
        Ok(true)
    }

    pub fn abort_generation(
        &mut self,
        expected_host_generation: &str,
    ) -> Result<(), ClaudeSdkHostSupervisorError> {
        let SupervisorState::Running {
            child,
            lease,
            runtime_directory,
            ..
        } = &mut self.state
        else {
            return Err(ClaudeSdkHostSupervisorError::contract("host_not_running"));
        };
        if lease.host_generation != expected_host_generation {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "stale_host_generation",
            ));
        }
        // Borrowing a discovered capability does not confer OS signal authority.
        // Adopted Hosts are retired through the authenticated DCH1 query/drain API.
        let child = child.as_mut().ok_or_else(|| {
            ClaudeSdkHostSupervisorError::contract("host_not_spawned_by_controller")
        })?;
        if child
            .try_wait()
            .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_observe_failed"))?
            .is_none()
        {
            child
                .kill()
                .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_abort_failed"))?;
            child
                .wait()
                .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_abort_failed"))?;
        }
        let runtime_directory = runtime_directory.clone();
        // A retirement is not a failure — nothing to replay.
        self.state = SupervisorState::Failed {
            observed_at: std::time::Instant::now(),
            detail: None,
        };
        cleanup_runtime_directory(&runtime_directory)?;
        Ok(())
    }
}

impl Drop for ClaudeSdkHostSupervisor {
    fn drop(&mut self) {
        let state = std::mem::replace(&mut self.state, SupervisorState::Empty);
        if let SupervisorState::Running {
            child: Some(mut child),
            ..
        } = state
        {
            // Controller loss detaches. Queries and replay remain Host-owned;
            // an empty, unowned Host exits itself. Reap without terminating it.
            let _ = thread::Builder::new()
                .name("claude-host-reaper".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

/// Drops the lease of a host that is gone, with what it left. One that was
/// lost leaves a line in the log, since no backend saw it end.
fn drop_gone_host(
    launch_lock: &HostLaunchLock,
    record: &str,
    published: &PublishedHost,
) -> Result<(), ClaudeSdkHostSupervisorError> {
    if was_lost(&published.runtime_directory) {
        backend_log::record(chat_helper_gone(
            HelperStage::Running,
            HelperEnd::Unseen,
            None,
        ));
    }
    launch_lock.remove(record)?;
    cleanup_runtime_directory(&published.runtime_directory)
}

/// Whether a host that is gone was lost with nobody watching. One that can
/// still end in order removes its own folder last
/// (`shared-sdk-host-process.mjs`), also when a signal from outside ended it,
/// which nobody can tell afterwards. A supervisor that saw one end has removed
/// the folder too.
fn was_lost(runtime_directory: &Path) -> bool {
    fs::symlink_metadata(runtime_directory).is_ok()
}

/// How a helper that is gone ended, in the log's terms.
fn helper_end(status: ExitStatus) -> (HelperEnd, Option<SystemCode>) {
    match (status.code(), status.signal()) {
        (Some(code), _) => (HelperEnd::Exited, Some(SystemCode(code))),
        (None, signal) => (HelperEnd::Signaled, signal.map(SystemCode)),
    }
}

fn safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphanumeric() || index > 0 && matches!(byte, b'.' | b'_' | b':' | b'-')
        })
}

fn exact_regular_file(
    path: &Path,
    executable: bool,
    reason: &'static str,
) -> Result<PathBuf, ClaudeSdkHostSupervisorError> {
    if !path.is_absolute() {
        return Err(ClaudeSdkHostSupervisorError::contract(reason));
    }
    let metadata =
        fs::symlink_metadata(path).map_err(|_| ClaudeSdkHostSupervisorError::contract(reason))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != 0 && metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o022 != 0
        || executable && metadata.permissions().mode() & 0o111 == 0
    {
        return Err(ClaudeSdkHostSupervisorError::contract(reason));
    }
    fs::canonicalize(path).map_err(|_| ClaudeSdkHostSupervisorError::contract(reason))
}

fn exact_owner_directory(
    path: &Path,
    reason: &'static str,
) -> Result<PathBuf, ClaudeSdkHostSupervisorError> {
    if !path.is_absolute() {
        return Err(ClaudeSdkHostSupervisorError::contract(reason));
    }
    let metadata =
        fs::symlink_metadata(path).map_err(|_| ClaudeSdkHostSupervisorError::contract(reason))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(ClaudeSdkHostSupervisorError::contract(reason));
    }
    fs::canonicalize(path).map_err(|_| ClaudeSdkHostSupervisorError::contract(reason))
}

fn cleanup_runtime_directory(path: &Path) -> Result<(), ClaudeSdkHostSupervisorError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "runtime_directory_cleanup_failed",
            ));
        }
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(ClaudeSdkHostSupervisorError::contract(
            "runtime_directory_cleanup_unsafe",
        ));
    }
    fs::remove_dir_all(path)
        .map_err(|_| ClaudeSdkHostSupervisorError::contract("runtime_directory_cleanup_failed"))
}

fn random_hex<const N: usize>() -> Result<String, ClaudeSdkHostSupervisorError> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|_| ClaudeSdkHostSupervisorError::contract("entropy_unavailable"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Where the last host's stderr is kept when the next spawn truncates its log.
const PREVIOUS_STDERR_LOG: &str = "host-stderr.previous.log";
/// How much of the last host's stderr is kept.
const PREVIOUS_STDERR_BYTES: u64 = 64 * 1024;

/// Keeps the tail of the last host's stderr beside the log the next spawn
/// truncates, so a host that crashed can still be read once its successor
/// runs (#2467). One file, at most [`PREVIOUS_STDERR_BYTES`] after a line
/// that says when it was kept, replaced by each spawn that finds something
/// to keep. Evidence only: a failure here never holds a spawn back, and
/// neither file is followed through a link or waited on as a FIFO.
fn keep_previous_stderr(current: &Path, previous: &Path) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(current)
    else {
        return;
    };
    let length = match file.metadata() {
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 => metadata.len(),
        _ => return,
    };
    let mut tail = Vec::new();
    if file
        .seek(SeekFrom::Start(
            length.saturating_sub(PREVIOUS_STDERR_BYTES),
        ))
        .and_then(|_| file.take(PREVIOUS_STDERR_BYTES).read_to_end(&mut tail))
        .is_err()
    {
        return;
    }
    let kept_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    if let Ok(mut kept) = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(previous)
    {
        let _ = writeln!(
            kept,
            "# kept at unix time {kept_at}, before the next host started"
        )
        .and_then(|()| kept.write_all(&tail));
    }
}

/// Last ~512 bytes of the host's captured stderr, collapsed to one line, for
/// spawn-failure evidence. `None` when the file is missing or empty so a
/// silent exit stays distinguishable from a crash with output.
fn read_stderr_tail(path: &Path) -> Option<String> {
    const TAIL_BYTES: usize = 512;
    let bytes = fs::read(path).ok()?;
    let start = bytes.len().saturating_sub(TAIL_BYTES);
    let tail = String::from_utf8_lossy(&bytes[start..]);
    let collapsed = tail
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string();
    (!collapsed.is_empty()).then_some(collapsed)
}

fn write_owner_file(path: &Path, value: &[u8]) -> Result<(), ClaudeSdkHostSupervisorError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| ClaudeSdkHostSupervisorError::contract("capability_write_failed"))?;
    file.write_all(value)
        .map_err(|_| ClaudeSdkHostSupervisorError::contract("capability_write_failed"))?;
    file.sync_all()
        .map_err(|_| ClaudeSdkHostSupervisorError::contract("capability_write_failed"))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostMarker {
    host_generation: String,
    pid: u32,
    role: String,
}

fn wait_until_ready(
    child: &mut Child,
    endpoint: &Path,
    capability_file: &Path,
    marker: &Path,
    host_generation: &str,
) -> Result<(), ClaudeSdkHostSupervisorError> {
    let deadline = Instant::now() + HOST_READY_TIMEOUT;
    loop {
        if child
            .try_wait()
            .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_observe_failed"))?
            .is_some()
        {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "host_exited_before_ready",
            ));
        }
        if let (Ok(endpoint_metadata), Ok(marker_metadata)) =
            (fs::symlink_metadata(endpoint), fs::symlink_metadata(marker))
        {
            if marker_metadata.file_type().is_symlink()
                || !marker_metadata.is_file()
                || marker_metadata.uid() != unsafe { libc::geteuid() }
                || marker_metadata.permissions().mode() & 0o077 != 0
                || marker_metadata.len() == 0
                || marker_metadata.len() > HOST_MARKER_MAX_BYTES
            {
                return Err(ClaudeSdkHostSupervisorError::contract(
                    "host_marker_invalid",
                ));
            }
            let source = fs::read(marker)
                .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_marker_invalid"))?;
            let marker: HostMarker = serde_json::from_slice(&source)
                .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_marker_invalid"))?;
            if !endpoint_metadata.file_type().is_socket()
                || endpoint_metadata.uid() != unsafe { libc::geteuid() }
                || endpoint_metadata.permissions().mode() & 0o077 != 0
                || marker.role != "dure-claude-sdk-host"
                || marker.pid != child.id()
                || marker.host_generation != host_generation
                || capability_file.exists()
            {
                return Err(ClaudeSdkHostSupervisorError::contract(
                    "host_ready_identity_mismatch",
                ));
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(ClaudeSdkHostSupervisorError::contract("host_ready_timeout"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[cfg(target_os = "linux")]
    use std::ffi::OsString;
    use std::io::Read;
    use std::ops::{Deref, DerefMut};
    #[cfg(target_os = "linux")]
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::net::UnixStream;

    /// The POSIX shell as the exact regular file the supervisor accepts as its
    /// interpreter. Debian and Ubuntu ship `/bin/sh` as a symlink to `dash`,
    /// and the supervisor rejects a symlinked interpreter by contract.
    fn exact_shell() -> PathBuf {
        fs::canonicalize("/bin/sh").unwrap()
    }

    struct SupervisorGuard {
        generation: String,
        supervisor: ClaudeSdkHostSupervisor,
    }

    impl Deref for SupervisorGuard {
        type Target = ClaudeSdkHostSupervisor;

        fn deref(&self) -> &Self::Target {
            &self.supervisor
        }
    }

    impl DerefMut for SupervisorGuard {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.supervisor
        }
    }

    impl Drop for SupervisorGuard {
        fn drop(&mut self) {
            let _ = self.supervisor.abort_generation(&self.generation);
        }
    }

    #[test]
    fn names_the_claude_code_version_of_the_sdk_beside_its_entrypoint() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let entrypoint = runtime_root.path().join("shared-sdk-host-entrypoint.mjs");
        fs::write(&entrypoint, "").unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        let configuration = ClaudeSdkHostSupervisorConfiguration::new(
            exact_shell(),
            &entrypoint,
            state_root.path(),
            runtime_root.path(),
            "host-version-1",
            Vec::new(),
        )
        .unwrap();
        assert_eq!(configuration.pinned_claude_code_version(), None);

        let manifest = runtime_root.path().join(SDK_MANIFEST);
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(
            &manifest,
            json!({"version": "0.3.337", "claudeCodeVersion": "2.1.337"}).to_string(),
        )
        .unwrap();
        assert_eq!(
            configuration.pinned_claude_code_version().as_deref(),
            Some("2.1.337")
        );

        fs::write(&manifest, json!({"version": "0.3.337"}).to_string()).unwrap();
        assert_eq!(configuration.pinned_claude_code_version(), None);
    }

    #[test]
    fn says_what_the_running_host_downloads_and_nothing_of_another() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let entrypoint = runtime_root.path().join("shared-sdk-host-entrypoint.mjs");
        fs::write(&entrypoint, "").unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        let mut host = Command::new("sleep").arg("60").spawn().unwrap();
        let process = exact_local_process_generation(host.id()).unwrap();
        let mut supervisor = ClaudeSdkHostSupervisor::new(
            ClaudeSdkHostSupervisorConfiguration::new(
                exact_shell(),
                &entrypoint,
                state_root.path(),
                runtime_root.path(),
                "host-download-1",
                Vec::new(),
            )
            .unwrap(),
        );
        let folder = |owner: u32| {
            runtime_root
                .path()
                .join(format!(".provision-{owner}-Ab12Cd"))
        };
        fs::create_dir(folder(host.id())).unwrap();
        assert_eq!(supervisor.waiting_for(), None, "no host runs");

        supervisor.state = SupervisorState::Running {
            child: None,
            lease: ClaudeSdkHostLease {
                capability: "test".into(),
                endpoint: state_root.path().join("host.sock"),
                host_generation: "host-download-1".into(),
                process_id: process.process_id,
            },
            process,
            _owner_lifetime: None,
            runtime_directory: state_root.path().into(),
        };
        let waiting = |received_bytes, total_bytes| {
            Some(StructuredProviderWaitV1::ClaudeChatRuntime {
                received_bytes,
                total_bytes,
            })
        };
        assert_eq!(supervisor.waiting_for(), None, "nothing arrives yet");

        let arriving = folder(host.id()).join("claude-source");
        fs::write(&arriving, vec![0; 4096]).unwrap();
        assert_eq!(supervisor.waiting_for(), waiting(4096, None));
        let runtimes = entrypoint.with_file_name("node_modules/@anthropic-ai/claude-agent-sdk");
        fs::create_dir_all(&runtimes).unwrap();
        let sizes = json!({ "darwin-arm64": { "size": 9000 }, "darwin-x64": { "size": 9000 },
            "linux-arm64": { "size": 9000 }, "linux-x64": { "size": 9000 } });
        fs::write(
            runtimes.join("manifest.json"),
            json!({ "platforms": sizes }).to_string(),
        )
        .unwrap();
        assert_eq!(supervisor.waiting_for(), waiting(4096, Some(9000)));

        // What an earlier process with the same ID left doesn't grow.
        let file = OpenOptions::new().write(true).open(&arriving).unwrap();
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(61);
        file.set_modified(long_ago).unwrap();
        assert_eq!(supervisor.waiting_for(), None);
        file.set_modified(std::time::SystemTime::now()).unwrap();

        // Another process's download isn't what this host's chats wait for.
        fs::rename(folder(host.id()), folder(1)).unwrap();
        assert_eq!(supervisor.waiting_for(), None);
        fs::rename(folder(1), folder(host.id())).unwrap();

        host.kill().unwrap();
        host.wait().unwrap();
        assert_eq!(supervisor.waiting_for(), None, "its process is gone");
        supervisor.state = SupervisorState::Empty;
    }

    #[test]
    fn rejects_unsafe_state_root_before_start() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o750)).unwrap();
        let current_executable = std::env::current_exe().unwrap();
        let error = ClaudeSdkHostSupervisorConfiguration::new(
            &current_executable,
            &current_executable,
            root.path(),
            root.path(),
            "host-test-1",
            Vec::new(),
        )
        .unwrap_err();
        assert_eq!(error.reason(), "state_root_unsafe");
    }

    #[test]
    fn rejects_unsafe_runtime_root_before_start() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o750)).unwrap();
        let current_executable = std::env::current_exe().unwrap();
        let error = ClaudeSdkHostSupervisorConfiguration::new(
            &current_executable,
            &current_executable,
            state_root.path(),
            runtime_root.path(),
            "host-test-1",
            Vec::new(),
        )
        .unwrap_err();
        assert_eq!(error.reason(), "runtime_root_unsafe");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_non_utf8_runtime_root_before_allocating_host_state() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_parent = tempfile::tempdir().unwrap();
        let runtime_root = runtime_parent.path().join(OsString::from_vec(vec![0xff]));
        fs::create_dir(&runtime_root).unwrap();
        fs::set_permissions(&runtime_root, fs::Permissions::from_mode(0o700)).unwrap();
        let current_executable = std::env::current_exe().unwrap();
        let error = ClaudeSdkHostSupervisorConfiguration::new(
            &current_executable,
            &current_executable,
            state_root.path(),
            &runtime_root,
            "host-test-1",
            Vec::new(),
        )
        .unwrap_err();
        assert_eq!(error.reason(), "runtime_root_unsafe");
        assert!(fs::read_dir(state_root.path()).unwrap().next().is_none());
    }

    /// Red-first contract for the respawn cooldown: a failed spawn latches
    /// Failed only for the cooldown window - afterwards the next caller
    /// attempts a fresh spawn instead of returning host_exited forever
    /// (a permanent latch once turned one bad spawn into a day-long global
    /// chat outage, 2026-08-31).
    #[test]
    fn failed_spawn_cools_down_then_respawns_instead_of_wedging_forever() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let configuration = ClaudeSdkHostSupervisorConfiguration::new(
            Path::new("/usr/bin/true"),
            std::env::current_exe().unwrap(),
            state_root.path(),
            runtime_root.path(),
            "host-cooldown-1",
            Vec::new(),
        )
        .unwrap();
        let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);
        // A window no scheduler delay can outlast, so the latch is observed
        // deterministically. A 50 ms window let a loaded CI runner reach the
        // second call after it had already closed (#257).
        supervisor.respawn_cooldown = Duration::from_secs(3600);

        let first = supervisor.ensure_started().unwrap_err();
        assert_ne!(first.reason(), "host_exited");

        // Inside the cooldown the latch answers instantly - and still says
        // why. Only the first caller in each window used to learn the cause;
        // every other one got a bare host_exited, which is how a
        // capability-boundary crash looked causeless for a day (2026-08-31).
        let latched = supervisor.ensure_started().unwrap_err();
        assert_eq!(latched.reason(), "host_exited");
        assert!(
            latched
                .detail()
                .is_some_and(|detail| detail.contains(first.reason())),
            "latched error must replay the failure it absorbed, got {:?}",
            latched.detail()
        );

        // After the cooldown the next caller really respawns - the error is
        // the spawn failure again, never the latch. Shortening the window
        // stands in for waiting it out: the failure is already older than it.
        supervisor.respawn_cooldown = Duration::from_millis(1);
        thread::sleep(Duration::from_millis(2));
        let respawned = supervisor.ensure_started().unwrap_err();
        assert_ne!(respawned.reason(), "host_exited");
        assert_eq!(respawned.reason(), first.reason());
    }

    /// Red-first contract for the host's lexical capability boundary: the
    /// argv must name `--capability-file` and `--endpoint` under one string
    /// dirname even when the address root is a symlink alias of the state
    /// root. The host compares `path.dirname` without resolving symlinks, so
    /// a durable-path capability beside an aliased endpoint dies instantly
    /// with capability_boundary_mismatch — the root cause of the 2026-08-31
    /// all-day Claude spawn outage (introduced by the socket-path bounding).
    #[test]
    fn host_argv_names_capability_and_endpoint_under_one_lexical_parent() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let alias_parent = tempfile::tempdir().unwrap();
        let address_root = alias_parent.path().join("alias");
        std::os::unix::fs::symlink(state_root.path(), &address_root).unwrap();
        let entrypoint = runtime_root.path().join("argv-entrypoint.sh");
        fs::write(&entrypoint, "printf '%s ' \"$@\" 1>&2\nexit 7\n").unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        let configuration = ClaudeSdkHostSupervisorConfiguration::new_with_address_root(
            exact_shell(),
            &entrypoint,
            state_root.path(),
            &address_root,
            runtime_root.path(),
            "host-lexical-1",
            Vec::new(),
        )
        .unwrap();
        let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

        let error = supervisor.ensure_started().unwrap_err();
        assert_eq!(error.reason(), "host_exited_before_ready");
        let detail = error.detail().expect("argv detail");
        let tokens: Vec<&str> = detail.split_whitespace().collect();
        let value_after = |flag: &str| {
            let index = tokens.iter().position(|token| *token == flag).unwrap();
            Path::new(tokens[index + 1]).parent().unwrap().to_path_buf()
        };
        assert_eq!(
            value_after("--capability-file"),
            value_after("--endpoint"),
            "host argv must keep the capability file and endpoint in one lexical directory",
        );
    }

    /// Red-first contract for spawn-failure evidence: a host that dies before
    /// ready must leave its stderr in `state_root/host-stderr.log` and on the
    /// returned error's detail. `Stdio::null()` here made two same-day spawn
    /// failures (2026-08-31) undiagnosable — `supervisor_host_exited` carried
    /// no cause.
    #[test]
    fn failed_spawn_surfaces_the_hosts_stderr_tail() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let entrypoint = state_root.path().join("failing-entrypoint.sh");
        fs::write(&entrypoint, "echo 'boom from host' 1>&2\nexit 7\n").unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        let configuration = ClaudeSdkHostSupervisorConfiguration::new(
            exact_shell(),
            &entrypoint,
            state_root.path(),
            runtime_root.path(),
            "host-stderr-1",
            Vec::new(),
        )
        .unwrap();
        let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

        let error = supervisor.ensure_started().unwrap_err();
        assert_eq!(error.reason(), "host_exited_before_ready");
        assert_eq!(error.detail(), Some("boom from host"));
        let log = fs::read_to_string(state_root.path().join("host-stderr.log")).unwrap();
        assert!(log.contains("boom from host"));
    }

    /// The next spawn truncates the host's stderr log, so the last host's
    /// stderr is kept beside it, bounded: a host that crashed stays readable
    /// once the next backend starts its own (#2467).
    #[test]
    fn a_respawn_keeps_the_last_hosts_stderr_beside_its_own() {
        let state_root = tempfile::tempdir().unwrap();
        fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let entrypoint = state_root.path().join("failing-entrypoint.sh");
        let spawn_failing = |words: &str| {
            fs::write(
                &entrypoint,
                format!(
                    "i=0\nwhile [ $i -lt 700 ]; do printf '%0100d' 0; i=$((i + 1)); done 1>&2\necho '{words}' 1>&2\nexit 7\n"
                ),
            )
            .unwrap();
            fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
            let configuration = ClaudeSdkHostSupervisorConfiguration::new(
                exact_shell(),
                &entrypoint,
                state_root.path(),
                runtime_root.path(),
                "host-stderr-kept",
                Vec::new(),
            )
            .unwrap();
            ClaudeSdkHostSupervisor::new(configuration)
                .ensure_started()
                .unwrap_err()
        };

        spawn_failing("boom from the first host");
        spawn_failing("boom from the second host");

        let log = fs::read_to_string(state_root.path().join("host-stderr.log")).unwrap();
        assert!(log.contains("boom from the second host"));
        assert!(!log.contains("boom from the first host"));
        let kept = fs::read_to_string(state_root.path().join(PREVIOUS_STDERR_LOG)).unwrap();
        let (header, tail) = kept.split_once('\n').unwrap();
        assert!(header.starts_with("# kept at unix time "), "{header}");
        assert_eq!(tail.len() as u64, PREVIOUS_STDERR_BYTES);
        assert!(tail.ends_with("boom from the first host\n"));
        assert_eq!(
            fs::metadata(state_root.path().join(PREVIOUS_STDERR_LOG))
                .unwrap()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn launch_identity_names_the_build_and_its_sdk_pin() {
        let root = tempfile::tempdir().unwrap();
        let node = exact_shell();
        let build = |name: &str, pin: &str| {
            let directory = root.path().join(name);
            fs::create_dir_all(&directory).unwrap();
            let entrypoint = directory.join("shared-sdk-host-entrypoint.mjs");
            fs::write(&entrypoint, "").unwrap();
            fs::write(
                directory.join("package.json"),
                format!(r#"{{"dependencies":{{"@anthropic-ai/claude-agent-sdk":"{pin}"}}}}"#),
            )
            .unwrap();
            entrypoint
        };
        let first = build("first", "0.3.234");
        let identity = launch_identity(&node, &first, root.path());
        assert_eq!(identity, launch_identity(&node, &first, root.path()));
        assert_eq!(identity.len(), 16);

        let second = build("second", "0.3.234");
        assert_ne!(identity, launch_identity(&node, &second, root.path()));
        build("first", "0.3.337");
        assert_ne!(identity, launch_identity(&node, &first, root.path()));
    }

    fn failing_configuration(
        state_root: &tempfile::TempDir,
        runtime_root: &tempfile::TempDir,
    ) -> ClaudeSdkHostSupervisorConfiguration {
        for root in [state_root, runtime_root] {
            fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let entrypoint = runtime_root.path().join("failing-entrypoint.sh");
        fs::write(&entrypoint, "exit 7\n").unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        ClaudeSdkHostSupervisorConfiguration::new(
            exact_shell(),
            &entrypoint,
            state_root.path(),
            runtime_root.path(),
            "host-this-build",
            Vec::new(),
        )
        .unwrap()
    }

    /// Publishes a host lease as another controller left it, for the exact
    /// process given.
    fn publish_host(
        configuration: &ClaudeSdkHostSupervisorConfiguration,
        record: &str,
        token: &str,
        process: ProcessDescriptor,
    ) -> ClaudeSdkHostLease {
        let name = format!("ch.{token}");
        let runtime_directory = configuration.state_root.join(&name);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&runtime_directory)
            .unwrap();
        let lease = ClaudeSdkHostLease {
            capability: "a".repeat(64),
            endpoint: configuration.address_root.join(&name).join("host.sock"),
            host_generation: "host-earlier-controller".into(),
            process_id: process.process_id,
        };
        HostLaunchLock::acquire(&configuration.state_root)
            .unwrap()
            .publish(
                record,
                &PublishedHost::new(lease.clone(), process, runtime_directory),
            )
            .unwrap();
        lease
    }

    fn live_process() -> ProcessDescriptor {
        exact_local_process_generation(std::process::id()).unwrap()
    }

    /// hebbianai/dure#1252: after `dure backend activate`, the new control
    /// plane adopted the live host the previous build had published, so every
    /// new Chat Run kept the previous build's Claude Agent SDK.
    #[test]
    fn a_host_another_build_published_is_never_adopted() {
        let state_root = tempfile::tempdir().unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        let configuration = failing_configuration(&state_root, &runtime_root);
        let another_build = publish_host(
            &configuration,
            "host-0000000000000000.json",
            "0000000000000001",
            live_process(),
        );
        let before_keyed_leases = publish_host(
            &configuration,
            "current-host.json",
            "0000000000000002",
            live_process(),
        );
        let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

        // This build launches its own host instead of borrowing either.
        let error = supervisor.ensure_started().unwrap_err();
        assert_eq!(error.reason(), "host_exited_before_ready");

        // Both stay reachable for the Queries they already run.
        let mut predecessors = supervisor
            .predecessors()
            .unwrap()
            .live
            .iter()
            .map(|predecessor| predecessor.lease().endpoint().to_path_buf())
            .collect::<Vec<_>>();
        predecessors.sort();
        assert_eq!(
            predecessors,
            vec![
                another_build.endpoint().to_path_buf(),
                before_keyed_leases.endpoint().to_path_buf(),
            ]
        );
    }

    /// hebbianai/dure#777 still holds: a restarted control plane of the same
    /// build adopts the host its predecessor launched.
    #[test]
    fn a_host_this_build_published_is_adopted_after_a_restart() {
        let state_root = tempfile::tempdir().unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        let configuration = failing_configuration(&state_root, &runtime_root);
        let record = lease::record_name(&configuration.launch_identity);
        let published = publish_host(&configuration, &record, "0000000000000003", live_process());
        let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

        let adopted = supervisor.ensure_started().unwrap();
        assert_eq!(adopted.endpoint(), published.endpoint());
        assert_eq!(adopted.process_id(), published.process_id());
        assert_eq!(supervisor.launch_count(), 0);
        assert!(supervisor.predecessors().unwrap().live.is_empty());
    }

    #[test]
    fn the_log_tells_an_exit_from_a_signal() {
        let ended = |script: &str| {
            helper_end(
                Command::new("/bin/sh")
                    .args(["-c", script])
                    .status()
                    .unwrap(),
            )
        };
        assert_eq!(ended("exit 7"), (HelperEnd::Exited, Some(SystemCode(7))));
        assert_eq!(
            ended("kill -9 $$"),
            (HelperEnd::Signaled, Some(SystemCode(9)))
        );
    }

    #[test]
    fn a_lease_whose_host_is_gone_is_removed() {
        let state_root = tempfile::tempdir().unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        let configuration = failing_configuration(&state_root, &runtime_root);
        let mut exited = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let process = exact_local_process_generation(exited.id()).unwrap();
        exited.kill().unwrap();
        exited.wait().unwrap();
        let record = "host-0000000000000000.json";
        publish_host(&configuration, record, "0000000000000004", process);
        let runtime_directory = configuration.state_root.join("ch.0000000000000004");
        let supervisor = ClaudeSdkHostSupervisor::new(configuration);

        let predecessors = supervisor.predecessors().unwrap();
        assert!(predecessors.live.is_empty());
        assert_eq!(predecessors.unreadable, 0);
        assert!(!state_root.path().join(record).exists());
        assert!(!runtime_directory.exists());
    }

    /// The crash of #2550: the helper went down with its backend, so only the
    /// next backend can say it. One that ended as it should removed its folder.
    #[test]
    fn a_helper_nobody_saw_end_leaves_one_line_and_one_that_ended_well_none() {
        let gone_process = || {
            let mut exited = Command::new("/bin/sleep").arg("30").spawn().unwrap();
            let process = exact_local_process_generation(exited.id()).unwrap();
            exited.kill().unwrap();
            exited.wait().unwrap();
            process
        };
        let unseen = || {
            let lines = backend_log::take_recorded();
            let found_gone = chat_helper_gone(HelperStage::Running, HelperEnd::Unseen, None);
            lines
                .iter()
                .filter(|line| line.repeats(&found_gone))
                .count()
        };
        for same_build in [true, false] {
            for lost in [true, false] {
                for through_a_start in [true, false] {
                    let state_root = tempfile::tempdir().unwrap();
                    let runtime_root = tempfile::tempdir().unwrap();
                    let configuration = failing_configuration(&state_root, &runtime_root);
                    let record = if same_build {
                        lease::record_name(&configuration.launch_identity)
                    } else {
                        "host-0000000000000000.json".into()
                    };
                    publish_host(&configuration, &record, "0000000000000005", gone_process());
                    let left = configuration.state_root.join("ch.0000000000000005");
                    if !lost {
                        fs::remove_dir_all(&left).unwrap();
                    }
                    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);
                    if through_a_start {
                        let _ = supervisor.ensure_started();
                    }
                    for _ in 0..2 {
                        assert!(supervisor.predecessors().unwrap().live.is_empty());
                    }
                    let case = format!("{same_build} {lost} {through_a_start}");
                    assert_eq!(unseen(), usize::from(lost), "{case}");
                    assert!(
                        !left.exists() && !state_root.path().join(&record).exists(),
                        "{case}"
                    );
                }
            }
        }
    }

    /// A lease this build cannot read may still name a live host, so it is
    /// reported rather than taken as proof that no host is there.
    #[test]
    fn an_unreadable_lease_is_reported_not_skipped() {
        let state_root = tempfile::tempdir().unwrap();
        let runtime_root = tempfile::tempdir().unwrap();
        let configuration = failing_configuration(&state_root, &runtime_root);
        let record = state_root.path().join("host-00000000000000ff.json");
        fs::write(&record, b"{\"schemaVersion\":2}\n").unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
        let supervisor = ClaudeSdkHostSupervisor::new(configuration);

        let predecessors = supervisor.predecessors().unwrap();
        assert!(predecessors.live.is_empty());
        assert_eq!(predecessors.unreadable, 1);
        assert!(record.exists());
    }

    #[test]
    #[ignore = "requires the channel-pinned Node executable"]
    fn lazy_supervisor_reuses_one_live_host_and_restarts_after_exit() {
        let node = PathBuf::from(std::env::var_os("DURE_NODE_BIN").expect("DURE_NODE_BIN"))
            .canonicalize()
            .unwrap();
        let entrypoint = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude-shared-sdk-host-fixture.mjs")
            .canonicalize()
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let generation = "host-supervisor-test-1";
        let mut environment = std::env::var("PATH")
            .ok()
            .map(|value| vec![("PATH".into(), value)])
            .unwrap_or_default();
        environment.push((
            "DURE_SUPERVISOR_SECRET_TEST".into(),
            "supervisor-secret-value".into(),
        ));
        let configuration = ClaudeSdkHostSupervisorConfiguration::new(
            node,
            entrypoint,
            root.path(),
            root.path(),
            generation,
            environment,
        )
        .unwrap();
        assert!(!format!("{configuration:?}").contains("supervisor-secret-value"));
        let mut supervisor = SupervisorGuard {
            generation: generation.into(),
            supervisor: ClaudeSdkHostSupervisor::new(configuration),
        };
        assert!(!supervisor.is_started());
        assert_eq!(supervisor.launch_count(), 0);

        let first = supervisor.ensure_started().unwrap();
        let runtime_directory = first.endpoint().parent().unwrap().to_path_buf();
        assert!(supervisor.is_started());
        assert_eq!(supervisor.launch_count(), 1);
        let second = supervisor.ensure_started().unwrap();
        assert_eq!(supervisor.launch_count(), 1);
        assert_eq!(first.process_id(), second.process_id());
        assert_eq!(first.capability(), second.capability());
        assert!(!format!("{first:?}").contains(first.capability()));

        let mut first_client = attach(&first, "client-supervisor-test-1");
        let first_snapshot = read_host_frame(&mut first_client);
        assert_eq!(first_snapshot["result"]["queries"], json!([]));
        drop(first_client);
        thread::sleep(Duration::from_millis(50));
        assert!(!supervisor.observe_exit().unwrap());

        let mut second_client = attach(&first, "client-supervisor-test-2");
        let second_snapshot = read_host_frame(&mut second_client);
        assert_eq!(second_snapshot["result"]["hostGeneration"], generation);
        write_host_frame(
            &mut second_client,
            &json!({
                "action": "begin_drain",
                "hostGeneration": generation,
                "kind": "request",
                "payload": {},
                "requestSequence": 2,
            }),
        );
        let drained = read_host_frame(&mut second_client);
        assert_eq!(drained["result"]["affected"], json!([]));
        assert_eq!(
            supervisor
                .abort_generation("stale-host-generation")
                .unwrap_err()
                .reason(),
            "stale_host_generation"
        );
        write_host_frame(
            &mut second_client,
            &json!({
                "action": "shutdown",
                "hostGeneration": generation,
                "kind": "request",
                "payload": {},
                "requestSequence": 3,
            }),
        );
        let shutdown = read_host_frame(&mut second_client);
        assert_eq!(shutdown["result"]["state"], "drained");
        drop(second_client);

        let deadline = Instant::now() + HOST_READY_TIMEOUT;
        while !supervisor.observe_exit().unwrap() {
            assert!(Instant::now() < deadline, "drained SDK Host did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!runtime_directory.exists());
        let replacement = supervisor.ensure_started().unwrap();
        assert_ne!(replacement.process_id(), first.process_id());
        assert_ne!(replacement.capability(), first.capability());
        assert_eq!(supervisor.launch_count(), 2);
    }

    fn attach(lease: &ClaudeSdkHostLease, client_generation: &str) -> UnixStream {
        let mut stream = UnixStream::connect(lease.endpoint()).unwrap();
        stream.set_read_timeout(Some(HOST_READY_TIMEOUT)).unwrap();
        write_host_frame(
            &mut stream,
            &json!({
                "capability": lease.capability(),
                "clientGeneration": client_generation,
                "cursors": {},
                "hostGeneration": lease.host_generation(),
                "kind": "attach",
                "requestSequence": 1,
            }),
        );
        stream
    }

    fn write_host_frame(stream: &mut UnixStream, value: &Value) {
        let body = serde_json::to_vec(value).unwrap();
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(b"DCH1");
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(&body);
        stream.write_all(&frame).unwrap();
    }

    fn read_host_frame(stream: &mut UnixStream) -> Value {
        let mut header = [0_u8; 8];
        stream.read_exact(&mut header).unwrap();
        assert_eq!(&header[..4], b"DCH1");
        let length = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
        assert!((1..=256 * 1024).contains(&length));
        let mut body = vec![0_u8; length];
        stream.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }
}
