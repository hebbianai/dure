//! New keeps the person's first note in Work. The spawn journal delivers
//! the prompt whether the person or another agent started the Run.
use std::path::Path;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentNameInputV1, AgentNamedByV1,
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore,
    AgentSpawnPreviewRequestV1, AgentSpawnPromptDigestV1, AgentTurnEffectStateV1,
    agent_name_from_note as name_from_note, agent_title_from_note as title_from_note,
};
use dure_team::host::Settlement;
use dure_team::id::{AgentRef, ClientId, DeliveryId, ResourceId};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::project_catalog::{ProjectAuthority, ProjectCatalog};
use crate::start_attendance::Attendance;
use crate::team::Decided;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState};

pub(crate) const OPERATION: &str = "agent_spawn.start";
pub(crate) const SUGGEST_NAME: &str = "agent_spawn.suggest_name";
pub(crate) const CAPABILITY: &str = "agent_spawn.start.v1";
const AGENT_ORIGIN: &str = "agent_spawn.started_by_agent.v1";

mod attachments;
mod cloud_choice;
pub(crate) use cloud_choice::{CLOUD_CHOICE, chosen_projects, cloud_choice};
mod cloud_offer;
#[cfg(all(test, unix))]
pub(crate) use cloud_offer::cloud_offer_when;
pub(crate) use cloud_offer::{CLOUD_OFFER, cloud_offer};
mod destination;
pub(crate) use destination::{CHOOSE_PLACE, CHOOSE_PLACE_CHECKS, choose_place, proven_environment};
mod from_phone;
pub(crate) use from_phone::{end_refused, follow_choice, tell_place, tell_refusal};
mod environments;
pub(crate) use environments::{CLOUD_ENVIRONMENTS, cloud_environments};
pub(crate) mod place;
use place::Place;

pub(crate) enum Source {
    DesktopOrCli,
    /// The app marked this request as a person's own press.
    Person,
    Phone,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    schema_version: u16,
    idempotency_key: String,
    note: String,
    confirmed_prompt_digest: Option<String>,
    #[serde(default)]
    attachments: Vec<String>,
    place: Place,
    name: Option<String>,
    #[serde(default)]
    prepare_only: bool,
    /// The caller knows that nobody is at this start to answer its provider:
    /// `dure run` in a script (`agent_spawn.unattended.v1`). Never recorded,
    /// so a start that goes on once a person trusted its folder is theirs.
    #[serde(default)]
    unattended: bool,
    /// An order can have no return address, even by choice (--no-parent).
    #[serde(default)]
    started_by_agent: bool,
    /// The commit that the worktree Dure makes for this start begins at, for
    /// a start that leaves its checkout to Dure. Without it, the project's own.
    base_commit_sha: Option<String>,
    #[serde(flatten)]
    launch: Map<String, Value>,
}

/// The branch of the worktree that Dure makes for a start which names none.
fn own_branch(name: &str, agent: &AgentIdV1) -> String {
    let nonce = agent.as_str().strip_prefix("agent-").unwrap_or_default();
    format!("agent/{name}-{}", nonce.get(..8).unwrap_or(nonce))
}

/// Whether Dure made the planned worktree, and not the caller's own choice.
fn has_own_worktree(planned: &AgentSpawnJournalReceiptV1) -> bool {
    let request = &planned.plan.request;
    matches!(
        &request.worktree,
        dure_app::AgentSpawnWorktreePolicyV1::Dedicated { branch, .. }
            if *branch == own_branch(&request.agent_name, &planned.plan.agent_id)
    )
}

