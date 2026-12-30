//! A move to another provider (#2857) whose target doesn't trust the Agent's
//! folder waits for the same question as any start (#3460), and stops nothing
//! meanwhile. Its row among the starts that wait goes by its Agent, which has
//! one such question at a time, and keeps the request in the place of a prompt.
//! Trust given to the provider the Agent runs on says nothing for the other.

use std::path::{Path, PathBuf};

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentRecoveryStore as _, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSelectionV1, AgentRuntimeSourceStopPolicyV1, AgentRuntimeTransitionStore as _,
    DomainStore as _, HeldAgentStartV1, OperationIdV1, ProviderCredentialProfileStore as _,
    ProviderIdV1, ProviderRecoveryAccountV1,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Asked, Outcome, WAITING, forget, held, whole_path};
use crate::agent_conversation_outcome as outcome;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::agent_runtime_transition_apply::{self, AgentRuntimeTransitionApplyBodyV1, AskedV1};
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
    operation_id: OperationIdV1,
    body: AgentRuntimeTransitionApplyBodyV1,
    /// Whether the Agent had ended, keeping its conversation, when its person
    /// asked. One that ended since stays ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ended: bool,
    /// Its person asked for it once the Agent rests. The question alone keeps
    /// the move until it is answered; the change that waits keeps it then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait: Option<AskedV1>,
    /// Recovery made it, for a stop that it doesn't outlive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<Recovery>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Recovery {
    attempt: String,
    target: ProviderRecoveryAccountV1,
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
        if !same {
            return Ok(false);
        }
        let agent_id = &self.body.agent_id;
        // Without its account there is no move left to ask about.
        if registered(state, self).await?.is_none() {
            return Ok(false);
        }
        let observed = read_locked(state, agent_id).await?;
        if observed.is_removed() || ended(state, agent_id, observed).await? != self.ended {
            return Ok(false);
        }
        let Some(Recovery { attempt, target }) = &self.recovery else {
            return Ok(true);
        };
        let wanted = crate::agent_recovery::move_still_wanted(state, agent_id, attempt, target);
        Ok(Box::pin(wanted).await?)
    }
}

/// Whether the Agent was ended, or its program exited by itself.
async fn ended(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed: AgentRuntimeObservedV1,
) -> Result<bool, String> {
    let authority = match observed {
        AgentRuntimeObservedV1::Stable { authority, .. } => *authority,
        observed => return Ok(observed.is_stopped()),
    };
    if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = authority {
        let page = outcome::read_tail(&state.store, &binding, outcome::OUTCOME_TAIL_ROWS);
        let page = page.await.map_err(store_error)?;
        return Ok(page.is_some_and(|page| {
            // One that ended while no backend ran rests as it did before.
            let outcome = outcome::ConversationOutcome::from_page(&page);
            outcome.provider_exit.is_some() && !outcome.left_ended
        }));
    }
    // A Host that can't answer says nothing of its program.
    let terminal = Box::pin(crate::agent_recovery::stable_native(state, agent_id)).await?;
    let Some((_, authority, inspection)) = terminal else {
        return Ok(false);
    };
    if !inspection
        .map_err(|failure| failure.code())?
        .is_exited_exact()
    {
        return Ok(false);
    }
    // Its session may go on in another that no one has recorded yet.
    crate::agent_runtime_native_rehost::request::has_successor(state, &authority)
        .await
        .map(|goes_on| !goes_on)
        .map_err(|error| error.code)
}

/// The folder to ask about, when the target provider doesn't trust the Agent's.
struct Place {
    folder: String,
    worktree: Option<MadeWorktree>,
}

/// None where the target trusts the Agent's folder.
async fn untrusted(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    provider: &ProviderIdV1,
    body: &AgentRuntimeTransitionApplyBodyV1,
) -> Result<Option<Place>, BackendDispatchError> {
    let refused = |why: String| {
        BackendDispatchError::from("agent_runtime_transition_request_invalid")
            .with_message(&format!("{why} The agent stays as it is."))
    };
    let Some(login) = &body.target_execution_profile else {
        return Err("agent_runtime_transition_request_invalid".into());
    };
    let (_, workspace) = agent_runtime_transition_apply::runtime_workspace(state, source)
        .await
        .map_err(String::from)?;
    let name = dure_app::provider_display_name(provider.as_str());
    let unread = || {
        refused(format!(
            "Dure can't read whether {name} trusts this agent's folder."
        ))
    };
    let own = workspace.to_str().and_then(whole_path).ok_or_else(unread)?;
    let profiles = &state.credential_profiles;
    let _ = profiles
        .carry_account_trust(provider, login, &workspace)
        .await;
    if profiles
        .workspace_trusted(provider, login, &workspace)
        .await
        .map_err(|_| unread())?
    {
        return Ok(None);
    }
    if !profiles.takes_folder_trust(provider, login).await {
        return Err(refused(format!(
            "{name} doesn't trust this agent's folder, and Dure can't change {name}'s settings \
             for this account."
        )));
    }
    // As for a new start, trust in the repository covers its worktrees.
    let repository =
        dure_git_checkout::linked_worktree_repository(&workspace).and_then(|project| {
            let path = PathBuf::from(&own);
            let repository =
                profiles.repository_to_trust(provider, &project, &path, &SystemAccounts)?;
            Some(Place {
                folder: repository.to_str()?.to_owned(),
                worktree: Some(MadeWorktree { project, path }),
            })
        });
    Ok(Some(repository.unwrap_or(Place {
        folder: own,
        worktree: None,
    })))
}

