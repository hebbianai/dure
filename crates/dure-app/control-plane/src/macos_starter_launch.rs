//! Moving `dure-control-plane serve` on macOS under Dure's pre-signed session
//! starter via `launchd` (#4060).
//!
//! Mirrors `hmux_local_platform::user_scope::rerun_in_own_scope()` on Linux and
//! Windows: before Tokio threads, locks, descriptors, or the store are opened,
//! `serve` asks Dure's unchanging signed starter to launch `current_exe()` with
//! the same `serve` arguments and environment plus a one-shot handoff mark.
//!
//! Safety against a double backend on a first start (where no expected
//! generation exists yet):
//! - The second `serve` removes the handoff mark immediately and blocks reading
//!   one go-byte on `stdin` before touching anything. If `stdin` hits EOF
//!   without that byte, it exits `0` immediately.
//! - The first `serve` writes that go-byte only after `Report::Started`. Once
//!   the byte is written, it never serves itself; it forwards the second
//!   `serve`'s exit status (or exits `0` after the CLI's 15 s start wait).
//! - On any failure before the byte is written (within the 3 s total budget,
//!   `launchctl bootout` included), the first `serve` closes the pipe with zero
//!   bytes written, cleans up, records a structured `backend_log` fallback
//!   event without touching `stderr`, and continues serving in place.

#[cfg(any(target_os = "macos", test))]
use std::io::{self, Read, Write};
#[cfg(any(target_os = "macos", all(test, unix)))]
use std::process::ExitStatus;
use std::time::Duration;

use crate::backend_log::event::{StarterStep, SystemCode};

/// One-shot environment mark passed from the first `serve` to the second so
/// the second does not ask for a starter again. Removed immediately on entry
/// so children spawned by the backend never inherit it.
#[cfg(target_os = "macos")]
const STARTER_HANDOFF_MARK: &str = "DURE_CONTROL_PLANE_STARTER_HANDOFF";

/// Single byte written by the first `serve` to the second `serve`'s `stdin`
/// once `Report::Started` arrives, committing ownership to the second process.
#[cfg(any(target_os = "macos", test))]
const GO_BYTE: u8 = b'1';

/// Total budget for the backend's starter attempt, including `launchctl bootout`
/// cleanup on failure. The CLI waits 15 s in total including store migration.
#[cfg(target_os = "macos")]
const BACKEND_STARTER_TOTAL_BUDGET: Duration = Duration::from_secs(3);

/// Handshake portion of the 3 s budget, reserving 500 ms for `launchctl bootout`
/// if `bootstrap`, `give`, or `hear` times out.
#[cfg(target_os = "macos")]
const BACKEND_STARTER_HANDSHAKE_BUDGET: Duration = Duration::from_millis(2_500);

/// How long the first `serve` waits after sending the go-byte to forward an
/// early exit status (such as `GENERATION_RUNNING_STATUS` or a start failure)
/// to the CLI before exiting `0` while the backend keeps running.
#[cfg(target_os = "macos")]
const CLI_WAIT_TIMEOUT: Duration = Duration::from_secs(15);

/// Structured fallback fact recorded via `backend_log::record_once_open` when
/// an eligible macOS `serve` falls back to running in place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StarterFallback {
    pub step: StarterStep,
    pub code: Option<SystemCode>,
    pub elapsed: Duration,
}

