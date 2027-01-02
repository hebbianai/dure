//! The person's question whether to trust the folder a start waits on (#3460).
//!
//! A start in a folder its provider doesn't trust waits here instead of
//! stopping at the provider's own dialog. Nothing here trusts a folder: the
//! person's own app writes the provider's record, or signs their answer for a
//! server (`signed_folder_trust`), and going on reads that record again. So
//! whoever asks this backend to go on, an Agent included, gets no further than
//! the person's answer.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, AgentSpawnPreviewIntentV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnWorktreePolicyV1, AgentTimelineStore, DomainStore, HeldAgentStartV1, OperationIdV1,
    ProviderIdV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_change_feed::AgentChangeTopic;
use crate::agent_spawn_discard::{discard_as, left_nothing};
use crate::agent_spawn_parents::run_parents;
use crate::agent_spawn_support::store_error;
use crate::asked_folders::AskedFolders;
use crate::start_attendance::Attendance;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState, agent_spawn_apply};

pub(crate) mod delegated;
pub(crate) mod moves;
#[cfg(test)]
mod moves_tests;

use delegated::Waiting;

pub(crate) const LIST: &str = "agent_spawn.folder_questions";
pub(crate) const SETTLE: &str = "agent_spawn.folder_question.settle";
/// What an app that follows asks for when it takes a delegated worker's question
/// too: on this computer only, as a server's app signs no answer for one yet.
pub(crate) const ANSWERS_DELEGATED: &str = "agent_spawn.delegated_folder_questions.v1";
pub(crate) const SUBSCRIBE: &str = "agent_spawn.folder_questions.changes.subscribe";
/// Why a start that waits hasn't launched.
pub(crate) const WAITING: &str = "agent_spawn_waiting_for_folder_trust";
/// Why a start ended when the person answered Don't trust.
pub(crate) const DECLINED: &str = "agent_spawn_folder_not_trusted";

/// The questions' feed. An app that shows them follows it; while none does, a
/// start launches as before, since nobody could answer.
pub(crate) struct FolderQuestions {
    changes: AgentChangeTopic,
    /// Held by each follower that writes the answer on this computer itself.
    here: Arc<()>,
    /// One signed answer at a time, so that each counts once.
    pub(crate) signed: tokio::sync::Mutex<()>,
    pub(crate) folders: AskedFolders,
}

impl Default for FolderQuestions {
    fn default() -> Self {
        Self {
            changes: AgentChangeTopic::new(
                "agent_spawn.folder_questions.changes",
                "agent_spawn_folder_questions_changes_request_invalid",
                "agent_spawn_folder_questions_changes_closed",
            ),
            here: Arc::default(),
            signed: tokio::sync::Mutex::default(),
            folders: AskedFolders::default(),
        }
    }
}

/// Where a start waits for the person's answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum FolderHold {
    Nowhere,
    Anywhere,
    /// In every folder but this one, a canonical path: what makes the person's
    /// answer needless there says nothing of another folder.
    AnywhereBut(PathBuf),
}

impl FolderHold {
    pub(crate) fn holds(&self, folder: &str) -> bool {
        match self {
            Self::Nowhere => false,
            Self::Anywhere => true,
            Self::AnywhereBut(except) => except != Path::new(folder),
        }
    }

    /// The records name the root of the checkout an earlier try ran in. A
    /// conversation that goes on in a subfolder ran, and may ask, there.
    pub(crate) fn started_in(self, folder: Option<&str>) -> Self {
        match (self, folder) {
            (Self::AnywhereBut(_), Some(folder)) => Self::AnywhereBut(folder.into()),
            (hold, _) => hold,
        }
    }
}

/// What a start does in a folder its provider doesn't trust.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum UntrustedFolder {
    /// Waits for the person's answer, where an app can ask them.
    Ask,
    /// The start already decided whether to keep a note, or its held
    /// folder question is being answered. A direct apply cannot say this.
    AskFromStart,
    /// The same, where whoever makes the start has looked already.
    Decided(FolderHold),
    /// Launches, and the provider asks in its own dialog.
    Launch,
}

impl FolderQuestions {
    pub(crate) fn changes(&self) -> &AgentChangeTopic {
        &self.changes
    }

