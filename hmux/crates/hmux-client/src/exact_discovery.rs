//! Reclaimable isolation for exact local discovery probes.
//!
//! `std::fs` has no portable cancellation primitive. A deadline can let a
//! caller stop waiting for a lookup thread, but it cannot reclaim that thread.
//! This module instead sends each probe to a no-descendant helper process and
//! keeps the process-wide scheduler, queue, and child count bounded.

use crate::control_plane::{
    SESSION_PROBE_QUANTUM, inspect_local_sessions_exact_streaming, inspection_from_probe,
    validate_exact_probe_targets,
};
use crate::runtime_broker::without_console_window;
use crate::{
    ExactSessionProbeBatchError, ExactSessionProbeResult, LocalSessionCatalog, SessionDescriptor,
    SessionLifecycle, SessionProbeStatus, SessionSelector, inspect_local_sessions_exact,
};
use hmux_runtime_contract::{read_json_frame, write_json_frame};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Private CLI entry point used by [`ExactDiscoveryWorker`].
#[doc(hidden)]
pub const EXACT_DISCOVERY_WORKER_SUBCOMMAND: &str = "internal-exact-discovery-lookup";

const MAX_PROCESS_WIDE_LOOKUPS: usize = 8;
const MAX_PENDING_LOOKUPS: usize = 128;
const MAX_ISOLATED_BATCH_BUDGET: Duration = Duration::from_secs(60);
const EXACT_DISCOVERY_BUDGET_OVERHEAD: Duration = Duration::from_secs(1);
/// Reserve a short window before the client's deadline so a streaming helper
/// stops waiting on stalled probes, flushes its completion frame, and exits
/// cleanly instead of being killed mid-flush.
const HELPER_DEADLINE_MARGIN: Duration = Duration::from_millis(50);
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(5);
const WORKER_FAILURE_CODE: &str = "hmux_discovery_worker_failed";
const WORKER_INVALID_CODE: &str = "hmux_discovery_worker_invalid";
const EXACT_SCHEMA_VERSION: u8 = 2;
const EXACT_BATCH_SCHEMA_VERSION: u8 = 3;
const EXACT_STREAMING_BATCH_SCHEMA_VERSION: u8 = 4;

/// Latched when a spawned worker rejects a batch frame (an older installed
/// runtime). Every later slice downgrades to single lookups for this process
/// lifetime; the next app start retries batch against the then-current
/// worker.
static BATCH_LOOKUP_UNSUPPORTED: AtomicBool = AtomicBool::new(false);

/// Bounded request accepted by the private exact-discovery helper.
#[doc(hidden)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExactDiscoveryLookupRequest {
    pub schema_version: u8,
    pub selector: SessionSelector,
    pub read_only_discovery_roots: Vec<PathBuf>,
    pub deadline_unix_ms: u64,
    /// Asks for the Host's provider conversation. Omitted while false, and
    /// answered only when set: a build from before this field refuses it in a
    /// request, and refuses the conversation in an answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_provider_conversation_identity: bool,
}

/// Bounded response returned by the private exact-discovery helper.
#[doc(hidden)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExactDiscoveryLookupResponse {
    Found {
        schema_version: u8,
        descriptor: Box<SessionDescriptor>,
        probe_status: Option<SessionProbeStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_runtime_state: Option<Box<crate::AgentRuntimeStateDescriptor>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        working_directory: Option<Box<crate::WorkingDirectoryDescriptor>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        semantic_idle_ms: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        process_load: Option<crate::ProcessLoadDescriptor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_conversation_identity: Option<Box<crate::ProviderConversationIdentityDescriptor>>,
    },
    NotFound {
        schema_version: u8,
    },
    LookupFailed {
        schema_version: u8,
        error_code: String,
    },
    Unprobed {
        schema_version: u8,
    },
}

/// Bounded batch request accepted by the private exact-discovery helper.
///
/// One helper process serves every selector in the batch sequentially. This
/// exists because process spawn dominated exact discovery: every selector
/// cost one helper process (~27MB binary page-in), and a ~45-target
/// observation pass every few seconds summed to ~876MB of disk I/O per wave
/// on the 2026-08-24 live daily driver (~600GB/day in Activity Monitor).
#[doc(hidden)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExactDiscoveryBatchLookupRequest {
    pub schema_version: u8,
    pub selectors: Vec<SessionSelector>,
    pub read_only_discovery_roots: Vec<PathBuf>,
    pub deadline_unix_ms: u64,
}

/// Bounded batch response: one entry per requested selector, in order.
#[doc(hidden)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExactDiscoveryBatchLookupResponse {
    pub schema_version: u8,
    pub results: Vec<ExactDiscoveryLookupResponse>,
}

/// Bounded streaming batch request accepted by the private exact-discovery
/// helper.
///
/// One helper process probes the selectors in parallel using up to
/// `max_workers` threads and streams each completed answer back immediately as
/// an [`ExactDiscoveryStreamingBatchFrame::Result`] frame before closing the
/// stream with [`ExactDiscoveryStreamingBatchFrame::Complete`]. That keeps
/// spawn count at one helper per call while ensuring a slow or stalled target
/// never discards healthy siblings in the same batch.
#[doc(hidden)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExactDiscoveryStreamingBatchLookupRequest {
    pub schema_version: u8,
    pub selectors: Vec<SessionSelector>,
    pub read_only_discovery_roots: Vec<PathBuf>,
    pub deadline_unix_ms: u64,
    pub max_workers: usize,
    /// Asks for the Host's provider conversation. Omitted while false, and
    /// answered only when set: a build from before this field refuses it in a
    /// request, and refuses the conversation in an answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_provider_conversation_identity: bool,
}

/// One framed message streamed back by a v4 exact-discovery helper.
#[doc(hidden)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "frame", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExactDiscoveryStreamingBatchFrame {
    Result {
        schema_version: u8,
        index: usize,
        result: ExactDiscoveryLookupResponse,
    },
    Complete {
        schema_version: u8,
    },
}

/// All request generations accepted on the worker's framed stdin. Streaming
/// batch (v4) requires `maxWorkers`, legacy batch (v3) has `selectors` without
/// `maxWorkers`, and single (v2) has `selector`. An older v2/v3 worker rejects
/// the v4 frame at parse time, which the client detects as process failure
/// before any frame and downgrades to single lookups.
#[derive(Deserialize)]
#[serde(untagged)]
enum AnyExactDiscoveryLookupRequest {
    StreamingBatch(ExactDiscoveryStreamingBatchLookupRequest),
    Batch(ExactDiscoveryBatchLookupRequest),
    Single(ExactDiscoveryLookupRequest),
}

/// Serve one private exact-discovery lookup request on bounded framed stdio.
#[doc(hidden)]
pub fn serve_exact_discovery_lookup(
    catalog: &LocalSessionCatalog,
    mut input: impl io::Read,
    mut output: impl io::Write,
) -> Result<(), hmux_runtime_contract::RuntimeContractError> {
    let request = match read_json_frame::<AnyExactDiscoveryLookupRequest>(&mut input)? {
        AnyExactDiscoveryLookupRequest::StreamingBatch(batch) => {
            return serve_streaming_batch_request(catalog, batch, &mut output);
        }
        AnyExactDiscoveryLookupRequest::Batch(batch) => {
            let response = serve_batch_request(catalog, batch);
            return write_json_frame(&mut output, &response);
        }
        AnyExactDiscoveryLookupRequest::Single(request) => request,
    };
    let lookup_catalog = LocalSessionCatalog::with_read_only_discovery_roots(
        catalog.discovery_root().to_path_buf(),
        request.read_only_discovery_roots,
    );
    let request_is_invalid = request.schema_version != EXACT_SCHEMA_VERSION
        || validate_exact_probe_targets(std::slice::from_ref(&request.selector)).is_err();
    let response = match (request_is_invalid, lookup_catalog) {
        (true, _) | (_, Err(_)) => ExactDiscoveryLookupResponse::LookupFailed {
            schema_version: EXACT_SCHEMA_VERSION,
            error_code: WORKER_INVALID_CODE.into(),
        },
        (false, Ok(lookup_catalog)) => {
            let budget = request
                .deadline_unix_ms
                .saturating_sub(unix_time_ms())
                .min(MAX_ISOLATED_BATCH_BUDGET.as_millis() as u64);
            match inspect_local_sessions_exact(
                &lookup_catalog,
                vec![request.selector],
                1,
                Duration::from_millis(budget),
            ) {
                Ok(mut results) => match results.pop() {
                    None => ExactDiscoveryLookupResponse::LookupFailed {
                        schema_version: EXACT_SCHEMA_VERSION,
                        error_code: WORKER_INVALID_CODE.into(),
                    },
                    Some(result) => probe_result_to_response(
                        result,
                        request.include_provider_conversation_identity,
                    ),
                },
                Err(_) => ExactDiscoveryLookupResponse::LookupFailed {
                    schema_version: EXACT_SCHEMA_VERSION,
                    error_code: WORKER_INVALID_CODE.into(),
                },
            }
        }
    };
    write_json_frame(&mut output, &response)
}

