//! Refusals that no other record holds: a start that a check stopped outside its
//! stages leaves no failure in the start's journal, and a refused message
//! ([`sends`]) leaves nothing, so `dure diagnostics` could not count them (#2891).
//!
//! One JSON line per refusal in `<backend>/logs/refusals.jsonl`: the time, the
//! Dure release that decided, the operation, how far it had come, a reason
//! from [`REASONS`], who asked, and a link that ties the tries of one request
//! together. The link is a digest of the request's key, never the key. No
//! message text, error text, path, name or account is among them.
//!
//! The file is the owner's only, holds 30 days and at most [`MAX_BYTES`], and
//! stays on this computer. It is written after the answer is known, on a thread
//! of its own, and a line that can't be written is dropped: counting never
//! delays, changes or repeats what was asked.

mod sends;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore as _,
    OperationIdV1,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::bounded_log::LOGS_DIRECTORY;
use crate::{
    BackendDispatchError, ControlPlaneError, ServiceState, agent_start,
    control_plane_release_version, ensure_owner_subdirectory, now_ms, owner_append_file,
    private_record,
};

const FILE: &str = "refusals.jsonl";
/// Some 1,300 refusals. Past it the older half goes.
const MAX_BYTES: usize = 256 * 1024;
const DAY_MS: i64 = 86_400_000;
const KEPT_MS: i64 = 30 * DAY_MS;

/// The codes a line may name: these, and any that begins like one of
/// [`REASON_FAMILIES`]. Another is written as `other`.
const REASONS: &[&str] = &[
    "backend_busy",
    "backend_capability_required",
    "conversation_resume_unsupported",
    "effort_selection_unsupported",
    "model_selection_unsupported",
    "permission_mode_unsupported",
    "recovering",
    "team_not_hosted",
    "team_personal_unavailable",
    "team_storage_failed",
    "workflow_provider_plan_invalid",
    "worktree_git_failed",
];
/// How the backend's own codes for a start or a message begin.
const REASON_FAMILIES: &[&str] = &[
    "agent_conversation_",
    "agent_runtime_native_",
    "agent_runtime_observation_",
    "agent_spawn_",
    "backend_project_",
    "backend_projects_",
    "cloud_",
    "codex_app_server_credential_",
    "credential_",
    "hmux_",
    "managed_provider_credential_",
    "provider_account_login_",
    "provider_credential_profile_",
    "provider_executable_",
    "provider_launch_defaults_",
    "provider_runtime_",
    "workspace_",
];
/// Answers that don't say whether the start or the message was stopped.
const UNDECIDED: &[&str] = &[
    "agent_conversation_store_failed",
    "agent_runtime_native_input_unconfirmed",
    "backend_request_deadline_exceeded",
    "backend_request_worker_failed",
];

static WRITING: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AskedBy {
    Person,
    Agent,
    Unknown,
}

/// How far a refused start or message had come.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// The backend took no request at all then.
    Admission,
    /// Only a plan was asked for: by a preview, or as a start's first step.
    Preview,
    /// No plan was made.
    Plan,
    /// The plan was there, and no stage of it had begun.
    Launch,
    /// A stage had begun, and the journal doesn't say that it failed.
    Begun,
    /// The message was refused where it would have gone.
    Delivery,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Refusal {
    at: i64,
    release: &'static str,
    operation: &'static str,
    stage: Stage,
    reason: String,
    asked_by: AskedBy,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<String>,
}

/// A request whose refusal is written down, kept until its answer is known.
pub(crate) enum Asked {
    Start(AskedStart),
    Send(sends::AskedSend),
}

impl Asked {
    pub(crate) fn of(
        operation: &str,
        body: &Value,
        origin: Option<&dure_app::AgentInputOriginV1>,
    ) -> Option<Self> {
        AskedStart::of(operation, body)
            .map(Self::Start)
            .or_else(|| sends::AskedSend::of(operation, body, origin).map(Self::Send))
    }