/// Who can answer whether a move's target may trust the Agent's folder.
pub(crate) enum Asks<'a> {
    /// The person, about a move asked for now, or for the Agent's rest.
    ThePerson(Option<&'a AskedV1>),
    /// A move that waited applies itself: its person was asked when they chose
    /// it, and may be gone.
    Nobody,
}

/// Lets a move go on where its target trusts the Agent's folder, and otherwise
/// refuses it, and keeps it as a question where someone can answer. The caller
/// holds the Agent's lock and has stopped nothing for it.
pub(crate) async fn admit(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    provider: &ProviderIdV1,
    operation_id: &OperationIdV1,
    body: &AgentRuntimeTransitionApplyBodyV1,
    asks: Asks<'_>,
) -> Result<(), BackendDispatchError> {
    let agent_id = &source.agent_id;
    let Some(place) = untrusted(state, source, provider, body).await? else {
        settled(state, agent_id).await?;
        return Ok(());
    };
    let Asks::ThePerson(wait) = asks else {
        return Err(
            BackendDispatchError::terminal(WAITING).with_message(&format!(
                "{} doesn't trust {} any more. The agent stays as it is.",
                dure_app::provider_display_name(provider.as_str()),
                place.folder
            )),
        );
    };
    let recovery = state
        .store
        .agent_recovery_attempts(agent_id)
        .await
        .map_err(store_error)?
        .into_iter()
        .find(|attempt| {
            attempt
                .runtime_operation_id()
                .is_ok_and(|id| id == *operation_id)
        })
        .and_then(|attempt| {
            Some(Recovery {
                attempt: attempt.attempt_id().to_owned(),
                target: attempt.target()?.clone(),
            })
        });
    let name = dure_app::provider_display_name(provider.as_str());
    let refusal = BackendDispatchError::retry_same(
        WAITING,
        &format!(
            "{name} doesn't trust {} yet. Dure asks you about it: once you trust it there, the \
             agent goes on with {name}. Until then it stays as it is.",
            place.folder
        ),
    )
    // Where it is asked: a phone brings that question into view.
    .with_details(json!({ "operationId": row_of(agent_id)? }));
    // Recovery, which goes through the accounts it may use, asks about the
    // first, and never in place of what the person asked for.
    let asks = match (&recovery, waiting(state, agent_id).await?) {
        (Some(recovery), Some(asked)) => {
            asked
                .recovery
                .as_ref()
                .is_some_and(|asked| asked.attempt != recovery.attempt)
                || !asked.stands(state).await.unwrap_or(true)
        }
        _ => true,
    };
    if asks {
        let mut body = body.clone();
        // Leave to stop the work under way was for the work of that moment.
        if body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Discard {
            body.source_stop_policy = AgentRuntimeSourceStopPolicyV1::Preserve;
        }
        let waiting = WaitingMove {
            operation_id: operation_id.clone(),
            body,
            ended: ended(state, agent_id, read_locked(state, agent_id).await?)
                .await
                .unwrap_or(false),
            wait: wait.cloned(),
            recovery,
        };
        keep(state, agent_id, &waiting, place).await?;
    }
    Err(refusal)
}

/// Whether the Agent's move waits for an answer. The caller holds its lock.
pub(crate) async fn waits(state: &ServiceState, agent_id: &AgentIdV1) -> Result<bool, String> {
    match waiting(state, agent_id).await? {
        Some(waiting) => waiting.stands(state).await,
        None => Ok(false),
    }
}

