//! Starting Hmux Hosts on macOS through the pre-signed session starter via
//! `launchd` (#4060).
//!
//! Each Host starts under its own transient `launchd` job running the unchanging
//! signed starter, so macOS holds the starter responsible for the session rather
//! than the desktop app. When `launchd` or the starter is unavailable before the
//! Host starts, callers fall back to starting the Host directly.

#![cfg(target_os = "macos")]

use std::env;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::thread;
use std::time::{Duration, Instant};

use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, exact_local_process_generation,
    probe_local_process_generation,
};
use hmux_session_starter::client::{
    AuditToken, LaunchStep, LoadStarterOutcome, StartedProcess, VerifiedStarter,
    current_open_files_limit, current_umask, launch_via_launchd_until, random_session_label,
    validate_order,
};
use hmux_session_starter::desk::{Desk, Report};
use hmux_session_starter::order::Order;

use super::launcher::{HostLaunchPacket, HostSpawnFailure, INTERNAL_HOST_SUBCOMMAND};

/// Maximum wait for `launchd` + starter handshake before falling back to direct
/// Host spawn (before step 4, so no Host has received a launch packet yet).
/// Matches the starter's 5 s `ORDER_TIMEOUT` with ~4x headroom over the
/// worst-case 40-concurrent full-CPU-load handshake measured on hosted macOS 15,
/// 26, and 27 (1,281.0 ms).
const STARTER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const LAUNCHCTL_BOOTOUT_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_PROVE_GONE_TIMEOUT: Duration = Duration::from_secs(2);
const ENDED_REPORT_GRACE: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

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

struct FallbackContext<'a> {
    discovery_root: &'a Path,
    workspace_id: &'a str,
    session_id: &'a str,
    started_at: Instant,
}

impl FallbackContext<'_> {
    fn log(&self, step: LaunchStep, detail: &str) {
        let step_name = step.as_str();
        let elapsed_ms = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::runtime_diagnostics::record_macos_starter_fallback(
            self.discovery_root,
            self.workspace_id,
            self.session_id,
            step_name,
            elapsed_ms,
            detail,
        );
        let line = format!(
            "macOS session starter fell back to direct Host launch at step {step_name} ({elapsed_ms}ms): {detail}"
        );
        crate::runtime_log(&line);
        let _ = writeln!(io::stderr(), "hmux-runtime: {line}");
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
                LaunchStep::StarterNotInstalled,
                "installed session starter bundle not found",
            );
            return StarterAttempt::Fallback;
        }
        LoadStarterOutcome::InvalidBundle => {
            fallback.log(
                LaunchStep::StarterBundleInvalid,
                "installed session starter bundle failed verification",
            );
            return StarterAttempt::Fallback;
        }
    };
    let label = match random_session_label() {
        Ok(label) => label,
        Err(error) => {
            fallback.log(LaunchStep::OrderBuild, &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let Some(order) = build_host_order(&label, executable) else {
        fallback.log(
            LaunchStep::OrderBuild,
            "Host executable path is not absolute",
        );
        return StarterAttempt::Fallback;
    };
    spawn_via_launchd(
        starter.executable(),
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
    if let Err(error) = validate_order(order) {
        fallback.log(LaunchStep::OrderEncode, &error.to_string());
        return StarterAttempt::Fallback;
    }
    let stdout_null = match OpenOptions::new().write(true).open("/dev/null") {
        Ok(file) => OwnedFd::from(file),
        Err(error) => {
            fallback.log(LaunchStep::StdioDevNull, &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let stderr_file = match host_stderr_file() {
        Ok(file) => OwnedFd::from(file),
        Err(error) => {
            fallback.log(LaunchStep::StdioStderr, &error.to_string());
            return StarterAttempt::Fallback;
        }
    };
    let handshake_deadline = Instant::now() + timeout;
    let total_deadline = handshake_deadline + LAUNCHCTL_BOOTOUT_TIMEOUT;
    match launch_via_launchd_until(
        starter_executable,
        order,
        stdout_null,
        stderr_file,
        trusts,
        fallback.started_at,
        handshake_deadline,
        total_deadline,
        LAUNCHCTL_BOOTOUT_TIMEOUT,
    ) {
        Ok(started) => finish_started_host(started),
        Err(failure) => {
            fallback.log(failure.step, &failure.detail);
            StarterAttempt::Fallback
        }
    }
}

fn finish_started_host(started: StartedProcess) -> StarterAttempt {
    let StartedProcess {
        pid: host_pid,
        stdin: stdin_write,
        desk,
        starter_token,
    } = started;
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

fn host_stderr_file() -> io::Result<File> {
    if let Some(path) = env::var_os("HMUX_RUNTIME_LOG").filter(|value| !value.is_empty())
        && let Ok(file) = OpenOptions::new().create(true).append(true).open(path)
    {
        return Ok(file);
    }
    OpenOptions::new().write(true).open("/dev/null")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_session_starter::client::cloexec_pipe;
    use hmux_session_starter::order::LABEL_PREFIX;
    use std::fs;
    use std::io::Read;
    use std::os::fd::AsFd;
    use std::process::{Command, Stdio};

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
        let StarterAttempt::Started(mut host) = finish_started_host(StartedProcess {
            pid: host_pid,
            stdin: stdin_write,
            desk,
            starter_token,
        }) else {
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
        let StarterAttempt::Started(mut host) = finish_started_host(StartedProcess {
            pid: host_pid,
            stdin: stdin_write,
            desk,
            starter_token,
        }) else {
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
