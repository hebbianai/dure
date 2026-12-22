#![cfg(unix)]

use hmux_client::{
    ClientError, ConnectionOptions, ControllerEvent, ControllerReceiptState, HMUX_SESSION_NAME_ENV,
    HostErrorCode, LocalAttachRole, LocalSession, LocalSessionCatalog, LocalSessionController,
    RetryDirective, SESSION_RETIREMENT_CAPABILITY, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use hmux_host::local_protocol::{ErrorCode, FrameBody, FrameCodec, FrameLimits, RetryPosture};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const MAX_PENDING_CONNECTIONS: usize = 16;
const MAX_HOST_QUEUED_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BURST_WORKERS: usize = 32;
/// What reading the Host's CPU time once before a burst and once after it can
/// add: Linux counts user and system time in ticks of 10 ms, each truncated,
/// and the Host does a little background work of its own meanwhile.
const HOST_CPU_RESOLUTION: Duration = Duration::from_millis(30);
/// The Host CPU that admitting connections must add up to before their
/// average is taken, so that Linux's ticks of 10 ms move it by a tenth at most.
const ADMISSION_CPU_SAMPLE: Duration = Duration::from_millis(200);
/// How many connections the test admits between two readings of the Host's CPU.
const ADMISSION_CHUNK: u32 = 100;
/// The most connections the test admits to reach `ADMISSION_CPU_SAMPLE`.
const MAX_ADMISSIONS: u32 = 20_000;
const RESOURCE_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);
/// The test holds every pending slot until the bursts and the checks after
/// them end, and the snapshot after each burst shows the slots still held. A
/// Host that made a refused connection or the live controller wait for room
/// could not answer within any wait, so these waits bound only a hung test.
const HELD_CAPACITY_WAIT: Duration = Duration::from_secs(60);
/// Refusals are timed one after another, as the admissions are, while every
/// pending slot is still held: this many batches of `REFUSAL_BATCH`, of
/// which the fastest counts, so that the machine stalling during one batch
/// does not decide the comparison. A Host slower at every refusal is slower
/// in every batch.
const REFUSAL_BATCHES: u32 = 5;
const REFUSAL_BATCH: u32 = 40;
/// A refusal's round trip may take at most this many times an admission's.
/// The Host answers each connection on its own: a refusal with one short
/// error frame, an admission by waiting for the connection to end and
/// closing it.
const REFUSAL_WALL_FACTOR: u32 = 2;
/// The fixture provider answers this line with more output than a socket holds.
const FLOOD_REQUEST: &[u8] = b"flood\n";
const FLOOD_END: &[u8] = b"end of output";

#[test]
#[ignore = "launched as the deterministic provider process by the admission tests"]
fn connection_admission_fixture_provider() {
    if !matches!(
        std::env::var(HMUX_SESSION_NAME_ENV).as_deref(),
        Ok("admission-primary" | "admission-sibling" | "active-admission")
    ) {
        return;
    }
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut buffer = [0_u8; 1024];
    loop {
        let read = input.read(&mut buffer).unwrap();
        if read == 0 {
            break;
        }
        if &buffer[..read] == FLOOD_REQUEST {
            for _ in 0..400 {
                output.write_all(&[b'x'; 1_024]).unwrap();
            }
            output.write_all(FLOOD_END).unwrap();
        } else {
            output.write_all(&buffer[..read]).unwrap();
        }
        output.flush().unwrap();
    }
}

struct RuntimeFixture {
    session: LocalSession,
    catalog: LocalSessionCatalog,
    discovery_root: PathBuf,
}

impl RuntimeFixture {
    fn create(root: &Path, name: &str) -> (Self, hmux_client::CreatedStandaloneSession) {
        let discovery_root = root.join(name);
        let creator = StandaloneSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
            .with_discovery_root(&discovery_root);
        let request = StandaloneCreateRequest::new(
            std::env::current_dir().unwrap().canonicalize().unwrap(),
            Some(name.to_string()),
            vec![
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                "--ignored".into(),
                "--exact".into(),
                "connection_admission_fixture_provider".into(),
                "--nocapture".into(),
            ],
            24,
            80,
        )
        .unwrap();
        let created = creator.create(request).unwrap();
        let session = created.session().clone();
        let catalog = LocalSessionCatalog::new(&discovery_root);
        (
            Self {
                session,
                catalog,
                discovery_root,
            },
            created,
        )
    }
}