    pub(crate) fn answered(
        self,
        state: &Arc<ServiceState>,
        answer: &Result<Value, BackendDispatchError>,
    ) {
        match self {
            Self::Start(start) => start.answered(state, answer),
            Self::Send(send) => send.answered(state, answer),
        }
    }
}

enum Request {
    Key(String, AskedBy),
    Planned(OperationIdV1),
}

/// A request to start an Agent, kept until its answer is known.
pub(crate) struct AskedStart {
    request: Request,
    plan_only: bool,
    since_ms: i64,
}

impl AskedStart {
    /// None for a request that starts nothing, or that names no start.
    pub(crate) fn of(operation: &str, body: &Value) -> Option<Self> {
        let text = |field: &str| body.get(field).and_then(Value::as_str);
        let request = match operation {
            agent_start::OPERATION | "agent_spawn.preview" => {
                let key = text("idempotencyKey")?;
                let has_parent = ["parent", "parentAgent", "parentClaim", "parentClient"]
                    .iter()
                    .any(|field| body.get(field).is_some_and(|parent| !parent.is_null()));
                Request::Key(key.to_owned(), asked_by(key, has_parent))
            }
            "agent_spawn.apply" => Request::Planned(OperationIdV1::new(text("operationId")?).ok()?),
            _ => return None,
        };
        Some(Self {
            request,
            plan_only: operation == "agent_spawn.preview"
                || body.get("prepareOnly") == Some(&Value::Bool(true)),
            since_ms: now_ms().ok()?,
        })
    }

    /// Writes down that the start was refused, if it was. Returns at once.
    pub(crate) fn answered(
        self,
        state: &Arc<ServiceState>,
        answer: &Result<Value, BackendDispatchError>,
    ) {
        let Some(reason) = answer.as_ref().err().and_then(reason) else {
            return;
        };
        let state = Arc::clone(state);
        tokio::spawn(async move {
            let Some(refusal) = self.refusal(&state, reason).await else {
                return;
            };
            let Some(root) = state.canonical_descriptor_path.parent().map(PathBuf::from) else {
                return;
            };
            drop(state);
            let _ = tokio::task::spawn_blocking(move || append(&root, refusal.at, &refusal)).await;
        });
    }

    /// None when the start's journal holds this refusal, or nobody can tell.
    async fn refusal(self, state: &ServiceState, reason: String) -> Option<Refusal> {
        let receipt = match &self.request {
            Request::Key(key, _) => {
                state
                    .store
                    .agent_spawn_receipt_by_idempotency_key(key)
                    .await
            }
            Request::Planned(operation) => state.store.agent_spawn_receipt(operation).await,
        }
        .ok()?;
        if receipt
            .as_ref()
            .is_some_and(|run| is_answered_by_journal(run, self.since_ms))
        {
            return None;
        }
        let stage = match reason.as_str() {
            "backend_busy" | "recovering" => Stage::Admission,
            _ if self.plan_only => Stage::Preview,
            _ => receipt.as_ref().map_or(Stage::Plan, |run| {
                if run.last_sequence == 1 {
                    Stage::Launch
                } else {
                    Stage::Begun
                }
            }),
        };
        let (key, asked_by) = match self.request {
            Request::Key(key, asked_by) => (key, asked_by),
            Request::Planned(_) => {
                let request = receipt?.plan.request;
                let has_parent = request.parent.is_some()
                    || request.parent_agent.is_some()
                    || request.parent_client.is_some();
                let asked_by = asked_by(&request.idempotency_key, has_parent);
                (request.idempotency_key, asked_by)
            }
        };
        Some(Refusal {
            at: now_ms().ok()?,
            release: control_plane_release_version(),
            operation: "start",
            stage,
            reason,
            asked_by,
            link: Some(link(&key)),
        })
    }
}