pub(crate) fn supported(body: &Value, capabilities: &[String]) -> bool {
    if body.get("startedByAgent").is_some() && !capabilities.iter().any(|cap| cap == AGENT_ORIGIN) {
        return false;
    }
    if body.get("workLevel").is_some()
        && !capabilities
            .iter()
            .any(|cap| cap == crate::agent_spawn_preview::WORK_LEVEL_CAPABILITY)
    {
        return false;
    }
    if body["providerId"] == "auto"
        && !capabilities
            .iter()
            .any(|cap| cap == "agent_spawn.provider_choice.v1")
    {
        return false;
    }
    if body.get("accountChoice").is_some()
        && !capabilities
            .iter()
            .any(|cap| cap == dure_backend_client::launch_account_capability(body))
    {
        return false;
    }
    let cloud = body["worktree"]["kind"] == "cloud";
    capabilities.iter().any(|cap| {
        cap == CAPABILITY
            || cloud
                && (cap == "agent_spawn.cloud.v1"
                    || (cap == "agent_spawn.cloud_antigravity.v1"
                        && body["providerId"] == "antigravity")
                    || (cap == "agent_spawn.cloud_claude.v1" && body["providerId"] == "claude"))
    })
}

fn invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_spawn_request_invalid")
}

pub(crate) fn nonce(backend: &str, key: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"dure.agent-start.v1\0");
    hash.update(backend.as_bytes());
    hash.update(b"\0");
    hash.update(key.as_bytes());
    format!("{:x}", hash.finalize())[..32].to_owned()
}

/// A draft can show what its Agent will be called without planning or launching
/// a Run. Send resolves uniqueness again against the current live names.
pub(crate) async fn suggest_name(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Suggest {
        schema_version: u16,
        note: String,
    }
    let request: Suggest = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if request.schema_version != 1 || request.note.len() > 16 * 1024 {
        return Err(invalid());
    }
    let occupied = state
        .store
        .occupied_agent_names()
        .await
        .map_err(crate::agent_spawn_support::store_error)?;
    let name = title_from_note(&request.note, &occupied).map_or_else(
        || name_from_note(&request.note, &occupied),
        |title| title.as_str().to_owned(),
    );
    Ok(json!({"schemaVersion":1,"name":name}))
}

pub(crate) fn validate_prompt(
    note: &str,
    attachments: &[String],
) -> Result<(), BackendDispatchError> {
    prompt(note, attachments)?;
    attachments::validate(attachments)
}

pub(crate) fn prompt_matches_receipt(
    note: &str,
    attachments: &[String],
    planned: Option<&AgentSpawnPromptDigestV1>,
) -> bool {
    prompt(note, attachments)
        .ok()
        .is_some_and(|w| planned_prompt(w, planned, note, attachments).is_some())
}

/// The note as written, or with files the shared prompt attachment contract's
/// text for it. Work keeps the original text separately, with files retained
/// by its existing uploader.
fn prompt(note: &str, attachments: &[String]) -> Result<String, BackendDispatchError> {
    if attachments.len() > dure_team::file::MAX_ATTACHMENTS
        || attachments
            .iter()
            .any(|path| !crate::valid_project_path(path))
    {
        return Err(invalid());
    }
    let prompt = if attachments.is_empty() {
        note.to_owned()
    } else {
        dure_provider_profile::transcript::prompt_attachments::prompt_with_attachments(
            note,
            attachments,
        )
    };
    if !dure_app::agent_provider_launch_prompt_is_valid(&prompt) || prompt.len() > 16 * 1024 {
        return Err(invalid());
    }
    Ok(prompt)
}

/// The text a start with files was written as before its lines told a
/// picture from another file (#3634): every file an image, in the order
/// given. It goes in 0.4.0.
fn earlier_prompt(note: &str, attachments: &[String]) -> String {
    let lines =
        dure_provider_profile::transcript::prompt_attachments::earlier_reference_lines(attachments);
    match note.trim() {
        "" => lines,
        words => format!("{words}\n\n{lines}"),
    }
}

/// The text a start already planned is delivered in: of `written` and the
/// earlier text, the one whose digest the plan holds. A start planned before
/// an update is then the same start after it, in the words it was planned in.
/// None when the plan holds neither: it is another start's.
fn planned_prompt(
    written: String,
    planned: Option<&AgentSpawnPromptDigestV1>,
    note: &str,
    attachments: &[String],
) -> Option<String> {
    let is_planned = |text: &str| planned == Some(&AgentSpawnPromptDigestV1::sha256(text));
    if is_planned(&written) {
        return Some(written);
    }
    let earlier = earlier_prompt(note, attachments);
    (!attachments.is_empty() && is_planned(&earlier)).then_some(earlier)
}

