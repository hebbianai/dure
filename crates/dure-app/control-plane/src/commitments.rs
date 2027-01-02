//! First-class durable commitments ledger (`commitments.v1`):
//! record, list, inspect, reschedule, complete, cancel, wake when due,
//! and re-surface open commitments after compaction or session changes.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use dure_app::{
    AgentIdV1, AgentRuntimeTransitionStore, AgentTurnIdV1, COMMITMENT_SCHEMA_VERSION_V1,
    CommitmentListFilterV1, CommitmentPartyKindV1, CommitmentRecordV1, CommitmentStatusV1,
    CommitmentWakeOutcomeV1, DomainStore, DomainStoreErrorV1, MAX_COMMITMENT_TEXT_BYTES_V1,
    NewCommitmentV1, normalize_commitment_line_endings, validate_commitment_id, validate_due_at_ms,
    validate_idempotency_key, validate_optional_note, validate_party, validate_text,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agent_inbox::{Advice, AgentInbox, Away, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::child_result_delivery::ChildParent;
use crate::{BackendDispatchError, ServiceState, agent_name, agent_process, now_ms};

pub(crate) const ADD: &str = "commitment.add";
pub(crate) const LIST: &str = "commitment.list";
pub(crate) const SHOW: &str = "commitment.show";
pub(crate) const DONE: &str = "commitment.done";
pub(crate) const MOVE: &str = "commitment.move";
pub(crate) const CANCEL: &str = "commitment.cancel";

pub(crate) const OPERATIONS: [&str; 6] = [ADD, LIST, SHOW, DONE, MOVE, CANCEL];
/// Operations that mutate commitments and require a verified local non-gateway peer.
pub(crate) const MUTATION_OPERATIONS: [&str; 4] = [ADD, MOVE, DONE, CANCEL];

/// Longest wait between checks while an open agent commitment is pending:
/// a sleeping computer's monotonic clock pauses while the wall clock moves on.
const LOOK_AGAIN_MS: i64 = 60_000;
const MIN_WAIT_MS: i64 = 500;
const DUE_BATCH_LIMIT: usize = 32;
const MAX_DUE_ITEMS_PER_PASS: usize = 256;
const MAX_DUE_PAGES_PER_PASS: usize = 64;
const MAX_REMINDER_ITEMS: usize = 8;
const MAX_SUMMARY_ITEM_BYTES: usize = 160;
const MAX_SUMMARY_TOTAL_BYTES: usize = 1_536;
const COMPACTION_REMINDER_BACKOFF_MS: i64 = 5 * 60_000;
const MAX_COMPACTION_REFUSAL_RETRIES: u32 = 5;

#[derive(Clone, Debug)]
struct CompactionReminderEntry {
    stop_end_ms: i64,
    attempts: u32,
    refused_turn: Option<AgentTurnIdV1>,
    retry_after_ms: i64,
}

/// Per-agent delivery state and backoff for post-compaction commitment reminders.
#[derive(Default)]
pub(crate) struct CompactionReminderBackoff {
    entries: Mutex<BTreeMap<AgentIdV1, CompactionReminderEntry>>,
}

impl CompactionReminderBackoff {
    fn prepare(
        &self,
        agent_id: &AgentIdV1,
        stop_end_ms: i64,
        now: i64,
    ) -> Option<(u32, Option<AgentTurnIdV1>)> {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard
            .entry(agent_id.clone())
            .or_insert_with(|| CompactionReminderEntry {
                stop_end_ms,
                attempts: 0,
                refused_turn: None,
                retry_after_ms: 0,
            });
        if entry.stop_end_ms != stop_end_ms {
            entry.stop_end_ms = stop_end_ms;
            entry.attempts = 0;
            entry.refused_turn = None;
            entry.retry_after_ms = 0;
        }
        if now < entry.retry_after_ms {
            return None;
        }
        Some((entry.attempts, entry.refused_turn.clone()))
    }

    fn record_refused(
        &self,
        agent_id: &AgentIdV1,
        stop_end_ms: i64,
        turn_id: AgentTurnIdV1,
        now: i64,
    ) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard
            .entry(agent_id.clone())
            .or_insert_with(|| CompactionReminderEntry {
                stop_end_ms,
                attempts: 0,
                refused_turn: None,
                retry_after_ms: 0,
            });
        if entry.stop_end_ms != stop_end_ms {
            entry.stop_end_ms = stop_end_ms;
            entry.attempts = 0;
        }
        entry.attempts = entry.attempts.saturating_add(1);
        entry.refused_turn = Some(turn_id);
        entry.retry_after_ms = if entry.attempts >= MAX_COMPACTION_REFUSAL_RETRIES {
            now.saturating_add(COMPACTION_REMINDER_BACKOFF_MS)
        } else {
            0
        };
    }

    fn defer(&self, agent_id: &AgentIdV1, stop_end_ms: i64, until: i64) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard
            .entry(agent_id.clone())
            .or_insert_with(|| CompactionReminderEntry {
                stop_end_ms,
                attempts: 0,
                refused_turn: None,
                retry_after_ms: 0,
            });
        entry.stop_end_ms = stop_end_ms;
        entry.retry_after_ms = until;
    }

    fn clear(&self, agent_id: &AgentIdV1) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddBody {
    schema_version: u16,
    to: String,
    #[serde(default)]
    to_kind: Option<CommitmentPartyKindV1>,
    due_at_ms: i64,
    text: String,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ShowBody {
    schema_version: u16,
    commitment_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveBody {
    schema_version: u16,
    commitment_id: String,
    due_at_ms: i64,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CloseBody {
    schema_version: u16,
    commitment_id: String,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

fn request_invalid(detail: impl Into<String>) -> BackendDispatchError {
    let detail = detail.into();
    BackendDispatchError::terminal("backend_request_invalid").with_message(&detail)
}

fn not_the_agent(detail: &str) -> BackendDispatchError {
    BackendDispatchError::terminal("not_the_agent").with_message(detail)
}

fn parse<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, BackendDispatchError> {
    serde_json::from_value(body.clone()).map_err(|error| request_invalid(error.to_string()))
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { field, reason } => {
            request_invalid(format!("{field} {reason}"))
        }
        DomainStoreErrorV1::NotFound { id, .. } => {
            BackendDispatchError::terminal("commitment_not_found")
                .with_message(&format!("No commitment with ID {id}."))
        }
        DomainStoreErrorV1::IdempotencyConflict { reason } => {
            BackendDispatchError::terminal("commitment_idempotency_key_reused")
                .with_message(&reason)
        }
        DomainStoreErrorV1::IdentityConflict {
            entity: "commitment_id",
            ..
        } => "commitment_store_failed".into(),
        DomainStoreErrorV1::IdentityConflict { reason, .. } => {
            BackendDispatchError::terminal("commitment_already_closed").with_message(&reason)
        }
        DomainStoreErrorV1::Unavailable {
            entity: "commitment_open_limit",
            reason,
            ..
        } => BackendDispatchError::terminal("commitment_open_limit").with_message(&reason),
        _ => "commitment_store_failed".into(),
    }
}

fn generate_commitment_id() -> Result<String, BackendDispatchError> {
    let mut bytes = [0u8; 5];
    getrandom::fill(&mut bytes).map_err(|_| "backend_entropy_unavailable")?;
    let mut hex = String::with_capacity(14);
    hex.push_str("owe-");
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

enum AuthenticatedCaller {
    /// Verified local agent (via OS peer) or remote agent (via `CallerAgentClaimV1`).
    Agent(AgentIdV1),
    /// Proven non-agent local caller (person) or remote caller without an agent claim.
    Person,
}

async fn authenticate_mutator(
    state: &ServiceState,
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<AuthenticatedCaller, BackendDispatchError> {
    if via_gateway {
        return Err(not_the_agent(
            "Commitments cannot be changed through an SSH gateway.",
        ));
    }
    if let Some(claim) = claim
        && (!claim.is_valid() || (claim.agent_id.is_some() && claim.session.is_some()))
    {
        return Err(request_invalid("invalid caller claim"));
    }
    let Some(peer) = peer else {
        return Err(not_the_agent(
            "Only the owning agent or the person can change this commitment.",
        ));
    };
    let verified = agent_process::checked_caller(state, peer)
        .await
        .map_err(|_| {
            not_the_agent("Only the owning agent or the person can change this commitment.")
        })?;
    if let Some(agent_id) = verified {
        if let Some(claim) = claim
            && claim.agent(state).await.as_ref() != Some(&agent_id)
        {
            return Err(not_the_agent(
                "An agent can only act on its own commitments.",
            ));
        }
        return Ok(AuthenticatedCaller::Agent(agent_id));
    }
    // Non-agent local process (person's terminal, or `dure gateway` forwarding a
    // remote caller claim). When a claim is provided, scope mutations to that agent.
    if let Some(claim) = claim {
        if let Some(agent_id) = claim.agent(state).await
            && state
                .store
                .agent(&agent_id)
                .await
                .map_err(store_error)?
                .is_some()
        {
            return Ok(AuthenticatedCaller::Agent(agent_id));
        }
        return Err(not_the_agent(
            "Caller agent could not be resolved on this backend.",
        ));
    }
    Ok(AuthenticatedCaller::Person)
}

async fn resolve_reader_agent(
    state: &ServiceState,
    peer: Option<&agent_process::Peer>,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    if let Some(claim) = claim
        && !claim.is_valid()
    {
        return Err(request_invalid("invalid caller claim"));
    }
    if let Some(peer) = peer
        && let Ok(Some(verified)) = agent_process::checked_caller(state, peer).await
    {
        return Ok(Some(verified));
    }
    if let Some(claim) = claim
        && let Some(agent_id) = claim.agent(state).await
        && state
            .store
            .agent(&agent_id)
            .await
            .map_err(store_error)?
            .is_some()
    {
        return Ok(Some(agent_id));
    }
    Ok(None)
}

async fn agent_display_name(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<String, BackendDispatchError> {
    if let Some(name) = agent_name::called_now(&state.store, agent_id)
        .await
        .ok()
        .flatten()
    {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }
    if let Some(record) = state.store.agent(agent_id).await.map_err(store_error)? {
        let trimmed = record.display_name.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }
    Ok(agent_id.as_str().to_owned())
}

enum AgentMatch {
    None,
    One(AgentIdV1),
    Ambiguous(Vec<AgentIdV1>),
}

async fn lookup_agent_reference(
    state: &ServiceState,
    reference: &str,
) -> Result<AgentMatch, BackendDispatchError> {
    if let Ok(agent_id) = AgentIdV1::new(reference.to_owned())
        && state
            .store
            .agent(&agent_id)
            .await
            .map_err(store_error)?
            .is_some()
    {
        return Ok(AgentMatch::One(agent_id));
    }
    let project_split = agent_name::split_project_agent_name(reference);
    let (direct, by_local_name) = state
        .store
        .agents_named_with_fallback(reference, project_split.as_ref().map(|(_, local)| *local))
        .await
        .map_err(store_error)?;
    let matches = if !direct.is_empty() {
        direct
    } else if let Some((project_key, _)) = project_split {
        agent_name::agents_in_project(&state.store, &by_local_name, &project_key, None)
            .await
            .map_err(store_error)?
    } else {
        Vec::new()
    };
    Ok(match matches.len() {
        0 => AgentMatch::None,
        1 => AgentMatch::One(matches.into_iter().next().unwrap()),
        _ => AgentMatch::Ambiguous(matches),
    })
}

async fn multiple_agents_error(
    state: &ServiceState,
    field: &str,
    reference: &str,
    ids: &[AgentIdV1],
) -> BackendDispatchError {
    let mut labels = Vec::with_capacity(ids.len());
    for id in ids.iter().take(6) {
        let name = agent_display_name(state, id)
            .await
            .unwrap_or_else(|_| id.as_str().to_owned());
        labels.push(format!("{name} ({id})"));
    }
    BackendDispatchError::terminal("commitment_multiple_agents").with_message(&format!(
        "Multiple agents match {field} \"{reference}\": {}. Use project/name or an Agent ID.",
        labels.join(", ")
    ))
}

fn is_person_alias(value: &str) -> bool {
    value.eq_ignore_ascii_case("person")
        || value.eq_ignore_ascii_case("owner")
        || value.eq_ignore_ascii_case("user")
}

async fn resolve_counterpart(
    state: &ServiceState,
    raw: &str,
    explicit_kind: Option<CommitmentPartyKindV1>,
    caller: Option<&AgentIdV1>,
) -> Result<(String, CommitmentPartyKindV1, Option<AgentIdV1>), BackendDispatchError> {
    let trimmed = raw.trim();
    validate_party("to", trimmed).map_err(store_error)?;
    if explicit_kind.is_none() && trimmed.eq_ignore_ascii_case("me") {
        if let Some(agent_id) = caller {
            let label = agent_display_name(state, agent_id).await?;
            return Ok((label, CommitmentPartyKindV1::Agent, Some(agent_id.clone())));
        }
        return Ok(("person".to_owned(), CommitmentPartyKindV1::Person, None));
    }
    if explicit_kind == Some(CommitmentPartyKindV1::Person) {
        return Ok((trimmed.to_owned(), CommitmentPartyKindV1::Person, None));
    }
    if explicit_kind.is_none() && is_person_alias(trimmed) {
        return Ok(("person".to_owned(), CommitmentPartyKindV1::Person, None));
    }
    match lookup_agent_reference(state, trimmed).await? {
        AgentMatch::One(agent_id) => {
            let label = agent_display_name(state, &agent_id).await?;
            Ok((label, CommitmentPartyKindV1::Agent, Some(agent_id)))
        }
        AgentMatch::Ambiguous(ids) => {
            Err(multiple_agents_error(state, "--to", trimmed, &ids).await)
        }
        AgentMatch::None => Ok((
            trimmed.to_owned(),
            explicit_kind.unwrap_or(CommitmentPartyKindV1::Person),
            None,
        )),
    }
}

async fn resolve_owner(
    state: &ServiceState,
    explicit_owner: Option<&str>,
    caller: &AuthenticatedCaller,
) -> Result<(String, Option<AgentIdV1>), BackendDispatchError> {
    match caller {
        AuthenticatedCaller::Agent(caller_id) => {
            if let Some(raw) = explicit_owner {
                let trimmed = raw.trim();
                validate_party("owner", trimmed).map_err(store_error)?;
                if !trimmed.eq_ignore_ascii_case("me") {
                    match lookup_agent_reference(state, trimmed).await? {
                        AgentMatch::One(resolved) if resolved == *caller_id => {}
                        AgentMatch::Ambiguous(ids) => {
                            return Err(multiple_agents_error(state, "--by", trimmed, &ids).await);
                        }
                        _ => {
                            return Err(not_the_agent(
                                "An agent can record commitments only for itself.",
                            ));
                        }
                    }
                }
            }
            let label = agent_display_name(state, caller_id).await?;
            Ok((label, Some(caller_id.clone())))
        }
        AuthenticatedCaller::Person => match explicit_owner {
            Some(raw) => {
                let trimmed = raw.trim();
                validate_party("owner", trimmed).map_err(store_error)?;
                if trimmed.eq_ignore_ascii_case("me") || is_person_alias(trimmed) {
                    return Ok(("person".to_owned(), None));
                }
                match lookup_agent_reference(state, trimmed).await? {
                    AgentMatch::One(agent_id) => {
                        let label = agent_display_name(state, &agent_id).await?;
                        Ok((label, Some(agent_id)))
                    }
                    AgentMatch::Ambiguous(ids) => {
                        Err(multiple_agents_error(state, "--by", trimmed, &ids).await)
                    }
                    AgentMatch::None => Ok((trimmed.to_owned(), None)),
                }
            }
            None => Ok(("person".to_owned(), None)),
        },
    }
}

async fn resolve_filter_party(
    state: &ServiceState,
    field: &str,
    raw: &str,
    caller: Option<&AgentIdV1>,
) -> Result<(Option<String>, Option<AgentIdV1>), BackendDispatchError> {
    let trimmed = raw.trim();
    validate_party("party", trimmed).map_err(store_error)?;
    if trimmed.eq_ignore_ascii_case("me") {
        if let Some(agent_id) = caller {
            return Ok((None, Some(agent_id.clone())));
        }
        return Ok((Some("person".to_owned()), None));
    }
    if is_person_alias(trimmed) {
        return Ok((Some("person".to_owned()), None));
    }
    match lookup_agent_reference(state, trimmed).await? {
        AgentMatch::One(agent_id) => Ok((Some(trimmed.to_owned()), Some(agent_id))),
        AgentMatch::Ambiguous(ids) => Err(multiple_agents_error(state, field, trimmed, &ids).await),
        AgentMatch::None => Ok((Some(trimmed.to_owned()), None)),
    }
}

fn parse_status_filter(
    raw: Option<&str>,
) -> Result<Option<CommitmentStatusV1>, BackendDispatchError> {
    match raw.map(str::trim) {
        None | Some("") | Some("open") => Ok(Some(CommitmentStatusV1::Open)),
        Some("done") => Ok(Some(CommitmentStatusV1::Done)),
        Some("cancelled") | Some("canceled") => Ok(Some(CommitmentStatusV1::Cancelled)),
        Some("all") => Ok(None),
        Some(_) => Err(request_invalid(
            "status must be open, done, cancelled or all",
        )),
    }
}

fn normalize_note(note: Option<&str>) -> Result<Option<String>, BackendDispatchError> {
    let Some(raw) = note else {
        return Ok(None);
    };
    let normalized = normalize_commitment_line_endings(raw);
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    validate_optional_note(Some(trimmed)).map_err(store_error)?;
    Ok(Some(trimmed.to_owned()))
}

async fn authorize_commitment_mutation(
    state: &ServiceState,
    commitment_id: &str,
    caller: &AuthenticatedCaller,
) -> Result<(), BackendDispatchError> {
    let AuthenticatedCaller::Agent(caller_id) = caller else {
        return Ok(());
    };
    let existing = state
        .store
        .commitment(commitment_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            BackendDispatchError::terminal("commitment_not_found")
                .with_message(&format!("No commitment with ID {commitment_id}."))
        })?;
    if existing.owner_agent_id.as_ref() != Some(caller_id) {
        return Err(not_the_agent(
            "Only the owning agent or the person can update this commitment.",
        ));
    }
    Ok(())
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
) -> Result<Value, BackendDispatchError> {
    match operation {
        ADD => add(state, body, peer, via_gateway).await,
        LIST => list(state, body, peer).await,
        SHOW => show(state, body).await,
        MOVE => reschedule(state, body, peer, via_gateway).await,
        DONE => close(state, body, peer, via_gateway, CommitmentStatusV1::Done).await,
        CANCEL => {
            close(
                state,
                body,
                peer,
                via_gateway,
                CommitmentStatusV1::Cancelled,
            )
            .await
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

async fn add(
    state: &ServiceState,
    body: &Value,
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
) -> Result<Value, BackendDispatchError> {
    let request: AddBody = parse(body)?;
    if request.schema_version != COMMITMENT_SCHEMA_VERSION_V1 {
        return Err(request_invalid("unsupported schemaVersion"));
    }
    let normalized_text = normalize_commitment_line_endings(&request.text);
    let text = normalized_text.trim();
    validate_text("text", text, MAX_COMMITMENT_TEXT_BYTES_V1).map_err(store_error)?;
    validate_due_at_ms(request.due_at_ms).map_err(store_error)?;
    let idempotency_key = match request.idempotency_key.as_deref() {
        Some(raw) => {
            validate_idempotency_key(raw).map_err(store_error)?;
            Some(raw.to_owned())
        }
        None => None,
    };

    let caller = authenticate_mutator(state, peer, via_gateway, request.caller.as_ref()).await?;
    let caller_agent_id = match &caller {
        AuthenticatedCaller::Agent(id) => Some(id),
        AuthenticatedCaller::Person => None,
    };
    let (owner, owner_agent_id) = resolve_owner(state, request.owner.as_deref(), &caller).await?;
    let (counterpart, counterpart_kind, counterpart_agent_id) =
        resolve_counterpart(state, &request.to, request.to_kind, caller_agent_id).await?;

    let observed_at_ms = now_ms().map_err(|_| "backend_clock_invalid")?;
    let mut attempts = 0;
    let outcome = loop {
        attempts += 1;
        let commitment_id = generate_commitment_id()?;
        let new = NewCommitmentV1 {
            commitment_id,
            owner: owner.clone(),
            owner_agent_id: owner_agent_id.clone(),
            counterpart: counterpart.clone(),
            counterpart_kind,
            counterpart_agent_id: counterpart_agent_id.clone(),
            text: text.to_owned(),
            due_at_ms: request.due_at_ms,
            idempotency_key: idempotency_key.clone(),
        };
        match state.store.add_commitment(&new, observed_at_ms).await {
            Ok(outcome) => break outcome,
            Err(DomainStoreErrorV1::IdentityConflict {
                entity: "commitment_id",
                ..
            }) if attempts < 4 => continue,
            Err(error) => return Err(store_error(error)),
        }
    };
    if outcome.created && outcome.commitment.owner_agent_id.is_some() {
        state.commitments_wakeup.notify_one();
    }
    Ok(json!({
        "schemaVersion": COMMITMENT_SCHEMA_VERSION_V1,
        "commitment": outcome.commitment,
        "created": outcome.created,
    }))
}

async fn list(
    state: &ServiceState,
    body: &Value,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    let request: ListBody = parse(body)?;
    if request.schema_version != COMMITMENT_SCHEMA_VERSION_V1 {
        return Err(request_invalid("unsupported schemaVersion"));
    }
    let status = parse_status_filter(request.status.as_deref())?;
    let caller = resolve_reader_agent(state, peer, request.caller.as_ref()).await?;
    let (owner, owner_agent_id) = match request.owner.as_deref() {
        Some(raw) => resolve_filter_party(state, "--by", raw, caller.as_ref()).await?,
        None => (None, None),
    };
    let (counterpart, counterpart_agent_id) = match request.to.as_deref() {
        Some(raw) => resolve_filter_party(state, "--to", raw, caller.as_ref()).await?,
        None => (None, None),
    };
    let involving_agent_id = if !request.all
        && owner.is_none()
        && owner_agent_id.is_none()
        && counterpart.is_none()
        && counterpart_agent_id.is_none()
    {
        caller.clone()
    } else {
        None
    };
    let filter = CommitmentListFilterV1 {
        status,
        owner,
        owner_agent_id,
        counterpart,
        counterpart_agent_id,
        involving_agent_id,
    };
    let (commitments, complete) = state
        .store
        .list_commitments(&filter)
        .await
        .map_err(store_error)?;
    let mut answer = json!({
        "schemaVersion": COMMITMENT_SCHEMA_VERSION_V1,
        "commitments": commitments,
        "complete": complete,
    });
    if let Some(agent_id) = caller {
        answer["callerAgentId"] = json!(agent_id);
    }
    Ok(answer)
}

async fn show(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let request: ShowBody = parse(body)?;
    if request.schema_version != COMMITMENT_SCHEMA_VERSION_V1 {
        return Err(request_invalid("unsupported schemaVersion"));
    }
    let commitment_id = request.commitment_id.trim();
    validate_commitment_id(commitment_id).map_err(store_error)?;
    let commitment = state
        .store
        .commitment(commitment_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            BackendDispatchError::terminal("commitment_not_found")
                .with_message(&format!("No commitment with ID {commitment_id}."))
        })?;
    Ok(json!({
        "schemaVersion": COMMITMENT_SCHEMA_VERSION_V1,
        "commitment": commitment,
    }))
}

async fn reschedule(
    state: &ServiceState,
    body: &Value,
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
) -> Result<Value, BackendDispatchError> {
    let request: MoveBody = parse(body)?;
    if request.schema_version != COMMITMENT_SCHEMA_VERSION_V1 {
        return Err(request_invalid("unsupported schemaVersion"));
    }
    let commitment_id = request.commitment_id.trim();
    validate_commitment_id(commitment_id).map_err(store_error)?;
    validate_due_at_ms(request.due_at_ms).map_err(store_error)?;
    let note = normalize_note(request.note.as_deref())?;
    let caller = authenticate_mutator(state, peer, via_gateway, request.caller.as_ref()).await?;
    authorize_commitment_mutation(state, commitment_id, &caller).await?;
    let observed_at_ms = now_ms().map_err(|_| "backend_clock_invalid")?;
    let outcome = state
        .store
        .move_commitment(
            commitment_id,
            request.due_at_ms,
            note.as_deref(),
            observed_at_ms,
        )
        .await
        .map_err(store_error)?;
    if outcome.changed && outcome.commitment.owner_agent_id.is_some() {
        state.commitments_wakeup.notify_one();
    }
    Ok(json!({
        "schemaVersion": COMMITMENT_SCHEMA_VERSION_V1,
        "commitment": outcome.commitment,
        "changed": outcome.changed,
    }))
}

async fn close(
    state: &ServiceState,
    body: &Value,
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
    target: CommitmentStatusV1,
) -> Result<Value, BackendDispatchError> {
    let request: CloseBody = parse(body)?;
    if request.schema_version != COMMITMENT_SCHEMA_VERSION_V1 {
        return Err(request_invalid("unsupported schemaVersion"));
    }
    let commitment_id = request.commitment_id.trim();
    validate_commitment_id(commitment_id).map_err(store_error)?;
    let note = normalize_note(request.note.as_deref())?;
    let caller = authenticate_mutator(state, peer, via_gateway, request.caller.as_ref()).await?;
    authorize_commitment_mutation(state, commitment_id, &caller).await?;
    let observed_at_ms = now_ms().map_err(|_| "backend_clock_invalid")?;
    let outcome = state
        .store
        .close_commitment(commitment_id, target, note.as_deref(), observed_at_ms)
        .await
        .map_err(store_error)?;
    Ok(json!({
        "schemaVersion": COMMITMENT_SCHEMA_VERSION_V1,
        "commitment": outcome.commitment,
        "changed": outcome.changed,
    }))
}

fn format_utc(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_else(|| format!("{ms}ms"))
}

fn format_delta(due_at_ms: i64, now: i64) -> String {
    let diff_ms = due_at_ms.saturating_sub(now);
    let abs_sec = diff_ms.unsigned_abs() / 1_000;
    let span = if abs_sec < 60 {
        format!("{abs_sec}s")
    } else if abs_sec < 3_600 {
        format!("{}m", abs_sec / 60)
    } else if abs_sec < 86_400 {
        let h = abs_sec / 3_600;
        let m = (abs_sec % 3_600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        let d = abs_sec / 86_400;
        let h = (abs_sec % 86_400) / 3_600;
        if h == 0 {
            format!("{d}d")
        } else {
            format!("{d}d {h}h")
        }
    };
    if diff_ms <= 0 {
        if abs_sec < 60 {
            "due now".to_owned()
        } else {
            format!("overdue by {span}")
        }
    } else {
        format!("in {span}")
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let ellipsis = '…';
    let budget = max_bytes.saturating_sub(ellipsis.len_utf8());
    let cut = text
        .char_indices()
        .map(|(idx, ch)| idx + ch.len_utf8())
        .take_while(|end| *end <= budget)
        .last()
        .unwrap_or(0);
    format!("{}{ellipsis}", &text[..cut])
}

fn short_digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

async fn recipient_for_agent(state: &ServiceState, agent_id: &AgentIdV1) -> ChildParent {
    // App-started terminal agents can own a checkpoint and an inbox without
    // a Run or a managed runtime selection (matching inbox_wake_policy.rs).
    let session = match current_binding(state, agent_id).await {
        CurrentBinding::Terminal(session) => Some(session),
        _ => None,
    };
    ChildParent::Agent {
        agent_id: agent_id.clone(),
        session,
    }
}

fn due_message(commitment: &CommitmentRecordV1, now: i64) -> InboxMessage {
    let key = short_digest(&[
        "dure.commitment-due.v1",
        &commitment.commitment_id,
        &commitment.due_at_ms.to_string(),
    ]);
    let due_utc = format_utc(commitment.due_at_ms);
    let delta = format_delta(commitment.due_at_ms, now);
    let markdown = format!(
        "Commitment `{id}` to **{to}** is due ({due_utc}, {delta}):\n\n> {text}\n\n\
         When complete, run `dure owe done {id}`. To reschedule, run \
         `dure owe move {id} --due <time>`. Run `dure owe list` to see all open commitments.",
        id = commitment.commitment_id,
        to = commitment.counterpart,
        text = commitment.text.replace('\n', "\n> "),
    );
    InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.commitment-due.{key}"),
            input_id: format!("commitment-due-{key}"),
        },
        title: format!("Commitment due ({})", commitment.commitment_id),
        markdown,
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    }
}

fn format_open_summary(commitments: &[CommitmentRecordV1], total: usize, now: i64) -> String {
    let mut out = String::from(
        "Open commitments (run `dure owe list` to inspect, `dure owe done <id>` or `dure owe move <id> --due <time>` to update):",
    );
    let mut shown = 0usize;
    for item in commitments {
        let single_line = truncate_utf8(
            &item.text.replace(['\r', '\n'], " "),
            MAX_SUMMARY_ITEM_BYTES,
        );
        let line = format!(
            "\n- [{}] due {} ({}, to {}): {}",
            item.commitment_id,
            format_utc(item.due_at_ms),
            format_delta(item.due_at_ms, now),
            item.counterpart,
            single_line,
        );
        // Reserve room for the trailing "... and N more" footer.
        if shown > 0 && out.len() + line.len() + 64 > MAX_SUMMARY_TOTAL_BYTES {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }
    if total > shown {
        out.push_str(&format!(
            "\n... and {} more (run `dure owe list`).",
            total - shown
        ));
    }
    out
}

/// Appends open commitments for `agent_id` to a successor notice (restart,
/// account switch, restore, or provider move), bounded to `max_bytes`.
/// Returns `None` when the agent has no open commitments or no bytes fit.
pub(crate) async fn successor_appendix(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    now: i64,
    max_bytes: usize,
) -> Option<String> {
    let Ok((items, total)) = state
        .store
        .open_commitments_for_agent(agent_id, MAX_REMINDER_ITEMS)
        .await
    else {
        return None;
    };
    if items.is_empty() {
        return None;
    }
    let summary = format_open_summary(&items, total, now);
    if summary.len() <= max_bytes {
        return Some(summary);
    }
    let short = format!(
        "You have {total} open commitment{} (run `dure owe list`).",
        if total == 1 { "" } else { "s" }
    );
    (short.len() <= max_bytes).then_some(short)
}

/// Delivers one idempotent advisory reminder of open commitments after a live
/// context compaction stop. Uses `AgentInbox::advise` so idle agents never
/// start an unprompted turn, bumps the input ID on `Advice::Refused` retries,
/// and backs off only on terminal/lookup failures.
pub(crate) async fn remind_after_compaction(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    conversation: &str,
    stop_end_ms: i64,
    now: i64,
) {
    if !state.is_mutation_authority() {
        return;
    }
    let Ok((items, total)) = state
        .store
        .commitments_needing_compaction_reminder(agent_id, stop_end_ms, MAX_REMINDER_ITEMS)
        .await
    else {
        return;
    };
    if items.is_empty() {
        state.commitments_compaction_backoff.clear(agent_id);
        return;
    }
    let Some((attempts, refused_turn)) =
        state
            .commitments_compaction_backoff
            .prepare(agent_id, stop_end_ms, now)
    else {
        return;
    };
    let recipient = recipient_for_agent(state, agent_id).await;
    let Ok(Some(inbox)) = AgentInbox::of(state, &recipient).await else {
        state.commitments_compaction_backoff.defer(
            agent_id,
            stop_end_ms,
            now.saturating_add(COMPACTION_REMINDER_BACKOFF_MS),
        );
        return;
    };
    let key = short_digest(&[
        "dure.commitment-compact.v1",
        agent_id.as_str(),
        conversation,
        &stop_end_ms.to_string(),
    ]);
    let mut input_id = format!("commitment-compact-{key}");
    if attempts > 0 {
        input_id.push_str(&format!("-{}", attempts + 1));
    }
    let message = InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.{input_id}"),
            input_id,
        },
        title: "Open commitments after compaction".to_owned(),
        markdown: format_open_summary(&items, total, now),
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    };
    match inbox.advise(state, message, refused_turn.as_ref()).await {
        Advice::Accepted | Advice::Unknown => {
            state.commitments_compaction_backoff.clear(agent_id);
            let _ = state
                .store
                .mark_commitments_compaction_reminded(agent_id, stop_end_ms)
                .await;
        }
        Advice::Refused(turn_id) => {
            state.commitments_compaction_backoff.record_refused(
                agent_id,
                stop_end_ms,
                turn_id,
                now,
            );
        }
        Advice::Wait | Advice::WaitForChange => {}
        Advice::RetryTerminal => {
            state.commitments_compaction_backoff.defer(
                agent_id,
                stop_end_ms,
                now.saturating_add(COMPACTION_REMINDER_BACKOFF_MS),
            );
        }
    }
}

async fn is_unmanaged_terminal_agent_still_present(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    recipient: &ChildParent,
) -> bool {
    matches!(
        recipient,
        ChildParent::Agent {
            session: Some(_),
            ..
        }
    ) && state.store.agent(agent_id).await.ok().flatten().is_some()
        && state
            .store
            .agent_runtime_selection(agent_id)
            .await
            .ok()
            .flatten()
            .is_none()
}

/// Processes due commitments up to `now` across keyset-paginated batches so
/// unavailable agents cannot starve other agents behind them. Returns the next
/// wall-clock timestamp (ms) when the loop should check again, or `None` when
/// nothing is waiting.
pub(crate) async fn process_due_once(state: &ServiceState, now: i64) -> Option<i64> {
    if !state.is_mutation_authority() {
        return Some(now.saturating_add(LOOK_AGAIN_MS));
    }
    let mut cursor: Option<(i64, i64, String)> = None;
    let mut attempted = 0usize;
    let mut pages = 0usize;
    let mut made_progress = 0usize;
    let mut next_ms: Option<i64> = None;
    let mut hit_pass_cap = false;
    let mut unavailable_agents: HashSet<AgentIdV1> = HashSet::new();

    loop {
        if pages >= MAX_DUE_PAGES_PER_PASS {
            hit_pass_cap = true;
            break;
        }
        pages += 1;
        let after = cursor
            .as_ref()
            .map(|(due, created, id)| (*due, *created, id.as_str()));
        let Ok((due, store_next_ms)) = state
            .store
            .due_commitments(now, after, DUE_BATCH_LIMIT)
            .await
        else {
            return Some(now.saturating_add(LOOK_AGAIN_MS));
        };
        if let Some(upcoming) = store_next_ms {
            next_ms = Some(next_ms.map_or(upcoming, |existing| existing.min(upcoming)));
        }
        if due.is_empty() {
            break;
        }
        let page_full = due.len() == DUE_BATCH_LIMIT;
        for commitment in due {
            cursor = Some((
                commitment.due_at_ms,
                commitment.created_at_ms,
                commitment.commitment_id.clone(),
            ));
            let Some(agent_id) = commitment.owner_agent_id.clone() else {
                continue;
            };
            if unavailable_agents.contains(&agent_id) {
                let retry_at = now.saturating_add(LOOK_AGAIN_MS);
                next_ms = Some(next_ms.map_or(retry_at, |existing| existing.min(retry_at)));
                continue;
            }
            attempted += 1;
            let recipient = recipient_for_agent(state, &agent_id).await;
            let outcome = match AgentInbox::waking(state, &recipient).await {
                Ok(Some(inbox)) => {
                    match inbox.deliver(state, due_message(&commitment, now)).await {
                        Ok(()) => Some(CommitmentWakeOutcomeV1::Sent),
                        Err(error) => {
                            if Away::of(&error).is_none() {
                                tracing::warn!(
                                    commitment_id = %commitment.commitment_id,
                                    agent_id = %agent_id,
                                    code = %error.code,
                                    "commitment due wake failed; will retry"
                                );
                            }
                            None
                        }
                    }
                }
                Ok(None) => {
                    if is_unmanaged_terminal_agent_still_present(state, &agent_id, &recipient).await
                    {
                        None
                    } else {
                        Some(CommitmentWakeOutcomeV1::AgentGone)
                    }
                }
                Err(_) => None,
            };
            if let Some(outcome) = outcome {
                match state
                    .store
                    .mark_commitment_woken(
                        &commitment.commitment_id,
                        commitment.due_at_ms,
                        now,
                        outcome,
                    )
                    .await
                {
                    Ok(_) => made_progress += 1,
                    Err(_) => {
                        let retry_at = now.saturating_add(LOOK_AGAIN_MS);
                        next_ms = Some(next_ms.map_or(retry_at, |existing| existing.min(retry_at)));
                    }
                }
            } else {
                unavailable_agents.insert(agent_id);
                let retry_at = now.saturating_add(LOOK_AGAIN_MS);
                next_ms = Some(next_ms.map_or(retry_at, |existing| existing.min(retry_at)));
            }
            if attempted >= MAX_DUE_ITEMS_PER_PASS {
                hit_pass_cap = true;
                break;
            }
        }
        if !page_full || hit_pass_cap {
            break;
        }
    }
    if hit_pass_cap {
        let wait = if made_progress > 0 {
            MIN_WAIT_MS
        } else {
            LOOK_AGAIN_MS
        };
        let again = now.saturating_add(wait);
        return Some(next_ms.map_or(again, |existing| existing.min(again)));
    }
    next_ms
}

/// Supervised background loop that wakes owning agents when commitments come due.
pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    loop {
        state.wait_for_mutation_authority().await;
        let Ok(now) = now_ms() else {
            tokio::select! {
                () = state.shutdown.notified() => return,
                () = tokio::time::sleep(Duration::from_millis(LOOK_AGAIN_MS as u64)) => continue,
            }
        };
        let next_ms = process_due_once(&state, now).await;
        match next_ms {
            Some(at) => {
                let wait_ms = at.saturating_sub(now).clamp(MIN_WAIT_MS, LOOK_AGAIN_MS) as u64;
                tokio::select! {
                    () = state.shutdown.notified() => return,
                    () = state.commitments_wakeup.notified() => {}
                    () = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                }
            }
            None => {
                tokio::select! {
                    () = state.shutdown.notified() => return,
                    () = state.commitments_wakeup.notified() => {}
                }
            }
        }
    }
}
