//! Starting Hmux Hosts on macOS through the pre-signed session starter via
//! `launchd` (#4060).
//!
//! Each Host starts under its own transient `launchd` job running the unchanging
//! signed starter, so macOS holds the starter responsible for the session rather
//! than the desktop app. When `launchd` or the starter is unavailable before the
//! Host starts, callers fall back to starting the Host directly.

#![cfg(target_os = "macos")]

use std::env;
use std::ffi::{CStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsFd, FromRawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use dure_code_signature::{AuditToken, SecRequirement};
use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, exact_local_process_generation,
    probe_local_process_generation,
};
use hmux_session_starter::desk::{Desk, Report};
use hmux_session_starter::order::{LABEL_PREFIX, Order};
use mach2::kern_return::KERN_SUCCESS;
use mach2::task::task_info;
use mach2::task_info::{TASK_AUDIT_TOKEN, TASK_AUDIT_TOKEN_COUNT};
use mach2::traps::mach_task_self;

use super::launcher::{HostLaunchPacket, HostSpawnFailure, INTERNAL_HOST_SUBCOMMAND};

/// Where the desktop app unpacks verified copies of `session-starter.tar`,
/// beside `~/.local/share/hebbian-ide-cli/versions/`.
const STARTER_INSTALL_SUBPATH: &str = ".local/share/hebbian-ide-cli/session-starter";
const STARTER_CURRENT_LINK: &str = "current";
const STARTER_APP_NAME: &str = "Dure.app";
const STARTER_EXECUTABLE_REL: &str = "Contents/MacOS/Dure";

/// Maximum wait for `launchd` + starter handshake before falling back to direct
/// Host spawn (before step 4, so no Host has received a launch packet yet).
/// Matches the starter's 5 s `ORDER_TIMEOUT` with >16x headroom over the
/// worst-case 40-concurrent full-CPU-load handshake measured on hosted macOS 15
/// (293.8 ms) and macOS 26 (305.9 ms).
const STARTER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const LAUNCHCTL_BOOTOUT_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_PROVE_GONE_TIMEOUT: Duration = Duration::from_secs(2);
const ENDED_REPORT_GRACE: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Darwin kernel 24.x corresponds to macOS 15 Sequoia (`LSMinimumSystemVersion`).
const MIN_DARWIN_MAJOR: u32 = 24;
/// `_CS_DARWIN_USER_TEMP_DIR` from `<unistd.h>`.
const CS_DARWIN_USER_TEMP_DIR: libc::c_int = 65537;

/// Result of attempting to start a Host through the macOS session starter.
pub(super) enum StarterAttempt {
    /// A Host process started (step 4 reached). Caller must not fall back to
    /// direct spawn.
    Started(StarterHost),
    /// The starter could not be used before any Host was started; caller may
    /// safely fall back to direct spawn.
    Fallback,
    /// A Host started but failed immediately before returning a usable handle.
    Failed(HostSpawnFailure),
}

/// A Host process started by the macOS session starter, before it reaches Ready.
pub(super) struct StarterHost {
    host_process: ProcessDescriptor,
    stdin: Option<File>,
    desk: Desk,
    starter_token: AuditToken,
    exit_status: Option<ExitStatus>,
    proven_gone: bool,
}

impl StarterHost {
    pub(super) fn process_descriptor(&self) -> &ProcessDescriptor {
        &self.host_process
    }

    pub(super) fn write_packet(&mut self, packet: &HostLaunchPacket) -> Result<(), String> {
        let Some(mut stdin) = self.stdin.take() else {
            return Err("Hmux host launch pipe is unavailable".to_string());
        };
        hmux_runtime_contract::write_json_frame(&mut stdin, packet).map_err(|e| e.to_string())
    }

    pub(super) fn drop_stdin(&mut self) {
        let _ = self.stdin.take();
    }