/// Reserves only the name/plan under the shared lock. Launches do not hold
/// it, so one provider's slow first turn cannot block another New request.
pub(crate) async fn start(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    source: Source,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let incoming: Start = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != 1
        || (body.get("startedByAgent").is_some()
            && (!incoming.started_by_agent || matches!(source, Source::Phone)))
        || !crate::valid_token(&incoming.idempotency_key)
        || (!incoming.prepare_only && incoming.launch.contains_key("accountChoice"))
        || (incoming.base_commit_sha.is_some() && incoming.launch.contains_key("worktree"))
        || (incoming.launch.contains_key("workLevel")
            && (body["providerId"] != "auto"
                || !body["workLevel"].is_object()
                || incoming.launch.contains_key("model")))
        || (body["providerId"] == "auto"
            && (!matches!(source, Source::DesktopOrCli)
                || !incoming.prepare_only
                || incoming.launch.contains_key("executionProfile")
                || incoming.launch.contains_key("accountChoice")))
    {
        return Err(invalid());
    }
    if incoming.launch.contains_key("providerConversationFork")
        || incoming
            .launch
            .get("providerConversationRef")
            .is_some_and(|value| !value.is_null())
    {
        return Err(invalid().with_message("New starts a new conversation."));
    }
    let cloud = incoming
        .launch
        .get("worktree")
        .is_some_and(|worktree| worktree["kind"] == "cloud");
    if cloud && !incoming.attachments.is_empty() {
        return Err(invalid().with_message("Cloud agents accept text only."));
    }
    let mut prompt = prompt(&incoming.note, &incoming.attachments)?;
    let nonce = nonce(&authority.backend_id, &incoming.idempotency_key);
    let agent_id = AgentIdV1::new(format!("agent-{nonce}")).map_err(|_| invalid())?;
    let provider = incoming
        .launch
        .get("providerId")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid().with_message("Choose a provider before starting the agent."))?;
    let names = state.agent_start_names.lock().await;
    let existing = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&incoming.idempotency_key)
        .await
        .map_err(crate::agent_spawn_support::store_error)?;
    if existing.is_none() {
        crate::agent_spawn_preview::require_active_provider(provider)?;
        attachments::validate(&incoming.attachments)?;
    }
    // A start already planned under this key is this one only as the same
    // Agent, in the words it was planned in.
    if let Some(existing) = &existing {
        let conflict = || BackendDispatchError::terminal("agent_spawn_idempotency_conflict");
        if existing.plan.agent_id != agent_id {
            return Err(conflict());
        }
        if incoming.prepare_only
            && body["providerId"] != "auto"
            && state
                .store
                .recorded_work_level(&existing.operation_id)
                .await
                .map_err(crate::agent_spawn_support::store_error)?
                .is_some()
        {
            return Err(conflict());
        }
        let planned = existing.plan.request.prompt_digest.as_ref();
        prompt = planned_prompt(prompt, planned, &incoming.note, &incoming.attachments)
            .ok_or_else(conflict)?;
    }
    // A name that can be the handle is one. Any other names the Agent in plain
    // words, and its handle is made from them as from a task.
    let handle = incoming
        .name
        .as_deref()
        .filter(|name| dure_app::valid_agent_name(name));
    let (named, named_by_handle) = (incoming.name.is_some(), handle.is_some());
    let (name, title) = match handle {
        Some(name) => (name.to_owned(), AgentNameInputV1::new(name).ok()),
        None => {
            let occupied = state
                .store
                .occupied_agent_names()
                .await
                .map_err(crate::agent_spawn_support::store_error)?;
            let name = match &existing {
                Some(existing) => existing.plan.request.agent_name.clone(),
                None => name_from_note(incoming.name.as_ref().unwrap_or(&incoming.note), &occupied),
            };
            let title = match &incoming.name {
                Some(words) => Some(
                    AgentNameInputV1::new(words)
                        .map_err(|_| invalid().with_message("Give the agent a name with words."))?,
                ),
                None => title_from_note(&incoming.note, &occupied),
            };
            (name, title)
        }
    };
    let resolved = place::resolve(state, &incoming.place, &agent_id, &name).await?;
    let project = &resolved.project;
    // A name and title can both come from the note. Check before even the
    // prepare-only plan is written, and before keeping a message for New.
    let planned_cloud = existing.as_ref().filter(|r| {
        matches!(
            r.plan.request.worktree,
            dure_app::AgentSpawnWorktreePolicyV1::Cloud { .. }
        )
    });
    // A start sent again after its task went out must not hear that it didn't.
    let handed_over = match planned_cloud {
        Some(receipt) => crate::cloud_task::handed_over(state, receipt).await,
        None => false,
    };
    let checked = if (cloud || planned_cloud.is_some()) && !handed_over {
        let marked = matches!(source, Source::Person)
            && !incoming.unattended
            && !incoming.started_by_agent
            && !incoming.launch.contains_key("parentClient")
            && made_by_new(&incoming.idempotency_key);
        let confirmed = if marked && let Some(receipt) = &existing {
            !started_by_agent(state, receipt, Source::DesktopOrCli, &incoming.place).await?
        } else {
            marked
        };
        let confirmation = incoming
            .confirmed_prompt_digest
            .as_deref()
            .filter(|_| confirmed);
        match crate::cloud_task::before_note(
            state,
            project,
            resolved.owned,
            provider,
            &prompt,
            confirmation,
        )
        .await
        {
            Ok(checked) => Some(checked),
            Err(error) => {
                if let Some(receipt) = &existing {
                    crate::cloud_task::discard(state, authority, receipt).await?;
                }
                return Err(error);
            }
        }
    } else {
        None
    };
    let mut preview = incoming.launch;
    // These are caller-facing New fields, never new fields in a persisted
    // plan. Old released readers continue reading every plan unchanged.
    preview.insert("schemaVersion".into(), json!(1));
    preview.insert("idempotencyKey".into(), json!(incoming.idempotency_key));
    preview.insert("projectId".into(), json!(project.projection().id));
    preview.insert("agentName".into(), json!(name));
    preview.insert("agentNameSupplied".into(), json!(true));
    preview.insert(
        "promptDigest".into(),
        json!(AgentSpawnPromptDigestV1::sha256(&prompt)),
    );
    if !preview.contains_key("worktree") {
        let worktree = if let Some(existing) = &existing {
            serde_json::to_value(&existing.plan.request.worktree).map_err(|_| invalid())?
        } else if project.root().join(".git").exists()
            && let base = incoming.base_commit_sha.as_deref()
            && (base.is_some() || !crate::workspace_git::has_no_commit(project.root()).await)
        {
            let base = crate::workspace_git::resolve_base_commit(project.root(), base).await?;
            json!({"kind":"dedicated", "base_commit_sha":base, "branch":own_branch(&name, &agent_id)})
        } else {
            json!({"kind":"project_root"})
        };
        preview.insert("worktree".into(), worktree);
    }
    preview.insert(
        "includePresentationProject".into(),
        json!(project.projection().id != agent_id.as_str()),
    );
    // The phone knows only this computer's accounts, not which one the app has
    // selected. A person who picks none there leaves the choice to Dure, also
    // on a phone too old to show why: no account it showed is left.
    if matches!(source, Source::Phone) && !cloud && !preview.contains_key("executionProfile") {
        preview.insert("accountChoice".into(), json!("automatic"));
    }
    let preview = Value::Object(preview);
    if resolved.owned && !cloud && preview["worktree"] != json!({"kind":"project_root"}) {
        return Err(invalid());
    }
    let identity = crate::agent_spawn_api::StartIdentity {
        nonce: &nonce,
        started_by_agent: incoming.started_by_agent,
    };
    let mut planned = match crate::agent_spawn_preview::preview_agent_spawn_at(
        state,
        authority,
        &preview,
        Some((project, identity, !resolved.owned)),
    )
    .await
    {
        Ok(planned) => planned,
        Err(error) => return Err(crate::agent_spawn_preview_failure(state, &preview, error).await),
    };
    let receipt: AgentSpawnJournalReceiptV1 = serde_json::from_value(planned["receipt"].clone())
        .map_err(|_| BackendDispatchError::from("agent_spawn_plan_invalid"))?;
    drop(names);
    if matches!(source, Source::Phone) {
        name_account(state, &receipt.plan.request, &mut planned).await;
    }
    if incoming.prepare_only {
        let mut result = planned;
        result["place"] = place_projection(&receipt, project.root());
        result["conversation"] = Value::Null;
        return Ok(result);
    }
    let note_guard = state.agent_operations.acquire(&receipt.plan.agent_id).await;
    // A discarded Run keeps its note and starts nothing again. A discard takes
    // the same lock, so one that came after the plan is seen here.
    let current = state
        .store
        .agent_spawn_receipt(&receipt.operation_id)
        .await
        .map_err(crate::agent_spawn_support::store_error)?;
    if let Some(ended) = current.filter(|run| run.state == AgentSpawnJournalStateV1::Failed) {
        let mut result = planned;
        result["receipt"] = json!(ended);
        add_status(state, &ended, &mut result).await?;
        return Ok(result);
    }
    let request = &receipt.plan.request;
    let kept = kept_note(state, &receipt).await?;
    let by_agent = started_by_agent(state, &receipt, source, &incoming.place).await?;
    // Kept before the launch, so the Agent has it once it is registered,
    // whoever tries a failed launch again. An agent's handle is all the
    // name it gave.
    let named_by = if named && !by_agent {
        AgentNamedByV1::Person
    } else {
        AgentNamedByV1::Agent
    };
    if let Some(title) = title.filter(|_| !named_by_handle || named_by == AgentNamedByV1::Person) {
        state
            .store
            .keep_start_name(&receipt.plan.agent_id, &title, named_by)
            .await
            .map_err(crate::agent_spawn_support::store_error)?;
    }
    if place::materialize(state, &resolved).await?
        && dure_provider_profile::keeps_workspace_trust(request.provider_id.as_str())
        && place::close_to_others(state).is_ok()
    {
        state
            .credential_profiles
            .trust_made_folder(
                &receipt.plan.agent_id,
                &request.provider_id,
                &request.execution_profile,
                project.root(),
            )
            .await;
    }
    // A note kept by an older version still gets its reply on replay.
    let note = match kept {
        Some(kept) => Some(kept),
        None if by_agent => None,
        None => {
            let (opened, home) = crate::phone_hub::personal_ops::opened(state, None).await?;
            let client = note_client_id(&receipt)?;
            let agent = AgentRef::new(receipt.plan.agent_id.as_str()).map_err(|_| invalid())?;
            let conversation = match opened
                .open_with(&home, agent.clone(), name.clone())
                .await
                .map_err(|_| BackendDispatchError::from("team_storage_failed"))?
            {
                Decided::Done((conversation, _)) => conversation,
                _ => return Err(BackendDispatchError::from("team_storage_failed")),
            };
            let files = attachments::keep(
                &opened,
                &home,
                &conversation,
                &agent,
                &client,
                &incoming.attachments,
            )
            .await?;
            match opened
                .keep_start_note(&home, agent, name, incoming.note, files, client)
                .await
                .map_err(|_| BackendDispatchError::from("team_storage_failed"))?
            {
                Decided::Done(at) => Some(at),
                _ => return Err(BackendDispatchError::from("team_storage_failed")),
            }
        }
    };
    drop(note_guard);
    let apply = crate::agent_spawn_apply::AgentSpawnApplyBody {
        schema_version: 1,
        operation_id: receipt.operation_id.clone(),
        plan_token: receipt.plan.plan_token.clone(),
        expected_last_sequence: receipt.last_sequence,
        prompt: Some(prompt),
    };
    let applied = crate::apply_agent_spawn_in(
        state,
        authority,
        apply,
        crate::folder_questions::UntrustedFolder::AskFromStart,
        dure_app::AgentStartCauseV1::Request,
        if incoming.unattended {
            Attendance::Nobody
        } else {
            Attendance::Recorded
        },
        checked,
    )
    .await?;
    let mut result = applied;
    result["place"] = place_projection(&receipt, project.root());
    result["conversation"] = note_projection(note);
    for field in ["presentationProject", "accountNotice"] {
        if let Some(value) = planned.get(field) {
            result[field] = value.clone();
        }
    }
    Ok(result)
}