fn probe_result_to_response(
    result: ExactSessionProbeResult,
    include_provider_conversation_identity: bool,
) -> ExactDiscoveryLookupResponse {
    match result {
        ExactSessionProbeResult::Inspection(inspection) => {
            let probe_status = inspection.probe_status();
            ExactDiscoveryLookupResponse::Found {
                schema_version: EXACT_SCHEMA_VERSION,
                probe_status,
                agent_runtime_state: inspection.agent_runtime_state.map(Box::new),
                working_directory: inspection.working_directory.map(Box::new),
                semantic_idle_ms: inspection.semantic_idle_ms,
                process_load: inspection.process_load,
                provider_conversation_identity: inspection
                    .provider_conversation_identity
                    .filter(|_| include_provider_conversation_identity),
                descriptor: Box::new(inspection.descriptor),
            }
        }
        ExactSessionProbeResult::NotFound(_) => ExactDiscoveryLookupResponse::NotFound {
            schema_version: EXACT_SCHEMA_VERSION,
        },
        ExactSessionProbeResult::LookupFailed { error_code, .. } => {
            ExactDiscoveryLookupResponse::LookupFailed {
                schema_version: EXACT_SCHEMA_VERSION,
                error_code,
            }
        }
        ExactSessionProbeResult::Unprobed(_) => ExactDiscoveryLookupResponse::Unprobed {
            schema_version: EXACT_SCHEMA_VERSION,
        },
    }
}

fn serve_streaming_batch_request(
    catalog: &LocalSessionCatalog,
    request: ExactDiscoveryStreamingBatchLookupRequest,
    output: &mut impl io::Write,
) -> Result<(), hmux_runtime_contract::RuntimeContractError> {
    let selector_count = request.selectors.len();
    let write_invalid =
        |output: &mut _| -> Result<(), hmux_runtime_contract::RuntimeContractError> {
            for index in 0..selector_count {
                write_json_frame(
                    output,
                    &ExactDiscoveryStreamingBatchFrame::Result {
                        schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                        index,
                        result: ExactDiscoveryLookupResponse::LookupFailed {
                            schema_version: EXACT_SCHEMA_VERSION,
                            error_code: WORKER_INVALID_CODE.into(),
                        },
                    },
                )?;
            }
            write_json_frame(
                output,
                &ExactDiscoveryStreamingBatchFrame::Complete {
                    schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                },
            )
        };
    if request.schema_version != EXACT_STREAMING_BATCH_SCHEMA_VERSION
        || validate_exact_probe_targets(&request.selectors).is_err()
    {
        return write_invalid(output);
    }
    let Ok(lookup_catalog) = LocalSessionCatalog::with_read_only_discovery_roots(
        catalog.discovery_root().to_path_buf(),
        request.read_only_discovery_roots,
    ) else {
        return write_invalid(output);
    };
    let budget = request
        .deadline_unix_ms
        .saturating_sub(unix_time_ms())
        .min(MAX_ISOLATED_BATCH_BUDGET.as_millis() as u64);
    let workers = request.max_workers.clamp(1, MAX_PROCESS_WIDE_LOOKUPS);
    let mut write_error = None;
    let inspect_result = inspect_local_sessions_exact_streaming(
        &lookup_catalog,
        request.selectors,
        workers,
        Duration::from_millis(budget),
        |index, result| {
            let frame = ExactDiscoveryStreamingBatchFrame::Result {
                schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                index,
                result: probe_result_to_response(
                    result,
                    request.include_provider_conversation_identity,
                ),
            };
            if let Err(error) = write_json_frame(output, &frame) {
                write_error = Some(error);
                return false;
            }
            true
        },
    );
    if let Some(error) = write_error {
        return Err(error);
    }
    if inspect_result.is_err() {
        return write_invalid(output);
    }
    write_json_frame(
        output,
        &ExactDiscoveryStreamingBatchFrame::Complete {
            schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
        },
    )
}

fn serve_batch_request(
    catalog: &LocalSessionCatalog,
    request: ExactDiscoveryBatchLookupRequest,
) -> ExactDiscoveryBatchLookupResponse {
    let selector_count = request.selectors.len();
    let invalid = |count: usize| ExactDiscoveryBatchLookupResponse {
        schema_version: EXACT_BATCH_SCHEMA_VERSION,
        results: (0..count)
            .map(|_| ExactDiscoveryLookupResponse::LookupFailed {
                schema_version: EXACT_SCHEMA_VERSION,
                error_code: WORKER_INVALID_CODE.into(),
            })
            .collect(),
    };
    if request.schema_version != EXACT_BATCH_SCHEMA_VERSION
        || validate_exact_probe_targets(&request.selectors).is_err()
    {
        return invalid(selector_count);
    }
    let Ok(lookup_catalog) = LocalSessionCatalog::with_read_only_discovery_roots(
        catalog.discovery_root().to_path_buf(),
        request.read_only_discovery_roots,
    ) else {
        return invalid(selector_count);
    };
    let budget = request
        .deadline_unix_ms
        .saturating_sub(unix_time_ms())
        .min(MAX_ISOLATED_BATCH_BUDGET.as_millis() as u64);
    match inspect_local_sessions_exact(
        &lookup_catalog,
        request.selectors,
        1,
        Duration::from_millis(budget),
    ) {
        Ok(results) if results.len() == selector_count => ExactDiscoveryBatchLookupResponse {
            schema_version: EXACT_BATCH_SCHEMA_VERSION,
            results: results
                .into_iter()
                .map(|result| probe_result_to_response(result, false))
                .collect(),
        },
        _ => invalid(selector_count),
    }
}

/// Trusted executable that implements [`EXACT_DISCOVERY_WORKER_SUBCOMMAND`].
///
/// The helper must serve exactly one framed request — a single exact catalog
/// lookup or one bounded batch of them — write one framed response, and exit
/// without spawning descendants. `hmux` itself implements this contract. Long-running consumers
/// should keep one value and use
/// [`inspect_local_sessions_exact_isolated`] so stalled filesystem operations
/// remain process-reclaimable.
#[derive(Clone, Debug)]
pub struct ExactDiscoveryWorker {
    executable: PathBuf,
    arguments: Arc<[OsString]>,
    include_provider_conversation_identity: bool,
}

impl ExactDiscoveryWorker {
    #[must_use]
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            arguments: Arc::from([OsString::from(EXACT_DISCOVERY_WORKER_SUBCOMMAND)]),
            include_provider_conversation_identity: false,
        }
    }

    /// Ask the helper for each Host's provider conversation too. Only for an
    /// executable of the caller's own build: an older helper refuses the
    /// request, and its lookups then fail.
    #[must_use]
    pub fn with_provider_conversation_identity(mut self, include: bool) -> Self {
        self.include_provider_conversation_identity = include;
        self
    }

    fn command(&self, discovery_root: &Path) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .arg("--discovery-root")
            .arg(discovery_root)
            .args(self.arguments.iter());
        // The app asks every few seconds, each time through a new worker.
        without_console_window(&mut command);
        command
    }
}

