//! The person's question whether to trust the folder a start waits on (#3460).
//!
//! A start in a folder its provider doesn't trust waits here instead of
//! stopping at the provider's own dialog. Nothing in this backend trusts a
//! folder: the person's own app writes the provider's record, and going on
//! reads that record again. So whoever asks this backend to go on, an Agent
//! included, gets no further than the person's answer.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use dure_app::{
    AgentIdV1, AgentSpawnJournalEventBodyV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, AgentSpawnRecoveryDirectiveV1, AgentSpawnTerminalOutcomeV1,
    HeldAgentStartV1, OperationIdV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_change_feed::AgentChangeTopic;
use crate::agent_spawn_parents::run_parents;
use crate::agent_spawn_support::store_error;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState, agent_spawn_apply};

pub(crate) const LIST: &str = "agent_spawn.folder_questions";
pub(crate) const SETTLE: &str = "agent_spawn.folder_question.settle";
pub(crate) const SUBSCRIBE: &str = "agent_spawn.folder_questions.changes.subscribe";
/// Why a start that waits hasn't launched.
pub(crate) const WAITING: &str = "agent_spawn_waiting_for_folder_trust";
/// Why a start ended when the person answered Don't trust.
pub(crate) const DECLINED: &str = "agent_spawn_folder_not_trusted";

/// The questions' feed, and whether an app that shows them has listened to it
/// since this backend started. Until then a start launches as before: on a
/// computer with no such app nobody could answer.
pub(crate) struct FolderQuestions {
    shown: AtomicBool,
    changes: AgentChangeTopic,
}

impl Default for FolderQuestions {
    fn default() -> Self {
        Self {
            shown: AtomicBool::new(false),
            changes: AgentChangeTopic::new(
                "agent_spawn.folder_questions.changes",
                "agent_spawn_folder_questions_changes_request_invalid",
                "agent_spawn_folder_questions_changes_closed",
            ),
        }
    }
}

/// What a start does in a folder its provider doesn't trust.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UntrustedFolder {
    /// Waits for the person's answer, where an app can ask them.
    Ask,
    /// Launches, and the provider asks in its own dialog.
    Launch,
}

impl FolderQuestions {
    /// The feed for an app that shows these questions from now on.
    pub(crate) fn shown(&self) -> &AgentChangeTopic {
        self.shown.store(true, Ordering::Release);
        &self.changes
    }

    /// Whether `operation_id` waits if its folder isn't trusted. One that waits
    /// already goes on waiting, also after a restart of this backend.
    pub(crate) async fn hold(
        &self,
        state: &ServiceState,
        operation_id: &OperationIdV1,
    ) -> Result<bool, String> {
        if self.shown.load(Ordering::Acquire) {
            return Ok(true);
        }
        Ok(held(state, operation_id).await?.is_some())
    }
}

/// The folder as the person has to see it, and as the provider records it.
pub(crate) fn whole_path(folder: &str) -> Option<String> {
    let folder = Path::new(folder).canonicalize().ok()?;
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

async fn held(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<HeldAgentStartV1>, String> {
    let held = state.store.held_agent_starts().await.map_err(store_error)?;
    Ok(held
        .into_iter()
        .find(|start| start.operation_id == *operation_id))
}

/// Tells the apps of a start that waits, and forgets the prompt of one that
/// waits no longer.
pub(crate) async fn settle_held(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), String> {
    let changed = waits(receipt)
        || state
            .store
            .release_agent_start(&receipt.operation_id)
            .await
            .map_err(store_error)?;
    if changed {
        state
            .folder_questions
            .changes
            .announce(&receipt.plan.agent_id);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
}

/// Every question that waits, oldest first, with what the person needs to
/// answer it. The prompt stays here.
pub(crate) async fn list(state: &ServiceState, body: &Value) -> Result<Value, String> {
    let body: ListBody = serde_json::from_value(body.clone())
        .map_err(|_| "agent_spawn_folder_questions_invalid".to_string())?;
    if body.schema_version != 1 {
        return Err("agent_spawn_folder_questions_invalid".into());
    }
    let mut questions = Vec::new();
    for start in state.store.held_agent_starts().await.map_err(store_error)? {
        let receipt = state
            .store
            .agent_spawn_receipt(&start.operation_id)
            .await
            .map_err(store_error)?;
        let Some(receipt) = receipt else {
            continue;
        };
        if !waits(&receipt) {
            // The backend stopped between the start's end and forgetting it. A
            // start still under way keeps its prompt.
            if receipt.recovery == AgentSpawnRecoveryDirectiveV1::None {
                settle_held(state, &receipt).await?;
            }
            continue;
        }
        let request = &receipt.plan.request;
        // One whose account is gone can't start any more, and nobody could
        // say whom the folder would be trusted for.
        let Ok(profile) = state
            .credential_profiles
            .resolve_bound(&request.provider_id, &request.execution_profile)
            .await
        else {
            continue;
        };
        let account = profile
            .as_ref()
            .and_then(|profile| profile.directory().file_name()?.to_str());
        questions.push(json!({
            "operationId": start.operation_id,
            "folder": start.folder,
            "providerId": request.provider_id,
            // The account's folder in the Dure home; none is the person's own
            // login.
            "account": account,
            "agentId": receipt.plan.agent_id,
            "agentName": request.agent_name,
            // Who asked for this start: an Agent or its Session, or nobody
            // where the person did.
            "parent": parent(state, &receipt.plan.agent_id).await,
            "askedAtMs": start.held_at_ms,
        }));
    }
    Ok(json!({ "schemaVersion": 1, "questions": questions }))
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
    /// Ends this one start. The same start made again asks again.
    End,
}

pub(crate) async fn settle(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: SettleBody = serde_json::from_value(body.clone())
        .map_err(|_| "agent_spawn_folder_question_invalid".to_string())?;
    if body.schema_version != 1 {
        return Err("agent_spawn_folder_question_invalid".into());
    }
    let start = held(state, &body.operation_id)
        .await?
        .ok_or_else(|| "agent_spawn_folder_question_gone".to_string())?;
    let receipt = waiting_receipt(state, &body.operation_id).await?;
    if body.outcome == Outcome::GoOn {
        let apply = agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: 1,
            operation_id: receipt.operation_id.clone(),
            plan_token: receipt.plan.plan_token.clone(),
            expected_last_sequence: receipt.last_sequence,
            prompt: start.prompt,
        };
        return crate::apply_agent_spawn_in(state, authority, apply, UntrustedFolder::Ask).await;
    }
    let _agent = state
        .agent_operations
        .acquire_all(vec![receipt.plan.agent_id.clone()])
        .await;
    // It may have gone on while this waited for the Agent.
    let receipt = waiting_receipt(state, &body.operation_id).await?;
    let ended = agent_spawn_apply::append(
        &state.store,
        &receipt,
        AgentSpawnJournalEventBodyV1::Terminated {
            outcome: AgentSpawnTerminalOutcomeV1::Failed,
            error_code: DECLINED.into(),
        },
    )
    .await?;
    settle_held(state, &ended).await?;
    Ok(json!({ "schemaVersion": 1, "receipt": ended }))
}

async fn waiting_receipt(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    state
        .store
        .agent_spawn_receipt(operation_id)
        .await
        .map_err(store_error)?
        .filter(waits)
        .ok_or_else(|| "agent_spawn_folder_question_gone".to_string())
}