/// Whether a move its person chose waits for their answer. The choice the
/// Agent keeps is older then, as a later one ends the question. The caller
/// holds its lock.
pub(crate) async fn chosen_by_the_person(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<bool, String> {
    match waiting(state, agent_id).await? {
        Some(waiting) if waiting.recovery.is_none() => waiting.stands(state).await,
        _ => Ok(false),
    }
}

async fn waiting(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<WaitingMove>, String> {
    let row = held(state, &row_of(agent_id)?).await?;
    Ok(row.as_ref().and_then(WaitingMove::of))
}

async fn keep(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    waiting: &WaitingMove,
    Place { folder, worktree }: Place,
) -> Result<(), String> {
    let row = row_of(agent_id)?;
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
pub(crate) async fn settled(state: &ServiceState, agent_id: &AgentIdV1) -> Result<(), String> {
    if forget(state, &row_of(agent_id)?).await? {
        state.folder_questions.changes().announce(agent_id);
    }
    Ok(())
}

/// Forgets a question that asks for nothing any more. One that can't be judged
/// now, as when its Host doesn't answer, stays. The Agent's lock is the
/// caller's.
pub(crate) async fn look_again(state: &ServiceState, agent_id: &AgentIdV1) {
    let Ok(Some(waiting)) = waiting(state, agent_id).await else {
        return;
    };
    if !waiting.stands(state).await.unwrap_or(true) {
        let _ = settled(state, agent_id).await;
    }
}

/// The same for whoever holds no lock. What runs on the Agent now looks itself.
pub(super) async fn forget_ended(state: &ServiceState, agent_id: &AgentIdV1) {
    if let Some(_idle) = state.agent_operations.try_acquire(agent_id) {
        look_again(state, agent_id).await;
    }
}

/// The question as the person needs it. A move that goes on has none.
pub(super) async fn question(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    row: &HeldAgentStartV1,
) -> Result<Option<Value>, String> {
    let Some(waiting) = WaitingMove::of(row) else {
        return Ok(None);
    };
    if !waiting.stands(state).await.unwrap_or(true) {
        forget_ended(state, agent_id).await;
        return Ok(None);
    }
    let Some(agent) = state.store.agent(agent_id).await.map_err(store_error)? else {
        return Ok(None);
    };
    let Some(account) = account(state, &waiting, &row.folder).await? else {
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

/// The account the answer for `folder` counts for, or none for the person's own
/// login. No answer where the target account is no longer registered.
async fn account(
    state: &ServiceState,
    waiting: &WaitingMove,
    folder: &str,
) -> Result<Option<Option<String>>, String> {
    let (Some(name), Some(provider), Some(login)) = (
        registered(state, waiting).await?,
        waiting.provider(),
        &waiting.body.target_execution_profile,
    ) else {
        return Ok(None);
    };
    let Some(name) = name else {
        return Ok(Some(None));
    };
    let profiles = &state.credential_profiles;
    Ok(Some(
        profiles
            .folder_trust_account(provider, login, &name, folder)
            .await,
    ))
}

/// The target account's folder, or none for the person's own login. No answer
/// where the account is registered no longer, or is another by now.
async fn registered(
    state: &ServiceState,
    waiting: &WaitingMove,
) -> Result<Option<Option<String>>, String> {
    let (Some(provider), Some(login)) =
        (waiting.provider(), &waiting.body.target_execution_profile)
    else {
        return Ok(None);
    };
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = login
    else {
        return Ok(Some(None));
    };
    let registered = state
        .store
        .provider_credential_profile(provider, reference_id)
        .await
        .map_err(store_error)?;
    Ok(registered
        .filter(|account| {
            credential_generation.as_ref() == Some(&account.profile.credential_generation)
        })
        .map(|account| Some(account.profile_directory_name.as_str().to_owned())))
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
    let account = account(state, &waiting, &row.folder).await?;
    Ok(account.map(|account| Asked {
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
    outcome: Outcome,
) -> Result<Value, BackendDispatchError> {
    let answer = |status: &str| json!({ "schemaVersion": 1, "receipt": { "status": status } });
    // From here to its end, so that the Agent isn't ended, nor the question
    // answered elsewhere, in between.
    let _agent_guard = state.agent_operations.acquire(agent_id).await;
    let Some(waiting) = waiting(state, agent_id).await? else {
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
    // An answer that changed nothing leaves the question as it was asked, but
    // for the folder, which may be another by now.
    let selection = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .map_err(store_error)?;
    if let (Some(source), Some(provider)) = (selection, waiting.provider())
        && let Some(place) = untrusted(state, &source, provider, &waiting.body).await?
    {
        keep(state, agent_id, &waiting, place).await?;
        return Ok(answer("starting"));
    }
    // A key of its own: recovery's names its attempt's own move.
    let key = format!("trusted-{}", waiting.operation_id);
    let body = waiting.body;
    let moved = match waiting.wait {
        // A change its person cancelled or replaced meanwhile refuses it.
        Some(asked) => {
            let asked = agent_runtime_transition_apply::ask_locked(state, &key, body, asked);
            Box::pin(asked).await.map(drop)
        }
        None => {
            let applied = agent_runtime_transition_apply::apply_asked_locked(state, &key, body);
            Box::pin(applied).await.map(drop)
        }
    };
    match moved {
        // In the words the app and the phones have for work that goes on.
        Ok(_) => Ok(answer("completed")),
        Err(error) if error.code == WAITING => Ok(answer("starting")),
        Err(error) => {
            // The person sees why on the agent, and can ask for the move again.
            settled(state, agent_id).await?;
            Err(error)
        }
    }
}