/// Default wall-clock budget for an isolated exact-discovery pass over
/// `target_count` targets at the library's probe concurrency.
///
/// Callers that do not impose a fixed external budget (such as the desktop
/// pane check) should use this or [`inspect_local_sessions_exact_isolated_default`]
/// instead of recomputing a helper or slice count from `SESSION_PROBE_QUANTUM`.
#[must_use]
pub fn exact_discovery_default_budget(target_count: usize) -> Duration {
    let waves = target_count.div_ceil(MAX_PROCESS_WIDE_LOOKUPS);
    let probe_budget =
        SESSION_PROBE_QUANTUM.saturating_mul(u32::try_from(waves).unwrap_or(u32::MAX));
    probe_budget
        .saturating_add(EXACT_DISCOVERY_BUDGET_OVERHEAD)
        .min(MAX_ISOLATED_BATCH_BUDGET)
}

/// Probe exact targets in an isolated helper process using the library's
/// default probe concurrency and budget for `selectors.len()`.
pub fn inspect_local_sessions_exact_isolated_default(
    catalog: &LocalSessionCatalog,
    worker: &ExactDiscoveryWorker,
    selectors: Vec<SessionSelector>,
) -> Result<Vec<ExactSessionProbeResult>, ExactSessionProbeBatchError> {
    let total_budget = exact_discovery_default_budget(selectors.len());
    inspect_local_sessions_exact_isolated(
        catalog,
        worker,
        selectors,
        MAX_PROCESS_WIDE_LOOKUPS,
        total_budget,
    )
}

/// Probe exact targets while isolating every potentially stalled filesystem
/// lookup in a reclaimable helper process.
///
/// Across overlapping calls in one consumer process, at most eight helper
/// processes run and at most 128 more wait in the FIFO scheduler. When a call
/// targets more than one session, one helper process probes its targets in
/// parallel using up to `maximum_workers` (clamped to 8) threads and streams
/// each answer as it finishes. A caller budget is capped at 60 seconds; work
/// that cannot enter the scheduler or finish before that deadline stays
/// `Unprobed`.
pub fn inspect_local_sessions_exact_isolated(
    catalog: &LocalSessionCatalog,
    worker: &ExactDiscoveryWorker,
    selectors: Vec<SessionSelector>,
    maximum_workers: usize,
    total_budget: Duration,
) -> Result<Vec<ExactSessionProbeResult>, ExactSessionProbeBatchError> {
    inspect_local_sessions_exact_isolated_with_latch(
        catalog,
        worker,
        selectors,
        maximum_workers,
        total_budget,
        &BATCH_LOOKUP_UNSUPPORTED,
    )
}

fn inspect_local_sessions_exact_isolated_with_latch(
    catalog: &LocalSessionCatalog,
    worker: &ExactDiscoveryWorker,
    selectors: Vec<SessionSelector>,
    maximum_workers: usize,
    total_budget: Duration,
    batch_unsupported: &AtomicBool,
) -> Result<Vec<ExactSessionProbeResult>, ExactSessionProbeBatchError> {
    validate_exact_probe_targets(&selectors)?;
    if selectors.is_empty() {
        return Ok(Vec::new());
    }

    let workers = maximum_workers
        .clamp(1, MAX_PROCESS_WIDE_LOOKUPS)
        .min(selectors.len());
    let mut results = selectors
        .iter()
        .cloned()
        .map(ExactSessionProbeResult::Unprobed)
        .collect::<Vec<_>>();
    let started = Instant::now();
    let Some(deadline) = started.checked_add(total_budget.min(MAX_ISOLATED_BATCH_BUDGET)) else {
        return Ok(results);
    };
    let deadline = Some(deadline);
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(results);
    }

    let discovery_root = catalog.discovery_root().to_path_buf();
    let read_only_discovery_roots = Arc::new(catalog.read_only_discovery_roots().to_vec());
    let selectors = Arc::new(selectors);

    // One streaming helper process per multi-target call instead of one per
    // slice or per selector: the helper probes targets in parallel with up to
    // `workers` threads and streams each completed answer back immediately.
    // Older workers that predate v4 reject the request before sending any
    // frame, which latches `batch_unsupported` and falls back to parallel
    // single lookups for this process lifetime.
    if selectors.len() > 1 && !batch_unsupported.load(Ordering::Relaxed) {
        let (sender, receiver) = mpsc::channel();
        let submitted = submit_streaming_batch_lookup(
            Arc::clone(&selectors),
            discovery_root.clone(),
            Arc::clone(&read_only_discovery_roots),
            worker.clone(),
            workers,
            deadline,
            sender,
        );
        if !submitted {
            return Ok(results);
        }
        let mut outcome = None;
        loop {
            let message = match deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match receiver.recv_timeout(remaining) {
                        Ok(message) => message,
                        Err(
                            mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected,
                        ) => break,
                    }
                }
                None => match receiver.recv() {
                    Ok(message) => message,
                    Err(_) => break,
                },
            };
            match message {
                StreamingBatchMessage::Result { index, result } => {
                    results[index] = result;
                }
                StreamingBatchMessage::Done(done) => {
                    outcome = Some(done);
                    break;
                }
            }
        }
        match outcome {
            None | Some(StreamingBatchProcessOutcome::Finished) => {
                return Ok(results);
            }
            Some(StreamingBatchProcessOutcome::PartialFailure { delivered }) => {
                if deadline.is_none_or(|deadline| Instant::now() < deadline) {
                    for (index, was_delivered) in delivered.into_iter().enumerate() {
                        if !was_delivered {
                            results[index] =
                                lookup_failed(selectors[index].clone(), WORKER_FAILURE_CODE);
                        }
                    }
                }
                return Ok(results);
            }
            Some(StreamingBatchProcessOutcome::SpawnFailed) => {
                if deadline.is_none_or(|deadline| Instant::now() < deadline) {
                    for (index, selector) in selectors.iter().enumerate() {
                        results[index] = lookup_failed(selector.clone(), WORKER_FAILURE_CODE);
                    }
                }
                return Ok(results);
            }
            Some(StreamingBatchProcessOutcome::Unsupported) => {
                batch_unsupported.store(true, Ordering::Relaxed);
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Ok(results);
                }
            }
        }
    }

    let (sender, receiver) = mpsc::channel();
    let chunk = selectors.len().div_ceil(workers);
    let mut expected = 0usize;
    let mut start = 0usize;
    while start < selectors.len() {
        let end = start.saturating_add(chunk).min(selectors.len());
        if submit_single_slice_lookup(
            start..end,
            Arc::clone(&selectors),
            discovery_root.clone(),
            Arc::clone(&read_only_discovery_roots),
            worker.clone(),
            deadline,
            sender.clone(),
        ) {
            expected += end - start;
        }
        start = end;
    }

    let mut received = 0usize;
    while received < expected {
        let message = match deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match receiver.recv_timeout(remaining) {
                    Ok(message) => message,
                    Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                        break;
                    }
                }
            }
            None => match receiver.recv() {
                Ok(message) => message,
                Err(_) => break,
            },
        };
        received += 1;
        results[message.index] = message.result;
    }
    Ok(results)
}

struct ExactLookupMessage {
    index: usize,
    result: ExactSessionProbeResult,
}

enum StreamingBatchMessage {
    Result {
        index: usize,
        result: ExactSessionProbeResult,
    },
    Done(StreamingBatchProcessOutcome),
}

enum StreamingBatchProcessOutcome {
    Finished,
    PartialFailure { delivered: Vec<bool> },
    SpawnFailed,
    Unsupported,
}