/// Whether the journal says all there is to say of a try since `since_ms`: its
/// own failure, or that the Agent had started, or may have, before it. A replay
/// refused then stopped no start.
fn is_answered_by_journal(run: &AgentSpawnJournalReceiptV1, since_ms: i64) -> bool {
    use AgentSpawnJournalStateV1::{PromptDeliveryUncertain, Succeeded};
    matches!(run.state, Succeeded | PromptDeliveryUncertain)
        || (run.failure_code().is_some() && run.updated_at_ms >= since_ms)
}

/// New and the desktop's Add agent make keys of their own form, also where the
/// person picked a parent. Any other start with a parent is an agent's.
fn asked_by(key: &str, has_parent: bool) -> AskedBy {
    if agent_start::made_by_new(key) || key.starts_with("add-agent:") {
        AskedBy::Person
    } else if has_parent {
        AskedBy::Agent
    } else {
        AskedBy::Unknown
    }
}

/// What ties a request's tries together. `cli/lib/refusal-records.mjs` makes
/// the same one from the key in the start's receipt.
fn link(key: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"dure.refusal.v1\0");
    hash.update(key.as_bytes());
    format!("{:x}", hash.finalize())[..32].to_owned()
}

/// The reason a line names for `refused`, or None when nobody knows whether
/// it was stopped. A provider's check stands for the refusal it caused.
fn reason(refused: &BackendDispatchError) -> Option<String> {
    if UNDECIDED.contains(&refused.code.as_str()) {
        return None;
    }
    let check = refused
        .details
        .as_ref()
        .and_then(|details| details.get("reasonCode"))
        .and_then(Value::as_str);
    let named = check
        .into_iter()
        .chain([refused.code.as_str()])
        .find(|code| is_listed(code));
    Some(named.unwrap_or("other").to_owned())
}

fn is_listed(code: &str) -> bool {
    let is_shaped = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    REASONS.contains(&code)
        || (code.len() <= 96
            && code.bytes().all(is_shaped)
            && REASON_FAMILIES
                .iter()
                .any(|family| code.starts_with(family)))
}

fn append(backend_root: &Path, at: i64, line: &impl Serialize) -> Result<(), ControlPlaneError> {
    let mut line =
        serde_json::to_vec(line).map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    line.push(b'\n');
    let _alone = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let path = ensure_owner_subdirectory(backend_root, LOGS_DIRECTORY)?.join(FILE);
    make_room(&path, at, line.len())?;
    Ok(owner_append_file(&path)?.write_all(&line)?)
}

/// Takes out what is older than 30 days or isn't a whole line and, where
/// `more` bytes would not fit, the older half.
fn make_room(path: &Path, now_ms: i64, more: usize) -> Result<(), ControlPlaneError> {
    #[derive(Deserialize)]
    struct Dated {
        at: i64,
    }
    // Two backends can each add a line while one replaces the other.
    let Some(source) = private_record::read_bounded(path, 2 * MAX_BYTES as u64)? else {
        return Ok(());
    };
    let mut kept: Vec<&[u8]> = source
        .split_inclusive(|byte| *byte == b'\n')
        .filter(|line| {
            line.ends_with(b"\n")
                && serde_json::from_slice::<Dated>(line)
                    .is_ok_and(|line| line.at >= now_ms - KEPT_MS)
        })
        .collect();
    let mut size: usize = kept.iter().map(|line| line.len()).sum();
    if size + more > MAX_BYTES {
        let mut gone = 0;
        while size > MAX_BYTES / 2 {
            size -= kept[gone].len();
            gone += 1;
        }
        kept.drain(..gone);
    }
    if size == source.len() {
        return Ok(());
    }
    if kept.is_empty() {
        return Ok(std::fs::remove_file(path)?);
    }
    private_record::write_bytes(path, &kept.concat())
}

/// Takes out expired lines at the backend's start and once a day, so that none
/// outlives its 30 days for want of a new refusal.
pub(crate) async fn expire_daily(backend_root: PathBuf) {
    let path = backend_root.join(LOGS_DIRECTORY).join(FILE);
    loop {
        let path = path.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _alone = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
            make_room(&path, now_ms()?, 0)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(DAY_MS.unsigned_abs())).await;
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests;
