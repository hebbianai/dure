use super::*;

const SWITCHING: &str =
    "the local backend is switching to a verified generation; retry this operation";
/// When the backend in place runs and doesn't answer (#3957).
const OWNER_RUNS: &str = "the local backend is running but doesn't answer, as when this computer is \
     overloaded; run the same command again in a minute, or see `dure backend status`";
/// When what it waits for is the process of the backend being replaced (#1995).
#[cfg(unix)]
const PREVIOUS_RUNS: &str = "an older Dure backend is still running and doesn't answer, so the \
     current one can't take over; `dure backend previous` shows it";

/// Whether the CLI refused with the `recovering` receipt of its command, in
/// exactly these words.
fn refused_with(output: &Output, message: &str) -> bool {
    if output.status.code() != Some(2) {
        return false;
    }
    let error = json!({ "code": "recovering", "message": message });
    if output.stderr.is_empty() {
        return serde_json::from_slice::<Value>(&output.stdout).is_ok_and(|report| {
            report
                == json!({
                    "schemaVersion": 1,
                    "apiVersion": "dure.local-backend/v1",
                    "kind": "dure.local_backend.receipt",
                    "profile": null,
                    "status": "recovering",
                    "retryable": true,
                    "error": error
                })
        });
    }
    output.stdout.is_empty()
        && serde_json::from_slice::<Value>(&output.stderr).is_ok_and(|report| {
            report
                == json!({
                    "schemaVersion": 1,
                    "apiVersion": "dure.backend-reconcile/v1",
                    "kind": "dure.backend.reconcile_error",
                    "error": error
                })
        })
}

pub(super) fn is_recovering_output(output: &Output) -> bool {
    refused_with(output, SWITCHING) || waits_for_a_silent_owner(output)
}

/// `recovering`, naming the backend in place that runs without answering.
pub(super) fn waits_for_a_silent_owner(output: &Output) -> bool {
    refused_with(output, OWNER_RUNS)
}

/// `recovering`, naming the older backend that still runs.
#[cfg(unix)]
pub(super) fn waits_for_an_older_backend(output: &Output) -> bool {
    refused_with(output, PREVIOUS_RUNS)
}

pub(super) fn output_with_recovery(command: &mut Command) -> Output {
    output_with_recovery_from(command, || true)
}

/// Runs `command`, and once more when it is `recovering`: a request racing a
/// backend generation switch legitimately sees that receipt once. The one retry
/// counts from the first run that `reached` what the test breaks.
pub(super) fn output_with_recovery_from(
    command: &mut Command,
    reached: impl Fn() -> bool,
) -> Output {
    let output = output_past_slow_start(command, reached);
    if is_recovering_output(&output) {
        wait_for_started_backends(command);
        command.output().unwrap()
    } else {
        output
    }
}

/// What `command` came to once its backend had started. On a slow machine the
/// CLI is `recovering` when it stops waiting for the backend it started, before
/// it `reached` what the test is about (#3848). Only then is it run again.
pub(super) fn output_past_slow_start(command: &mut Command, reached: impl Fn() -> bool) -> Output {
    let deadline = Instant::now() + START_LIMIT;
    loop {
        let started = Instant::now();
        let output = command.output().unwrap();
        if !is_recovering_output(&output) || reached() {
            return output;
        }
        // The backend may have got ready just as the CLI gave up on it.
        let outlasted =
            backend_is_starting(command) || started.elapsed() >= Duration::from_secs(15);
        if !outlasted {
            return output;
        }
        assert!(
            Instant::now() < deadline,
            "it kept outlasting its command: {output:?}"
        );
        wait_for_started_backends(command);
    }
}

/// Only a backend that hangs takes this long to start.
const START_LIMIT: Duration = Duration::from_secs(120);

fn wait_for_started_backends(command: &Command) {
    until(START_LIMIT, "the backend's start", || {
        (!backend_is_starting(command)).then_some(())
    });
}