impl Drop for RuntimeFixture {
    fn drop(&mut self) {
        let _ = self
            .session
            .terminate_standalone(&self.catalog, Duration::from_secs(3));
    }
}

#[derive(Clone, Copy, Debug)]
struct ProcessMetrics {
    threads: usize,
    rss_kib: u64,
    cpu: Duration,
}

#[derive(Debug)]
struct BurstMeasurement {
    elapsed: Duration,
    p95: Duration,
    peak_metrics: ProcessMetrics,
    host_cpu: Duration,
}

#[test]
fn stalled_handshakes_bound_reconnect_bursts_without_harming_live_sessions() {
    let state = tempfile::tempdir().unwrap();
    let (primary, mut created) = RuntimeFixture::create(state.path(), "admission-primary");
    let controller = created.connect_controller().unwrap();
    let address = primary.session.descriptor().endpoint.address.clone();
    let host_pid = primary.session.descriptor().host_process.process_id;
    let baseline = process_metrics(host_pid).expect("Host process metrics must be observable");
    let baseline_resources = wait_for_resource_snapshot(&primary, |snapshot| {
        snapshot["activeConnections"].as_u64() == Some(1)
            && snapshot["connectionWorkers"].as_u64() == Some(1)
    });
    let baseline_workers = baseline_resources["connectionWorkers"].as_u64().unwrap();
    let admission_before = admission_cost(&address, host_pid);
    eprintln!("Hmux connection admission: per admission before the bursts={admission_before:?}");
    wait_for_admissions_to_end(&primary, baseline_workers);
    let before_idle = process_metrics(host_pid).expect("Host process metrics must be observable");
    thread::sleep(Duration::from_millis(250));
    let idle = process_metrics(host_pid).expect("idle Host process metrics must be observable");
    eprintln!(
        "Hmux idle accept: interval=250ms Host CPU delta={:?} threads={} RSS={}KiB",
        idle.cpu.saturating_sub(before_idle.cpu),
        idle.threads,
        idle.rss_kib,
    );
    let stalled = fill_pending_capacity(&primary, &address);
    let expected_saturated_workers = baseline_workers + MAX_PENDING_CONNECTIONS as u64;
    let saturated_resources = wait_for_resource_snapshot(&primary, |snapshot| {
        snapshot["peakPendingConnections"].as_u64() == Some(MAX_PENDING_CONNECTIONS as u64)
            && snapshot["peakConnectionWorkers"].as_u64() == Some(expected_saturated_workers)
    });
    let saturated_peak_workers = saturated_resources["peakConnectionWorkers"]
        .as_u64()
        .unwrap();
    let mut cumulative_rejections = 0_u64;
    let mut refusal_cpu = Vec::new();

    for attempts in [1, 10, 100, 1_000] {
        let measurement = measure_rejection_burst(&address, host_pid, baseline, attempts);
        cumulative_rejections += attempts as u64;
        let resources = wait_for_resource_snapshot(&primary, |snapshot| {
            snapshot
                .get("rejectedPendingConnections")
                .and_then(Value::as_u64)
                .is_some_and(|count| count >= cumulative_rejections)
        });

        eprintln!(
            "Hmux connection admission {attempts}x: elapsed={:?} p95={:?} Host CPU={:?} processThreads={}/{} connectionWorkers={}/{} RSS={}KiB/{}KiB queued={} peakQueued={}",
            measurement.elapsed,
            measurement.p95,
            measurement.host_cpu,
            measurement.peak_metrics.threads,
            baseline.threads,
            resources["connectionWorkers"],
            resources["peakConnectionWorkers"],
            measurement.peak_metrics.rss_kib,
            baseline.rss_kib,
            resources["queuedBytes"],
            resources["peakQueuedBytes"],
        );
        refusal_cpu.push((attempts, measurement.host_cpu));
        assert_eq!(
            resources["connectionWorkers"].as_u64(),
            Some(expected_saturated_workers)
        );
        assert_eq!(
            resources["peakConnectionWorkers"].as_u64(),
            Some(saturated_peak_workers)
        );
        assert_eq!(
            resources["peakPendingConnections"].as_u64(),
            Some(MAX_PENDING_CONNECTIONS as u64)
        );
        assert!(measurement.peak_metrics.rss_kib <= baseline.rss_kib + 64 * 1024);
        assert!(resources["queuedBytes"].as_u64().unwrap_or_default() <= MAX_HOST_QUEUED_BYTES);
        assert!(resources["peakQueuedBytes"].as_u64().unwrap_or_default() <= MAX_HOST_QUEUED_BYTES);
    }
    let refusal_wall = serial_refusal_wall(&address);
    let _controller = assert_controller_input_survives(controller);

    let (sibling, _created) = RuntimeFixture::create(state.path(), "admission-sibling");
    sibling
        .session
        .read_screen(None)
        .expect("a saturated Host must not block a sibling session Host");
    drop(stalled);

    // Measured again once the Host has room, so that a machine slowing down
    // or speeding up during the bursts does not decide the comparison.
    wait_for_admissions_to_end(&primary, baseline_workers);
    let admission_after = admission_cost(&address, host_pid);
    let admission_cpu = admission_before.cpu.max(admission_after.cpu);
    let admission_wall = admission_before.wall.max(admission_after.wall);
    eprintln!("Hmux connection admission: per admission after the bursts={admission_after:?}");
    eprintln!(
        "Hmux connection admission: per refusal one after another={refusal_wall:?}, per admission={admission_wall:?}"
    );
    assert!(
        refusal_wall <= admission_wall * REFUSAL_WALL_FACTOR,
        "refusing a connection took {refusal_wall:?}, more than {REFUSAL_WALL_FACTOR} times the {admission_wall:?} admitting one took",
    );
    for (attempts, host_cpu) in refusal_cpu {
        let allowed_host_cpu =
            admission_cpu * u32::try_from(attempts).unwrap() + HOST_CPU_RESOLUTION;
        assert!(
            host_cpu <= allowed_host_cpu,
            "refusing {attempts} connections cost the Host {host_cpu:?} of CPU, more than admitting as many that close at once ({admission_cpu:?} each, {allowed_host_cpu:?} with the clock's resolution)",
        );
    }
}

