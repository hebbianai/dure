//! Bounded transport for the managed Claude hook. The Host's state-report
//! broker decides lifecycle events (#1277): the published hook names the app's
//! validated `hmux-runtime` in `DURE_HMUX_RUNTIME_EXECUTABLE`, and the event
//! goes to that runtime's broker whether or not the app runs. Once it has
//! reported a question, the hook goes on as the broker that waits for the
//! person's answers and prints them for Claude (#2359).
//! PreCompact decides guidance locally before sending a best-effort report.

pub(crate) mod coalescing;
pub(crate) mod short_summary;

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use dure_provider_hooks::native_approval::{
    CLAUDE_SLIM_TEXT_CHARS, CLAUDE_UNSANDBOXED_FIELD, claude_approval_summary_fields,
    claude_bounded_tool_input,
};
#[cfg(unix)]
use dure_provider_hooks::native_question::claude_answerable_question;
use hmux_client::AgentStateReportOutcome;
use serde_json::Value;
use tokio::io::AsyncReadExt;

pub(crate) const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_BODY_BYTES: usize = 64 * 1024;
/// What the hook leaves of Claude's own limit, so that it ends by itself and
/// says why instead of being killed.
const EXIT_MARGIN: Duration = Duration::from_millis(600);
const TOTAL_TIMEOUT: Duration =
    Duration::from_secs(dure_app::CLAUDE_HOOK_TIMEOUT_SECONDS_V1).saturating_sub(EXIT_MARGIN);
/// For a start that begins or resumes a session: Claude reports it once and
/// nothing repeats it.
const SESSION_START_TIMEOUT: Duration =
    Duration::from_secs(dure_app::CLAUDE_SESSION_START_HOOK_TIMEOUT_SECONDS_V1)
        .saturating_sub(EXIT_MARGIN);
/// The `hmux-runtime` whose broker decides this hook's events, as the
/// published hook names it.
const RUNTIME_ENV: &str = "DURE_HMUX_RUNTIME_EXECUTABLE";
/// The variables that name the exact Host generation the hook runs in.
pub(crate) const FENCE_VARIABLES: [&str; 7] = [
    "HMUX_SESSION_ID",
    "HMUX_WORKSPACE_ID",
    "HMUX_RUNNER_PRINCIPAL",
    "HMUX_RUNNER_INSTANCE",
    "HMUX_CHANNEL_EPOCH",
    "HMUX_HOST_INSTANCE_ID",
    "HMUX_TERMINAL_EPOCH",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookFailure {
    InputUnavailable,
    InvalidInput,
    InvalidFence,
    /// The published hook names no `hmux-runtime` to report to.
    RuntimeMissing,
    /// The broker did not answer: its runtime could not run, or gave no answer.
    Unavailable,
    /// The report was not confirmed within the budget.
    Timeout,
    /// The broker answered, but the Host did not take the report: its session
    /// moved to another generation or exited since the event.
    NotApplied,
}

impl HookFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::InputUnavailable => "managed_hook_input_unavailable",
            Self::InvalidInput => "managed_hook_input_invalid",
            Self::InvalidFence => "managed_hook_fence_invalid",
            Self::RuntimeMissing => "managed_hook_runtime_missing",
            Self::Unavailable => "managed_hook_report_unavailable",
            Self::Timeout => "managed_hook_report_timeout",
            Self::NotApplied => "managed_hook_report_not_applied",
        }
    }

    /// A broker that is slow, busy or restarting, or a Host that moved on, is
    /// nothing the person can act on, and the report is best effort. Only a
    /// misconfiguration fails the hook: input or fence that cannot be
    /// reported, or a hook that names no runtime.
    pub fn degrades(self) -> bool {
        matches!(self, Self::Unavailable | Self::Timeout | Self::NotApplied)
    }
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:+-".contains(&byte))
}

/// Shared with the direct Python hook: a host-wide clock captured before any
/// input or transport wait, never a receiver timestamp or process-local epoch.
#[cfg(unix)]
pub(crate) fn source_sequence() -> Result<u64, HookFailure> {
    let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: clock_gettime writes one timespec to a valid output pointer.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, time.as_mut_ptr()) } != 0 {
        return Err(HookFailure::Unavailable);
    }
    // SAFETY: the successful call initialized the timespec.
    let time = unsafe { time.assume_init() };
    u64::try_from(time.tv_sec)
        .ok()
        .and_then(|seconds| seconds.checked_mul(1_000_000_000))
        .and_then(|nanos| nanos.checked_add(u64::try_from(time.tv_nsec).ok()?))
        .filter(|sequence| *sequence > 0)
        .ok_or(HookFailure::Unavailable)
}