/// The phone knows accounts only by the names its offer gave, so the notice of
/// an account Dure chose carries that name. The start stands without one.
async fn name_account(
    state: &ServiceState,
    request: &AgentSpawnPreviewRequestV1,
    planned: &mut Value,
) {
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = &request.execution_profile
    else {
        return;
    };
    if planned["accountNotice"].is_null() {
        return;
    }
    let names = state
        .store
        .provider_account_names(&request.provider_id)
        .await
        .unwrap_or_default();
    let name = account_label(&names, reference_id, credential_generation.as_deref());
    planned["accountNotice"]["name"] = json!(name);
}

pub(crate) use dure_app::provider_account_label as account_label;

/// The first plan owns the origin. A retry from an older command cannot
/// erase it, and a newer command cannot reclassify an earlier personal start.
/// Without the flag, keep the original rules for independently updated clients.
///
/// Only an agent on another computer sends a parent client, in any place.
/// A local parent agent can also mean a person chose "Reports to". The phone
/// has its own entry point and desktop sends only Folder or NoProject. Keep
/// a local agent's `dure run` with NoProject on the person's side too, so
/// an ambiguous start never loses the person's first message and reply. Its
/// key tells once the note is read again, in [`order_parent`].
///
/// The plan doesn't store the original place, so use this request's on replay.
/// For previously stored notes without that request, see [`order_parent`].
async fn started_by_agent(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    source: Source,
    place: &Place,
) -> Result<bool, BackendDispatchError> {
    let request = &receipt.plan.request;
    if request.parent_client.is_some()
        || state
            .store
            .agent_spawn_started_by_agent(&receipt.operation_id)
            .await
            .map_err(crate::agent_spawn_support::store_error)?
    {
        return Ok(true);
    }
    Ok(matches!(source, Source::DesktopOrCli)
        && matches!(
            place,
            Place::Project { .. } | Place::CurrentDirectory { .. } | Place::RegisteredPath { .. }
        )
        && crate::agent_spawn_parents::has_local_agent_parent(&state.store, request).await?)
}

