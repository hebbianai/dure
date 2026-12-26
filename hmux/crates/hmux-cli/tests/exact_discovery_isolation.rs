#![cfg(unix)]

// The control plane's tests write their fixtures the same way.
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;

use fixture_executable::write_fixture_executable;
use hmux_client::{
    ExactDiscoveryWorker, ExactSessionProbeResult, LocalSessionCatalog, SessionSelector,
    inspect_local_sessions_exact_isolated,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn hmux_executable() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hmux"))
}

/// How long a stalled lookup helper sleeps, which is how long it would hold
/// its slot if nobody stopped it.
const STALL: Duration = Duration::from_secs(60);

#[test]
fn stalled_exact_discovery_is_process_wide_bounded_and_reclaimable() {
    let fixture = TempDir::new().unwrap();
    let pid_directory = fixture.path().join("worker-pids");
    fs::create_dir(&pid_directory).unwrap();
    let worker_script = fixture.path().join("stalled-worker");
    write_fixture_executable(
        &worker_script,
        format!(
            "#!/bin/sh\nset -eu\n: >{}/\"$$\"\nexec /bin/sleep {}\n",
            shell_quote(&pid_directory),
            STALL.as_secs()
        ),
    );

    let calls = 16;
    let start = Arc::new(Barrier::new(calls + 1));
    let catalog = Arc::new(LocalSessionCatalog::new(
        fixture.path().join("missing-discovery"),
    ));
    let mut callers = Vec::new();
    for index in 0..calls {
        let start = Arc::clone(&start);
        let catalog = Arc::clone(&catalog);
        let worker = ExactDiscoveryWorker::new(worker_script.clone());
        callers.push(std::thread::spawn(move || {
            start.wait();
            inspect_local_sessions_exact_isolated(
                &catalog,
                &worker,
                vec![SessionSelector::new(
                    format!("stalled-{index}"),
                    Some("workspace".into()),
                )],
                1,
                Duration::from_secs(5),
            )
            .unwrap()
        }));
    }
    start.wait();

    // The all-target gate runs this binary beside other Rust test binaries, so
    // process startup can take longer than a sub-second functional deadline on
    // a loaded self-hosted runner. Keep the observation window below the
    // lookup deadline while leaving enough room for all eight helpers to exec.
    let observation_deadline = Instant::now() + Duration::from_secs(4);
    let mut observed_maximum = 0;
    while Instant::now() < observation_deadline {
        observed_maximum = observed_maximum.max(recorded_processes(&pid_directory));
        assert!(
            observed_maximum <= 8,
            "overlapping batches exceeded the process-wide lookup cap"
        );
        if observed_maximum == 8 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        observed_maximum, 8,
        "fixture did not occupy every lookup slot"
    );

    for caller in callers {
        let results = caller.join().unwrap();
        assert!(matches!(
            results.as_slice(),
            [ExactSessionProbeResult::Unprobed(_)]
        ));
    }
    // The slots come back when the stalled lookups give up. A slot kept
    // until its helper ended by itself would leave this lookup queued past
    // its budget, which ends long before the stall does, on any runner.
    let healthy_worker = ExactDiscoveryWorker::new(hmux_executable());
    let results = inspect_local_sessions_exact_isolated(
        &catalog,
        &healthy_worker,
        vec![SessionSelector::new(
            "healthy-missing",
            Some("workspace".into()),
        )],
        1,
        STALL / 2,
    )
    .unwrap();
    assert!(
        matches!(results.as_slice(), [ExactSessionProbeResult::NotFound(_)]),
        "a healthy exact lookup was starved after stalled workers: {results:?}"
    );
}

fn recorded_processes(directory: &Path) -> usize {
    fs::read_dir(directory)
        .unwrap()
        .filter_map(Result::ok)
        .count()
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