enum StreamingReaderOutcome {
    Completed {
        delivered: Vec<bool>,
    },
    ChannelClosed,
    Broken {
        delivered: Vec<bool>,
        received_any: bool,
    },
}

fn submit_streaming_batch_lookup(
    selectors: Arc<Vec<SessionSelector>>,
    discovery_root: PathBuf,
    read_only_discovery_roots: Arc<Vec<PathBuf>>,
    worker: ExactDiscoveryWorker,
    max_workers: usize,
    deadline: Option<Instant>,
    sender: mpsc::Sender<StreamingBatchMessage>,
) -> bool {
    exact_lookup_executor().submit_until(
        Box::new(move || {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                let _ = sender.send(StreamingBatchMessage::Done(
                    StreamingBatchProcessOutcome::Finished,
                ));
                return;
            }
            let outcome = run_streaming_batch_lookup_process(
                &discovery_root,
                read_only_discovery_roots.as_ref(),
                &worker,
                Arc::clone(&selectors),
                max_workers,
                deadline,
                sender.clone(),
            );
            let _ = sender.send(StreamingBatchMessage::Done(outcome));
        }),
        deadline,
    )
}

fn run_streaming_batch_lookup_process(
    discovery_root: &Path,
    read_only_discovery_roots: &[PathBuf],
    worker: &ExactDiscoveryWorker,
    selectors: Arc<Vec<SessionSelector>>,
    max_workers: usize,
    deadline: Option<Instant>,
    sender: mpsc::Sender<StreamingBatchMessage>,
) -> StreamingBatchProcessOutcome {
    let selector_count = selectors.len();
    let request = ExactDiscoveryStreamingBatchLookupRequest {
        schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
        selectors: selectors.as_ref().clone(),
        read_only_discovery_roots: read_only_discovery_roots.to_vec(),
        deadline_unix_ms: streaming_worker_deadline_unix_ms(deadline),
        max_workers,
        include_provider_conversation_identity: worker.include_provider_conversation_identity,
    };
    let mut child = match worker
        .command(discovery_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return StreamingBatchProcessOutcome::SpawnFailed,
    };
    let Some(input) = child.stdin.take() else {
        terminate_child(&mut child);
        return StreamingBatchProcessOutcome::SpawnFailed;
    };
    let Some(output) = child.stdout.take() else {
        terminate_child(&mut child);
        return StreamingBatchProcessOutcome::SpawnFailed;
    };
    let writer = match std::thread::Builder::new()
        .name("hmux-exact-discovery-request".into())
        .spawn(move || {
            let mut input = input;
            write_json_frame(&mut input, &request)
        }) {
        Ok(writer) => writer,
        Err(_) => {
            terminate_child(&mut child);
            return StreamingBatchProcessOutcome::SpawnFailed;
        }
    };
    let reader = match std::thread::Builder::new()
        .name("hmux-exact-discovery-stream".into())
        .spawn(move || {
            let mut output = output;
            let mut delivered = vec![false; selector_count];
            let mut received_any = false;
            loop {
                match read_json_frame::<ExactDiscoveryStreamingBatchFrame>(&mut output) {
                    Ok(ExactDiscoveryStreamingBatchFrame::Result {
                        schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                        index,
                        result,
                    }) if index < selector_count && !delivered[index] => {
                        delivered[index] = true;
                        received_any = true;
                        let finalized = finalize_lookup(selectors[index].clone(), result, deadline);
                        if sender
                            .send(StreamingBatchMessage::Result {
                                index,
                                result: finalized,
                            })
                            .is_err()
                        {
                            return StreamingReaderOutcome::ChannelClosed;
                        }
                    }
                    Ok(ExactDiscoveryStreamingBatchFrame::Complete {
                        schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                    }) => {
                        return StreamingReaderOutcome::Completed { delivered };
                    }
                    _ => {
                        return StreamingReaderOutcome::Broken {
                            delivered,
                            received_any,
                        };
                    }
                }
            }
        }) {
        Ok(reader) => reader,
        Err(_) => {
            terminate_child(&mut child);
            let _ = join_writer(writer);
            return StreamingBatchProcessOutcome::SpawnFailed;
        }
    };

    loop {
        if reader.is_finished() {
            let outcome = join_streaming_reader(reader, selector_count);
            terminate_child(&mut child);
            let wrote = join_writer(writer);
            return classify_streaming_outcome(wrote, outcome);
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let wrote = join_writer(writer);
                let outcome = join_streaming_reader(reader, selector_count);
                return classify_streaming_outcome(wrote, outcome);
            }
            Ok(Some(_)) | Err(_) => {
                terminate_child(&mut child);
                let _ = join_writer(writer);
                let outcome = join_streaming_reader(reader, selector_count);
                return match outcome {
                    StreamingReaderOutcome::Completed { delivered }
                    | StreamingReaderOutcome::Broken {
                        delivered,
                        received_any: true,
                    } => StreamingBatchProcessOutcome::PartialFailure { delivered },
                    StreamingReaderOutcome::ChannelClosed => StreamingBatchProcessOutcome::Finished,
                    StreamingReaderOutcome::Broken {
                        received_any: false,
                        ..
                    } => StreamingBatchProcessOutcome::Unsupported,
                };
            }
            Ok(None) => {}
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            terminate_child(&mut child);
            let _ = join_writer(writer);
            let _ = join_streaming_reader(reader, selector_count);
            return StreamingBatchProcessOutcome::Finished;
        }
        std::thread::sleep(CHILD_POLL_INTERVAL);
    }
}

fn classify_streaming_outcome(
    wrote: bool,
    outcome: StreamingReaderOutcome,
) -> StreamingBatchProcessOutcome {
    match outcome {
        StreamingReaderOutcome::Completed { .. } if wrote => StreamingBatchProcessOutcome::Finished,
        StreamingReaderOutcome::Completed { delivered } => {
            StreamingBatchProcessOutcome::PartialFailure { delivered }
        }
        StreamingReaderOutcome::ChannelClosed => StreamingBatchProcessOutcome::Finished,
        StreamingReaderOutcome::Broken {
            delivered,
            received_any: true,
        } => StreamingBatchProcessOutcome::PartialFailure { delivered },
        StreamingReaderOutcome::Broken {
            received_any: false,
            ..
        } => StreamingBatchProcessOutcome::Unsupported,
    }
}

fn join_streaming_reader(
    reader: JoinHandle<StreamingReaderOutcome>,
    selector_count: usize,
) -> StreamingReaderOutcome {
    reader.join().unwrap_or(StreamingReaderOutcome::Broken {
        delivered: vec![false; selector_count],
        received_any: false,
    })
}

fn submit_single_slice_lookup(
    range: std::ops::Range<usize>,
    selectors: Arc<Vec<SessionSelector>>,
    discovery_root: PathBuf,
    read_only_discovery_roots: Arc<Vec<PathBuf>>,
    worker: ExactDiscoveryWorker,
    deadline: Option<Instant>,
    sender: mpsc::Sender<ExactLookupMessage>,
) -> bool {
    exact_lookup_executor().submit_until(
        Box::new(move || {
            let slice = &selectors[range.clone()];
            let send_unprobed_from = |offset: usize| {
                for (extra, selector) in slice.iter().enumerate().skip(offset) {
                    let _ = sender.send(ExactLookupMessage {
                        index: range.start + extra,
                        result: ExactSessionProbeResult::Unprobed(selector.clone()),
                    });
                }
            };
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                send_unprobed_from(0);
                return;
            }
            for (offset, selector) in slice.iter().enumerate() {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    send_unprobed_from(offset);
                    return;
                }
                let _ = sender.send(ExactLookupMessage {
                    index: range.start + offset,
                    result: execute_lookup(
                        &discovery_root,
                        read_only_discovery_roots.as_ref(),
                        &worker,
                        selector.clone(),
                        deadline,
                    ),
                });
            }
        }),
        deadline,
    )
}

