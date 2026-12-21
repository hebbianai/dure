//! Bounded transport for the managed Claude hook. The Host's state-report
//! broker decides each event (#1277): the published hook names the app's
//! validated `hmux-runtime` in `DURE_HMUX_RUNTIME_EXECUTABLE`, and the event
//! goes to that runtime's broker whether or not the app runs. A hook published
//! before that names no runtime and posts to the app's `/hooks/claude`, which
//! hands the event to the same broker.

mod coalescing;
mod descriptor;

use std::{
    collections::{BTreeMap, VecDeque},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use reqwest::{
    Client, Response,
    header::{HeaderMap, HeaderValue},
};
use serde_json::Value;
use tokio::io::AsyncReadExt;

const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 16 * 1024;
const TOTAL_TIMEOUT: Duration = Duration::from_millis(2_400);
/// First wait for each candidate's liveness check; see `deliver_to_candidates`.
const PING_TIMEOUT: Duration = Duration::from_millis(350);
const CAPABILITY: &str = "managed_claude_host_report_causality_v1";
const SOURCE_SEQUENCE_HEADER: &str = "x-hebbian-hmux-source-sequence";
/// The `hmux-runtime` whose broker decides this hook's events, as the
/// published hook names it.
const RUNTIME_ENV: &str = "DURE_HMUX_RUNTIME_EXECUTABLE";
const PARENT_PROCESS_HEADER: &str = "x-hebbian-hook-parent-process-id";
const FENCE_HEADERS: [(&str, &str); 7] = [
    ("X-Hebbian-Hmux-Session-Id", "HMUX_SESSION_ID"),
    ("X-Hebbian-Hmux-Workspace-Id", "HMUX_WORKSPACE_ID"),
    ("X-Hebbian-Hmux-Runner-Principal", "HMUX_RUNNER_PRINCIPAL"),
    ("X-Hebbian-Hmux-Runner-Instance", "HMUX_RUNNER_INSTANCE"),
    ("X-Hebbian-Hmux-Channel-Epoch", "HMUX_CHANNEL_EPOCH"),
    ("X-Hebbian-Hmux-Host-Instance-Id", "HMUX_HOST_INSTANCE_ID"),
    ("X-Hebbian-Hmux-Terminal-Epoch", "HMUX_TERMINAL_EPOCH"),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookFailure {
    InputUnavailable,
    InvalidInput,
    InvalidFence,
    /// No app has published a descriptor for this home.
    AppNotFound,
    /// The app answered the report with a refusal it named.
    Rejected,
    /// The app or the broker did not answer: busy, restarting or closed.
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
            Self::AppNotFound => "managed_hook_app_not_found",
            Self::Rejected => "managed_hook_report_rejected",
            Self::Unavailable => "managed_hook_report_unavailable",
            Self::Timeout => "managed_hook_report_timeout",
            Self::NotApplied => "managed_hook_report_not_applied",
        }
    }

    /// A published app that is slow, busy or restarting is nothing the person
    /// can act on, and the report is best effort. Only a misconfiguration
    /// fails the hook: input or fence that cannot be reported, no app at all,
    /// or an app that refuses the report.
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
fn source_sequence() -> Result<u64, HookFailure> {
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

fn fence_headers(environment: &BTreeMap<String, String>) -> Result<HeaderMap, HookFailure> {
    let mut headers = HeaderMap::new();
    for (header, variable) in FENCE_HEADERS {
        let value = environment
            .get(variable)
            .ok_or(HookFailure::InvalidFence)?
            .trim();
        let valid = if variable == "HMUX_CHANNEL_EPOCH" {
            value.parse::<u64>().is_ok_and(|epoch| epoch > 0)
                && value.bytes().all(|byte| byte.is_ascii_digit())
        } else {
            identifier(value)
        };
        if !valid {
            return Err(HookFailure::InvalidFence);
        }
        headers.insert(
            reqwest::header::HeaderName::from_bytes(header.as_bytes())
                .map_err(|_| HookFailure::InvalidFence)?,
            HeaderValue::from_str(value).map_err(|_| HookFailure::InvalidFence)?,
        );
    }
    Ok(headers)
}

/// The exact Host generation the hook's environment names, validated as
/// [`fence_headers`] validates it.
fn session_fence(
    environment: &BTreeMap<String, String>,
) -> Result<hmux_client::SessionFence, HookFailure> {
    fence_headers(environment)?;
    let value = |variable: &str| {
        environment
            .get(variable)
            .map(|value| value.trim().to_owned())
            .ok_or(HookFailure::InvalidFence)
    };
    Ok(hmux_client::SessionFence {
        workspace_id: value("HMUX_WORKSPACE_ID")?,
        session_id: value("HMUX_SESSION_ID")?,
        runner_principal: value("HMUX_RUNNER_PRINCIPAL")?,
        runner_instance: value("HMUX_RUNNER_INSTANCE")?,
        channel_epoch: value("HMUX_CHANNEL_EPOCH")?
            .parse()
            .map_err(|_| HookFailure::InvalidFence)?,
        host_instance_id: value("HMUX_HOST_INSTANCE_ID")?,
        terminal_epoch: value("HMUX_TERMINAL_EPOCH")?,
    })
}

/// The process that ran this hook. Claude starts each hook command as its own
/// child, and the published shim `exec`s this companion, so this is the
/// Claude process whose event it is. A Claude process the pane's provider did
/// not start in place (a background session, say) inherits the same fence;
/// the app tells them apart by this process.
fn hook_parent_process() -> Option<u32> {
    Some(std::os::unix::process::parent_id()).filter(|process| *process > 1)
}

/// Everything the app needs besides the event itself: the exact fence, the
/// event's place in the source order and the process that reported it.
fn report_headers(
    environment: &BTreeMap<String, String>,
    sequence: u64,
    parent_process: Option<u32>,
) -> Result<HeaderMap, HookFailure> {
    let mut headers = fence_headers(environment)?;
    headers.insert(SOURCE_SEQUENCE_HEADER, HeaderValue::from(sequence));
    if let Some(process) = parent_process {
        headers.insert(PARENT_PROCESS_HEADER, HeaderValue::from(process));
    }
    Ok(headers)
}

#[derive(Debug, PartialEq)]
struct Input {
    body: Vec<u8>,
    coalescing: Option<Coalescing>,
}

/// What a report does to the tool-call coalescing of its thread, keyed by
/// conversation, and `…/subagent` for a subagent's tool calls.
#[derive(Debug, PartialEq)]
enum Coalescing {
    /// A tool call: one the hook reported moments ago for the same thread
    /// needs no second report.
    ToolCall(String),
    /// Anything else the main thread reports, such as the turn's Stop: it is
    /// newer than the tool call the stamp stands for, so the next one reports
    /// again, and a turn its Stop hook keeps going reads as working.
    Ends(String),
}

fn bounded_body(raw: Vec<u8>) -> Result<Input, HookFailure> {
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
            Value::String(prompt.chars().take(4096).collect()),
        );
    }
    // A permission prompt keeps what it asks: the input field the app
    // summarizes, whether it leaves the sandbox, and the folder and agent its
    // dialog names. A large Write keeps its path, never its content.
    if let Some(input) = object.get("tool_input").and_then(Value::as_object) {
        use dure_provider_hooks::native_approval::{
            CLAUDE_UNSANDBOXED_FIELD, claude_approval_summary_fields,
        };
        let unsandboxed = input
            .get(CLAUDE_UNSANDBOXED_FIELD)
            .map(|asks| (CLAUDE_UNSANDBOXED_FIELD.into(), (*asks != false).into()));
        let summarized = claude_approval_summary_fields()
            .filter_map(|field| {
                input.get(field).and_then(Value::as_str).map(|value| {
                    (
                        field.to_string(),
                        Value::String(value.chars().take(4096).collect()),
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
    let body = serde_json::to_vec(&minimal).map_err(|_| HookFailure::InvalidInput)?;
    if body.len() > MAX_BODY_BYTES {
        return Err(HookFailure::InvalidInput);
    }
    Ok(Input { body, coalescing })
}

/// A timeout means the request's wait ended, not that the peer is absent.
fn transport_failure(error: &reqwest::Error) -> HookFailure {
    if error.is_timeout() {
        HookFailure::Timeout
    } else {
        HookFailure::Unavailable
    }
}

async fn bounded_response(mut response: Response) -> Result<Vec<u8>, HookFailure> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_failure(&error))?
    {
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(HookFailure::Unavailable);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn remaining(deadline: Instant) -> Result<Duration, HookFailure> {
    Some(deadline.saturating_duration_since(Instant::now()))
        .filter(|remaining| !remaining.is_zero())
        .ok_or(HookFailure::Timeout)
}

enum Attempt {
    Delivered,
    /// The liveness check got no answer before its wait ended.
    Late,
    /// The candidate is not the live app, or did not answer as one.
    Skipped,
    /// The app refused, naming why.
    Refused(String),
}

/// A non-success answer is the app's refusal only when it names one; any
/// other is not an answer from the app.
fn refusal(body: &[u8]) -> Attempt {
    rejection_code(body).map_or(Attempt::Skipped, Attempt::Refused)
}

/// Checks that the candidate is the exact app generation it names, then
/// posts the report there.
async fn attempt(
    client: &Client,
    template: &reqwest::Request,
    descriptor: &descriptor::Descriptor,
    ping_wait: Duration,
    deadline: Instant,
) -> Result<Attempt, HookFailure> {
    let ping = match client
        .get(format!("http://127.0.0.1:{}/ping", descriptor.port))
        .bearer_auth(&descriptor.report_token)
        .timeout(ping_wait)
        .send()
        .await
    {
        Ok(ping) => ping,
        Err(error) if error.is_timeout() => return Ok(Attempt::Late),
        Err(_) => return Ok(Attempt::Skipped),
    };
    let answered = ping.status().is_success();
    let ping = match bounded_response(ping).await {
        Ok(ping) => ping,
        Err(HookFailure::Timeout) => return Ok(Attempt::Late),
        Err(_) => return Ok(Attempt::Skipped),
    };
    if !answered {
        return Ok(refusal(&ping));
    }
    let Ok(ping) = serde_json::from_slice::<Value>(&ping) else {
        return Ok(Attempt::Skipped);
    };
    if ping.get("ok") != Some(&Value::Bool(true))
        || ping.get("channel").and_then(Value::as_str) != Some(&descriptor.channel)
        || ping.get("generation").and_then(Value::as_str) != Some(&descriptor.generation)
        || ping.get("processId").and_then(Value::as_u64) != Some(u64::from(descriptor.process_id))
        || !ping
            .get("capabilities")
            .and_then(Value::as_array)
            .is_some_and(|values| {
                values
                    .iter()
                    .any(|value| value.as_str() == Some(CAPABILITY))
            })
    {
        return Ok(Attempt::Skipped);
    }
    let mut request = template.try_clone().ok_or(HookFailure::InvalidInput)?;
    request
        .url_mut()
        .set_port(Some(descriptor.port))
        .map_err(|_| HookFailure::Unavailable)?;
    // The app answers `202 accepted` once the report is queued for its Host.
    // On a loaded machine that answer can still be late, so the report waits
    // for the rest of the budget rather than a share of it.
    *request.timeout_mut() = Some(remaining(deadline)?);
    let mut authorization = HeaderValue::from_str(&format!("Bearer {}", descriptor.report_token))
        .map_err(|_| HookFailure::Unavailable)?;
    authorization.set_sensitive(true);
    request
        .headers_mut()
        .insert(reqwest::header::AUTHORIZATION, authorization);
    // The report waits for the rest of the budget, so its timeout ends the
    // invocation; the app may already hold the report and is not sent it again.
    let response = match client.execute(request).await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return Err(HookFailure::Timeout),
        Err(_) => return Ok(Attempt::Skipped),
    };
    let success = response.status().is_success();
    match bounded_response(response).await {
        Ok(_) if success => Ok(Attempt::Delivered),
        Ok(body) => Ok(refusal(&body)),
        Err(HookFailure::Timeout) => Err(HookFailure::Timeout),
        Err(_) => Ok(Attempt::Skipped),
    }
}

/// Every candidate first gets a short liveness check, so a stale or foreign
/// listener cannot hold the report away from the live app. A candidate that
/// answers only late is usually the live app on a loaded host, or one whose
/// single report thread is still serving another agent, so it is checked
/// again with the rest of the budget instead of being called unavailable.
async fn deliver_to_candidates(
    client: &Client,
    template: &reqwest::Request,
    descriptors: Vec<descriptor::Descriptor>,
    deadline: Instant,
) -> Result<(), HookFailure> {
    if descriptors.is_empty() {
        return Err(HookFailure::AppNotFound);
    }
    let mut queue: VecDeque<_> = descriptors
        .into_iter()
        .map(|descriptor| (descriptor, false))
        .collect();
    let mut refused = None;
    while let Some((descriptor, patient)) = queue.pop_front() {
        let budget = remaining(deadline)?;
        let wait = if patient {
            budget
        } else {
            PING_TIMEOUT.min(budget)
        };
        match attempt(client, template, &descriptor, wait, deadline).await? {
            Attempt::Delivered => return Ok(()),
            Attempt::Late if !patient => queue.push_back((descriptor, true)),
            Attempt::Refused(code) => refused = Some(code),
            Attempt::Late | Attempt::Skipped => {}
        }
    }
    if let Some(code) = refused {
        // Name why the app refused the report; its message is never copied.
        eprintln!("managed_hook_report_rejected: {code}");
        return Err(HookFailure::Rejected);
    }
    // A patient check that went unanswered spent the rest of the budget.
    remaining(deadline).and(Err(HookFailure::Unavailable))
}

/// A tool call the hook reported moments ago for the same thread: its report
/// is not needed (`Coalescing`).
struct Coalesced;

/// What `input` does to its thread's coalescing stamp before it is delivered:
/// `Coalesced` for a tool call that needs no report, else the stamp to record
/// once it is delivered. Anything else the main thread reports forgets that
/// thread's stamp.
fn coalesce(
    root: Option<&descriptor::AppRoot>,
    input: &Input,
    headers: &HeaderMap,
) -> Result<Option<coalescing::Stamp>, Coalesced> {
    let (Some(root), Some(coalescing)) = (root, input.coalescing.as_ref()) else {
        return Ok(None);
    };
    match coalescing {
        Coalescing::ToolCall(thread) => {
            let stamp = coalescing::Stamp::new(&root.path, thread, headers);
            if stamp.recent() {
                Err(Coalesced)
            } else {
                Ok(Some(stamp))
            }
        }
        Coalescing::Ends(thread) => {
            if root.writable {
                coalescing::Stamp::new(&root.path, thread, headers).forget();
            }
            Ok(None)
        }
    }
}

/// Hand the event to `runtime`'s broker, which decides it with the
/// provider-owned rules and delivers it to the exact Host generation. `root`,
/// the app root if there is one, keeps the coalescing stamps.
async fn report_to_broker(
    runtime: PathBuf,
    root: Option<descriptor::AppRoot>,
    fence: hmux_client::SessionFence,
    headers: HeaderMap,
    sequence: u64,
    parent_process: Option<u32>,
    raw: Vec<u8>,
) -> Result<(), HookFailure> {
    let input = bounded_body(raw)?;
    let Ok(stamp) = coalesce(root.as_ref(), &input, &headers) else {
        return Ok(());
    };
    let event: Value =
        serde_json::from_slice(&input.body).map_err(|_| HookFailure::InvalidInput)?;
    let directory = runtime
        .parent()
        .map(Path::to_path_buf)
        .ok_or(HookFailure::Unavailable)?;
    let reported = tokio::task::spawn_blocking(move || {
        hmux_client::ManagedClaudeHookReporter::new(runtime, directory).report(
            fence,
            event,
            sequence,
            parent_process,
        )
    })
    .await
    .map_err(|_| HookFailure::Unavailable)?;
    match reported {
        Ok(_) => {
            if let (Some(stamp), Some(true)) = (&stamp, root.map(|root| root.writable)) {
                stamp.record();
            }
            Ok(())
        }
        Err(error) if error.code() == "hmux_claude_hook_report_refused" => {
            Err(HookFailure::NotApplied)
        }
        Err(_) => Err(HookFailure::Unavailable),
    }
}

async fn deliver(
    root: descriptor::AppRoot,
    headers: HeaderMap,
    raw: Vec<u8>,
    deadline: Instant,
) -> Result<(), HookFailure> {
    let input = bounded_body(raw)?;
    let Ok(stamp) = coalesce(Some(&root), &input, &headers) else {
        return Ok(());
    };
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| HookFailure::Unavailable)?;
    let template = client
        .post("http://127.0.0.1/hooks/claude")
        .headers(headers)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(input.body)
        .build()
        .map_err(|_| HookFailure::Unavailable)?;
    let descriptors = descriptor::candidates(&root.path, deadline)
        .iter()
        .filter_map(|candidate| descriptor::read(&root.path, candidate))
        .collect();
    let delivered = deliver_to_candidates(&client, &template, descriptors, deadline).await;
    if let (Ok(()), Some(stamp), true) = (&delivered, &stamp, root.writable) {
        stamp.record();
    }
    delivered
}

/// The app's refusal code, when it is a plain identifier. Messages may carry
/// paths or provider input and are never surfaced.
fn rejection_code(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let code = value.get("error")?.get("code")?.as_str()?;
    identifier(code).then(|| code.to_owned())
}

/// One invocation owns one deadline, including input and discovery. Neither
/// provider input nor descriptor credentials are included in failure output.
/// Hook output for a `SessionStart` in a repository's primary checkout. Any
/// other event, a linked worktree or a failed query yields no guidance.
async fn session_start_guidance(
    raw: &[u8],
    fallback_cwd: &Path,
    deadline: Instant,
) -> Option<String> {
    let input: Value = serde_json::from_slice(raw).ok()?;
    if input.get("hook_event_name").and_then(Value::as_str) != Some("SessionStart") {
        return None;
    }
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
fn completed(delivered: Result<(), HookFailure>, guided: bool) -> Result<(), HookFailure> {
    match delivered {
        Err(failure) if guided || failure.degrades() => {
            eprintln!("{}", failure.code());
            Ok(())
        }
        delivered => delivered,
    }
}

pub async fn run() -> Result<(), HookFailure> {
    let sequence = source_sequence()?;
    let environment = FENCE_HEADERS
        .iter()
        .filter_map(|(_, variable)| {
            std::env::var(variable)
                .ok()
                .map(|value| ((*variable).into(), value))
        })
        .collect();
    let parent_process = hook_parent_process();
    let headers = report_headers(&environment, sequence, parent_process)?;
    let runtime = std::env::var_os(RUNTIME_ENV)
        .map(PathBuf::from)
        .filter(|runtime| runtime.is_absolute());
    let deadline = Instant::now() + TOTAL_TIMEOUT;
    let expires = tokio::time::Instant::from_std(deadline);
    let mut raw = Vec::new();
    // Input that never arrives is the caller's failure, not a slow app.
    tokio::time::timeout_at(
        expires,
        tokio::io::stdin()
            .take((MAX_INPUT_BYTES + 1) as u64)
            .read_to_end(&mut raw),
    )
    .await
    .map_err(|_| HookFailure::InputUnavailable)?
    .map_err(|_| HookFailure::InputUnavailable)?;
    let fallback_cwd = std::env::current_dir().unwrap_or_default();
    let guidance = session_start_guidance(&raw, &fallback_cwd, deadline).await;
    if let Some(output) = &guidance {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{output}").and_then(|()| stdout.flush());
    }
    let delivered = match (runtime, descriptor::app_root()) {
        (Some(runtime), root) => {
            let fence = session_fence(&environment)?;
            tokio::time::timeout_at(
                expires,
                report_to_broker(runtime, root, fence, headers, sequence, parent_process, raw),
            )
            .await
            .map_err(|_| HookFailure::Timeout)
            .and_then(|delivered| delivered)
        }
        (None, Some(root)) => {
            tokio::time::timeout_at(expires, deliver(root, headers, raw, deadline))
                .await
                .map_err(|_| HookFailure::Timeout)
                .and_then(|delivered| delivered)
        }
        (None, None) => Err(HookFailure::AppNotFound),
    };
    completed(delivered, guidance.is_some())
}

#[cfg(test)]
mod tests;