    /// For as long as an app follows that takes a delegated worker's question
    /// ([`ANSWERS_DELEGATED`]).
    pub(crate) fn answering_here(&self) -> Arc<()> {
        Arc::clone(&self.here)
    }

    fn answered_here(&self) -> bool {
        self.changes.followed() && Arc::strong_count(&self.here) > 1
    }

    /// Whether a new start would wait for the person's answer in a folder its
    /// provider doesn't trust.
    pub(crate) async fn asks(
        &self,
        state: &ServiceState,
        request: &AgentSpawnPreviewIntentV1,
    ) -> bool {
        self.changes.followed()
            && matters(
                state,
                &request.provider_id,
                &request.execution_profile,
                &request.worktree,
            )
            .await
    }

    /// Where this start waits if its folder isn't trusted: an app can ask the
    /// person now, or it waits already, and their answer can be written. One
    /// whose provider may run already goes on with it instead, in the folder
    /// that try was recorded in.
    pub(crate) async fn hold(
        &self,
        state: &ServiceState,
        receipt: &AgentSpawnJournalReceiptV1,
    ) -> Result<FolderHold, String> {
        let request = &receipt.plan.request;
        let asks = (self.changes.followed() || held(state, &receipt.operation_id).await?.is_some())
            && matters(
                state,
                &request.provider_id,
                &request.execution_profile,
                &request.worktree,
            )
            .await;
        if !asks {
            return Ok(FolderHold::Nowhere);
        }
        let tried = matches!(
            receipt.recovery,
            AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { .. }
                | AgentSpawnRecoveryDirectiveV1::RetryRequired { .. }
        );
        if tried && !waits(receipt) && !left_nothing(state, receipt).await {
            let same = tried_folder(state, receipt).await?;
            return Ok(same.map_or(FolderHold::Anywhere, FolderHold::AnywhereBut));
        }
        Ok(FolderHold::Anywhere)
    }
}

/// Whether the provider looks at its trust in the folder, and an answer can be
/// written for it. For a cloud start, the others still run their command in the
/// folder and stop at their question; Codex only sends the task.
async fn matters(
    state: &ServiceState,
    provider: &ProviderIdV1,
    profile: &AgentExecutionProfileV1,
    worktree: &AgentSpawnWorktreePolicyV1,
) -> bool {
    let cloud = matches!(worktree, AgentSpawnWorktreePolicyV1::Cloud { .. });
    (!cloud || provider.as_str() != "codex")
        && state
            .credential_profiles
            .takes_folder_trust(provider, profile)
            .await
}

/// The folder an earlier try of this start was recorded in before it launched,
/// if it was with the same provider and account. A terminal's launch is found by
/// its Run, whose plan keeps both. The path is read as it was recorded: a link
/// put in its place since leads somewhere else.
async fn tried_folder(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<Option<PathBuf>, String> {
    let plan = &receipt.plan;
    let agent = state.store.agent(&plan.agent_id).await;
    let agent = agent.map_err(store_error)?;
    if agent.is_none_or(|agent| agent.provider_id != plan.request.provider_id) {
        return Ok(None);
    }
    let chat = state
        .store
        .agent_interaction_for_agent(&plan.agent_id)
        .await;
    if chat.map_err(store_error)?.is_some_and(|chat| {
        chat.provider_id != plan.request.provider_id
            || chat.execution_profile != plan.request.execution_profile
    }) {
        return Ok(None);
    }
    let workspace = state.store.workspace(&plan.workspace_id).await;
    Ok(workspace
        .map_err(store_error)?
        .map(|workspace| workspace.root_path.into()))
}

/// The folder as the person has to see it, and as the provider records it.
pub(crate) fn whole_path(folder: &str) -> Option<String> {
    let folder = dunce::canonicalize(folder).ok()?;
    folder.to_str().map(str::to_string)
}

/// The receipt's own sentence, which has to be one line of at most 1 KiB. A
/// folder that doesn't fit is left to the question, which names it whole.
pub(crate) fn waiting_detail(folder: &str) -> Option<String> {
    let breaks =
        |character: char| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}');
    let detail = format!("waiting for the person to answer in Dure whether to trust {folder}");
    (detail.len() <= 1024 && !detail.contains(breaks)).then_some(detail)
}