fn execute_lookup(
    discovery_root: &Path,
    read_only_discovery_roots: &[PathBuf],
    worker: &ExactDiscoveryWorker,
    selector: SessionSelector,
    deadline: Option<Instant>,
) -> ExactSessionProbeResult {
    let response = match run_lookup_process(
        discovery_root,
        read_only_discovery_roots,
        worker,
        &selector,
        deadline,
    ) {
        Ok(response) => response,
        Err(LookupProcessError::Deadline) => {
            return ExactSessionProbeResult::Unprobed(selector);
        }
        Err(LookupProcessError::Failed) => {
            return lookup_failed(selector, WORKER_FAILURE_CODE);
        }
    };
    finalize_lookup(selector, response, deadline)
}

fn finalize_lookup(
    selector: SessionSelector,
    response: ExactDiscoveryLookupResponse,
    deadline: Option<Instant>,
) -> ExactSessionProbeResult {
    match response {
        ExactDiscoveryLookupResponse::Found {
            schema_version: EXACT_SCHEMA_VERSION,
            descriptor,
            mut probe_status,
            mut agent_runtime_state,
            mut working_directory,
            mut semantic_idle_ms,
            mut process_load,
            mut provider_conversation_identity,
        } if descriptor.session_id == selector.session_id
            && selector.workspace_id.as_deref() == Some(descriptor.workspace_id.as_str()) =>
        {
            if descriptor.lifecycle == SessionLifecycle::Exited {
                return ExactSessionProbeResult::Inspection(Box::new(inspection_from_probe(
                    *descriptor,
                    Some(SessionProbeStatus::Exited),
                )));
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                probe_status = None;
                agent_runtime_state = None;
                working_directory = None;
                semantic_idle_ms = None;
                process_load = None;
                provider_conversation_identity = None;
            }
            let mut inspection = inspection_from_probe(*descriptor, probe_status);
            if probe_status == Some(SessionProbeStatus::Healthy) {
                inspection.agent_runtime_state = agent_runtime_state.map(|state| *state);
                inspection.working_directory = working_directory.map(|directory| *directory);
                inspection.semantic_idle_ms = semantic_idle_ms;
                inspection.process_load = process_load;
                inspection.provider_conversation_identity = provider_conversation_identity;
            }
            ExactSessionProbeResult::Inspection(Box::new(inspection))
        }
        ExactDiscoveryLookupResponse::NotFound {
            schema_version: EXACT_SCHEMA_VERSION,
        } => ExactSessionProbeResult::NotFound(selector),
        ExactDiscoveryLookupResponse::LookupFailed {
            schema_version: EXACT_SCHEMA_VERSION,
            error_code,
        } => lookup_failed(selector, lookup_error_code(&error_code)),
        ExactDiscoveryLookupResponse::Unprobed {
            schema_version: EXACT_SCHEMA_VERSION,
        } => ExactSessionProbeResult::Unprobed(selector),
        _ => lookup_failed(selector, WORKER_INVALID_CODE),
    }
}

fn lookup_failed(selector: SessionSelector, error_code: &'static str) -> ExactSessionProbeResult {
    ExactSessionProbeResult::LookupFailed {
        selector,
        error_code: error_code.into(),
    }
}

fn lookup_error_code(code: &str) -> &'static str {
    match code {
        "hmux_discovery_failed" => "hmux_discovery_failed",
        "hmux_io_failed" => "hmux_io_failed",
        "hmux_discovery_root_invalid" => "hmux_discovery_root_invalid",
        "hmux_discovery_root_limit" => "hmux_discovery_root_limit",
        "hmux_discovery_generation_ambiguous" => "hmux_discovery_generation_ambiguous",
        "hmux_session_ambiguous" => "hmux_session_ambiguous",
        _ => WORKER_INVALID_CODE,
    }
}

enum LookupProcessError {
    Deadline,
    Failed,
}

fn run_lookup_process(
    discovery_root: &Path,
    read_only_discovery_roots: &[PathBuf],
    worker: &ExactDiscoveryWorker,
    selector: &SessionSelector,
    deadline: Option<Instant>,
) -> Result<ExactDiscoveryLookupResponse, LookupProcessError> {
    let request = ExactDiscoveryLookupRequest {
        schema_version: EXACT_SCHEMA_VERSION,
        selector: selector.clone(),
        read_only_discovery_roots: read_only_discovery_roots.to_vec(),
        deadline_unix_ms: worker_deadline_unix_ms(deadline),
        include_provider_conversation_identity: worker.include_provider_conversation_identity,
    };
    run_worker_process(discovery_root, worker, request, deadline)
}

/// Spawn one helper process, write one framed request, read one framed
/// response. Shared by the single (v2) and batch (v3) request generations.
fn run_worker_process<Request, Response>(
    discovery_root: &Path,
    worker: &ExactDiscoveryWorker,
    request: Request,
    deadline: Option<Instant>,
) -> Result<Response, LookupProcessError>
where
    Request: Serialize + Send + 'static,
    Response: serde::de::DeserializeOwned + Send + 'static,
{
    let mut child = worker
        .command(discovery_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| LookupProcessError::Failed)?;
    let Some(input) = child.stdin.take() else {
        terminate_child(&mut child);
        return Err(LookupProcessError::Failed);
    };
    let Some(output) = child.stdout.take() else {
        terminate_child(&mut child);
        return Err(LookupProcessError::Failed);
    };
    let writer = match std::thread::Builder::new()
        .name("hmux-exact-discovery-request".into())
        .spawn(move || {
            let mut input = input;
            write_json_frame(&mut input, &request)
        }) {
        Ok(writer) => writer,
        Err(_) => {
            terminate_child(&mut child);
            return Err(LookupProcessError::Failed);
        }
    };
    let reader = match std::thread::Builder::new()
        .name("hmux-exact-discovery-response".into())
        .spawn(move || {
            let mut output = output;
            read_json_frame::<Response>(&mut output)
        }) {
        Ok(reader) => reader,
        Err(_) => {
            terminate_child(&mut child);
            let _ = join_writer(writer);
            return Err(LookupProcessError::Failed);
        }
    };

    loop {
        if reader.is_finished() {
            let response = join_reader(reader);
            terminate_child(&mut child);
            let wrote = join_writer(writer);
            return match (wrote, response) {
                (true, Some(response)) => Ok(response),
                _ => Err(LookupProcessError::Failed),
            };
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let wrote = join_writer(writer);
                let response = join_reader(reader);
                return match (wrote, response) {
                    (true, Some(response)) => Ok(response),
                    _ => Err(LookupProcessError::Failed),
                };
            }
            Ok(Some(_)) | Err(_) => {
                terminate_child(&mut child);
                let _ = join_writer(writer);
                let _ = join_reader(reader);
                return Err(LookupProcessError::Failed);
            }
            Ok(None) => {}
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            terminate_child(&mut child);
            let _ = join_writer(writer);
            let _ = join_reader(reader);
            return Err(LookupProcessError::Deadline);
        }
        std::thread::sleep(CHILD_POLL_INTERVAL);
    }
}

fn worker_deadline_unix_ms(deadline: Option<Instant>) -> u64 {
    let remaining = deadline
        .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(SESSION_PROBE_QUANTUM);
    unix_time_ms().saturating_add(u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX))
}

fn helper_remaining_budget(remaining: Duration) -> Duration {
    if remaining <= Duration::from_millis(1) {
        return remaining;
    }
    let margin = HELPER_DEADLINE_MARGIN.min(remaining / 4);
    remaining
        .saturating_sub(margin)
        .max(Duration::from_millis(1))
}