/// Before #4086 even orders had a personal note. A person's New is known by
/// its key: the desktop's is a UUID, the phone's press-*. Both can set
/// parentAgent, even with a bound session. Any other key is `dure run`'s,
/// generated or given with --idempotency-key. One given in New's form can't
/// be told apart and stays the person's. For new starts and replays with
/// the original place, see [`started_by_agent`].
pub(crate) fn order_parent(run: &dure_app_sqlite::RunParentage) -> Option<&AgentIdV1> {
    let request = &run.request;
    if !start_identity(
        &run.agent_id,
        &run.authority.backend_id,
        &request.idempotency_key,
    ) {
        return None;
    }
    if let Some(parent) = &request.parent_client {
        return Some(&parent.agent_id);
    }
    if made_by_new(&request.idempotency_key) {
        return None;
    }
    Some(&request.parent_agent.as_ref()?.agent_id)
}

/// Whether New on the desktop (`crypto.randomUUID`) or on the phone
/// (`actionId`) made this key.
pub(crate) fn made_by_new(key: &str) -> bool {
    let uuid = key.len() == 36
        && key.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    uuid || key.starts_with("press-")
}

fn start_identity(agent: &AgentIdV1, backend: &str, key: &str) -> bool {
    agent.as_str() == format!("agent-{}", nonce(backend, key))
}