/// Python's Windows monotonic clock uses the performance counter too.
#[cfg(windows)]
pub(crate) fn source_sequence() -> Result<u64, HookFailure> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryPerformanceCounter(count: *mut i64) -> i32;
        fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
    }
    let (mut count, mut frequency) = (0, 0);
    // SAFETY: each call writes one signed 64-bit value to its output.
    if unsafe { QueryPerformanceCounter(&mut count) } == 0
        || unsafe { QueryPerformanceFrequency(&mut frequency) } == 0
        || count <= 0
        || frequency <= 0
    {
        return Err(HookFailure::Unavailable);
    }
    u64::try_from(i128::from(count) * 1_000_000_000 / i128::from(frequency))
        .map_err(|_| HookFailure::Unavailable)
}

/// The exact Host generation the hook's environment names: every field a
/// plain identifier, and the channel epoch a positive decimal.
pub(crate) fn session_fence(
    environment: &BTreeMap<String, String>,
) -> Result<hmux_client::SessionFence, HookFailure> {
    let value = |variable: &str| {
        environment
            .get(variable)
            .map(|value| value.trim())
            .filter(|value| identifier(value))
            .map(str::to_owned)
            .ok_or(HookFailure::InvalidFence)
    };
    let channel_epoch = value("HMUX_CHANNEL_EPOCH")?;
    if !channel_epoch.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(HookFailure::InvalidFence);
    }
    Ok(hmux_client::SessionFence {
        workspace_id: value("HMUX_WORKSPACE_ID")?,
        session_id: value("HMUX_SESSION_ID")?,
        runner_principal: value("HMUX_RUNNER_PRINCIPAL")?,
        runner_instance: value("HMUX_RUNNER_INSTANCE")?,
        channel_epoch: channel_epoch
            .parse()
            .ok()
            .filter(|epoch| *epoch > 0)
            .ok_or(HookFailure::InvalidFence)?,
        host_instance_id: value("HMUX_HOST_INSTANCE_ID")?,
        terminal_epoch: value("HMUX_TERMINAL_EPOCH")?,
    })
}

/// The process that ran this hook. Claude starts each hook command as its own
/// child, and the published shim `exec`s this companion, so this is the
/// Claude process whose event it is. A Claude process the pane's provider did
/// not start in place (a background session, say) inherits the same fence;
/// the broker tells them apart by this process.
pub(crate) fn hook_parent_process() -> Option<u32> {
    // The broker accepts an unknown announcer. Windows has no exec shim
    // here to establish that the parent is Claude.
    #[cfg(windows)]
    return None;
    #[cfg(unix)]
    Some(std::os::unix::process::parent_id()).filter(|process| *process > 1)
}

#[derive(Debug, PartialEq)]
pub(crate) struct Input {
    pub(crate) body: Vec<u8>,
    pub(crate) coalescing: Option<Coalescing>,
}

/// What a report does to the tool-call coalescing of its thread, keyed by
/// conversation, and `…/subagent` for a subagent's tool calls.
#[derive(Debug, PartialEq)]
pub(crate) enum Coalescing {
    /// A tool call: one the hook reported moments ago for the same thread
    /// needs no second report.
    ToolCall(String),
    /// Anything else the main thread reports, such as the turn's Stop: it is
    /// newer than the tool call the stamp stands for, so the next one reports
    /// again, and a turn its Stop hook keeps going reads as working.
    Ends(String),
}

