//! A move to another provider (#2857) whose target doesn't trust the Agent's
//! folder waits for the same question as any start (#3460), and stops nothing
//! meanwhile. Its row among the starts that wait goes by its Agent, which has
//! one such question at a time, and keeps the request in the place of a prompt.
//! Trust given to the provider the Agent runs on says nothing for the other.

use std::path::{Path, PathBuf};

use dure_app::{
    AgentIdV1, AgentRecoveryStore as _, AgentRuntimeSelectionV1, AgentRuntimeTransitionStore as _,
    DomainStore as _, HeldAgentStartV1, OperationIdV1, ProviderIdV1,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Asked, Outcome, WAITING, forget, held, whole_path};
use crate::agent_runtime_transition_apply::{self, AgentRuntimeTransitionApplyBodyV1};
use crate::agent_spawn_support::store_error;
use crate::asked_folders::{AskedFolder, MadeWorktree};
use crate::owner_write_access::SystemAccounts;
use crate::{BackendDispatchError, ServiceState, now_ms};

const PREFIX: &str = "move-";

/// The Agent whose move the row `operation_id` keeps, if it is one.
pub(super) fn agent_of(operation_id: &OperationIdV1) -> Option<AgentIdV1> {
    AgentIdV1::new(operation_id.as_str().strip_prefix(PREFIX)?).ok()
}

fn row_of(agent_id: &AgentIdV1) -> Result<OperationIdV1, String> {
    OperationIdV1::new(format!("{PREFIX}{agent_id}")).map_err(|error| error.to_string())
}

/// The request that waits, as it is made again once the folder is trusted.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WaitingMove {
    key: String,
    body: AgentRuntimeTransitionApplyBodyV1,
    /// The attempt of recovery that made it, which it doesn't outlive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt: Option<String>,
}

impl WaitingMove {
    /// None for a row of a later Dure.
    fn of(row: &HeldAgentStartV1) -> Option<Self> {
        serde_json::from_str(row.prompt.as_deref()?).ok()
    }

    fn provider(&self) -> Option<&ProviderIdV1> {
        self.body.target_provider_id.as_ref()
    }

    /// Whether the Agent still stands where it was asked to move from.
    async fn stands(&self, state: &ServiceState) -> Result<bool, String> {
        let selection = state
            .store
            .agent_runtime_selection(&self.body.agent_id)
            .await
            .map_err(store_error)?;
        let same = selection.is_some_and(|selection| {
            self.body
                .provider_move_from(&selection.provider_id)
                .is_some()
                && self
                    .body
                    .expected_source_revision
                    .is_none_or(|revision| revision == selection.revision)
        });
        Ok(same
            && match &self.attempt {
                Some(attempt) => {
                    crate::agent_recovery::move_still_wanted(state, &self.body.agent_id, attempt)
                        .await?
                }
                None => true,
            })
    }
}

/// Lets a move go on where its target trusts the Agent's folder, and otherwise
/// keeps it as a question and refuses it. The caller holds the Agent's lock and
/// has stopped nothing.
pub(crate) async fn admit(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    provider: &ProviderIdV1,
    key: &str,
    body: &AgentRuntimeTransitionApplyBodyV1,
) -> Result<(), BackendDispatchError> {
    let Some(login) = &body.target_execution_profile else {
        return Err("agent_runtime_transition_request_invalid".into());
    };
    let (_, workspace) = agent_runtime_transition_apply::runtime_workspace(state, source)
        .await
        .map_err(String::from)?;
    let name = dure_app::provider_display_name(provider.as_str());
    let profiles = &state.credential_profiles;
    let unread = || {
        BackendDispatchError::from("agent_runtime_transition_request_invalid").with_message(
            &format!(
                "Dure can't read whether {name} trusts this agent's folder. Nothing was stopped or \
             changed."
            ),
        )
    };
    let own = workspace.to_str().and_then(whole_path).ok_or_else(unread)?;
    let _ = profiles
        .carry_account_trust(provider, login, &workspace)
        .await;
    if profiles
        .workspace_trusted(provider, login, &workspace)
        .await
        .map_err(|_| unread())?
    {
        settled(state, &source.agent_id).await?;
        return Ok(());
    }
    if !profiles.takes_folder_trust(provider, login).await {
        return Err(unread());
    }
    // As for a new start, trust in the repository covers its worktrees.
    let project = dure_git_checkout::linked_worktree_repository(Path::new(&own));
    let repository = project.and_then(|project| {
        let own = Path::new(&own);
        let repository = profiles.repository_to_trust(provider, &project, own, &SystemAccounts)?;
        let worktree = MadeWorktree {
            project,
            path: own.into(),
        };
        Some((repository.to_str()?.to_owned(), worktree))
    });
    let (folder, worktree) = match repository {
        Some((repository, worktree)) => (repository, Some(worktree)),
        None => (own, None),
    };
    let attempt = state
        .store
        .agent_recovery_attempts(&source.agent_id)
        .await
        .map_err(store_error)?
        .into_iter()
        .find(|attempt| attempt.runtime_attempt_id() == key)
        .map(|attempt| attempt.attempt_id().to_owned());
    let waiting = WaitingMove {
        key: key.to_owned(),
        body: body.clone(),
        attempt,
    };
    keep(state, &source.agent_id, &waiting, folder.clone(), worktree).await?;
    Err(BackendDispatchError::retry_same(
        WAITING,
        &format!(
            "{name} doesn't trust {folder} yet. Dure asks you about it; once you trust it there, \
             the agent goes on with {name}. Nothing was stopped or changed."
        ),
    ))
}