pub(crate) fn is_start(receipt: &AgentSpawnJournalReceiptV1) -> bool {
    let plan = &receipt.plan;
    start_identity(
        &plan.agent_id,
        &plan.authority.backend_id,
        &plan.request.idempotency_key,
    )
}

/// Only keep_start_note assigns the note's client ID to its delivery.
/// Check the delivery ID, never a caller-supplied message client ID.
pub(crate) fn is_note_delivery(delivery: &DeliveryId) -> bool {
    delivery.as_str().starts_with("start-")
}

/// The journal owns this delivery only when both the start identity and
/// the delivery match and a runtime actually launched.
pub(crate) async fn start_note(
    state: &ServiceState,
    agent: &AgentIdV1,
    delivery: &DeliveryId,
) -> Option<AgentSpawnJournalReceiptV1> {
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .ok()??;
    (is_start(&receipt)
        && note_client_id(&receipt).ok()?.as_str() == delivery.as_str()
        && receipt.completed.iter().any(|stage| {
            matches!(
                stage.evidence,
                dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { .. }
                    | dure_app::AgentSpawnStageEvidenceV1::StructuredLaunch { .. }
            )
        }))
    .then_some(receipt)
}

/// The exact runtime must still be able to answer an open command.
/// A durable binding alone can survive a failed restart.
pub(crate) async fn delivery_effect(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
    message: &dure_app::AgentClientMessageIdV1,
) -> Result<Option<dure_app::AgentTurnEffectReceiptV1>, dure_app::DomainStoreErrorV1> {
    let mut effect = state
        .store
        .agent_delivery_effect(&binding.interaction_session_id, message)
        .await?;
    if let Some(effect) = &mut effect
        && effect.state == AgentTurnEffectStateV1::Prepared
        && (effect.intent.runtime != binding.runtime
            || state.agent_conversation_runtimes.resolve(binding).is_err())
    {
        effect.state = AgentTurnEffectStateV1::Uncertain;
    }
    Ok(effect)
}