pub(crate) fn bounded_body(raw: Vec<u8>) -> Result<Input, HookFailure> {
    if raw.is_empty() || raw.len() > MAX_INPUT_BYTES {
        return Err(HookFailure::InvalidInput);
    }
    let input: Value = serde_json::from_slice(&raw).map_err(|_| HookFailure::InvalidInput)?;
    let object = input.as_object().ok_or(HookFailure::InvalidInput)?;
    // A subagent's tool calls are background work. Coalesce them apart so they
    // never suppress the parent's own tool call, which starts foreground work.
    let subagent = object
        .get("agent_id")
        .and_then(Value::as_str)
        .is_some_and(|agent| !agent.is_empty());
    let tool_call = object.get("hook_event_name").and_then(Value::as_str) == Some("PreToolUse");
    let coalescing = object
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|value| identifier(value))
        .and_then(|conversation| match (tool_call, subagent) {
            (true, false) => Some(Coalescing::ToolCall(conversation.to_owned())),
            (true, true) => Some(Coalescing::ToolCall(format!("{conversation}/subagent"))),
            (false, false) => Some(Coalescing::Ends(conversation.to_owned())),
            (false, true) => None,
        });
    if raw.len() <= MAX_BODY_BYTES {
        return Ok(Input {
            body: raw,
            coalescing,
        });
    }
    let mut minimal = serde_json::Map::new();
    for field in [
        "hook_event_name",
        "session_id",
        "source",
        "prompt_id",
        "notification_type",
        "error",
        "tool_name",
        "transcript_path",
        "agent_id",
        "agent_type",
        "cwd",
    ] {
        if let Some(value) = object.get(field).and_then(Value::as_str) {
            minimal.insert(field.into(), Value::String(value.into()));
        }
    }
    if let Some(prompt) = object.get("prompt").and_then(Value::as_str) {
        minimal.insert(
            "prompt".into(),
            Value::String(prompt.chars().take(CLAUDE_SLIM_TEXT_CHARS).collect()),
        );
    }
    // A permission prompt keeps what it asks: the input field the broker
    // summarizes, whether it leaves the sandbox, and the folder and agent its
    // dialog names. A large Write keeps its path, never its content.
    if let Some(input) = object.get("tool_input").and_then(Value::as_object) {
        let unsandboxed = input
            .get(CLAUDE_UNSANDBOXED_FIELD)
            .map(|asks| (CLAUDE_UNSANDBOXED_FIELD.into(), (*asks != false).into()));
        let summarized = claude_approval_summary_fields()
            .filter_map(|field| {
                input.get(field).and_then(Value::as_str).map(|value| {
                    (
                        field.to_string(),
                        Value::String(value.chars().take(CLAUDE_SLIM_TEXT_CHARS).collect()),
                    )
                })
            })
            .chain(unsandboxed)
            .collect::<serde_json::Map<_, _>>();
        if !summarized.is_empty() {
            minimal.insert("tool_input".into(), Value::Object(summarized));
            // What was dropped does not show in what is left.
            minimal.insert("tool_input_slimmed".into(), Value::Bool(true));
        }
    }
    // Empty registries are complete evidence. Nonempty or malformed values
    // may degrade to unknown, but never to fabricated quiescence.
    for field in ["background_tasks", "session_crons"] {
        if object
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            minimal.insert(field.into(), Value::Array(Vec::new()));
        }
    }
    // A prompt that shows its tool's whole input keeps all of it, bounded, where
    // that fits. Otherwise the summary fields above are what is left.
    let bounded = claude_bounded_tool_input(object).map(|tool_input| {
        let mut event = minimal.clone();
        event.insert("tool_input".into(), tool_input);
        event.insert("tool_input_slimmed".into(), Value::Bool(true));
        event
    });
    for event in bounded.into_iter().chain([minimal]) {
        let body = serde_json::to_vec(&event).map_err(|_| HookFailure::InvalidInput)?;
        if body.len() <= MAX_BODY_BYTES {
            return Ok(Input { body, coalescing });
        }
    }
    Err(HookFailure::InvalidInput)
}

/// A tool call the hook reported moments ago for the same thread: its report
/// is not needed (`Coalescing`).
struct Coalesced;

/// What `input` does to its thread's coalescing stamp under `root` before it
/// is delivered: `Coalesced` for a tool call that needs no report, else the
/// stamp to record once it is delivered. Anything else the main thread
/// reports forgets that thread's stamp.
fn coalesce(
    root: Option<&Path>,
    input: &Input,
    fence: &hmux_client::SessionFence,
) -> Result<Option<coalescing::Stamp>, Coalesced> {
    let (Some(root), Some(coalescing)) = (root, input.coalescing.as_ref()) else {
        return Ok(None);
    };
    match coalescing {
        Coalescing::ToolCall(thread) => {
            let stamp = coalescing::Stamp::new(root, thread, fence);
            if stamp.recent() {
                Err(Coalesced)
            } else {
                Ok(Some(stamp))
            }
        }
        Coalescing::Ends(thread) => {
            coalescing::Stamp::new(root, thread, fence).forget();
            Ok(None)
        }
    }
}

/// A question the Host took the report of, for the wait that follows it.
#[cfg(unix)]
#[derive(Debug)]
pub(crate) struct ReportedQuestion {
    reporter: hmux_client::ManagedClaudeHookReporter,
    fence: hmux_client::SessionFence,
    event: Value,
    sequence: u64,
}

/// To wait for the answers, the broker takes this process over, which Windows
/// can't do. The Host still learns of the question there, and the person
/// answers it in the terminal.
#[cfg(windows)]
#[derive(Debug)]
pub(crate) enum ReportedQuestion {}