#[test]
fn active_observers_cannot_consume_the_priority_reserve() {
    let state = tempfile::tempdir().unwrap();
    let (fixture, mut created) = RuntimeFixture::create(state.path(), "active-admission");
    let controller = created.connect_controller().unwrap();
    wait_for_creator_to_leave(&fixture);
    let ordinary = (0..56)
        .map(|_| {
            fixture
                .session
                .connect(LocalAttachRole::Observer, None)
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_resource_limit(fixture.session.connect(LocalAttachRole::Observer, None));
    let rejected = closing_record(&fixture, "connection_rejected", 57);
    assert_eq!(rejected["failureCode"], "active_connection_limit");

    let priority = (0..7)
        .map(|_| {
            fixture
                .session
                .connect_with_options(
                    ConnectionOptions::new(LocalAttachRole::Observer, None)
                        .with_optional_capabilities(&[SESSION_RETIREMENT_CAPABILITY]),
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_resource_limit(
        fixture.session.connect_with_options(
            ConnectionOptions::new(LocalAttachRole::Observer, None)
                .with_optional_capabilities(&[SESSION_RETIREMENT_CAPABILITY]),
        ),
    );

    let controller = assert_controller_input_survives(controller);
    drop(priority);
    drop(ordinary);
    drop(controller);
}

/// Nothing is recorded for a connection after its closing record, so that
/// record must not count anything the connection held.
#[test]
fn the_closing_record_counts_only_the_connections_still_there() {
    let state = tempfile::tempdir().unwrap();
    let (fixture, mut created) = RuntimeFixture::create(state.path(), "active-admission");
    let controller = created.connect_controller().unwrap();
    wait_for_creator_to_leave(&fixture);

    assert!(matches!(
        fixture.session.connect(LocalAttachRole::Controller, None),
        Err(ClientError::HostRefused {
            code: HostErrorCode::ControllerConflict,
            ..
        })
    ));
    let refused = closing_record(&fixture, "attach_failed", 1);
    assert_eq!(refused["failureCode"], "controller_conflict");

    let unread = fixture
        .session
        .connect(LocalAttachRole::Observer, None)
        .unwrap();
    let _controller = flood_attached_clients(controller);
    drop(unread);
    closing_record(&fixture, "attach_detached", 1);
}

/// The client that created the session can still be leaving when the controller
/// attaches, and is counted until then.
fn wait_for_creator_to_leave(fixture: &RuntimeFixture) {
    wait_for_resource_snapshot(fixture, |snapshot| {
        snapshot["activeConnections"].as_u64() == Some(1)
            && snapshot["connectionWorkers"].as_u64() == Some(1)
    });
}

/// Waits for the newest reading to be a closing record, which must count the
/// `connections` still attached and nothing else.
fn closing_record(fixture: &RuntimeFixture, event: &str, connections: u64) -> Value {
    let record = wait_for_resource_snapshot(fixture, |record| record["event"] == event);
    for (count, expected) in [
        ("pendingConnections", 0),
        ("activeConnections", connections),
        ("connectionWorkers", connections),
        ("queuedBytes", 0),
    ] {
        assert_eq!(record[count].as_u64(), Some(expected), "{count}: {record}");
    }
    record
}

/// Returns once the controller has read all of it, so only clients that do not
/// read still have output waiting.
fn flood_attached_clients(mut controller: LocalSessionController) -> LocalSessionController {
    controller
        .mutation_handle()
        .send_input(FLOOD_REQUEST.to_vec())
        .unwrap();
    let mut unmatched = Vec::new();
    loop {
        match controller.read_event().unwrap() {
            Some(ControllerEvent::Output(delta)) => {
                unmatched.extend(delta.bytes);
                if unmatched.ends_with(FLOOD_END) {
                    return controller;
                }
                let kept = unmatched.len().saturating_sub(FLOOD_END.len());
                unmatched.drain(..kept);
            }
            Some(_) => {}
            None => panic!("the controller was disconnected"),
        }
    }
}

fn assert_resource_limit<T>(result: Result<T, ClientError>) {
    assert!(matches!(
        result,
        Err(ClientError::HostRefused {
            code: HostErrorCode::ResourceLimit,
            retry: RetryDirective::Reconnect,
            ..
        })
    ));
}

fn fill_pending_capacity(fixture: &RuntimeFixture, address: &str) -> Vec<UnixStream> {
    let mut stalled = Vec::with_capacity(MAX_PENDING_CONNECTIONS);
    for expected_pending in 1..=MAX_PENDING_CONNECTIONS {
        let mut stream = UnixStream::connect(address).unwrap();
        // Cross the Host's first-byte readiness boundary, then stop inside the
        // length prefix. A completely silent socket shares the Host's
        // three-second hello deadline with this fixture's diagnostic wait;
        // under full-gate load all sixteen could expire just before the
        // snapshot was observed, turning a reached peak into current=0.
        // This is the stalled *handshake* the test is meant to hold, and
        // dropping the streams below still releases every pending permit.
        stream.write_all(&[0]).unwrap();
        stalled.push(stream);
        // Admit one exact slot at a time instead of depending on the OS listen
        // backlog and sixteen diagnostic writes being scheduled as one burst.
        wait_for_resource_snapshot(fixture, |snapshot| {
            snapshot["pendingConnections"].as_u64() == Some(expected_pending as u64)
        });
    }
    stalled
}

fn measure_rejection_burst(
    address: &str,
    host_pid: u32,
    baseline: ProcessMetrics,
    attempts: usize,
) -> BurstMeasurement {
    let started_metrics =
        process_metrics(host_pid).expect("Host process metrics must be observable");
    let next = Arc::new(AtomicUsize::new(0));
    let latencies = Arc::new(Mutex::new(Vec::with_capacity(attempts)));
    let sampling = Arc::new(AtomicBool::new(true));
    let peak = Arc::new(Mutex::new(baseline));
    let sample_flag = Arc::clone(&sampling);
    let sample_peak = Arc::clone(&peak);
    let sampler = thread::spawn(move || {
        while sample_flag.load(Ordering::Acquire) {
            if let Some(current) = process_metrics(host_pid) {
                let mut observed = sample_peak.lock().unwrap();
                observed.threads = observed.threads.max(current.threads);
                observed.rss_kib = observed.rss_kib.max(current.rss_kib);
                observed.cpu = observed.cpu.max(current.cpu);
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let started = Instant::now();
    let workers = attempts.min(MAX_BURST_WORKERS);
    let handles = (0..workers)
        .map(|_| {
            let address = address.to_string();
            let next = Arc::clone(&next);
            let latencies = Arc::clone(&latencies);
            thread::spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= attempts {
                        break;
                    }
                    let attempt_started = Instant::now();
                    assert_typed_resource_limit(&address);
                    latencies.lock().unwrap().push(attempt_started.elapsed());
                }
            })
        })
        .collect::<Vec<_>>();
    for handle in handles {
        handle.join().unwrap();
    }
    let elapsed = started.elapsed();
    if let Some(current) = process_metrics(host_pid) {
        let mut observed = peak.lock().unwrap();
        observed.threads = observed.threads.max(current.threads);
        observed.rss_kib = observed.rss_kib.max(current.rss_kib);
        observed.cpu = observed.cpu.max(current.cpu);
    }
    sampling.store(false, Ordering::Release);
    sampler.join().unwrap();
    let mut latencies = Arc::try_unwrap(latencies).unwrap().into_inner().unwrap();
    latencies.sort_unstable();
    assert_eq!(latencies.len(), attempts);
    let p95_index = attempts.saturating_mul(95).div_ceil(100).saturating_sub(1);
    let p95 = latencies[p95_index];
    let peak_metrics = *peak.lock().unwrap();
    BurstMeasurement {
        elapsed,
        p95,
        peak_metrics,
        host_cpu: peak_metrics.cpu.saturating_sub(started_metrics.cpu),
    }
}

/// What admitting a connection that closes before its hello costs the Host in
/// CPU, and how long it takes from connecting to the Host's close, measured
/// one after another while the Host has room. Both admitting and refusing one
/// accept it, check its peer and append a diagnostic record. Admitting one
/// also starts a worker thread, waits for the connection to be readable,
/// reads it and appends a second record, while refusing one only writes one
/// short error frame, so a refusal costs the Host a fraction of an admission.
#[derive(Debug, Clone, Copy)]
struct AdmissionCost {
    cpu: Duration,
    wall: Duration,
}

fn admission_cost(address: &str, host_pid: u32) -> AdmissionCost {
    let before = process_metrics(host_pid).expect("Host process metrics must be observable");
    let mut wall = Duration::ZERO;
    let mut admitted = 0;
    loop {
        let chunk = Instant::now();
        for _ in 0..ADMISSION_CHUNK {
            let mut stream = UnixStream::connect(address).unwrap();
            stream.shutdown(Shutdown::Write).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            // The Host closes the connection once it reads that it has ended.
            stream.read_to_end(&mut Vec::new()).unwrap();
        }
        wall += chunk.elapsed();
        admitted += ADMISSION_CHUNK;
        let after = process_metrics(host_pid).expect("Host process metrics must be observable");
        let spent = after.cpu.saturating_sub(before.cpu);
        if spent >= ADMISSION_CPU_SAMPLE {
            return AdmissionCost {
                cpu: spent / admitted,
                wall: wall / admitted,
            };
        }
        assert!(
            admitted < MAX_ADMISSIONS,
            "admitting {admitted} connections cost the Host only {spent:?} of CPU, too little to measure",
        );
    }
}

fn wait_for_admissions_to_end(fixture: &RuntimeFixture, workers: u64) {
    wait_for_resource_snapshot(fixture, |snapshot| {
        snapshot["pendingConnections"].as_u64() == Some(0)
            && snapshot["connectionWorkers"].as_u64() == Some(workers)
    });
}

fn serial_refusal_wall(address: &str) -> Duration {
    (0..REFUSAL_BATCHES)
        .map(|_| {
            let started = Instant::now();
            for _ in 0..REFUSAL_BATCH {
                assert_typed_resource_limit(address);
            }
            started.elapsed() / REFUSAL_BATCH
        })
        .min()
        .unwrap()
}

fn assert_typed_resource_limit(address: &str) {
    let mut stream = UnixStream::connect(address).unwrap();
    stream.set_read_timeout(Some(HELD_CAPACITY_WAIT)).unwrap();
    let frame = FrameCodec::new(FrameLimits::default())
        .read_from(&mut stream)
        .unwrap();
    let FrameBody::Error(error) = frame.body else {
        panic!("overloaded Host did not return a typed error");
    };
    assert_eq!(error.code, ErrorCode::ResourceLimit);
    assert_eq!(error.retry, RetryPosture::Reconnect);
}

fn assert_controller_input_survives(
    mut controller: LocalSessionController,
) -> LocalSessionController {
    let request_id = controller
        .mutation_handle()
        .send_input(b"admission-still-live\n".to_vec())
        .unwrap();
    let interrupt = controller.interrupt_handle().unwrap();
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        loop {
            match controller.read_event() {
                Ok(Some(ControllerEvent::InputReceipt(receipt)))
                    if receipt.request_id == request_id
                        && receipt.state == ControllerReceiptState::WrittenToPty =>
                {
                    let _ = result_tx.send(Ok(controller));
                    break;
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    let _ = result_tx.send(Err("controller disconnected"));
                    break;
                }
                Err(_) => {
                    let _ = result_tx.send(Err("controller read failed"));
                    break;
                }
            }
        }
    });
    match result_rx.recv_timeout(HELD_CAPACITY_WAIT) {
        Ok(Ok(returned)) => {
            reader.join().unwrap();
            returned
        }
        outcome => {
            interrupt.interrupt();
            let _ = reader.join();
            panic!("existing controller input failed under overload: {outcome:?}");
        }
    }
}

fn wait_for_resource_snapshot(
    fixture: &RuntimeFixture,
    predicate: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + RESOURCE_SNAPSHOT_TIMEOUT;
    let mut latest = None;
    loop {
        if let Some(snapshot) = latest_resource_snapshot(fixture) {
            if predicate(&snapshot) {
                return snapshot;
            }
            latest = Some(snapshot);
        }
        assert!(
            Instant::now() < deadline,
            "Host resource diagnostics did not reach the expected state; latest={latest:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn latest_resource_snapshot(fixture: &RuntimeFixture) -> Option<Value> {
    let path = fixture
        .discovery_root
        .join(".diagnostics/runtime-v1/runtime.jsonl");
    let raw = fs::read_to_string(path).ok()?;
    raw.lines().rev().find_map(|line| {
        let value = serde_json::from_str::<Value>(line).ok()?;
        (value["session"]["sessionId"].as_str()
            == Some(fixture.session.descriptor().session_id.as_str())
            && value.get("pendingConnections").is_some())
        .then_some(value)
    })
}

fn process_metrics(process_id: u32) -> Option<ProcessMetrics> {
    let metrics = Command::new("ps")
        .args(["-o", "rss=", "-p", &process_id.to_string()])
        .output()
        .ok()?;
    let rss_kib = String::from_utf8(metrics.stdout)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    Some(ProcessMetrics {
        threads: process_thread_count(process_id)?,
        rss_kib,
        // Not `ps`, which counts CPU time in whole seconds on Linux.
        cpu: hebbian_process_sampler::process_cpu_time(process_id)?,
    })
}

#[cfg(target_os = "macos")]
fn process_thread_count(process_id: u32) -> Option<usize> {
    let output = Command::new("ps")
        .args(["-M", "-p", &process_id.to_string()])
        .output()
        .ok()?;
    let lines = String::from_utf8(output.stdout).ok()?.lines().count();
    lines.checked_sub(1)
}

#[cfg(target_os = "linux")]
fn process_thread_count(process_id: u32) -> Option<usize> {
    fs::read_dir(format!("/proc/{process_id}/task"))
        .ok()
        .map(Iterator::count)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn process_thread_count(_process_id: u32) -> Option<usize> {
    None
}