/// The spawn journal records the handoff once. Only the original
/// prompt's effect can resolve an unconfirmed handoff afterwards.
pub(crate) async fn structured_prompt(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<(
    dure_app::AgentTurnIdV1,
    dure_app::AgentClientMessageIdV1,
    AgentTurnEffectStateV1,
)> {
    let (turn, id) = dure_app::structured_prompt_identity(&receipt.operation_id)?;
    if receipt.completed.iter().any(|stage| {
        matches!(&stage.evidence,
            dure_app::AgentSpawnStageEvidenceV1::StructuredPromptDelivery {
                turn_id, client_message_id, ..
            } if turn_id == &turn && client_message_id == &id)
    }) {
        return Some((turn, id, AgentTurnEffectStateV1::Accepted));
    }
    let binding = crate::agent_spawn_apply::structured_binding(receipt).ok()?;
    let effect = delivery_effect(state, binding, &id).await.ok()??;
    let status = if dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref()) {
        AgentTurnEffectStateV1::Uncertain
    } else {
        effect.state
    };
    (effect.intent.turn_id == turn && effect.intent.client_message_id == id)
        .then_some((turn, id, status))
}

pub(crate) async fn finish_note(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    let (opened, home) = crate::phone_hub::personal_ops::opened(state, None).await?;
    opened
        .finish_start_note(&home, note_client_id(receipt)?, Settlement::Taken)
        .await
        .map_err(|_| BackendDispatchError::from("agent_spawn_first_note_settlement_failed"))
}

/// The person's first note stays in its conversation, as never read, once
/// its Run is discarded.
pub(crate) async fn drop_note(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    if !is_start(receipt) || !note_exists(state, receipt).await? {
        return Ok(());
    }
    let (opened, home) = crate::phone_hub::personal_ops::opened(state, None).await?;
    opened
        .finish_start_note(&home, note_client_id(receipt)?, Settlement::Dropped)
        .await
        .map_err(|_| BackendDispatchError::from("agent_spawn_first_note_settlement_failed"))
}