impl ReportedQuestion {
    #[cfg(windows)]
    fn wait(self) -> HookFailure {
        match self {}
    }

    /// Goes on as the broker that waits for its answers, for as long as
    /// Claude lets this hook run. Returns only when that broker can not start.
    #[cfg(unix)]
    fn wait(self) -> HookFailure {
        let _ = self
            .reporter
            .become_question_wait(self.fence, self.event, self.sequence);
        HookFailure::Unavailable
    }
}

/// Hand the event to `runtime`'s broker, which decides it with the
/// provider-owned rules and delivers it to the exact Host generation. `root`,
/// when there is one, keeps the coalescing stamps (`coalesce`). Returns the
/// question the event asks, when the hook can wait for answers to it.
/// Kills and reaps the broker child before returning if `deadline` expires.
pub(crate) async fn report_to_broker(
    runtime: PathBuf,
    root: Option<PathBuf>,
    fence: hmux_client::SessionFence,
    sequence: u64,
    parent_process: Option<u32>,
    raw: Vec<u8>,
    deadline: Instant,
) -> Result<Option<ReportedQuestion>, HookFailure> {
    let input = bounded_body(raw)?;
    let Ok(stamp) = coalesce(root.as_deref(), &input, &fence) else {
        return Ok(None);
    };
    let event: Value =
        serde_json::from_slice(&input.body).map_err(|_| HookFailure::InvalidInput)?;
    let directory = runtime
        .parent()
        .map(Path::to_path_buf)
        .ok_or(HookFailure::Unavailable)?;
    let reporter = hmux_client::ManagedClaudeHookReporter::new(runtime, directory);
    #[cfg(windows)]
    let question: Option<ReportedQuestion> = None;
    #[cfg(unix)]
    let question = event
        .as_object()
        .and_then(claude_answerable_question)
        .map(|_| ReportedQuestion {
            reporter: reporter.clone(),
            fence: fence.clone(),
            event: event.clone(),
            sequence,
        });
    let reported = tokio::task::spawn_blocking(move || {
        reporter.report_before(fence, event, sequence, parent_process, deadline)
    })
    .await
    .map_err(|_| HookFailure::Unavailable)?;
    match reported {
        Ok(receipt) => {
            if let Some(stamp) = &stamp {
                stamp.record();
            }
            // A report sent again, because its answer was lost, is no news to
            // the Host. The wait names that report, so the Host decides.
            Ok(question.filter(|_| receipt.outcome != AgentStateReportOutcome::DroppedExited))
        }
        Err(hmux_client::ClientError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::TimedOut =>
        {
            Err(HookFailure::Timeout)
        }
        Err(error) if error.code() == "hmux_claude_hook_report_refused" => {
            Err(HookFailure::NotApplied)
        }
        Err(_) => Err(HookFailure::Unavailable),
    }
}

/// The event in `raw`, when it is a `SessionStart`.
fn session_start(raw: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(raw).ok().filter(|event| {
        event.get("hook_event_name").and_then(Value::as_str) == Some("SessionStart")
    })
}

/// Hook output for a `SessionStart` in a repository's primary checkout. Any
/// other event, a linked worktree or a failed query yields no guidance.
pub(crate) async fn session_start_guidance(
    raw: &[u8],
    fallback_cwd: &Path,
    deadline: Instant,
) -> Option<String> {
    let input = session_start(raw)?;
    let cwd = input
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map(Path::new)
        .unwrap_or(fallback_cwd);
    let budget = crate::primary_checkout::PRIMARY_CHECKOUT_QUERY_TIMEOUT
        .min(deadline.saturating_duration_since(Instant::now()));
    let context = crate::primary_checkout::primary_checkout_session_context(cwd, budget).await?;
    Some(dure_app::session_start_additional_context_output_v1(
        &context,
    ))
}

/// Claude applies hook output only after a successful exit, so a failed report
/// must not discard guidance that was already written, and a failure that
/// degrades never fails the hook. Either way its code goes to stderr.
pub(crate) fn completed(
    delivered: Result<(), HookFailure>,
    guided: bool,
) -> Result<(), HookFailure> {
    match delivered {
        Err(failure) if guided || failure.degrades() => {
            eprintln!("{}", failure.code());
            Ok(())
        }
        delivered => delivered,
    }
}

/// The session this hook ran in, and its runtime program: the one Claude was
/// told to pass, else the one its environment names.
fn destination(
    runtime: Option<PathBuf>,
) -> Result<(hmux_client::SessionFence, Option<PathBuf>), HookFailure> {
    let environment = FENCE_VARIABLES
        .iter()
        .filter_map(|variable| {
            std::env::var(variable)
                .ok()
                .map(|value| ((*variable).into(), value))
        })
        .collect();
    let fence = session_fence(&environment)?;
    let runtime = runtime
        .or_else(|| std::env::var_os(RUNTIME_ENV).map(PathBuf::from))
        .filter(|runtime| runtime.is_absolute());
    Ok((fence, runtime))
}

/// One invocation owns one deadline, including input and guidance, and its
/// event decides how long that is. Provider input is never included in failure
/// output.
/// `runtime` is the `hmux-runtime` the hook's arguments name; a hook that is a
/// script names it in its environment.
pub async fn run(runtime: Option<PathBuf>) -> Result<(), HookFailure> {
    let sequence = source_sequence();
    let parent_process = hook_parent_process();
    let started = Instant::now();
    let mut raw = Vec::new();
    // Input that never arrives is the caller's failure, not a slow broker.
    tokio::time::timeout(
        TOTAL_TIMEOUT,
        tokio::io::stdin()
            .take((MAX_INPUT_BYTES + 1) as u64)
            .read_to_end(&mut raw),
    )
    .await
    .map_err(|_| HookFailure::InputUnavailable)?
    .map_err(|_| HookFailure::InputUnavailable)?;
    let event = serde_json::from_slice::<Value>(&raw).unwrap_or(Value::Null);
    if raw.len() > MAX_INPUT_BYTES || !event["hook_event_name"].is_string() {
        // A cut-off PreCompact must never block Claude. Other failures
        // still belong to the normal report path and its diagnostics.
        const PRE_COMPACT: &[u8] = br#""PreCompact""#;
        if raw
            .windows(PRE_COMPACT.len())
            .any(|word| word == PRE_COMPACT)
        {
            return Ok(());
        }
    } else if event["hook_event_name"] == "PreCompact" {
        let report = match (event["trigger"].as_str(), event["session_id"].as_str()) {
            (Some(trigger @ ("manual" | "auto")), Some(id))
                if event["agent_id"].is_null() && identifier(id) =>
            {
                Some((trigger.to_owned(), id.to_owned()))
            }
            _ => None,
        };
        if short_summary::needed(event).await {
            let _ = writeln!(
                std::io::stdout().lock(),
                "{}",
                short_summary::INSTRUCTION.trim()
            );
        }
        if let (Some((trigger, id)), Ok(sequence), Ok((fence, Some(runtime)))) =
            (report, sequence, destination(runtime))
            && let Some(dir) = runtime.parent()
        {
            if let Some(root) = coalescing::stamp_root() {
                coalescing::Stamp::new(&root, &id, &fence).forget();
            }
            let edge = serde_json::json!({"hook_event_name":"PreCompact","trigger":trigger,"session_id":id});
            hmux_client::ManagedClaudeHookReporter::new(&runtime, dir)
                .report_pre_compact(fence, edge, sequence);
        }
        return Ok(());
    }
    // A compaction reports a start too, but can come inside a turn.
    let begins_session = event["hook_event_name"] == "SessionStart" && event["source"] != "compact";
    drop(event);
    let sequence = sequence?;
    let (fence, runtime) = destination(runtime)?;
    let deadline = started
        + if begins_session {
            SESSION_START_TIMEOUT
        } else {
            TOTAL_TIMEOUT
        };
    let fallback_cwd = std::env::current_dir().unwrap_or_default();
    let guidance = session_start_guidance(&raw, &fallback_cwd, deadline).await;
    if let Some(output) = &guidance {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{output}").and_then(|()| stdout.flush());
    }
    // `report_before` kills and reaps `hmux-runtime` at `deadline`; keep a
    // brief outer grace window within `EXIT_MARGIN` so teardown completes
    // before the process exits.
    let delivered = match runtime {
        Some(runtime) => tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline + Duration::from_millis(400)),
            report_to_broker(
                runtime,
                coalescing::stamp_root(),
                fence,
                sequence,
                parent_process,
                raw,
                deadline,
            ),
        )
        .await
        .map_err(|_| HookFailure::Timeout)
        .and_then(|delivered| delivered),
        None => Err(HookFailure::RuntimeMissing),
    }
    .and_then(|question| match question {
        // The report is over, and so is its budget.
        Some(question) => Err(question.wait()),
        None => Ok(()),
    });
    completed(delivered, guidance.is_some())
}