    /// Checks whether the starter reported Host exit or the exact Host process
    /// generation is already gone.
    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.exit_status {
            return Ok(Some(status));
        }
        match self.desk.hear(
            &self.starter_token,
            Instant::now() + Duration::from_millis(1),
        ) {
            Ok(Report::Ended(status)) => {
                self.exit_status = Some(status);
                self.proven_gone = true;
                return Ok(Some(status));
            }
            Ok(Report::Started(_) | Report::NotStarted(_)) => {}
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {}
            Err(error) => return Err(error),
        }
        if matches!(
            probe_local_process_generation(&self.host_process),
            Ok(LocalProcessGenerationStatus::Absent)
        ) {
            // The kernel can mark the Host as exiting/absent slightly before
            // the starter's `waitpid` returns and delivers `Report::Ended` over
            // Mach. Wait briefly so real exit codes (such as
            // `HOST_REGISTRATION_CAPACITY_EXIT_CODE`) are not lost.
            if let Ok(Report::Ended(status)) = self
                .desk
                .hear(&self.starter_token, Instant::now() + ENDED_REPORT_GRACE)
            {
                self.exit_status = Some(status);
                self.proven_gone = true;
                return Ok(Some(status));
            }
            self.proven_gone = true;
            // The starter may have exited without reporting; mark exited with a
            // generic non-zero status while preserving exact-gone proof.
            let status = ExitStatus::from_raw(1 << 8);
            self.exit_status = Some(status);
            return Ok(Some(status));
        }
        Ok(None)
    }

    /// Stops this exact Host process (without risking PID reuse) and proves it
    /// is gone before returning `Ok(())`.
    pub(super) fn stop_and_prove_gone(&mut self) -> Result<(), String> {
        self.drop_stdin();
        if self.proven_gone || self.exit_status.is_some() {
            return Ok(());
        }
        if matches!(self.try_wait(), Ok(Some(_))) {
            return Ok(());
        }
        match probe_local_process_generation(&self.host_process) {
            Ok(LocalProcessGenerationStatus::Absent) => {
                self.proven_gone = true;
                return Ok(());
            }
            Ok(LocalProcessGenerationStatus::Live) => {}
            Err(error) => {
                return Err(format!(
                    "could not verify Hmux Host process generation before stop: {error}"
                ));
            }
        }
        let pid = libc::pid_t::try_from(self.host_process.process_id)
            .map_err(|_| "Hmux Host process id does not fit pid_t".to_string())?;
        // Re-check generation right before signalling so a recycled PID is not
        // signalled.
        if matches!(
            probe_local_process_generation(&self.host_process),
            Ok(LocalProcessGenerationStatus::Live)
        ) {
            // SAFETY: `pid` is positive and verified to match the Host's exact
            // generation.
            let _ = unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let deadline = Instant::now() + STOP_PROVE_GONE_TIMEOUT;
        loop {
            if matches!(self.try_wait(), Ok(Some(_))) {
                return Ok(());
            }
            match probe_local_process_generation(&self.host_process) {
                Ok(LocalProcessGenerationStatus::Absent) => {
                    self.proven_gone = true;
                    return Ok(());
                }
                Ok(LocalProcessGenerationStatus::Live) => {}
                Err(error) => {
                    return Err(format!(
                        "could not verify Hmux Host process exit after stop: {error}"
                    ));
                }
            }
            if Instant::now() >= deadline {
                return Err("Hmux Host process did not exit after stop".to_string());
            }
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// The verified identity of the session starter Dure will hand orders to.
///
/// Dure checks the starter bundle on disk before submitting the `launchd` job,
/// and then checks the live kernel Mach audit token of the process that asks
/// for the order before transferring any environment, arguments, or file
/// descriptors.
struct VerifiedStarter {
    executable: PathBuf,
    pinned_requirement: SecRequirement,
    code_hash: String,
    euid: u32,
    ruid: u32,
}

struct FallbackContext<'a> {
    discovery_root: &'a Path,
    workspace_id: &'a str,
    session_id: &'a str,
    started_at: Instant,
}

impl FallbackContext<'_> {
    fn log(&self, step: &str, detail: &str) {
        let elapsed_ms = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::runtime_diagnostics::record_macos_starter_fallback(
            self.discovery_root,
            self.workspace_id,
            self.session_id,
            step,
            elapsed_ms,
            detail,
        );
        let line = format!(
            "macOS session starter fell back to direct Host launch at step {step} ({elapsed_ms}ms): {detail}"
        );
        crate::runtime_log(&line);
        let _ = writeln!(io::stderr(), "hmux-runtime: {line}");
    }
}

enum LoadStarterOutcome {
    NotEligible,
    MissingBundle,
    InvalidBundle,
    Ready(VerifiedStarter),
}

impl VerifiedStarter {
    fn load_installed() -> LoadStarterOutcome {
        if !cfg!(target_arch = "aarch64") || !macos_at_least_15() {
            return LoadStarterOutcome::NotEligible;
        }
        // Only start through the starter when this process already has Dure's
        // permissions and would be accepted by the starter's own caller check.
        let Some(own) = own_audit_token() else {
            return LoadStarterOutcome::NotEligible;
        };
        if !hmux_session_starter::caller::may_ask(&own) {
            return LoadStarterOutcome::NotEligible;
        }
        let Some(app_path) = installed_starter_app_path() else {
            return LoadStarterOutcome::MissingBundle;
        };
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        match Self::verify_bundle(
            &app_path,
            dure_code_signature::released_starter!(),
            euid,
            ruid,
        ) {
            Some(starter) => LoadStarterOutcome::Ready(starter),
            None => LoadStarterOutcome::InvalidBundle,
        }
    }

    fn verify_bundle(
        app_path: &Path,
        requirement_source: &str,
        euid: u32,
        ruid: u32,
    ) -> Option<Self> {
        let meta = fs::symlink_metadata(app_path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        let requirement = requirement_source.parse::<SecRequirement>().ok()?;
        let code_hash =
            dure_code_signature::sealed_code_hash_without_entitlements(app_path, &requirement)?;
        if code_hash.is_empty()
            || !code_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        // Bake the verified on-disk CDHash directly into the runtime
        // requirement so `SecCodeCheckValidity` itself pins the live process
        // to this exact starter build.
        let pinned_requirement = format!("{requirement_source} and cdhash H\"{code_hash}\"")
            .parse::<SecRequirement>()
            .ok()?;
        let executable = app_path.join(STARTER_EXECUTABLE_REL);
        let exe_meta = fs::symlink_metadata(&executable).ok()?;
        if exe_meta.file_type().is_symlink() || !exe_meta.is_file() {
            return None;
        }
        Some(Self {
            executable,
            pinned_requirement,
            code_hash,
            euid,
            ruid,
        })
    }

    /// Whether the Mach audit token `token` belongs to the exact verified
    /// session starter running under this user, with hardened runtime, zero
    /// entitlements, matching CodeDirectory hash, and itself as its own
    /// responsible process (started by `launchd`, not under another app).
    fn trusts(&self, token: &AuditToken) -> bool {
        // Words 1 and 3 of `audit_token_t` are `euid` and `ruid`.
        token[1] == self.euid
            && token[3] == self.ruid
            && dure_code_signature::meets_hardened_without_entitlements(
                token,
                &self.pinned_requirement,
                &self.code_hash,
            )
            && hmux_session_starter::caller::responsible_for(token) == Some(*token)
    }
}

/// Attempts to start an Hmux Host through the installed macOS session starter.
pub(super) fn try_spawn_host(
    executable: &Path,
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> StarterAttempt {
    let fallback = FallbackContext {
        discovery_root,
        workspace_id,
        session_id,
        started_at: Instant::now(),
    };
    let starter = match VerifiedStarter::load_installed() {
        LoadStarterOutcome::Ready(starter) => starter,
        LoadStarterOutcome::NotEligible => return StarterAttempt::Fallback,
        LoadStarterOutcome::MissingBundle => {
            fallback.log(
                "starter_not_installed",
                "installed session starter bundle not found",
            );
            return StarterAttempt::Fallback;
        }
        LoadStarterOutcome::InvalidBundle => {
            fallback.log(
                "starter_bundle_invalid",
                "installed session starter bundle failed verification",
            );
            return StarterAttempt::Fallback;
        }
    };
    let label = format!("{LABEL_PREFIX}{}", uuid::Uuid::new_v4().simple());
    let Some(order) = build_host_order(&label, executable) else {
        fallback.log("order_build", "Host executable path is not absolute");
        return StarterAttempt::Fallback;
    };
    spawn_via_launchd(
        &starter.executable,
        &order,
        |token| starter.trusts(token),
        STARTER_HANDSHAKE_TIMEOUT,
        &fallback,
    )
}

fn spawn_via_launchd(
    starter_executable: &Path,
    order: &Order,
    trusts: impl Fn(&AuditToken) -> bool,
    timeout: Duration,
    fallback: &FallbackContext<'_>,
) -> StarterAttempt {
    // Validate order encoding before touching `launchd` so an oversized or
    // malformed order never creates a transient job.
    if let Err(error) = order.encode() {
        fallback.log("order_encode", &error.to_string());
        return StarterAttempt::Fallback;
    }
    let desk = match Desk::open() {
        Ok(desk) => desk,
        Err(error) => {
            fallback.log("desk_open", &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let Some(plist_xml) = render_launchd_plist(&order.label, starter_executable, desk.name())
    else {
        fallback.log("plist_render", "launchd plist inputs contain invalid bytes");
        return StarterAttempt::Fallback;
    };
    let (stdin_read, stdin_write) = match cloexec_pipe() {
        Ok(pipe) => pipe,
        Err(error) => {
            fallback.log("pipe", &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let stdout_null = match OpenOptions::new().write(true).open("/dev/null") {
        Ok(file) => file,
        Err(error) => {
            fallback.log("stdio_devnull", &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let stderr_file = match host_stderr_file() {
        Ok(file) => file,
        Err(error) => {
            fallback.log("stdio_stderr", &error.to_string());
            return StarterAttempt::Fallback;
        }
    };

    let deadline = Instant::now() + timeout;
    let plist_file = match PlistFile::create(&plist_xml) {
        Ok(file) => file,
        Err(error) => {
            fallback.log("plist_create", &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let bootstrap_outcome = launchctl_bootstrap(plist_file.path(), deadline);
    // Delete the plist immediately after `launchctl bootstrap`; launchd does
    // not need it on disk once loaded.
    drop(plist_file);
    if let Err(detail) = bootstrap_outcome {
        // If `launchctl bootstrap` timed out right after launchd accepted the
        // job, remove the label so it does not linger until next backend start.
        if Instant::now() >= deadline {
            launchctl_bootout(&order.label);
        }
        fallback.log("launchctl_bootstrap", &detail);
        return StarterAttempt::Fallback;
    }

    let files = [stdin_read.as_fd(), stdout_null.as_fd(), stderr_file.as_fd()];
    let starter_token = match desk.give(order, files, trusts, deadline) {
        Ok(token) => token,
        Err(error) => {
            drop(stdin_write);
            launchctl_bootout(&order.label);
            fallback.log("desk_give", &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    // The starter now holds its own file descriptors for the Host; close our
    // copies of the child's ends so pipe EOF works as expected.
    drop(stdin_read);
    drop(stdout_null);
    drop(stderr_file);

    match desk.hear(&starter_token, deadline) {
        Ok(Report::Started(host_pid)) => {
            finish_started_host(host_pid, stdin_write, desk, starter_token)
        }
        Ok(Report::NotStarted(code)) => {
            drop(stdin_write);
            launchctl_bootout(&order.label);
            fallback.log("desk_hear", &format!("starter reported NotStarted({code})"));
            StarterAttempt::Fallback
        }
        Ok(Report::Ended(status)) => {
            drop(stdin_write);
            launchctl_bootout(&order.label);
            fallback.log(
                "desk_hear",
                &format!("starter reported Ended({status}) before Started"),
            );
            StarterAttempt::Fallback
        }
        Err(error) => {
            // Close stdin without sending any launch packet so any Host that
            // could race past a timeout reads EOF and exits without creating an
            // agent, then remove the launchd job and fall back safely.
            drop(stdin_write);
            launchctl_bootout(&order.label);
            fallback.log("desk_hear", &error.to_string());
            StarterAttempt::Fallback
        }
    }
}

fn finish_started_host(
    host_pid: u32,
    stdin_write: File,
    desk: Desk,
    starter_token: AuditToken,
) -> StarterAttempt {
    match exact_local_process_generation(host_pid) {
        Ok(host_process) => StarterAttempt::Started(StarterHost {
            host_process,
            stdin: Some(stdin_write),
            desk,
            starter_token,
            exit_status: None,
            proven_gone: false,
        }),
        Err(error) => {
            // No packet was sent; close stdin so the Host cannot start an agent.
            drop(stdin_write);
            if let Ok(Report::Ended(status)) =
                desk.hear(&starter_token, Instant::now() + Duration::from_millis(500))
            {
                return StarterAttempt::Failed(HostSpawnFailure::from_child_exit(
                    status,
                    format!("Hmux Host exited before ready: {status}"),
                ));
            }
            let gone = libc::pid_t::try_from(host_pid)
                .ok()
                .filter(|&pid| pid > 0)
                .is_some_and(|pid| {
                    // SAFETY: signal 0 only probes process existence for a positive pid.
                    let rc = unsafe { libc::kill(pid, 0) };
                    rc == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                });
            let message = format!("spawned Hmux Host process generation is unavailable: {error}");
            if gone {
                StarterAttempt::Failed(HostSpawnFailure::definite(message))
            } else {
                StarterAttempt::Failed(HostSpawnFailure::uncertain(message))
            }
        }
    }
}

fn build_host_order(label: &str, executable: &Path) -> Option<Order> {
    if !executable.is_absolute() {
        return None;
    }
    let folder = env::current_dir()
        .ok()
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/"));
    let stripped: std::collections::HashSet<String> =
        hmux_runtime_contract::launching_client_session_env_keys(
            env::vars_os().filter_map(|(key, _)| key.into_string().ok()),
        )
        .into_iter()
        .collect();
    let environment = env::vars_os()
        .filter(|(key, _)| {
            key != "HMUX_BROKER_TIMING_REQUEST"
                && key.to_str().is_none_or(|name| !stripped.contains(name))
        })
        .collect();
    Some(Order {
        label: label.to_string(),
        folder,
        umask: current_umask(),
        open_files: current_open_files_limit(),
        program: executable.to_path_buf(),
        arguments: vec![OsString::from(INTERNAL_HOST_SUBCOMMAND)],
        environment,
    })
}

fn installed_starter_app_path() -> Option<PathBuf> {
    let home = env::var_os("HOME").filter(|value| !value.is_empty())?;
    let root = PathBuf::from(home).join(STARTER_INSTALL_SUBPATH);
    let canonical_root = fs::canonicalize(&root).ok()?;
    let candidate = root.join(STARTER_CURRENT_LINK).join(STARTER_APP_NAME);
    let canonical_app = fs::canonicalize(&candidate).ok()?;
    canonical_app
        .starts_with(&canonical_root)
        .then_some(canonical_app)
}

fn own_audit_token() -> Option<AuditToken> {
    let mut token = AuditToken::default();
    let mut count = TASK_AUDIT_TOKEN_COUNT;
    // SAFETY: `token` holds 8 `u32` words matching `TASK_AUDIT_TOKEN_COUNT`.
    let code = unsafe {
        task_info(
            mach_task_self(),
            TASK_AUDIT_TOKEN,
            token.as_mut_ptr().cast(),
            &mut count,
        )
    };
    (code == KERN_SUCCESS && count == TASK_AUDIT_TOKEN_COUNT).then_some(token)
}

fn macos_at_least_15() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        darwin_release()
            .and_then(|release| parse_darwin_major(&release))
            .is_some_and(|major| major >= MIN_DARWIN_MAJOR)
    })
}

fn darwin_release() -> Option<String> {
    let mut buffer = [0u8; 64];
    let mut size = buffer.len();
    // SAFETY: `kern.osrelease` is a valid C string and `buffer` is writable for
    // `size` bytes.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.osrelease".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || size == 0 {
        return None;
    }
    let slice = &buffer[..size.min(buffer.len())];
    CStr::from_bytes_until_nul(slice)
        .ok()?
        .to_str()
        .ok()
        .map(str::to_string)
}

fn parse_darwin_major(release: &str) -> Option<u32> {
    release.split('.').next()?.parse::<u32>().ok()
}

fn current_umask() -> u32 {
    static UMASK_LOCK: Mutex<()> = Mutex::new(());
    let _guard = UMASK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Temporarily tighten to 0o077 rather than 0 so no concurrent creation can
    // observe a more permissive mask.
    // SAFETY: `umask` has no pointer arguments and cannot fail.
    let previous = unsafe { libc::umask(0o077) };
    // SAFETY: restores the previous mask immediately.
    unsafe { libc::umask(previous) };
    u32::from(previous)
}

fn current_open_files_limit() -> u64 {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is valid writable storage for `getrlimit`.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 && limit.rlim_cur > 0 {
        limit.rlim_cur
    } else {
        1024
    }
}

fn cloexec_pipe() -> io::Result<(File, File)> {
    let mut fds = [-1; 2];
    // SAFETY: `fds` is a valid two-element buffer for `pipe(2)`.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created by `pipe(2)` and have no other owner.
    let (read, write) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    for fd in [fds[0], fds[1]] {
        // SAFETY: `fd` is owned by `read` or `write` and valid for `F_SETFD`.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((read, write))
}

fn host_stderr_file() -> io::Result<File> {
    if let Some(path) = env::var_os("HMUX_RUNTIME_LOG").filter(|value| !value.is_empty())
        && let Ok(file) = OpenOptions::new().create(true).append(true).open(path)
    {
        return Ok(file);
    }
    OpenOptions::new().write(true).open("/dev/null")
}

fn render_launchd_plist(
    label: &str,
    starter_executable: &Path,
    service_name: &str,
) -> Option<String> {
    let exe = starter_executable.to_str()?;
    if exe.contains('\0') || label.contains('\0') || service_name.contains('\0') {
        return None;
    }
    Some(format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
            "<plist version=\"1.0\">\n",
            "<dict>\n",
            "\t<key>Label</key>\n",
            "\t<string>{label}</string>\n",
            "\t<key>ProgramArguments</key>\n",
            "\t<array>\n",
            "\t\t<string>{exe}</string>\n",
            "\t\t<string>{service}</string>\n",
            "\t</array>\n",
            "\t<key>RunAtLoad</key>\n",
            "\t<true/>\n",
            "\t<key>KeepAlive</key>\n",
            "\t<false/>\n",
            "\t<key>AbandonProcessGroup</key>\n",
            "\t<true/>\n",
            "\t<key>ProcessType</key>\n",
            "\t<string>Interactive</string>\n",
            "</dict>\n",
            "</plist>\n",
        ),
        label = escape_xml(label),
        exe = escape_xml(exe),
        service = escape_xml(service_name),
    ))
}

fn escape_xml(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

struct PlistFile {
    path: PathBuf,
}

impl PlistFile {
    fn create(contents: &str) -> io::Result<Self> {
        let dir = private_plist_dir()?;
        let name = format!(
            "dure-session-starter-{}.plist",
            uuid::Uuid::new_v4().simple()
        );
        let path = dir.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        // Construct `Self` before writing so any write error removes the file
        // via `Drop`.
        let plist = Self { path };
        file.write_all(contents.as_bytes())?;
        Ok(plist)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

/// Returns a private, owner-only (`0700`) directory owned by `geteuid()` for
/// transient `launchd` plists without trusting `$TMPDIR`.
fn private_plist_dir() -> io::Result<PathBuf> {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if let Some(dir) = darwin_user_temp_dir().and_then(|dir| private_owned_dir(&dir, euid)) {
        return Ok(dir);
    }
    let home = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| io::Error::other("HOME is unavailable for private plist directory"))?;
    let fallback = PathBuf::from(home)
        .join(STARTER_INSTALL_SUBPATH)
        .join(".plists");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&fallback)?;
    let meta = fs::symlink_metadata(&fallback)?;
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private plist directory is not owned by the current user",
        ));
    }
    fs::set_permissions(&fallback, fs::Permissions::from_mode(0o700))?;
    Ok(fallback)
}

fn darwin_user_temp_dir() -> Option<PathBuf> {
    // SAFETY: `confstr` with null buffer returns required buffer size including NUL.
    let needed = unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 4096 {
        return None;
    }
    let mut buf = vec![0u8; needed];
    // SAFETY: `buf` is writable for `buf.len()` bytes.
    let written =
        unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    if written == 0 || written > buf.len() {
        return None;
    }
    let bytes = CStr::from_bytes_until_nul(&buf[..written]).ok()?.to_bytes();
    (!bytes.is_empty()).then(|| PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

fn private_owned_dir(path: &Path, euid: u32) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    let meta = fs::symlink_metadata(&canonical).ok()?;
    (!meta.file_type().is_symlink()
        && meta.is_dir()
        && meta.uid() == euid
        && (meta.mode() & 0o077) == 0)
        .then_some(canonical)
}

impl Drop for PlistFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn launchctl_bootstrap(plist_path: &Path, deadline: Instant) -> Result<(), String> {
    // SAFETY: `getuid` has no arguments and cannot fail.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let mut command = Command::new("/bin/launchctl");
    command
        .arg("bootstrap")
        .arg(&domain)
        .arg(plist_path)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    run_bounded(command, deadline)
}

fn launchctl_bootout(label: &str) {
    // SAFETY: `getuid` has no arguments and cannot fail.
    let service = format!("gui/{}/{label}", unsafe { libc::getuid() });
    let mut command = Command::new("/bin/launchctl");
    command
        .args(["bootout", &service])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = run_bounded(command, Instant::now() + LAUNCHCTL_BOOTOUT_TIMEOUT);
}

fn run_bounded(mut command: Command, deadline: Instant) -> Result<(), String> {
    let mut child = command
        .spawn()
        .map_err(|error| format!("spawn failed: {error}"))?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("exited with {status}")),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL_INTERVAL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".to_string());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("wait failed: {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn darwin_major_version_check_gates_macos_15_and_newer() {
        assert_eq!(parse_darwin_major("23.6.0"), Some(23));
        assert_eq!(parse_darwin_major("24.0.0"), Some(24));
        assert_eq!(parse_darwin_major("25.7.3"), Some(25));
        assert_eq!(parse_darwin_major(""), None);
        assert!(parse_darwin_major("23.6.0").unwrap() < MIN_DARWIN_MAJOR);
        assert!(parse_darwin_major("24.0.0").unwrap() >= MIN_DARWIN_MAJOR);
    }

    #[test]
    fn launchd_plist_escapes_xml_and_sets_expected_keys() {
        let plist = render_launchd_plist(
            "io.hebbian.ade.session.abc123",
            Path::new("/Users/a&b/Library/Dure's <App>/Contents/MacOS/Dure"),
            "io.hebbian.ade.session-starter.0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        assert!(plist.contains("<string>io.hebbian.ade.session.abc123</string>"));
        assert!(plist.contains(
            "<string>/Users/a&amp;b/Library/Dure&apos;s &lt;App&gt;/Contents/MacOS/Dure</string>"
        ));
        assert!(plist.contains("<key>AbandonProcessGroup</key>\n\t<true/>"));
        assert!(plist.contains("<key>ProcessType</key>\n\t<string>Interactive</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n\t<false/>"));
    }

    #[test]
    fn verified_starter_rejects_unsigned_caller_and_non_starter_bundles() {
        let token = own_audit_token().unwrap();
        // A test binary is not Developer ID signed, so it is refused.
        let req: SecRequirement = dure_code_signature::released_starter!().parse().unwrap();
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        let starter = VerifiedStarter {
            executable: PathBuf::from("/nonexistent"),
            pinned_requirement: req,
            code_hash: "a".repeat(40),
            euid,
            ruid,
        };
        assert!(!starter.trusts(&token));
        // Wrong euid and wrong ruid are both refused immediately.
        let mut wrong_euid = token;
        wrong_euid[1] = wrong_euid[1].wrapping_add(1);
        assert!(!starter.trusts(&wrong_euid));
        let mut wrong_ruid = token;
        wrong_ruid[3] = wrong_ruid[3].wrapping_add(1);
        assert!(!starter.trusts(&wrong_ruid));

        // An ad-hoc bundle on disk fails Developer ID verification.
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Dure.app");
        let contents = app.join("Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::copy("/usr/bin/true", contents.join("MacOS/Dure")).unwrap();
        fs::write(
            contents.join("Info.plist"),
            "<plist version=\"1.0\"><dict>\
             <key>CFBundleExecutable</key><string>Dure</string>\
             <key>CFBundleIdentifier</key><string>io.hebbian.ade</string>\
             <key>CFBundleShortVersionString</key><string>0.0.1</string>\
             <key>CFBundleVersion</key><string>0</string>\
             <key>LSUIElement</key><true/>\
             </dict></plist>",
        )
        .unwrap();
        assert!(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            VerifiedStarter::verify_bundle(
                &app,
                dure_code_signature::released_starter!(),
                euid,
                ruid
            )
            .is_none()
        );
    }

    const HELPER_SERVICE_ENV: &str = "HMUX_TEST_STARTER_HELPER_SERVICE";
    const HELPER_PARENT_PID_ENV: &str = "HMUX_TEST_STARTER_HELPER_PARENT_PID";

    #[test]
    #[ignore = "subprocess helper invoked by macos_starter tests"]
    fn starter_subprocess_helper() {
        let Some(service) = env::var(HELPER_SERVICE_ENV).ok() else {
            return;
        };
        let parent_pid: u32 = env::var(HELPER_PARENT_PID_ENV)
            .expect("parent pid")
            .parse()
            .expect("numeric parent pid");
        let _ = hmux_session_starter::serve(&service, |token| token[5] == parent_pid, || true);
    }

    fn spawn_starter_helper(service: &str) -> std::process::Child {
        let exe = env::current_exe().unwrap();
        Command::new(exe)
            .args([
                "--exact",
                "host::macos_starter::tests::starter_subprocess_helper",
                "--ignored",
                "--nocapture",
            ])
            .env(HELPER_SERVICE_ENV, service)
            .env(HELPER_PARENT_PID_ENV, std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn starter_handover_delivers_stdin_reports_exit_and_stops_exact_host() {
        let desk = Desk::open().unwrap();
        let mut helper = spawn_starter_helper(desk.name());
        let helper_pid = helper.id();
        let is_helper = move |token: &AuditToken| token[5] == helper_pid;

        let (stdin_read, stdin_write) = cloexec_pipe().unwrap();
        let (mut output_read, output_write) = cloexec_pipe().unwrap();
        let stderr_null = OpenOptions::new().write(true).open("/dev/null").unwrap();
        let order = Order {
            label: format!("{LABEL_PREFIX}test-handover"),
            folder: PathBuf::from("/"),
            umask: 0o022,
            open_files: 256,
            program: PathBuf::from("/bin/sh"),
            arguments: vec![OsString::from("-c"), OsString::from("cat; exit 42")],
            environment: vec![],
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let starter_token = desk
            .give(
                &order,
                [
                    stdin_read.as_fd(),
                    output_write.as_fd(),
                    stderr_null.as_fd(),
                ],
                is_helper,
                deadline,
            )
            .unwrap();
        drop(stdin_read);
        drop(output_write);
        drop(stderr_null);

        let Report::Started(host_pid) = desk.hear(&starter_token, deadline).unwrap() else {
            panic!("expected Report::Started");
        };
        let StarterAttempt::Started(mut host) =
            finish_started_host(host_pid, stdin_write, desk, starter_token)
        else {
            panic!("expected StarterAttempt::Started");
        };
        host.stdin
            .take()
            .unwrap()
            .write_all(b"hello-from-desk")
            .unwrap();
        let mut echoed = String::new();
        output_read.read_to_string(&mut echoed).unwrap();
        assert_eq!(echoed, "hello-from-desk");

        let wait_deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = host.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < wait_deadline, "timed out waiting for exit");
            thread::sleep(POLL_INTERVAL);
        };
        assert_eq!(status.code(), Some(42));
        assert!(host.stop_and_prove_gone().is_ok());
        let _ = helper.wait();
    }

    #[test]
    fn starter_stop_kills_and_proves_live_host_gone() {
        let desk = Desk::open().unwrap();
        let mut helper = spawn_starter_helper(desk.name());
        let helper_pid = helper.id();
        let is_helper = move |token: &AuditToken| token[5] == helper_pid;

        let (stdin_read, stdin_write) = cloexec_pipe().unwrap();
        let null = OpenOptions::new().write(true).open("/dev/null").unwrap();
        let order = Order {
            label: format!("{LABEL_PREFIX}test-stop"),
            folder: PathBuf::from("/"),
            umask: 0o022,
            open_files: 256,
            program: PathBuf::from("/bin/sleep"),
            arguments: vec![OsString::from("30")],
            environment: vec![],
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let starter_token = desk
            .give(
                &order,
                [stdin_read.as_fd(), null.as_fd(), null.as_fd()],
                is_helper,
                deadline,
            )
            .unwrap();
        drop(stdin_read);
        drop(null);

        let Report::Started(host_pid) = desk.hear(&starter_token, deadline).unwrap() else {
            panic!("expected Report::Started");
        };
        let StarterAttempt::Started(mut host) =
            finish_started_host(host_pid, stdin_write, desk, starter_token)
        else {
            panic!("expected StarterAttempt::Started");
        };
        assert!(host.stop_and_prove_gone().is_ok());
        assert_eq!(
            probe_local_process_generation(host.process_descriptor()).unwrap(),
            LocalProcessGenerationStatus::Absent
        );
        let _ = helper.wait();
    }

    #[test]
    fn plist_file_is_owner_only_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let path = {
            let plist = PlistFile::create("<plist/>").unwrap();
            let path = plist.path().to_path_buf();
            let meta = fs::symlink_metadata(&path).unwrap();
            assert!(meta.is_file());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            path
        };
        assert!(!path.exists());
    }

    #[test]
    fn verified_starter_accepts_the_committed_signed_starter_bundle() {
        let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../src-tauri/resources/session-starter/session-starter.tar");
        if !archive.is_file() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let status = Command::new("/usr/bin/tar")
            .args(["-xf"])
            .arg(&archive)
            .args(["-C"])
            .arg(root.path())
            .status()
            .unwrap();
        assert!(status.success());
        let app = root.path().join(STARTER_APP_NAME);
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        let verified = VerifiedStarter::verify_bundle(
            &app,
            dure_code_signature::released_starter!(),
            euid,
            ruid,
        )
        .expect("the committed signed session starter must pass production verification");
        assert_eq!(verified.code_hash.len(), 40);
        assert_eq!(verified.executable, app.join(STARTER_EXECUTABLE_REL));
    }

    #[test]
    fn fallback_records_the_step_it_stopped_at() {
        let root = tempfile::tempdir().unwrap();
        let fallback = FallbackContext {
            discovery_root: root.path(),
            workspace_id: "ws-fallback",
            session_id: "sess-fallback",
            started_at: Instant::now(),
        };
        let invalid_order = Order {
            label: "not-a-session-label".to_string(),
            folder: PathBuf::from("/"),
            umask: 0o022,
            open_files: 256,
            program: PathBuf::from("/bin/true"),
            arguments: vec![OsString::from("bad\0arg")],
            environment: vec![],
        };
        assert!(matches!(
            spawn_via_launchd(
                Path::new("/nonexistent/Dure"),
                &invalid_order,
                |_| false,
                Duration::from_millis(50),
                &fallback,
            ),
            StarterAttempt::Fallback
        ));
        let log_path = root
            .path()
            .join(".diagnostics/runtime-v1/starter-fallback.jsonl");
        let content = fs::read_to_string(&log_path).expect("fallback log must be written");
        let record: serde_json::Value =
            serde_json::from_str(content.trim()).expect("valid jsonl fallback record");
        assert_eq!(record["event"], "macos_starter_fallback");
        assert_eq!(record["workspaceId"], "ws-fallback");
        assert_eq!(record["sessionId"], "sess-fallback");
        assert_eq!(record["step"], "order_encode");
        assert!(record["elapsedMs"].is_u64());
        assert!(!record["detail"].as_str().unwrap_or_default().is_empty());
    }
}