pub(crate) async fn note_exists(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<bool, BackendDispatchError> {
    Ok(kept_note(state, receipt).await?.is_some())
}

async fn kept_note(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<Option<(ResourceId, u64)>, BackendDispatchError> {
    let Some(opened) = crate::phone_hub::personal_ops::existing(state).await? else {
        return Ok(None);
    };
    opened
        .start_note(note_client_id(receipt)?)
        .await
        .map_err(|_| BackendDispatchError::from("team_storage_failed"))
}

fn note_projection(note: Option<(ResourceId, u64)>) -> Value {
    note.map_or(
        Value::Null,
        |(conversation, seq)| json!({"conversation":conversation,"seq":seq}),
    )
}

pub(crate) fn note_client_id(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<ClientId, BackendDispatchError> {
    ClientId::new(format!("start-{}", receipt.operation_id.as_str())).map_err(|_| invalid())
}

/// Reconstructs the owned folder from the unchanged accepted plan. Its
/// initial name, not a later rename, remains part of that folder's path.
pub(crate) fn execution_project(
    state: &ServiceState,
    catalog: &ProjectCatalog,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<ProjectAuthority, String> {
    if is_start(receipt)
        && receipt.plan.authority.project_id.as_str() == receipt.plan.agent_id.as_str()
    {
        return place::owned(
            state,
            &receipt.plan.agent_id,
            &receipt.plan.request.agent_name,
        )
        .map_err(|error| error.code)
        .map(|resolved| resolved.project);
    }
    catalog
        .project(receipt.plan.authority.project_id.as_str())
        .ok_or_else(|| "agent_spawn_project_not_found".into())
}

fn place_projection(receipt: &AgentSpawnJournalReceiptV1, root: &Path) -> Value {
    if receipt.plan.authority.project_id.as_str() == receipt.plan.agent_id.as_str() {
        json!({"kind":"no_project", "path": root})
    } else {
        json!({"kind":"project", "path":root, "projectId":receipt.plan.authority.project_id})
    }
}

pub(crate) async fn add_status(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    response: &mut Value,
) -> Result<(), String> {
    let catalog = crate::projects_catalog(state).await?;
    response["place"] = execution_project(state, &catalog, receipt)
        .ok()
        .map_or(Value::Null, |project| {
            place_projection(receipt, project.root())
        });
    response["conversation"] = note_projection(
        kept_note(state, receipt)
            .await
            .map_err(|error| error.code)?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_with_files_is_written_as_the_shared_attachment_contract_writes_it() {
        assert_eq!(prompt("  as typed  ", &[]).unwrap(), "  as typed  ");
        let files = ["/p/0-notes.txt", "/p/1-shot.png"].map(crate::fixture_programs::absolute);
        let [notes, shot] = &files;
        assert_eq!(
            prompt("  Summarize these  ", &files).unwrap(),
            format!(
                "Summarize these\n\n\
                 Read the attached image 1 before starting: {shot}\n\
                 Read the attached file 2 before starting: {notes}"
            )
        );
        assert!(prompt("Summarize", &["notes.txt".to_owned()]).is_err());
    }

    #[test]
    fn a_start_planned_in_the_earlier_words_is_retried_in_them() {
        let files = ["/p/0-notes.txt", "/p/1-shot.png"].map(crate::fixture_programs::absolute);
        let [notes, shot] = &files;
        let written = prompt("  Summarize these  ", &files).unwrap();
        let earlier = format!(
            "Summarize these\n\n\
             Read the attached image 1 before starting: {notes}\n\
             Read the attached image 2 before starting: {shot}"
        );
        let earlier = earlier.as_str();
        let planned_as = |text: Option<&str>| {
            let planned = text.map(AgentSpawnPromptDigestV1::sha256);
            planned_prompt(
                written.clone(),
                planned.as_ref(),
                "  Summarize these  ",
                &files,
            )
        };
        assert_eq!(planned_as(Some(earlier)).as_deref(), Some(earlier));
        assert_eq!(planned_as(Some(written.as_str())), Some(written.clone()));
        // A plan of any other text, or of none, is another start's: no text
        // answers for it, and the start is refused.
        assert_eq!(planned_as(Some("Summarize those")), None);
        assert_eq!(planned_as(None), None);
    }
}
