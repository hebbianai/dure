use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

mod endpoint;
pub(crate) mod lease;
use dure_private_files::{Entry, open_without_following};
use hebbian_bounded_process::person_launch;
use hmux_client::{ProcessDescriptor, exact_local_process_generation};
pub use lease::*;
use sha2::{Digest, Sha256};

use crate::backend_log;
use crate::backend_log::event::{HelperEnd, HelperStage, SystemCode, chat_helper_gone};
use crate::backend_runtime_root::endpoint_in;
use crate::exact_path;
use endpoint::served_by;

pub(crate) const HOST_READY_TIMEOUT: Duration = Duration::from_secs(5);
const HOST_MARKER_MAX_BYTES: u64 = 64 * 1024;
/// The pinned SDK's manifest, where the host resolves the SDK from its
/// entrypoint's directory.
pub(crate) const SDK_MANIFEST: &str = "node_modules/@anthropic-ai/claude-agent-sdk/package.json";
const SDK_MANIFEST_MAX_BYTES: u64 = 64 * 1024;

pub struct ClaudeSdkHostSupervisorConfiguration {
    environment: Vec<(String, String)>,
    host_generation: String,
    /// The build this configuration launches. It names the lease the host is
    /// published under, so only the same build ever adopts that host.
    pub(crate) launch_identity: String,
    node: PathBuf,
    runtime_root: PathBuf,
    pub(crate) state_root: PathBuf,
    pub(crate) address_root: PathBuf,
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
        let manifest = fs::File::open(self.entrypoint.parent()?.join(SDK_MANIFEST)).ok()?;
        let manifest: serde_json::Value =
            serde_json::from_reader(std::io::Read::take(manifest, SDK_MANIFEST_MAX_BYTES)).ok()?;
        manifest["claudeCodeVersion"].as_str().map(str::to_owned)
    }
}

/// Which build a host runs: the interpreter, the entrypoint, the runtime root
/// it provisions Claude Code into, and the driver manifest beside the
/// entrypoint, which pins the Claude Agent SDK. Installed bundles already
/// differ by path; the manifest also tells apart a pin changed in place.
pub(crate) fn launch_identity(node: &Path, entrypoint: &Path, runtime_root: &Path) -> String {
    let mut digest = Sha256::new();
    for path in [node, entrypoint, runtime_root] {
        digest.update(path.as_os_str().as_encoded_bytes());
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
    pub(crate) respawn_cooldown: Duration,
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
        let runtime_name = format!("ch.{runtime_token}");
        let runtime_directory = self.configuration.state_root.join(&runtime_name);
        let endpoint = endpoint_in(&self.configuration.address_root, &runtime_name, "host.sock");
        if endpoint.as_os_str().len() >= 100 {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "endpoint_path_too_long",
            ));
        }
        dure_private_files::create_private_directory(&runtime_directory).map_err(|_| {
            ClaudeSdkHostSupervisorError::contract("runtime_directory_create_failed")
        })?;
        let capability_file = runtime_directory.join("host-capability");
        // The host argv must name the capability file and the endpoint with one
        // lexical parent: the host's boundary check compares `path.dirname`
        // strings without resolving symlinks, so a durable-path capability next
        // to an aliased-address endpoint dies instantly with
        // capability_boundary_mismatch (2026-08-31: every Claude host spawn
        // failed this way after the address indirection landed, silently under
        // the then-discarded stderr). The address directory is an alias of the
        // state directory by construction, so the file is written once through
        // the durable path and read through the alias. A pipe has no folder,
        // so on Windows the host takes the file from its state directory.
        let capability_argument = if cfg!(windows) {
            capability_file.clone()
        } else {
            endpoint.with_file_name("host-capability")
        };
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
        let stderr_sink = emptied(&stderr_log_path)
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
            .envs(person_launch::path_override())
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
pub(crate) fn helper_end(status: ExitStatus) -> (HelperEnd, Option<SystemCode>) {
    match status.code() {
        Some(code) => (HelperEnd::Exited, Some(SystemCode(code))),
        #[cfg(unix)]
        None => {
            use std::os::unix::process::ExitStatusExt as _;
            (HelperEnd::Signaled, status.signal().map(SystemCode))
        }
        #[cfg(windows)]
        None => (HelperEnd::Signaled, None),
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
    let unfit = || ClaudeSdkHostSupervisorError::contract(reason);
    let entry = Entry::at(path).map_err(|_| unfit())?;
    if !path.is_absolute()
        || entry.is_link()
        || !entry.metadata().is_file()
        || !entry.is_the_systems() && !entry.is_this_accounts()
        || entry.others_may_write()
        || executable && !crate::may_run(entry.metadata())
    {
        return Err(unfit());
    }
    dunce::canonicalize(path).map_err(|_| unfit())
}

fn exact_owner_directory(
    path: &Path,
    reason: &'static str,
) -> Result<PathBuf, ClaudeSdkHostSupervisorError> {
    exact_path::owner_directory(path).ok_or_else(|| ClaudeSdkHostSupervisorError::contract(reason))
}

fn cleanup_runtime_directory(path: &Path) -> Result<(), ClaudeSdkHostSupervisorError> {
    let entry = match Entry::at(path) {
        Ok(entry) => entry,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(ClaudeSdkHostSupervisorError::contract(
                "runtime_directory_cleanup_failed",
            ));
        }
    };
    if entry.is_link() || !entry.metadata().is_dir() || !entry.is_this_accounts() {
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
pub(crate) const PREVIOUS_STDERR_LOG: &str = "host-stderr.previous.log";
/// How much of the last host's stderr is kept.
pub(crate) const PREVIOUS_STDERR_BYTES: u64 = 64 * 1024;

/// Keeps the tail of the last host's stderr beside the log the next spawn
/// truncates, so a host that crashed can still be read once its successor
/// runs (#2467). One file, at most [`PREVIOUS_STDERR_BYTES`] after a line
/// that says when it was kept, replaced by each spawn that finds something
/// to keep. Evidence only: a failure here never holds a spawn back, and
/// neither file is followed through a link or waited on as a FIFO.
fn keep_previous_stderr(current: &Path, previous: &Path) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = open_without_following(current, OpenOptions::new().read(true)) else {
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
    if let Ok(mut kept) = emptied(previous) {
        let _ = writeln!(
            kept,
            "# kept at unix time {kept_at}, before the next host started"
        )
        .and_then(|()| kept.write_all(&tail));
    }
}

/// A log of this account's alone, empty, made where there is none.
fn emptied(path: &Path) -> std::io::Result<fs::File> {
    crate::made_or_opened(OpenOptions::new().write(true).truncate(true), path)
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
    let mut file = dure_private_files::create_private_file(path)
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
        if let Ok(written) = Entry::kept_at(marker)
            && let Some(kept) = served_by(endpoint, child.id())
        {
            let metadata = written.metadata();
            if !metadata.is_file()
                || !written.owner_only()
                || metadata.len() == 0
                || metadata.len() > HOST_MARKER_MAX_BYTES
            {
                return Err(ClaudeSdkHostSupervisorError::contract(
                    "host_marker_invalid",
                ));
            }
            let source = fs::read(marker)
                .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_marker_invalid"))?;
            let marker: HostMarker = serde_json::from_slice(&source)
                .map_err(|_| ClaudeSdkHostSupervisorError::contract("host_marker_invalid"))?;
            if !kept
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