fn streaming_worker_deadline_unix_ms(deadline: Option<Instant>) -> u64 {
    let remaining = deadline
        .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(SESSION_PROBE_QUANTUM);
    let helper_budget = helper_remaining_budget(remaining);
    unix_time_ms().saturating_add(u64::try_from(helper_budget.as_millis()).unwrap_or(u64::MAX))
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn join_writer(
    writer: JoinHandle<Result<(), hmux_runtime_contract::RuntimeContractError>>,
) -> bool {
    writer.join().is_ok_and(|result| result.is_ok())
}

fn join_reader<Response>(
    reader: JoinHandle<Result<Response, hmux_runtime_contract::RuntimeContractError>>,
) -> Option<Response> {
    reader.join().ok().and_then(Result::ok)
}

type ExactLookupTask = Box<dyn FnOnce() + Send + 'static>;

struct ExactLookupExecutor {
    shared: Arc<ExactLookupQueue>,
    workers: usize,
}

struct ExactLookupQueue {
    state: Mutex<VecDeque<ExactLookupTask>>,
    available: Condvar,
    capacity: Condvar,
}

impl ExactLookupExecutor {
    fn new() -> Self {
        let shared = Arc::new(ExactLookupQueue {
            state: Mutex::new(VecDeque::new()),
            available: Condvar::new(),
            capacity: Condvar::new(),
        });
        let mut workers = 0;
        for index in 0..MAX_PROCESS_WIDE_LOOKUPS {
            let worker_queue = Arc::clone(&shared);
            if std::thread::Builder::new()
                .name(format!("hmux-exact-discovery-{index}"))
                .spawn(move || worker_loop(&worker_queue))
                .is_err()
            {
                break;
            }
            workers += 1;
        }
        Self { shared, workers }
    }

    fn submit_until(&self, task: ExactLookupTask, deadline: Option<Instant>) -> bool {
        if self.workers == 0 {
            return false;
        }
        let mut task = Some(task);
        let mut queue = lock_queue(&self.shared.state);
        loop {
            if queue.len() < MAX_PENDING_LOOKUPS {
                queue.push_back(task.take().expect("lookup task is enqueued once"));
                self.shared.available.notify_one();
                return true;
            }
            queue = match deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return false;
                    }
                    let (queue, timeout) = self
                        .shared
                        .capacity
                        .wait_timeout(queue, remaining)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if timeout.timed_out() && queue.len() >= MAX_PENDING_LOOKUPS {
                        return false;
                    }
                    queue
                }
                None => self
                    .shared
                    .capacity
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            };
        }
    }
}

fn exact_lookup_executor() -> &'static ExactLookupExecutor {
    static EXECUTOR: OnceLock<ExactLookupExecutor> = OnceLock::new();
    EXECUTOR.get_or_init(ExactLookupExecutor::new)
}

fn worker_loop(shared: &ExactLookupQueue) {
    loop {
        let task = {
            let mut queue = lock_queue(&shared.state);
            while queue.is_empty() {
                queue = shared
                    .available
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            let task = queue.pop_front().expect("non-empty lookup queue");
            shared.capacity.notify_all();
            task
        };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task));
    }
}

