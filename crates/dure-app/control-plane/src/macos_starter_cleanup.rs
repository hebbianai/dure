//! Reaps orphaned macOS `launchd` session starter jobs at backend startup (#4060).
//!
//! When a session starter exits normally it removes its own `launchd` job. If a
//! starter is terminated abruptly (for example via `SIGKILL`), its inactive job
//! entry remains loaded in `launchd`. At backend startup we remove only Dure
//! session starter jobs (`io.hebbian.ade.session.*`) whose process is confirmed
//! exited, never touching any running job or any other `launchd` label.

#[cfg(any(target_os = "macos", test))]
const SESSION_LABEL_PREFIX: &str = "io.hebbian.ade.session.";

/// Maximum number of orphaned jobs reaped in a single backend startup pass.
#[cfg(target_os = "macos")]
const MAX_REAP_PER_START: usize = 256;

/// Maximum bytes read from a single `launchctl` stdout capture.
#[cfg(target_os = "macos")]
const MAX_CAPTURE_BYTES: u64 = 4 * 1024 * 1024;

/// Returns whether `label` is a valid Dure session starter `launchd` label.
#[cfg(any(target_os = "macos", test))]
fn is_session_label(label: &str) -> bool {
    label
        .strip_prefix(SESSION_LABEL_PREFIX)
        .is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Parses `launchctl list` output and returns Dure session starter labels that
/// currently have no running PID (`"-"` in the first column).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_inactive_session_labels(list_output: &str) -> Vec<String> {
    let mut labels = Vec::new();
    for line in list_output.lines() {
        let mut columns = line.split('\t');
        let (Some(pid), Some(_status), Some(label), None) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        ) else {
            continue;
        };
        if pid.trim() == "-" && is_session_label(label.trim()) {
            labels.push(label.trim().to_string());
        }
    }
    labels
}

/// Confirms from `launchctl print gui/<uid>/<label>` output that the job is not
/// running and has already run/exited, so a freshly submitted job whose spawn
/// is still scheduled is never booted out.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_exited_launchd_job(print_output: &str) -> bool {
    let mut not_running = false;
    let mut ran_or_exited = false;
    for line in print_output.lines() {
        // Only inspect top-level job properties (`\tkey = value`), ignoring
        // doubly-indented nested blocks such as `resource coalition` or
        // `environment`.
        let Some(rest) = line.strip_prefix('\t') else {
            continue;
        };
        if rest.starts_with('\t') {
            continue;
        }
        let trimmed = rest.trim();
        if trimmed.starts_with("pid = ") {
            return false;
        }
        if trimmed == "state = not running" {
            not_running = true;
        } else if trimmed == "job state = exited" {
            ran_or_exited = true;
        } else if let Some(runs_str) = trimmed.strip_prefix("runs = ")
            && runs_str.trim().parse::<u64>().is_ok_and(|runs| runs > 0)
        {
            ran_or_exited = true;
        }
    }
    not_running && ran_or_exited
}

#[cfg(target_os = "macos")]
fn run_capture(mut command: std::process::Command, timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::thread;
    use std::time::{Duration, Instant};

    const POLL: Duration = Duration::from_millis(10);

    let mut child = command
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    // Drain stdout on a helper thread so large `launchctl list` outputs cannot
    // fill the OS pipe buffer and deadlock `try_wait`.
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(MAX_CAPTURE_BYTES).read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + timeout;
    let exited = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok()?;
    exited?
        .success()
        .then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// Best-effort startup pass that removes orphaned `io.hebbian.ade.session.*`
/// `launchd` jobs whose process is gone. Never touches a running job.
#[cfg(target_os = "macos")]
pub fn reap_orphaned_jobs() {
    use std::process::Command;
    use std::time::Duration;

    const LIST_TIMEOUT: Duration = Duration::from_secs(3);
    const JOB_TIMEOUT: Duration = Duration::from_secs(2);

    let mut list_cmd = Command::new("/bin/launchctl");
    list_cmd.arg("list");
    let Some(list_stdout) = run_capture(list_cmd, LIST_TIMEOUT) else {
        return;
    };
    let candidates = parse_inactive_session_labels(&list_stdout);
    if candidates.is_empty() {
        return;
    }
    // SAFETY: `getuid` has no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    for label in candidates.into_iter().take(MAX_REAP_PER_START) {
        let service = format!("gui/{uid}/{label}");
        let mut print_cmd = Command::new("/bin/launchctl");
        print_cmd.args(["print", &service]);
        let Some(print_stdout) = run_capture(print_cmd, JOB_TIMEOUT) else {
            continue;
        };
        if !is_exited_launchd_job(&print_stdout) {
            continue;
        }
        let mut bootout_cmd = Command::new("/bin/launchctl");
        bootout_cmd.args(["bootout", &service]);
        let _ = run_capture(bootout_cmd, JOB_TIMEOUT);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn reap_orphaned_jobs() {}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_inactive_valid_session_starter_labels() {
        let sample = concat!(
            "PID\tStatus\tLabel\n",
            "84401\t0\tio.hebbian.ade.session.running1\n",
            "-\t-9\tio.hebbian.ade.session.dead-9\n",
            "-\t0\tio.hebbian.ade.session.exited0\n",
            "-\t0\tio.hebbian.ade.session.\n",
            "-\t0\tio.hebbian.ade.session.bad/path\n",
            "-\t0\tio.hebbian.ade.other\n",
            "-\t0\tcom.apple.progressd\n",
        );
        assert_eq!(
            parse_inactive_session_labels(sample),
            vec![
                "io.hebbian.ade.session.dead-9".to_string(),
                "io.hebbian.ade.session.exited0".to_string(),
            ]
        );
    }

    #[test]
    fn confirms_exited_launchd_job_and_skips_running_or_pending_jobs() {
        let exited =
            "\tstate = not running\n\truns = 1\n\tlast exit code = -9\n\tjob state = exited\n";
        assert!(is_exited_launchd_job(exited));

        let running = "\tstate = running\n\truns = 1\n\tpid = 4242\n";
        assert!(!is_exited_launchd_job(running));

        let freshly_submitted = "\tstate = not running\n\truns = 0\n";
        assert!(!is_exited_launchd_job(freshly_submitted));

        let scheduled = "\tstate = spawn scheduled\n\truns = 0\n";
        assert!(!is_exited_launchd_job(scheduled));

        let nested_only = "\tstate = running\n\tresource coalition = {\n\t\tstate = not running\n\t\truns = 1\n\t}\n";
        assert!(!is_exited_launchd_job(nested_only));

        let has_pid = "\tstate = not running\n\truns = 1\n\tpid = 4242\n";
        assert!(!is_exited_launchd_job(has_pid));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn run_capture_drains_output_larger_than_pipe_buffer() {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            "i=0; while [ $i -lt 2048 ]; do printf '1234567890123456789012345678901234567890123456789012345678901234\\n'; i=$((i + 1)); done",
        ]);
        let output = run_capture(cmd, std::time::Duration::from_secs(5))
            .expect("large output should not deadlock pipe buffer");
        assert!(output.len() >= 128 * 1024);
    }
}