/// Whether this start waits for the person's answer now.
pub(crate) fn waits(receipt: &AgentSpawnJournalReceiptV1) -> bool {
    receipt.state == AgentSpawnJournalStateV1::RetryRequired
        && receipt.failure_code() == Some(WAITING)
}

pub(crate) async fn held(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<HeldAgentStartV1>, String> {
    let held = state.store.held_agent_starts().await.map_err(store_error)?;
    Ok(held
        .into_iter()
        .find(|start| start.operation_id == *operation_id))
}

/// Where a start stands with the person's answer, for whoever made it and
/// looks again later.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Standing {
    /// Nothing is asked about it, or no longer.
    Settled,
    /// It waits for the answer, or goes on with it right now.
    Undecided,
    /// Going on broke off. Its question stands.
    BrokeOff,
}

pub(crate) async fn standing(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<(Standing, AgentSpawnJournalReceiptV1), String> {
    // Read in this order, a start that ends meanwhile is read as ended.
    let held = held(state, operation_id).await?.is_some();
    let receipt = state.store.agent_spawn_receipt(operation_id).await;
    let receipt = receipt
        .map_err(store_error)?
        .ok_or_else(|| "agent_spawn_operation_not_found".to_string())?;
    let going_on = || {
        let agent = &receipt.plan.agent_id;
        state.agent_operations.try_acquire(agent).is_none()
    };
    let standing = match held {
        _ if waits(&receipt) => Standing::Undecided,
        false => Standing::Settled,
        true if going_on() => Standing::Undecided,
        true => Standing::BrokeOff,
    };
    Ok((standing, receipt))
}

/// Tells the apps of a start that waits, and forgets the prompt of one that is
/// over here.
pub(crate) async fn settle_held(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), String> {
    let changed = if over(receipt) {
        let released = forget(state, &receipt.operation_id).await?;
        if released {
            state
                .agent_unfinished
                .claims_changed(Some(&receipt.plan.agent_id));
        }
        released
    } else {
        held(state, &receipt.operation_id).await?.is_some()
    };
    if changed {
        state
            .folder_questions
            .changes
            .announce(&receipt.plan.agent_id);
    }
    Ok(())
}

async fn forget(state: &ServiceState, operation_id: &OperationIdV1) -> Result<bool, String> {
    let forgotten = state.store.release_agent_start(operation_id).await;
    // Left behind, it vouches for a start that is over.
    let _ = state
        .folder_questions
        .folders
        .forget(&state.home, operation_id);
    forgotten.map_err(store_error)
}

/// At the backend's start: forgets the prompt of every start that ended, or
/// whose record is gone, while no backend ran to do it.
pub(crate) async fn forget_ended(state: &ServiceState) -> Result<(), String> {
    for start in state.store.held_agent_starts().await.map_err(store_error)? {
        match Waiting::of(&start.operation_id) {
            Waiting::Start => {}
            Waiting::Delegation(delegation) => {
                delegated::forget_ended(state, &delegation).await?;
                continue;
            }
            Waiting::Move(agent) => {
                moves::forget_ended(state, &agent).await;
                continue;
            }
            Waiting::Unknown => continue,
        }
        let receipt = state.store.agent_spawn_receipt(&start.operation_id).await;
        match receipt.map_err(store_error)? {
            Some(receipt) => settle_held(state, &receipt).await?,
            None => drop(forget(state, &start.operation_id).await?),
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
}

/// Tells the apps of a start that broke off before its journal said how: its
/// question still stands.
pub(crate) async fn broke_off(state: &ServiceState, operation_id: &OperationIdV1) {
    if let Ok(Some(_)) = held(state, operation_id).await {
        if let Ok(Some(receipt)) = state.store.agent_spawn_receipt(operation_id).await {
            state
                .folder_questions
                .changes
                .announce(&receipt.plan.agent_id);
        }
    }
}

/// Every start that waits, oldest first, with what the person needs to answer
/// it. One stays here until it is over, also when going on broke off or this
/// backend stopped meanwhile. The prompt is never told.
pub(crate) async fn list(state: &ServiceState, body: &Value) -> Result<Value, String> {
    let body: ListBody = serde_json::from_value(body.clone())
        .map_err(|_| "agent_spawn_request_invalid".to_string())?;
    if body.schema_version != 1 {
        return Err("agent_spawn_request_invalid".into());
    }
    let mut questions = Vec::new();
    for start in state.store.held_agent_starts().await.map_err(store_error)? {
        match Waiting::of(&start.operation_id) {
            Waiting::Start => {}
            Waiting::Delegation(delegation) => {
                questions.extend(delegated::question(state, &delegation, &start).await?);
                continue;
            }
            Waiting::Move(agent) => {
                questions.extend(moves::question(state, &agent, &start).await?);
                continue;
            }
            Waiting::Unknown => continue,
        }
        let receipt = state
            .store
            .agent_spawn_receipt(&start.operation_id)
            .await
            .map_err(store_error)?;
        let Some(receipt) = receipt else {
            forget(state, &start.operation_id).await?;
            continue;
        };
        if !waits(&receipt) {
            let agent = &receipt.plan.agent_id;
            let going_on = state.agent_operations.try_acquire(agent).is_none();
            // The backend stopped between the start's end and forgetting it.
            if !going_on && over(&receipt) {
                settle_held(state, &receipt).await?;
            }
            if going_on || over(&receipt) {
                continue;
            }
        }
        let request = &receipt.plan.request;
        let account = account(state, &receipt, &start.folder).await;
        let schedule = crate::schedule_runtime::asking_schedule(state, &start.operation_id).await?;
        questions.push(json!({
            "operationId": start.operation_id,
            "folder": start.folder,
            "providerId": request.provider_id,
            // The account's folder in the Dure home. None is the person's own
            // login, whose answer reaches every Codex account.
            "account": account.as_ref().ok(),
            "accountGone": account.is_err(),
            "agentId": receipt.plan.agent_id,
            "agentName": request.agent_name,
            // Who asked for this start: an Agent or its Session, or nobody
            // where the person did.
            "parent": parent(state, &receipt.plan.agent_id).await,
            // The schedule whose run this is: Don't trust pauses it.
            "schedule": schedule.map(|schedule| json!({
                "scheduleId": schedule.schedule_id,
                "name": schedule.name,
            })),
            "askedAtMs": start.held_at_ms,
        }));
    }
    Ok(json!({ "schemaVersion": 1, "questions": questions }))
}

/// The account the answer for `folder` counts for, or none for the person's own
/// login, as the launch looks it up. A start whose account is gone, or signed in
/// anew, can't launch any more: the person can only end it.
async fn account(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    folder: &str,
) -> Result<Option<String>, AccountGone> {
    let request = &receipt.plan.request;
    let profile = state
        .credential_profiles
        .resolve(&request.provider_id, &request.execution_profile)
        .await
        .map_err(|_| AccountGone)?;
    let Some(profile) = profile else {
        return Ok(None);
    };
    let name = profile
        .directory()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(AccountGone)?;
    Ok(state
        .credential_profiles
        .folder_trust_account(
            &request.provider_id,
            &request.execution_profile,
            name,
            folder,
        )
        .await)
}

struct AccountGone;

/// What the person is asked about a start, as far as their answer goes.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Asked {
    pub(crate) folder: String,
    pub(crate) provider: String,
    pub(crate) account: Option<String>,
}

/// The Agent whose start or move `operation_id` keeps waiting, if it is one that
/// an answer from another computer reaches.
pub(crate) async fn asked_agent(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<AgentIdV1>, String> {
    if let Waiting::Move(agent) = Waiting::of(operation_id) {
        return Ok(Some(agent));
    }
    let receipt = state.store.agent_spawn_receipt(operation_id).await;
    Ok(receipt
        .map_err(store_error)?
        .map(|receipt| receipt.plan.agent_id))
}

/// The question that `operation_id` keeps waiting, if Trust can answer it now.
/// The Agent's lock is the caller's.
pub(crate) async fn asked(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<Asked>, String> {
    if let Waiting::Move(_) = Waiting::of(operation_id) {
        return moves::asked(state, operation_id).await;
    }
    let receipt = state.store.agent_spawn_receipt(operation_id).await;
    match receipt.map_err(store_error)? {
        Some(receipt) => asked_start(state, &receipt).await,
        None => Ok(None),
    }
}

async fn asked_start(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<Option<Asked>, String> {
    let Some(start) = held(state, &receipt.operation_id).await? else {
        return Ok(None);
    };
    if over(receipt) {
        return Ok(None);
    }
    let account = account(state, receipt, &start.folder).await;
    Ok(account.ok().map(|account| Asked {
        folder: start.folder,
        provider: receipt.plan.request.provider_id.as_str().into(),
        account,
    }))
}

/// Whether the question is over: the Agent runs, the start ended, or it failed
/// for a reason it records, as any start can.
fn over(receipt: &AgentSpawnJournalReceiptV1) -> bool {
    match receipt.recovery {
        AgentSpawnRecoveryDirectiveV1::None
        | AgentSpawnRecoveryDirectiveV1::Finish
        | AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { .. } => true,
        AgentSpawnRecoveryDirectiveV1::RetryRequired { .. } => !waits(receipt),
        AgentSpawnRecoveryDirectiveV1::Continue { .. }
        | AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { .. } => false,
    }
}

async fn parent(state: &ServiceState, agent_id: &AgentIdV1) -> Option<Value> {
    let read = run_parents(&state.store, [agent_id.clone()]).await.ok()?;
    read.parents.first().map(|(_, parent)| parent.to_json())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SettleBody {
    schema_version: u16,
    operation_id: OperationIdV1,
    outcome: Outcome,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    /// Reads the provider's record again and starts the Agent if it trusts the
    /// folder now. Otherwise the start goes on waiting.
    GoOn,
    /// Ends this one start, and pauses the schedule whose run it is. The same
    /// start made again asks again.
    End,
}

pub(crate) async fn settle(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: SettleBody = serde_json::from_value(body.clone())
        .map_err(|_| "agent_spawn_request_invalid".to_string())?;
    if body.schema_version != 1 {
        return Err("agent_spawn_request_invalid".into());
    }
    let start = held(state, &body.operation_id)
        .await?
        .ok_or_else(|| "agent_spawn_operation_not_found".to_string())?;
    match Waiting::of(&body.operation_id) {
        Waiting::Start => {}
        Waiting::Delegation(delegation) => {
            return delegated::settle(state, &delegation, body.outcome).await;
        }
        Waiting::Move(agent) => {
            return moves::settle(state, &agent, body.outcome).await;
        }
        Waiting::Unknown => return Err("agent_spawn_operation_not_found".into()),
    }
    let receipt = state
        .store
        .agent_spawn_receipt(&body.operation_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| "agent_spawn_operation_not_found".to_string())?;
    if body.outcome == Outcome::End {
        // One whose account is gone was not asked about its folder.
        let request = &receipt.plan.request;
        let account = state
            .credential_profiles
            .resolve(&request.provider_id, &request.execution_profile);
        let reason = match account.await {
            Ok(_) => DECLINED,
            Err(_) => crate::agent_spawn_discard::DISCARDED,
        };
        let ended = discard_as(state, authority, &body.operation_id, reason).await?;
        crate::schedule_runtime::record_ended(state, &body.operation_id).await;
        // The apps read the schedule again, which may be paused now.
        let agent = &receipt.plan.agent_id;
        state.folder_questions.changes.announce(agent);
        return Ok(ended);
    }
    let checked = crate::cloud_task::Checked::after_wait(state, &receipt);
    let apply = agent_spawn_apply::AgentSpawnApplyBody {
        schema_version: 1,
        operation_id: receipt.operation_id,
        plan_token: receipt.plan.plan_token,
        expected_last_sequence: receipt.last_sequence,
        prompt: start.prompt,
    };
    // The person's answer starts it, whoever planned it. The start repeats the
    // launch that waited, so `dure runs show` has no line for it (#3249).
    let cause = dure_app::AgentStartCauseV1::Request;
    crate::apply_agent_spawn_in(
        state,
        authority,
        apply,
        UntrustedFolder::AskFromStart,
        cause,
        Attendance::Recorded,
        checked,
    )
    .await
}