async fn keep(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    waiting: &WaitingMove,
    folder: String,
    worktree: Option<MadeWorktree>,
) -> Result<(), String> {
    let row = row_of(agent_id)?;
    // Recovery, which goes through the accounts it may use, asks about the
    // first, and never in place of what the person asked for.
    if waiting.attempt.is_some()
        && let Some(asked) = held(state, &row).await?.as_ref().and_then(WaitingMove::of)
        && (asked.attempt.is_none() || asked.attempt == waiting.attempt)
        && asked.stands(state).await?
    {
        return Ok(());
    }
    if let Some(asked) = AskedFolder::read(Path::new(&folder), worktree, &SystemAccounts) {
        let folders = &state.folder_questions.folders;
        folders.keep(&state.home, &row, asked)?;
    }
    state
        .store
        .hold_agent_start(&HeldAgentStartV1 {
            operation_id: row,
            folder,
            prompt: Some(serde_json::to_string(waiting).map_err(|error| error.to_string())?),
            held_at_ms: now_ms().map_err(|_| "backend_clock_invalid".to_string())?,
        })
        .await
        .map_err(store_error)?;
    state.folder_questions.changes().announce(agent_id);
    Ok(())
}

/// Forgets the question of an Agent that has moved, or won't.
pub(super) async fn settled(state: &ServiceState, agent_id: &AgentIdV1) -> Result<(), String> {
    if forget(state, &row_of(agent_id)?).await? {
        state.folder_questions.changes().announce(agent_id);
    }
    Ok(())
}

/// The same for one that got there while no backend ran to forget it.
pub(super) async fn forget_ended(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    row: &HeldAgentStartV1,
) -> Result<(), String> {
    match WaitingMove::of(row) {
        Some(waiting) if !waiting.stands(state).await? => settled(state, agent_id).await,
        _ => Ok(()),
    }
}

/// The question as the person needs it. None while the move goes on.
pub(super) async fn question(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    row: &HeldAgentStartV1,
) -> Result<Option<Value>, String> {
    let Some(_idle) = state.agent_operations.try_acquire(agent_id) else {
        return Ok(None);
    };
    let Some(waiting) = WaitingMove::of(row) else {
        return Ok(None);
    };
    // A Host that can't answer now leaves the question as it was.
    if !waiting.stands(state).await.unwrap_or(true) {
        settled(state, agent_id).await?;
        return Ok(None);
    }
    let Some(agent) = state.store.agent(agent_id).await.map_err(store_error)? else {
        settled(state, agent_id).await?;
        return Ok(None);
    };
    // Without its account there is no move left to ask about.
    let Ok(account) = account(state, &waiting).await else {
        return Ok(None);
    };
    Ok(Some(json!({
        "operationId": row.operation_id,
        "folder": row.folder,
        "providerId": waiting.provider(),
        "account": account,
        "accountGone": false,
        "agentId": agent_id,
        "agentName": agent.display_name,
        "parent": null,
        "schedule": null,
        // The Agent runs already: only its move waits for the answer.
        "moves": true,
        "askedAtMs": row.held_at_ms,
    })))
}

/// The target account's folder, or none for the person's own login.
async fn account(state: &ServiceState, waiting: &WaitingMove) -> Result<Option<String>, ()> {
    let provider = waiting.provider().ok_or(())?;
    let login = waiting.body.target_execution_profile.as_ref().ok_or(())?;
    let profile = state
        .credential_profiles
        .resolve(provider, login)
        .await
        .map_err(|_| ())?;
    let Some(directory) = profile.map(|profile| PathBuf::from(profile.directory())) else {
        return Ok(None);
    };
    let name = directory.file_name().and_then(|name| name.to_str());
    name.map(|name| Some(name.to_owned())).ok_or(())
}

/// What the person is asked, if Trust can answer it now. The Agent's lock is
/// the caller's.
pub(super) async fn asked(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<Option<Asked>, String> {
    let Some(row) = held(state, operation_id).await? else {
        return Ok(None);
    };
    let Some(waiting) = WaitingMove::of(&row) else {
        return Ok(None);
    };
    if !waiting.stands(state).await? {
        return Ok(None);
    }
    let Some(provider) = waiting.provider() else {
        return Ok(None);
    };
    Ok(account(state, &waiting).await.ok().map(|account| Asked {
        folder: row.folder.clone(),
        provider: provider.as_str().into(),
        account,
    }))
}

/// Makes the request again, which looks at the trust anew, or forgets it.
/// Either way the Agent goes on where it is until the move stops it.
pub(super) async fn settle(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    row: &HeldAgentStartV1,
    outcome: Outcome,
) -> Result<Value, BackendDispatchError> {
    let answer = |status: &str| json!({ "schemaVersion": 1, "receipt": { "status": status } });
    let Some(waiting) = WaitingMove::of(row) else {
        return Err("agent_spawn_operation_not_found".into());
    };
    if outcome == Outcome::End {
        settled(state, agent_id).await?;
        return Ok(answer("ended"));
    }
    if !waiting.stands(state).await? {
        settled(state, agent_id).await?;
        return Err("agent_spawn_operation_not_found".into());
    }
    // A key of its own: the one of recovery names its attempt's own move.
    let key = format!("trusted-{}", waiting.key);
    let moved = Box::pin(agent_runtime_transition_apply::apply(
        state,
        &key,
        waiting.body,
    ))
    .await;
    match moved {
        // In the words the app and the phones have for work that goes on.
        Ok(_) => Ok(answer("completed")),
        // As the app reads it of any start that still waits.
        Err(error) if error.code == WAITING => Ok(answer("starting")),
        Err(error) => {
            // The person sees why on the agent, and can ask for the move again.
            settled(state, agent_id).await?;
            Err(error)
        }
    }
}