#[cfg(any(target_os = "macos", test))]
fn wait_for_go_byte(reader: &mut impl Read) -> bool {
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(1) => return byte[0] == GO_BYTE,
            Ok(_) => return false,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn send_go_byte(writer: &mut impl Write) -> io::Result<()> {
    loop {
        match writer.write(&[GO_BYTE]) {
            Ok(1) => return Ok(()),
            Ok(_) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn exit_code_for_status(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    use std::os::unix::process::ExitStatusExt;
    if let Some(signal) = status.signal() {
        return 128 + signal;
    }
    1
}

#[cfg(target_os = "macos")]
mod macos {
    use std::env;
    use std::ffi::OsString;
    use std::fs::OpenOptions;
    use std::io;
    use std::os::fd::{AsFd, OwnedFd};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use hmux_session_starter::client::{
        LaunchFailure, LaunchStep, LoadStarterOutcome, StartedProcess, VerifiedStarter,
        current_open_files_limit, current_umask, launch_via_launchd_until, launchctl_bootout,
        random_session_label,
    };
    use hmux_session_starter::desk::Report;
    use hmux_session_starter::order::Order;

    use super::{
        BACKEND_STARTER_HANDSHAKE_BUDGET, BACKEND_STARTER_TOTAL_BUDGET, CLI_WAIT_TIMEOUT,
        STARTER_HANDOFF_MARK, StarterFallback, exit_code_for_status, send_go_byte,
        wait_for_go_byte,
    };
    use crate::backend_log::event::{StarterStep, SystemCode};

    fn map_step(step: LaunchStep) -> StarterStep {
        match step {
            LaunchStep::StarterNotInstalled => StarterStep::StarterNotInstalled,
            LaunchStep::StarterBundleInvalid => StarterStep::StarterBundleInvalid,
            LaunchStep::OrderBuild => StarterStep::OrderBuild,
            LaunchStep::OrderEncode => StarterStep::OrderEncode,
            LaunchStep::DeskOpen => StarterStep::DeskOpen,
            LaunchStep::PlistRender => StarterStep::PlistRender,
            LaunchStep::Pipe => StarterStep::Pipe,
            LaunchStep::StdioDevNull => StarterStep::StdioDevNull,
            LaunchStep::StdioStderr => StarterStep::StdioStderr,
            LaunchStep::PlistCreate => StarterStep::PlistCreate,
            LaunchStep::LaunchctlBootstrap => StarterStep::LaunchctlBootstrap,
            LaunchStep::DeskGive => StarterStep::DeskGive,
            LaunchStep::DeskHear => StarterStep::DeskHear,
            LaunchStep::NotStarted => StarterStep::NotStarted,
            LaunchStep::EndedBeforeStarted => StarterStep::EndedBeforeStarted,
            LaunchStep::CommitWrite => StarterStep::CommitWrite,
        }
    }

    fn fallback_from_failure(failure: &LaunchFailure) -> StarterFallback {
        StarterFallback {
            step: map_step(failure.step),
            code: failure.os_code.map(SystemCode),
            elapsed: failure.elapsed,
        }
    }

    pub(super) fn build_serve_order(
        label: String,
        program: PathBuf,
        arguments: Vec<OsString>,
        folder: PathBuf,
        environment: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Option<Order> {
        if !program.is_absolute() || arguments.first().is_none_or(|arg| arg != "serve") {
            return None;
        }
        let folder = if folder.is_absolute() {
            folder
        } else {
            PathBuf::from("/")
        };
        let mut env_pairs: Vec<(OsString, OsString)> = environment
            .into_iter()
            .filter(|(key, _)| key != STARTER_HANDOFF_MARK)
            .collect();
        env_pairs.push((OsString::from(STARTER_HANDOFF_MARK), OsString::from("1")));
        Some(Order {
            label,
            folder,
            umask: current_umask(),
            open_files: current_open_files_limit(),
            program,
            arguments,
            environment: env_pairs,
        })
    }

    pub(super) fn redirect_stdin_to_devnull() {
        let fd = loop {
            // SAFETY: `/dev/null` is a valid C string.
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
            if fd != -1 {
                break fd;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return;
            }
        };
        if fd != libc::STDIN_FILENO {
            // SAFETY: `fd` is open and `STDIN_FILENO` is 0.
            while unsafe { libc::dup2(fd, libc::STDIN_FILENO) } == -1 {
                if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    break;
                }
            }
            // SAFETY: `fd` is distinct from `STDIN_FILENO` and owned here.
            unsafe { libc::close(fd) };
        }
    }

    /// Writes the single commit byte to `started.stdin` and, once written,
    /// waits until the starter reports `Report::Ended` or `wait_timeout`
    /// elapses.
    ///
    /// Returns `Ok(exit_code)` once the commit byte was sent (the caller must
    /// exit with that code and never serve in place). Returns `Err(fallback)`
    /// only if zero bytes were written, after closing the pipe and removing
    /// `label` within `total_deadline`.
    pub(super) fn handoff_after_started(
        mut started: StartedProcess,
        label: &str,
        started_at: Instant,
        total_deadline: Instant,
        wait_timeout: Duration,
    ) -> Result<i32, StarterFallback> {
        if let Err(error) = send_go_byte(&mut started.stdin) {
            drop(started.stdin);
            launchctl_bootout(label, total_deadline);
            return Err(StarterFallback {
                step: StarterStep::CommitWrite,
                code: error.raw_os_error().map(SystemCode),
                elapsed: started_at.elapsed(),
            });
        }
        // Commit point crossed: the second `serve` now owns startup. Close the
        // pipe write end cleanly and never fall back to serving in this process.
        drop(started.stdin);
        let wait_deadline = Instant::now() + wait_timeout;
        loop {
            match started.desk.hear(&started.starter_token, wait_deadline) {
                Ok(Report::Ended(status)) => return Ok(exit_code_for_status(status)),
                Ok(Report::Started(_) | Report::NotStarted(_)) => {
                    if Instant::now() >= wait_deadline {
                        return Ok(0);
                    }
                }
                Err(_) => return Ok(0),
            }
        }
    }

    /// # Safety
    ///
    /// No other thread may run in this process yet: this function removes
    /// `STARTER_HANDOFF_MARK` from the process environment.
    pub(super) unsafe fn rerun() -> Option<StarterFallback> {
        let had_mark = env::var_os(STARTER_HANDOFF_MARK).is_some();
        if had_mark {
            // SAFETY: caller guarantees no other thread runs yet.
            unsafe { env::remove_var(STARTER_HANDOFF_MARK) };
            let mut stdin = io::stdin().lock();
            if !wait_for_go_byte(&mut stdin) {
                std::process::exit(0);
            }
            drop(stdin);
            redirect_stdin_to_devnull();
            return None;
        }

        let started_at = Instant::now();
        let total_deadline = started_at + BACKEND_STARTER_TOTAL_BUDGET;
        let handshake_deadline = started_at + BACKEND_STARTER_HANDSHAKE_BUDGET;

        let starter = match VerifiedStarter::load_installed() {
            LoadStarterOutcome::Ready(starter) => starter,
            LoadStarterOutcome::NotEligible => return None,
            LoadStarterOutcome::MissingBundle => {
                return Some(StarterFallback {
                    step: StarterStep::StarterNotInstalled,
                    code: None,
                    elapsed: started_at.elapsed(),
                });
            }
            LoadStarterOutcome::InvalidBundle => {
                return Some(StarterFallback {
                    step: StarterStep::StarterBundleInvalid,
                    code: None,
                    elapsed: started_at.elapsed(),
                });
            }
        };

        let label = match random_session_label() {
            Ok(label) => label,
            Err(error) => {
                return Some(StarterFallback {
                    step: StarterStep::OrderBuild,
                    code: error.raw_os_error().map(SystemCode),
                    elapsed: started_at.elapsed(),
                });
            }
        };
        let program = match env::current_exe() {
            Ok(program) => program,
            Err(error) => {
                return Some(StarterFallback {
                    step: StarterStep::OrderBuild,
                    code: error.raw_os_error().map(SystemCode),
                    elapsed: started_at.elapsed(),
                });
            }
        };
        let arguments: Vec<OsString> = env::args_os().skip(1).collect();
        let folder = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let Some(order) = build_serve_order(label, program, arguments, folder, env::vars_os())
        else {
            return Some(StarterFallback {
                step: StarterStep::OrderBuild,
                code: Some(SystemCode(libc::EINVAL)),
                elapsed: started_at.elapsed(),
            });
        };

        let stdout_null = match OpenOptions::new().write(true).open("/dev/null") {
            Ok(file) => OwnedFd::from(file),
            Err(error) => {
                return Some(StarterFallback {
                    step: StarterStep::StdioDevNull,
                    code: error.raw_os_error().map(SystemCode),
                    elapsed: started_at.elapsed(),
                });
            }
        };
        let stderr_dup = match io::stderr().as_fd().try_clone_to_owned() {
            Ok(fd) => fd,
            Err(error) => {
                return Some(StarterFallback {
                    step: StarterStep::StdioStderr,
                    code: error.raw_os_error().map(SystemCode),
                    elapsed: started_at.elapsed(),
                });
            }
        };

        let started = match launch_via_launchd_until(
            starter.executable(),
            &order,
            stdout_null,
            stderr_dup,
            |token| starter.trusts(token),
            started_at,
            handshake_deadline,
            total_deadline,
            BACKEND_STARTER_TOTAL_BUDGET,
        ) {
            Ok(started) => started,
            Err(failure) => return Some(fallback_from_failure(&failure)),
        };

        match handoff_after_started(
            started,
            &order.label,
            started_at,
            total_deadline,
            CLI_WAIT_TIMEOUT,
        ) {
            Ok(exit_code) => std::process::exit(exit_code),
            Err(fallback) => Some(fallback),
        }
    }
}

/// Moves `dure-control-plane serve` on macOS under Dure's pre-signed session
/// starter, returning `None` when serving normally (either as the second
/// `serve` after receiving its go-byte, or when not eligible) and
/// `Some(fallback)` when an eligible starter attempt fell back before the
/// go-byte.
///
/// Once the go-byte is written to the second `serve`, the first process exits
/// directly from this function with the second process's exit status (or `0`
/// after the CLI's 15 s wait) and never returns.
///
/// # Safety
///
/// No other thread may run in this process yet: on macOS this removes
/// `STARTER_HANDOFF_MARK` from the process environment.
#[cfg(target_os = "macos")]
pub unsafe fn rerun_via_starter() -> Option<StarterFallback> {
    // SAFETY: caller upholds single-threaded precondition.
    unsafe { macos::rerun() }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct InterruptedOnceReader<'a> {
        inner: Cursor<&'a [u8]>,
        interrupted: bool,
    }

    impl Read for InterruptedOnceReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            self.inner.read(buf)
        }
    }

    struct FailingWriter(io::ErrorKind);

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(self.0))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn go_byte_gate_accepts_only_the_go_byte_and_rejects_eof_or_wrong_byte() {
        assert!(wait_for_go_byte(&mut Cursor::new(&[GO_BYTE][..])));
        assert!(wait_for_go_byte(&mut InterruptedOnceReader {
            inner: Cursor::new(&[GO_BYTE][..]),
            interrupted: false,
        }));
        assert!(!wait_for_go_byte(&mut Cursor::new(&[][..])));
        assert!(!wait_for_go_byte(&mut Cursor::new(&b"0"[..])));
        assert!(!wait_for_go_byte(&mut Cursor::new(&[0u8][..])));
    }

    #[test]
    fn send_go_byte_writes_the_exact_byte_and_reports_errors() {
        let mut out = Vec::new();
        send_go_byte(&mut out).unwrap();
        assert_eq!(out, vec![GO_BYTE]);

        let err = send_go_byte(&mut FailingWriter(io::ErrorKind::BrokenPipe)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[cfg(unix)]
    #[test]
    fn exit_code_for_status_preserves_exit_codes_and_maps_signals() {
        use std::os::unix::process::ExitStatusExt;

        assert_eq!(exit_code_for_status(ExitStatus::from_raw(0)), 0);
        assert_eq!(exit_code_for_status(ExitStatus::from_raw(43 << 8)), 43);
        assert_eq!(exit_code_for_status(ExitStatus::from_raw(9)), 128 + 9);
    }

    #[test]
    fn backend_log_event_records_starter_fallback_without_runtime_text() {
        let event = crate::backend_log::event::ran_without_starter(
            StarterStep::DeskHear,
            Some(SystemCode(libc::ETIMEDOUT)),
            Duration::from_millis(250),
        );
        assert_eq!(event.name(), "ran_without_starter");
        assert_eq!(event.field("step").unwrap(), "desk_hear");
        assert_eq!(event.field("code").unwrap(), libc::ETIMEDOUT);
        assert_eq!(event.field("elapsed").unwrap(), 250);
    }

    #[cfg(target_os = "macos")]
    mod macos_tests {
        use super::super::macos::{
            build_serve_order, handoff_after_started, redirect_stdin_to_devnull,
        };
        use super::super::*;
        use hmux_session_starter::client::{AuditToken, StartedProcess, cloexec_pipe};
        use hmux_session_starter::desk::{Desk, Report};
        use hmux_session_starter::order::{LABEL_PREFIX, Order};
        use std::env;
        use std::ffi::OsString;
        use std::fs::{self, OpenOptions};
        use std::io::Write;
        use std::os::fd::AsFd;
        use std::path::PathBuf;
        use std::process::{Command, Stdio};
        use std::time::Instant;

        const HELPER_SERVICE_ENV: &str = "DURE_TEST_BACKEND_STARTER_SERVICE";
        const HELPER_PARENT_PID_ENV: &str = "DURE_TEST_BACKEND_STARTER_PARENT_PID";
        const SECOND_SERVE_MARKER_ENV: &str = "DURE_TEST_SECOND_SERVE_MARKER";
        const SECOND_SERVE_EXIT_ENV: &str = "DURE_TEST_SECOND_SERVE_EXIT";
        const SECOND_SERVE_SLEEP_MS_ENV: &str = "DURE_TEST_SECOND_SERVE_SLEEP_MS";
        const SECOND_SERVE_SIGNAL_ENV: &str = "DURE_TEST_SECOND_SERVE_SIGNAL";

        #[test]
        fn build_serve_order_only_accepts_absolute_serve_and_sets_single_handoff_mark() {
            assert!(
                build_serve_order(
                    format!("{LABEL_PREFIX}a"),
                    PathBuf::from("relative/dure-control-plane"),
                    vec![OsString::from("serve")],
                    PathBuf::from("/"),
                    [],
                )
                .is_none()
            );
            assert!(
                build_serve_order(
                    format!("{LABEL_PREFIX}a"),
                    PathBuf::from("/opt/dure-control-plane"),
                    vec![OsString::from("identity")],
                    PathBuf::from("/"),
                    [],
                )
                .is_none()
            );
            let order = build_serve_order(
                format!("{LABEL_PREFIX}a"),
                PathBuf::from("/opt/dure-control-plane"),
                vec![
                    OsString::from("serve"),
                    OsString::from("--home"),
                    OsString::from("/tmp/h"),
                ],
                PathBuf::from("relative-dir"),
                [
                    (OsString::from("KEEP"), OsString::from("yes")),
                    (OsString::from(STARTER_HANDOFF_MARK), OsString::from("old")),
                ],
            )
            .expect("valid serve order");
            assert_eq!(order.folder, PathBuf::from("/"));
            let marks: Vec<_> = order
                .environment
                .iter()
                .filter(|(k, _)| k == STARTER_HANDOFF_MARK)
                .collect();
            assert_eq!(marks.len(), 1);
            assert_eq!(marks[0].1, "1");
        }

        #[test]
        #[ignore = "subprocess helper invoked by macos_starter_launch tests"]
        fn test_starter_helper() {
            let Ok(service) = env::var(HELPER_SERVICE_ENV) else {
                return;
            };
            let parent_pid: u32 = env::var(HELPER_PARENT_PID_ENV)
                .expect("parent pid")
                .parse()
                .expect("numeric parent pid");
            let _ = hmux_session_starter::serve(&service, |token| token[5] == parent_pid, || true);
        }

        #[test]
        #[ignore = "subprocess helper simulating the second serve behind the 1-byte gate"]
        fn test_second_serve_helper() {
            let Some(marker_path) = env::var_os(SECOND_SERVE_MARKER_ENV) else {
                return;
            };
            let had_mark = env::var_os(STARTER_HANDOFF_MARK).is_some();
            assert!(had_mark, "second serve must receive handoff mark");
            // SAFETY: invoked single-threaded with `--test-threads=1`.
            unsafe { env::remove_var(STARTER_HANDOFF_MARK) };
            let mut stdin = io::stdin().lock();
            if !wait_for_go_byte(&mut stdin) {
                std::process::exit(0);
            }
            drop(stdin);
            redirect_stdin_to_devnull();

            // Verify stdin is now EOF (/dev/null) and mark is removed.
            assert!(env::var_os(STARTER_HANDOFF_MARK).is_none());
            let mut probe = [0u8; 1];
            assert_eq!(io::stdin().read(&mut probe).unwrap(), 0);

            // Record that second serve passed the 1-byte gate.
            fs::write(&marker_path, format!("pid={}\n", std::process::id())).unwrap();

            if let Ok(ms) = env::var(SECOND_SERVE_SLEEP_MS_ENV)
                && let Ok(ms) = ms.parse::<u64>()
            {
                std::thread::sleep(Duration::from_millis(ms));
            }
            if let Ok(sig) = env::var(SECOND_SERVE_SIGNAL_ENV)
                && let Ok(sig) = sig.parse::<libc::c_int>()
            {
                // SAFETY: raising a terminating signal against this test child.
                unsafe { libc::raise(sig) };
            }
            if let Ok(code) = env::var(SECOND_SERVE_EXIT_ENV)
                && let Ok(code) = code.parse::<i32>()
            {
                let _ = writeln!(io::stderr(), "dure-control-plane: simulated start failure");
                std::process::exit(code);
            }
        }

        fn spawn_test_starter(service: &str) -> std::process::Child {
            let exe = env::current_exe().unwrap();
            Command::new(exe)
                .args([
                    "--exact",
                    "macos_starter_launch::tests::macos_tests::test_starter_helper",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(HELPER_SERVICE_ENV, service)
                .env(HELPER_PARENT_PID_ENV, std::process::id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        }

        fn start_second_serve_via_helper(
            marker_path: &std::path::Path,
            exit_code: Option<i32>,
            sleep_ms: Option<u64>,
            stderr_file: &std::fs::File,
        ) -> (std::process::Child, StartedProcess) {
            let desk = Desk::open().unwrap();
            let starter_child = spawn_test_starter(desk.name());
            let starter_pid = starter_child.id();
            let is_starter = move |token: &AuditToken| token[5] == starter_pid;

            let (stdin_read, stdin_write) = cloexec_pipe().unwrap();
            let stdout_null = OpenOptions::new().write(true).open("/dev/null").unwrap();
            let mut extra_env = vec![
                (OsString::from(STARTER_HANDOFF_MARK), OsString::from("1")),
                (
                    OsString::from(SECOND_SERVE_MARKER_ENV),
                    marker_path.as_os_str().to_os_string(),
                ),
            ];
            if let Some(code) = exit_code {
                extra_env.push((
                    OsString::from(SECOND_SERVE_EXIT_ENV),
                    OsString::from(code.to_string()),
                ));
            }
            if let Some(ms) = sleep_ms {
                extra_env.push((
                    OsString::from(SECOND_SERVE_SLEEP_MS_ENV),
                    OsString::from(ms.to_string()),
                ));
            }
            let order = Order {
                label: format!("{LABEL_PREFIX}test-backend-handoff"),
                folder: PathBuf::from("/"),
                umask: 0o022,
                open_files: 256,
                program: env::current_exe().unwrap(),
                arguments: vec![
                    OsString::from("--exact"),
                    OsString::from(
                        "macos_starter_launch::tests::macos_tests::test_second_serve_helper",
                    ),
                    OsString::from("--ignored"),
                    OsString::from("--test-threads=1"),
                ],
                environment: extra_env,
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            let starter_token = desk
                .give(
                    &order,
                    [stdin_read.as_fd(), stdout_null.as_fd(), stderr_file.as_fd()],
                    is_starter,
                    deadline,
                )
                .unwrap();
            drop(stdin_read);
            drop(stdout_null);

            let Report::Started(pid) = desk.hear(&starter_token, deadline).unwrap() else {
                panic!("expected Report::Started");
            };
            (
                starter_child,
                StartedProcess {
                    pid,
                    stdin: stdin_write,
                    desk,
                    starter_token,
                },
            )
        }

        #[test]
        fn handoff_forwards_exit_status_and_stderr_after_go_byte() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("second-ran");
            let stderr_path = dir.path().join("stderr.log");
            let stderr_file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&stderr_path)
                .unwrap();

            let (mut starter_child, started) =
                start_second_serve_via_helper(&marker, Some(43), None, &stderr_file);
            let now = Instant::now();
            let code = handoff_after_started(
                started,
                &format!("{LABEL_PREFIX}test-backend-handoff"),
                now,
                now + Duration::from_secs(3),
                Duration::from_secs(5),
            )
            .expect("commit byte sent must never fall back");
            assert_eq!(code, 43);
            assert!(marker.exists(), "second serve must run after go-byte");
            let stderr_text = fs::read_to_string(&stderr_path).unwrap();
            assert!(stderr_text.contains("dure-control-plane: simulated start failure"));
            let _ = starter_child.wait();
        }

        #[test]
        fn handoff_exits_zero_at_wait_timeout_while_second_serve_runs() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("second-running");
            let stderr_null = OpenOptions::new().write(true).open("/dev/null").unwrap();

            let (mut starter_child, started) =
                start_second_serve_via_helper(&marker, None, Some(600), &stderr_null);
            let now = Instant::now();
            let code = handoff_after_started(
                started,
                &format!("{LABEL_PREFIX}test-backend-timeout"),
                now,
                now + Duration::from_secs(3),
                Duration::from_millis(150),
            )
            .expect("commit byte sent must return 0 on wait timeout");
            assert_eq!(code, 0);
            let _ = starter_child.wait();
            assert!(marker.exists(), "second serve must have continued running");
        }

        #[test]
        fn closing_stdin_without_go_byte_exits_second_serve_before_touching_anything() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("must-not-exist");
            let stderr_null = OpenOptions::new().write(true).open("/dev/null").unwrap();

            let (mut starter_child, started) =
                start_second_serve_via_helper(&marker, Some(99), None, &stderr_null);
            // Simulate first `serve` giving up before writing the go-byte.
            drop(started.stdin);
            let Report::Ended(status) = started
                .desk
                .hear(
                    &started.starter_token,
                    Instant::now() + Duration::from_secs(5),
                )
                .unwrap()
            else {
                panic!("expected second serve to exit cleanly on stdin EOF");
            };
            assert_eq!(status.code(), Some(0));
            assert!(
                !marker.exists(),
                "second serve must exit on EOF without touching any state"
            );
            let _ = starter_child.wait();
        }

        #[test]
        fn handoff_falls_back_with_commit_write_on_epipe_before_go_byte() {
            let desk = Desk::open().unwrap();
            let (stdin_read, stdin_write) = cloexec_pipe().unwrap();
            // Drop read end immediately so `send_go_byte` sees `EPIPE` with 0 bytes written.
            drop(stdin_read);
            let now = Instant::now();
            let fallback = handoff_after_started(
                StartedProcess {
                    pid: std::process::id(),
                    stdin: stdin_write,
                    desk,
                    starter_token: AuditToken::default(),
                },
                &format!("{LABEL_PREFIX}test-epipe"),
                now,
                now + Duration::from_millis(200),
                Duration::from_secs(5),
            )
            .expect_err("EPIPE with 0 bytes written must fall back");
            assert_eq!(fallback.step, StarterStep::CommitWrite);
            assert_eq!(fallback.code, Some(SystemCode(libc::EPIPE)));
            assert!(now.elapsed() < Duration::from_secs(2));
        }

        #[test]
        fn handoff_forwards_signal_termination_as_128_plus_signal() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("second-signaled");
            let desk = Desk::open().unwrap();
            let mut starter_child = spawn_test_starter(desk.name());
            let starter_pid = starter_child.id();
            let is_starter = move |token: &AuditToken| token[5] == starter_pid;

            let (stdin_read, stdin_write) = cloexec_pipe().unwrap();
            let null = OpenOptions::new().write(true).open("/dev/null").unwrap();
            let order = Order {
                label: format!("{LABEL_PREFIX}test-signal"),
                folder: PathBuf::from("/"),
                umask: 0o022,
                open_files: 256,
                program: env::current_exe().unwrap(),
                arguments: vec![
                    OsString::from("--exact"),
                    OsString::from(
                        "macos_starter_launch::tests::macos_tests::test_second_serve_helper",
                    ),
                    OsString::from("--ignored"),
                    OsString::from("--test-threads=1"),
                ],
                environment: vec![
                    (OsString::from(STARTER_HANDOFF_MARK), OsString::from("1")),
                    (
                        OsString::from(SECOND_SERVE_MARKER_ENV),
                        marker.as_os_str().to_os_string(),
                    ),
                    (
                        OsString::from(SECOND_SERVE_SIGNAL_ENV),
                        OsString::from(libc::SIGKILL.to_string()),
                    ),
                ],
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            let starter_token = desk
                .give(
                    &order,
                    [stdin_read.as_fd(), null.as_fd(), null.as_fd()],
                    is_starter,
                    deadline,
                )
                .unwrap();
            drop(stdin_read);
            drop(null);

            let Report::Started(pid) = desk.hear(&starter_token, deadline).unwrap() else {
                panic!("expected Report::Started");
            };
            let now = Instant::now();
            let code = handoff_after_started(
                StartedProcess {
                    pid,
                    stdin: stdin_write,
                    desk,
                    starter_token,
                },
                &order.label,
                now,
                now + Duration::from_secs(3),
                Duration::from_secs(5),
            )
            .expect("commit byte sent must forward signal exit");
            assert_eq!(code, 128 + libc::SIGKILL);
            assert!(marker.exists());
            let _ = starter_child.wait();
        }
    }
}