fn lock_queue(
    queue: &Mutex<VecDeque<ExactLookupTask>>,
) -> std::sync::MutexGuard<'_, VecDeque<ExactLookupTask>> {
    queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EndpointDescriptor, EndpointKind, ProcessDescriptor, ProtocolVersion, SessionClass,
        VersionRange,
    };
    use std::io::Cursor;
    use tempfile::TempDir;

    fn ready_descriptor() -> SessionDescriptor {
        SessionDescriptor {
            schema_version: 1,
            session_id: "session-1".into(),
            session_name: None,
            workspace_id: "workspace-1".into(),
            session_class: SessionClass::Standalone,
            lifecycle: SessionLifecycle::Ready,
            provider_id: "fixture".into(),
            runtime_host: None,
            worktree_alias: None,
            branch: None,
            launch_program: None,
            runner_principal: "runner".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            output_seq: "0".into(),
            host_build_version: "test".into(),
            supported_protocol: VersionRange {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            capabilities: vec![],
            retirement_policy: None,
            host_process: ProcessDescriptor {
                process_id: 1,
                start_marker: "host".into(),
            },
            provider_process: ProcessDescriptor {
                process_id: 1,
                start_marker: "provider".into(),
            },
            endpoint: EndpointDescriptor {
                kind: EndpointKind::UnixSocket,
                address: "/unreachable/session-1.sock".into(),
            },
            created_unix_ms: "1".into(),
            lifecycle_changed_unix_ms: "2".into(),
            exit: None,
            failure: None,
        }
    }

    fn conversation_identity() -> crate::ProviderConversationIdentityDescriptor {
        crate::ProviderConversationIdentityDescriptor {
            session_id: "session-1".into(),
            workspace_id: "workspace-1".into(),
            runner_principal: "runner".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            revision: "2".into(),
            observed_through_output_seq: "8".into(),
            provider_id: "fixture".into(),
            conversation_id: "conversation-1".into(),
            source: crate::ProviderConversationIdentitySource::ProviderEvent,
        }
    }

    #[test]
    fn a_descriptor_returned_after_the_deadline_stays_unprobed() {
        let selector = SessionSelector::new("session-1", Some("workspace-1".into()));
        let result = finalize_lookup(
            selector,
            ExactDiscoveryLookupResponse::Found {
                schema_version: EXACT_SCHEMA_VERSION,
                descriptor: Box::new(ready_descriptor()),
                probe_status: Some(SessionProbeStatus::Healthy),
                agent_runtime_state: None,
                working_directory: None,
                semantic_idle_ms: Some("5000".into()),
                process_load: Some(crate::ProcessLoadDescriptor {
                    cpu_percent: 40,
                    process_count: 3,
                    window_ms: 3_000,
                }),
                provider_conversation_identity: Some(Box::new(conversation_identity())),
            },
            Some(Instant::now()),
        );

        let ExactSessionProbeResult::Inspection(inspection) = result else {
            panic!("a resolved descriptor should retain its generation")
        };
        assert_eq!(inspection.health, crate::SessionHealth::Unprobed);
        assert_eq!(inspection.semantic_idle_ms, None);
        assert_eq!(inspection.process_load, None);
        assert_eq!(inspection.provider_conversation_identity, None);
    }

    /// The caller may be an older build than the helper it starts, so an
    /// answer has nothing in it that the request did not ask for.
    #[test]
    fn a_helper_answers_with_the_provider_conversation_only_when_asked() {
        let mut observed =
            inspection_from_probe(ready_descriptor(), Some(SessionProbeStatus::Healthy));
        observed.provider_conversation_identity = Some(Box::new(conversation_identity()));
        let answer = |include| {
            serde_json::to_value(probe_result_to_response(
                ExactSessionProbeResult::Inspection(Box::new(observed.clone())),
                include,
            ))
            .unwrap()
        };

        assert!(
            answer(false)
                .get("provider_conversation_identity")
                .is_none()
        );
        let result = finalize_lookup(
            SessionSelector::new("session-1", Some("workspace-1".into())),
            serde_json::from_value(answer(true)).unwrap(),
            None,
        );
        let ExactSessionProbeResult::Inspection(inspection) = result else {
            panic!("a healthy isolated lookup must remain an inspection")
        };
        assert_eq!(
            inspection.provider_conversation_identity.as_deref(),
            Some(&conversation_identity())
        );
    }

    /// The helper may be an older build than its caller, and refuses keys it
    /// does not know, so a request says nothing about what it leaves out.
    #[test]
    fn a_request_names_the_provider_conversation_only_when_it_asks() {
        const KEY: &str = "includeProviderConversationIdentity";
        for include in [false, true] {
            let single = serde_json::to_value(ExactDiscoveryLookupRequest {
                schema_version: EXACT_SCHEMA_VERSION,
                selector: SessionSelector::new("session-1", Some("workspace-1".into())),
                read_only_discovery_roots: Vec::new(),
                deadline_unix_ms: 0,
                include_provider_conversation_identity: include,
            })
            .unwrap();
            let streaming = serde_json::to_value(ExactDiscoveryStreamingBatchLookupRequest {
                schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                selectors: Vec::new(),
                read_only_discovery_roots: Vec::new(),
                deadline_unix_ms: 0,
                max_workers: 1,
                include_provider_conversation_identity: include,
            })
            .unwrap();
            let expected = include.then_some(&serde_json::Value::Bool(true));
            assert_eq!(single.get(KEY), expected);
            assert_eq!(streaming.get(KEY), expected);
        }
    }

    #[test]
    fn isolated_lookup_preserves_the_agent_runtime_projection() {
        let selector = SessionSelector::new("session-1", Some("workspace-1".into()));
        let mut observed =
            inspection_from_probe(ready_descriptor(), Some(SessionProbeStatus::Healthy));
        observed.agent_runtime_state = Some(crate::AgentRuntimeStateDescriptor {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: "3".into(),
            observed_through_output_seq: "8".into(),
            lifecycle: crate::AgentRuntimeLifecycle::Running,
            activity: crate::AgentRuntimeActivity::Waiting,
            attention: crate::AgentRuntimeAttention::None,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: None,
            source: crate::AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: "1".into(),
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        });
        observed.working_directory = Some(crate::WorkingDirectoryDescriptor {
            terminal_epoch: "terminal-1".into(),
            observed_through_output_seq: "8".into(),
            path: "/repo/worktree".into(),
            source: crate::WorkingDirectorySource::ProcessInspection,
        });
        observed.semantic_idle_ms = Some("125000".into());
        let load = crate::ProcessLoadDescriptor {
            cpu_percent: 230,
            process_count: 12,
            window_ms: 3_250,
        };
        observed.process_load = Some(load);

        let result = finalize_lookup(
            selector,
            probe_result_to_response(
                ExactSessionProbeResult::Inspection(Box::new(observed)),
                false,
            ),
            None,
        );

        let ExactSessionProbeResult::Inspection(inspection) = result else {
            panic!("a healthy isolated lookup must remain an inspection")
        };
        assert_eq!(
            inspection
                .agent_runtime_state
                .as_ref()
                .map(|state| (&state.activity, state.turn_completed_count.as_str())),
            Some((&crate::AgentRuntimeActivity::Waiting, "1")),
        );
        assert_eq!(
            inspection
                .working_directory
                .as_ref()
                .map(|directory| directory.path.as_str()),
            Some("/repo/worktree"),
        );
        // `dure ls` reads how long the agent has been idle from this batch.
        assert_eq!(inspection.semantic_idle_ms.as_deref(), Some("125000"));
        // ...and how much its process tree is using.
        assert_eq!(inspection.process_load, Some(load));
    }

    #[test]
    fn a_batch_request_returns_one_framed_response_per_selector() {
        // Process spawn dominated exact discovery: every selector cost one
        // helper process (~27MB binary page-in), and a ~45-target observation
        // pass every few seconds summed to ~876MB of disk I/O per wave on the
        // 2026-08-24 live daily driver (~600GB/day in Activity Monitor). One
        // worker process must serve a bounded batch of selectors.
        let fixture = TempDir::new().unwrap();
        let request = serde_json::json!({
            "schemaVersion": 3,
            "selectors": [
                {"sessionId": "session-1", "workspaceId": "workspace-1"},
                {"sessionId": "session-2", "workspaceId": "workspace-1"},
            ],
            "readOnlyDiscoveryRoots": [],
            "deadlineUnixMs": unix_time_ms() + 1_000,
        });
        let mut input = Vec::new();
        write_json_frame(&mut input, &request).unwrap();
        let mut output = Vec::new();

        serve_exact_discovery_lookup(
            &LocalSessionCatalog::new(fixture.path().join("canonical-missing")),
            Cursor::new(input),
            &mut output,
        )
        .unwrap();

        let response = read_json_frame::<serde_json::Value>(&mut Cursor::new(output)).unwrap();
        assert_eq!(
            response
                .get("results")
                .and_then(|results| results.as_array())
                .map(Vec::len),
            Some(2),
            "a batch request must yield one response per selector: {response}"
        );
    }

    #[test]
    fn an_expired_worker_request_does_not_touch_discovery() {
        let fixture = TempDir::new().unwrap();
        let invalid_root = fixture.path().join("regular-file-not-a-root");
        std::fs::write(&invalid_root, b"not a discovery directory").unwrap();
        let request = ExactDiscoveryLookupRequest {
            schema_version: EXACT_SCHEMA_VERSION,
            selector: SessionSelector::new("session-1", Some("workspace-1".into())),
            read_only_discovery_roots: Vec::new(),
            deadline_unix_ms: 0,
            include_provider_conversation_identity: false,
        };
        let mut input = Vec::new();
        write_json_frame(&mut input, &request).unwrap();
        let mut output = Vec::new();

        serve_exact_discovery_lookup(
            &LocalSessionCatalog::new(invalid_root),
            Cursor::new(input),
            &mut output,
        )
        .unwrap();

        let response =
            read_json_frame::<ExactDiscoveryLookupResponse>(&mut Cursor::new(output)).unwrap();
        assert!(matches!(
            response,
            ExactDiscoveryLookupResponse::Unprobed {
                schema_version: EXACT_SCHEMA_VERSION
            }
        ));
    }

    #[test]
    fn worker_exact_lookup_applies_the_bounded_read_only_roots_from_its_request() {
        let fixture = TempDir::new().unwrap();
        let invalid_legacy_root = fixture.path().join("legacy-regular-file");
        std::fs::write(&invalid_legacy_root, b"not a discovery directory").unwrap();
        let request = ExactDiscoveryLookupRequest {
            schema_version: EXACT_SCHEMA_VERSION,
            selector: SessionSelector::new("session-1", Some("workspace-1".into())),
            read_only_discovery_roots: vec![invalid_legacy_root],
            deadline_unix_ms: unix_time_ms() + 1_000,
            include_provider_conversation_identity: false,
        };
        let mut input = Vec::new();
        write_json_frame(&mut input, &request).unwrap();
        let mut output = Vec::new();

        serve_exact_discovery_lookup(
            &LocalSessionCatalog::new(fixture.path().join("canonical-missing")),
            Cursor::new(input),
            &mut output,
        )
        .unwrap();

        assert!(matches!(
            read_json_frame::<ExactDiscoveryLookupResponse>(&mut Cursor::new(output)).unwrap(),
            ExactDiscoveryLookupResponse::LookupFailed {
                schema_version: EXACT_SCHEMA_VERSION,
                ref error_code,
            } if error_code == "hmux_discovery_failed"
        ));
    }

    #[test]
    fn a_streaming_batch_request_streams_each_result_then_completes() {
        let fixture = TempDir::new().unwrap();
        let request = ExactDiscoveryStreamingBatchLookupRequest {
            schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
            selectors: vec![
                SessionSelector::new("session-1", Some("workspace-1".into())),
                SessionSelector::new("session-2", Some("workspace-1".into())),
                SessionSelector::new("session-3", Some("workspace-1".into())),
            ],
            read_only_discovery_roots: Vec::new(),
            deadline_unix_ms: unix_time_ms() + 1_000,
            max_workers: 4,
            include_provider_conversation_identity: false,
        };
        let mut input = Vec::new();
        write_json_frame(&mut input, &request).unwrap();
        let mut output = Vec::new();

        serve_exact_discovery_lookup(
            &LocalSessionCatalog::new(fixture.path().join("canonical-missing")),
            Cursor::new(input),
            &mut output,
        )
        .unwrap();

        let mut cursor = Cursor::new(output);
        let mut seen = [false; 3];
        loop {
            match read_json_frame::<ExactDiscoveryStreamingBatchFrame>(&mut cursor).unwrap() {
                ExactDiscoveryStreamingBatchFrame::Result {
                    schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                    index,
                    result:
                        ExactDiscoveryLookupResponse::NotFound {
                            schema_version: EXACT_SCHEMA_VERSION,
                        },
                } => {
                    assert!(!seen[index], "duplicate frame for index {index}");
                    seen[index] = true;
                }
                ExactDiscoveryStreamingBatchFrame::Complete {
                    schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
                } => break,
                other => panic!("unexpected streaming batch frame: {other:?}"),
            }
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn an_expired_streaming_batch_request_does_not_touch_discovery() {
        let fixture = TempDir::new().unwrap();
        let invalid_root = fixture.path().join("regular-file-not-a-root");
        std::fs::write(&invalid_root, b"not a discovery directory").unwrap();
        let request = ExactDiscoveryStreamingBatchLookupRequest {
            schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
            selectors: vec![
                SessionSelector::new("session-1", Some("workspace-1".into())),
                SessionSelector::new("session-2", Some("workspace-1".into())),
            ],
            read_only_discovery_roots: Vec::new(),
            deadline_unix_ms: 0,
            max_workers: 4,
            include_provider_conversation_identity: false,
        };
        let mut input = Vec::new();
        write_json_frame(&mut input, &request).unwrap();
        let mut output = Vec::new();

        serve_exact_discovery_lookup(
            &LocalSessionCatalog::new(invalid_root),
            Cursor::new(input),
            &mut output,
        )
        .unwrap();

        let frame =
            read_json_frame::<ExactDiscoveryStreamingBatchFrame>(&mut Cursor::new(output)).unwrap();
        assert!(matches!(
            frame,
            ExactDiscoveryStreamingBatchFrame::Complete {
                schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION
            }
        ));
    }

    #[test]
    fn helper_remaining_budget_leaves_margin_before_client_deadline() {
        assert_eq!(helper_remaining_budget(Duration::ZERO), Duration::ZERO);
        assert_eq!(
            helper_remaining_budget(Duration::from_millis(1)),
            Duration::from_millis(1)
        );
        assert_eq!(
            helper_remaining_budget(Duration::from_millis(80)),
            Duration::from_millis(60)
        );
        assert_eq!(
            helper_remaining_budget(Duration::from_millis(500)),
            Duration::from_millis(450)
        );
        assert_eq!(
            helper_remaining_budget(Duration::from_secs(4)),
            Duration::from_millis(3_950)
        );
    }

    #[test]
    fn exact_discovery_default_budget_scales_by_waves_and_caps_at_limit() {
        assert_eq!(exact_discovery_default_budget(0), Duration::from_secs(1));
        assert_eq!(
            exact_discovery_default_budget(1),
            Duration::from_millis(1_500)
        );
        assert_eq!(
            exact_discovery_default_budget(8),
            Duration::from_millis(1_500)
        );
        assert_eq!(exact_discovery_default_budget(45), Duration::from_secs(4));
        assert_eq!(exact_discovery_default_budget(128), Duration::from_secs(9));
        assert_eq!(
            exact_discovery_default_budget(usize::MAX),
            MAX_ISOLATED_BATCH_BUDGET
        );
    }

    #[cfg(unix)]
    #[test]
    fn downgrade_latch_falls_back_to_single_lookups_for_older_worker() {
        let fixture = TempDir::new().unwrap();
        let count_dir = fixture.path().join("invocations");
        std::fs::create_dir(&count_dir).unwrap();
        let script = fixture.path().join("legacy-v2-worker");
        let not_found_json = serde_json::to_string(&ExactDiscoveryLookupResponse::NotFound {
            schema_version: EXACT_SCHEMA_VERSION,
        })
        .unwrap();
        let payload_len = not_found_json.len();
        let script_body = format!(
            r#"#!/usr/bin/env python3
import os, struct, sys, json
open(os.path.join({count_dir:?}, str(os.getpid())), "w").close()
raw_len = sys.stdin.buffer.read(4)
if len(raw_len) != 4:
    sys.exit(1)
length = struct.unpack(">I", raw_len)[0]
payload = json.loads(sys.stdin.buffer.read(length))
if "selectors" in payload:
    sys.exit(1)
body = {not_found_json:?}.encode("utf-8")
sys.stdout.buffer.write(struct.pack(">I", {payload_len}) + body)
sys.stdout.buffer.flush()
"#,
            count_dir = count_dir.to_string_lossy(),
            not_found_json = not_found_json,
            payload_len = payload_len,
        );
        crate::fixture_executable::write_fixture_executable(&script, script_body);

        let catalog = LocalSessionCatalog::new(fixture.path().join("missing"));
        let worker = ExactDiscoveryWorker::new(script);
        let selectors = vec![
            SessionSelector::new("s-1", Some("w-1".into())),
            SessionSelector::new("s-2", Some("w-1".into())),
            SessionSelector::new("s-3", Some("w-1".into())),
        ];
        let latch = AtomicBool::new(false);

        let first = inspect_local_sessions_exact_isolated_with_latch(
            &catalog,
            &worker,
            selectors.clone(),
            4,
            Duration::from_secs(5),
            &latch,
        )
        .unwrap();
        assert!(latch.load(Ordering::Relaxed));
        assert_eq!(
            first,
            selectors
                .iter()
                .cloned()
                .map(ExactSessionProbeResult::NotFound)
                .collect::<Vec<_>>()
        );
        // 1 rejected streaming batch attempt + 3 single-lookup fallbacks.
        let after_first = std::fs::read_dir(&count_dir).unwrap().count();
        assert_eq!(after_first, 4);

        let second = inspect_local_sessions_exact_isolated_with_latch(
            &catalog,
            &worker,
            selectors.clone(),
            4,
            Duration::from_secs(5),
            &latch,
        )
        .unwrap();
        assert_eq!(
            second,
            selectors
                .iter()
                .cloned()
                .map(ExactSessionProbeResult::NotFound)
                .collect::<Vec<_>>()
        );
        // Latch prevents retrying the unsupported streaming batch frame: only 3 singles run.
        let after_second = std::fs::read_dir(&count_dir).unwrap().count();
        assert_eq!(after_second, 7);
    }

    #[cfg(unix)]
    #[test]
    fn partial_streaming_crash_preserves_delivered_results_without_latching_downgrade() {
        let fixture = TempDir::new().unwrap();
        let script = fixture.path().join("crashing-v4-worker");
        let first_frame = serde_json::to_string(&ExactDiscoveryStreamingBatchFrame::Result {
            schema_version: EXACT_STREAMING_BATCH_SCHEMA_VERSION,
            index: 0,
            result: ExactDiscoveryLookupResponse::NotFound {
                schema_version: EXACT_SCHEMA_VERSION,
            },
        })
        .unwrap();
        let script_body = format!(
            r#"#!/usr/bin/env python3
import struct, sys
raw_len = sys.stdin.buffer.read(4)
if len(raw_len) == 4:
    sys.stdin.buffer.read(struct.unpack(">I", raw_len)[0])
body = {first_frame:?}.encode("utf-8")
sys.stdout.buffer.write(struct.pack(">I", len(body)) + body)
sys.stdout.buffer.flush()
sys.exit(1)
"#,
            first_frame = first_frame,
        );
        crate::fixture_executable::write_fixture_executable(&script, script_body);

        let catalog = LocalSessionCatalog::new(fixture.path().join("missing"));
        let worker = ExactDiscoveryWorker::new(script);
        let selectors = vec![
            SessionSelector::new("s-1", Some("w-1".into())),
            SessionSelector::new("s-2", Some("w-1".into())),
        ];
        let latch = AtomicBool::new(false);

        let results = inspect_local_sessions_exact_isolated_with_latch(
            &catalog,
            &worker,
            selectors.clone(),
            4,
            Duration::from_secs(5),
            &latch,
        )
        .unwrap();
        assert!(
            !latch.load(Ordering::Relaxed),
            "receiving a valid v4 frame proves v4 support and must not latch downgrade"
        );
        assert_eq!(
            results[0],
            ExactSessionProbeResult::NotFound(selectors[0].clone())
        );
        assert_eq!(
            results[1],
            ExactSessionProbeResult::LookupFailed {
                selector: selectors[1].clone(),
                error_code: WORKER_FAILURE_CODE.into(),
            }
        );
    }
}