/// Whether a backend of `command`'s home runs and has not published its
/// descriptor yet.
fn backend_is_starting(command: &Command) -> bool {
    let home = command
        .get_envs()
        .find_map(|(name, value)| (name == "DURE_HOME").then_some(value?));
    let Some(home) = home else {
        return false;
    };
    let serve = format!(" serve --home {} ", home.to_str().unwrap());
    // Listed first: one that publishes in between is then seen as ready.
    #[cfg(unix)]
    let listed = Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=,args="])
        .output()
        .unwrap();
    // Windows quotes paths containing spaces. Report only fixture processes,
    // in the same PID and command format as ps.
    #[cfg(windows)]
    let listed = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"[Console]::OutputEncoding = [Text.Encoding]::UTF8
Get-CimInstance Win32_Process -Filter "Name='dure-control-plane.exe'" -ErrorAction Stop |
    ForEach-Object { "$($_.ProcessId) $($_.CommandLine.Replace('"', ''))" }"#,
        ])
        .output()
        .unwrap();
    assert!(
        listed.status.success(),
        "process listing failed: {}",
        listed.status
    );
    let ready = published_processes(Path::new(home));
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|line| line.contains(&serve))
        .filter_map(|line| line.split_whitespace().next()?.parse::<i32>().ok())
        .any(|pid| !ready.contains(&pid))
}

/// The processes that the descriptors in `home` name: the backend in place,
/// staged ones and the ones that were replaced.
fn published_processes(home: &Path) -> Vec<i32> {
    let Ok(entries) = fs::read_dir(home.join("backend")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("control-plane.") && name.ends_with(".json")
        })
        .filter_map(|entry| fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Descriptor>(&bytes).ok())
        .map(|descriptor| descriptor.process_id)
        .collect()
}

#[test]
fn reconcile_receipt_retries_once_and_preserves_nonrecovering_failures() {
    let temporary = tempfile::tempdir().unwrap();
    let script = temporary.path().join("reconcile.mjs");
    fs::write(
        &script,
        r#"
import fs from "node:fs";
import { pathToFileURL } from "node:url";
const { runBackendReconcileFromCli } = await import(pathToFileURL(process.argv[2]));
const [counter, code, failUntil] = process.argv.slice(3);
const attempt = fs.existsSync(counter) ? Number(fs.readFileSync(counter)) + 1 : 1;
fs.writeFileSync(counter, String(attempt));
process.exitCode = await runBackendReconcileFromCli({
  json: true,
  prepareBackendProfile: async () => {
    if (attempt <= Number(failUntil)) {
      const error = new Error("the local backend is switching to a verified generation; retry this operation");
      error.code = code;
      throw error;
    }
    return {
      managedLocal: true,
      source: "fixture",
      profile: { id: "local", transport: { kind: "unix" }, expected: { backendId: "dure-local", generation: "fixture" } },
    };
  },
});
"#,
    )
    .unwrap();
    for (code, failures, expected_attempts, expected_status) in [
        ("recovering", 1, 2, 0),
        ("recovering", 2, 2, 2),
        ("local_backend_descriptor_changed", 1, 1, 2),
    ] {
        let counter = temporary.path().join(format!("{code}-{failures}"));
        let mut command = Command::new("node");
        command
            .arg(&script)
            .arg(repository_root().join("cli/lib/backend-reconcile.mjs"))
            .arg(&counter)
            .arg(code)
            .arg(failures.to_string());
        let output = output_with_recovery(&mut command);
        assert_eq!(
            fs::read_to_string(counter).unwrap(),
            expected_attempts.to_string(),
            "{code}, failUntil={failures}"
        );
        assert_eq!(output.status.code(), Some(expected_status));
        if expected_status == 0 {
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["status"], "ready");
            assert!(output.stderr.is_empty());
        } else {
            let report: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(report["error"]["code"], code);
            assert!(output.stdout.is_empty());
        }
    }
}

/// Polls `read` until it answers `Some`, or fails after `limit`.
pub(super) fn until<T>(limit: Duration, what: &str, mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(25));
    }
}
