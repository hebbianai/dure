//! New is a Run with its first note kept in Work. The spawn journal remains
//! the only launch owner; the personal store keeps the note and claims its
//! delivery for that journal in the same transaction as the message.
use std::collections::BTreeSet;
use std::path::Path;

use dure_app::{AgentIdV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStore, AgentSpawnPromptDigestV1};
use dure_team::id::{AgentRef, ClientId};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::project_catalog::{ProjectAuthority, ProjectCatalog};
use crate::team::Decided;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState};

pub(crate) const OPERATION: &str = "agent_spawn.start";
pub(crate) const SUGGEST_NAME: &str = "agent_spawn.suggest_name";
pub(crate) const CAPABILITY: &str = "agent_spawn.start.v1";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Place {
    Project { #[serde(rename = "projectId")] project_id: String },
    Folder { path: String },
    RegisteredPath { path: String },
    NoProject,
    /// Only the CLI's implicit working directory uses this selection. An
    /// explicit --path remains the existing registered-project selector.
    CurrentDirectory { path: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    schema_version: u16,
    idempotency_key: String,
    note: String,
    #[serde(default)]
    attachments: Vec<String>,
    place: Place,
    name: Option<String>,
    #[serde(default)]
    prepare_only: bool,
    #[serde(flatten)]
    launch: Map<String, Value>,
}

fn invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_spawn_request_invalid")
}

fn nonce(backend: &str, key: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"dure.agent-start.v1\0");
    hash.update(backend.as_bytes());
    hash.update(b"\0");
    hash.update(key.as_bytes());
    format!("{:x}", hash.finalize())[..32].to_owned()
}

/// The same short, filesystem-safe name for every caller. Names consisting
/// entirely of characters outside the existing slug contract use `agent`.
fn name_from_note(note: &str, occupied: &BTreeSet<String>) -> String {
    let mut name = note.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty()).take(4)
        .map(str::to_ascii_lowercase).collect::<Vec<_>>().join("-");
    name.truncate(48);
    name = name.trim_end_matches('-').to_owned();
    if name.is_empty() { name = "agent".into(); }
    if !occupied.contains(&name) { return name; }
    for suffix in 2_u64.. {
        let candidate = format!("{name}-{suffix}");
        if !occupied.contains(&candidate) { return candidate; }
    }
    unreachable!()
}

/// A draft can show the same naming rule without planning or launching a
/// Run. Send resolves uniqueness again against the current live names.
pub(crate) async fn suggest_name(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Suggest { schema_version: u16, note: String }
    let request: Suggest = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if request.schema_version != 1 || request.note.len() > 16 * 1024 { return Err(invalid()); }
    let occupied = state.store.occupied_agent_names().await.map_err(crate::agent_spawn_support::store_error)?;
    Ok(json!({"schemaVersion":1,"name":name_from_note(&request.note, &occupied)}))
}

/// Mirrors the existing prompt attachment contract. The same references are
/// kept with the person's text and delivered by the Run, without file bytes.
fn prompt(note: &str, attachments: &[String]) -> Result<String, BackendDispatchError> {
    if attachments.len() > 16 || attachments.iter().any(|path| !crate::valid_project_path(path)) {
        return Err(invalid());
    }
    let mut prompt = if attachments.is_empty() { note.to_owned() } else { note.trim().to_owned() };
    if !attachments.is_empty() {
        if !prompt.is_empty() { prompt.push_str("\n\n"); }
        prompt.push_str(&attachments.iter().enumerate().map(|(index, path)| {
            format!("Read the attached image {} before starting: {path}", index + 1)
        }).collect::<Vec<_>>().join("\n"));
    }
    if !dure_app::agent_provider_launch_prompt_is_valid(&prompt) || prompt.len() > 16 * 1024 {
        return Err(invalid());
    }
    Ok(prompt)
}

/// Reserves only the name/plan under the shared lock. Launches do not hold
/// it, so one provider's slow first turn cannot block another New request.
pub(crate) async fn start(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let incoming: Start = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != 1 || !crate::valid_token(&incoming.idempotency_key) {
        return Err(invalid());
    }
    let prompt = prompt(&incoming.note, &incoming.attachments)?;
    let nonce = nonce(&authority.backend_id, &incoming.idempotency_key);
    let agent_id = AgentIdV1::new(format!("agent-{nonce}")).map_err(|_| invalid())?;
    // Open before provisioning anything: an unavailable Work store must not
    // turn a successful launch into a note the person cannot find.
    let (opened, home) = crate::phone_hub::personal_ops::opened(state, None).await?;
    let names = state.agent_start_names.lock().await;
    let existing = state.store.agent_spawn_receipt_by_idempotency_key(&incoming.idempotency_key)
        .await.map_err(crate::agent_spawn_support::store_error)?;
    if let Some(existing) = &existing {
        if existing.plan.agent_id != agent_id || existing.plan.request.prompt_digest != Some(AgentSpawnPromptDigestV1::sha256(&prompt)) {
            return Err(BackendDispatchError::terminal("agent_spawn_idempotency_conflict"));
        }
    }
    let name = match (&incoming.name, &existing) {
        (Some(name), _) => name.clone(),
        (None, Some(existing)) => existing.plan.request.agent_name.clone(),
        (None, None) => name_from_note(&incoming.note, &state.store.occupied_agent_names().await
            .map_err(crate::agent_spawn_support::store_error)?),
    };
    let project = resolve_place(state, &incoming.place, &agent_id, &name).await?;
    let mut preview = incoming.launch;
    // These are caller-facing New fields, never new fields in a persisted
    // plan. Old released readers continue reading every plan unchanged.
    preview.insert("schemaVersion".into(), json!(1));
    preview.insert("idempotencyKey".into(), json!(incoming.idempotency_key));
    preview.insert("projectId".into(), json!(project.projection().id));
    preview.insert("agentName".into(), json!(name));
    preview.insert("agentNameSupplied".into(), json!(true));
    preview.insert("promptDigest".into(), json!(AgentSpawnPromptDigestV1::sha256(&prompt)));
    preview.entry("providerId").or_insert_with(|| json!("claude"));
    if !preview.contains_key("worktree") {
        let worktree = if let Some(existing) = &existing {
            serde_json::to_value(&existing.plan.request.worktree).map_err(|_| invalid())?
        } else if project.root().join(".git").exists() {
            let base = crate::workspace_git::resolve_base_commit(project.root(), None).await?;
            json!({"kind":"dedicated", "base_commit_sha":base, "branch":format!("agent/{name}-{}", &nonce[..8])})
        } else { json!({"kind":"project_root"}) };
        preview.insert("worktree".into(), worktree);
    }
    preview.insert("includePresentationProject".into(), json!(project.projection().id != agent_id.as_str()));
    let preview = Value::Object(preview);
    let planned = crate::agent_spawn_preview::preview_agent_spawn_at(state, authority, &preview, Some((&project, &nonce)))
        .await.map_err(|code| crate::agent_spawn_preview_failure(state, &preview, code))?;
    let receipt: AgentSpawnJournalReceiptV1 = serde_json::from_value(planned["receipt"].clone())
        .map_err(|_| BackendDispatchError::from("agent_spawn_receipt_invalid"))?;
    drop(names);
    let client = note_client_id(&receipt)?;
    let agent = AgentRef::new(receipt.plan.agent_id.as_str()).map_err(|_| invalid())?;
    let kept = opened.keep_start_note(&home, agent, receipt.plan.request.agent_name.clone(), prompt.clone(), client).await
        .map_err(|error| BackendDispatchError::from(format!("team_storage_failed: {error}")))?;
    let (conversation, seq) = match kept {
        Decided::Done(at) => at,
        refused => return Err(BackendDispatchError::terminal("agent_spawn_first_note_refused")
            .with_message(&format!("The first note could not be kept: {refused:?}"))),
    };
    if incoming.prepare_only {
        let mut result = planned;
        result["place"] = place_projection(&receipt, project.root());
        result["conversation"] = json!({"conversation": conversation, "seq": seq});
        return Ok(result);
    }
    let apply = crate::agent_spawn_apply::AgentSpawnApplyBody {
        schema_version: 1, operation_id: receipt.operation_id.clone(),
        plan_token: receipt.plan.plan_token.clone(), expected_last_sequence: receipt.last_sequence,
        prompt: Some(prompt),
    };
    let mut result = crate::apply_agent_spawn(state, authority, apply).await?;
    result["place"] = place_projection(&receipt, project.root());
    result["conversation"] = json!({"conversation": conversation, "seq": seq});
    if let Some(project) = planned.get("presentationProject") {
        result["presentationProject"] = project.clone();
    }
    Ok(result)
}

pub(crate) fn is_start(receipt: &AgentSpawnJournalReceiptV1) -> bool {
    receipt.plan.agent_id.as_str() == format!("agent-{}", nonce(&receipt.plan.authority.backend_id, &receipt.plan.request.idempotency_key))
}

pub(crate) async fn finish_note(state: &ServiceState, receipt: &AgentSpawnJournalReceiptV1) -> Result<(), BackendDispatchError> {
    let (opened, home) = crate::phone_hub::personal_ops::opened(state, None).await?;
    opened.finish_start_note(&home, note_client_id(receipt)?).await
        .map_err(|_| BackendDispatchError::from("agent_spawn_first_note_settlement_failed"))
}

fn note_client_id(receipt: &AgentSpawnJournalReceiptV1) -> Result<ClientId, BackendDispatchError> {
    ClientId::new(format!("start-{}", receipt.operation_id.as_str())).map_err(|_| invalid())
}

async fn resolve_place(state: &ServiceState, place: &Place, agent: &AgentIdV1, name: &str) -> Result<ProjectAuthority, BackendDispatchError> {
    let catalog = crate::projects_catalog_before_effects(state).await?;
    match place {
        Place::Project { project_id } => catalog.project(project_id)
            .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_project_not_found")),
        Place::RegisteredPath { path } => catalog.project_for_path(path)
            .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_project_not_found")),
        Place::CurrentDirectory { path } => {
            if !crate::valid_project_path(path) { return Err(invalid()); }
            match catalog.project_for_path(path) {
                Some(project) => Ok(project),
                None => owned_directory(state, agent, name),
            }
        }
        Place::NoProject => owned_directory(state, agent, name),
        Place::Folder { path } => {
            if !crate::valid_project_path(path) { return Err(invalid()); }
            let path = std::fs::canonicalize(path).map_err(|_| BackendDispatchError::terminal("backend_project_root_unavailable"))?;
            if let Some(project) = catalog.projects().find(|project| project.root() == path) { return Ok(project); }
            let root = path.to_str().ok_or_else(invalid)?.to_owned();
            let id = format!("folder-{}", &format!("{:x}", Sha256::digest(root.as_bytes()))[..24]);
            let display_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("Folder").to_owned();
            crate::register_backend_project(state, crate::ProjectsRegisterBody {
                schema_version: 1, project_id: id.clone(), display_name, root,
            }).await?;
            crate::projects_catalog_before_effects(state).await?.project(&id)
                .ok_or_else(|| BackendDispatchError::from("agent_spawn_project_not_found"))
        }
    }
}

fn owned_directory(state: &ServiceState, agent: &AgentIdV1, name: &str) -> Result<ProjectAuthority, BackendDispatchError> {
    let root = state.agent_directory_root.join(agent.as_str());
    std::fs::create_dir_all(&root).map_err(|_| BackendDispatchError::from("agent_spawn_directory_unavailable"))?;
    ProjectAuthority::for_folder(agent.as_str().into(), name.into(), root.to_str().ok_or_else(invalid)?.into())
        .map_err(Into::into)
}

/// A No-project Run's project identity is its own agent identity. Its folder
/// is an execution workspace, never an entry in the project catalog. The
/// existing authority comparison still fences its filesystem identity.
pub(crate) fn execution_project(state: &ServiceState, catalog: &ProjectCatalog, receipt: &AgentSpawnJournalReceiptV1) -> Result<ProjectAuthority, String> {
    if receipt.plan.authority.project_id.as_str() == receipt.plan.agent_id.as_str() {
        let root = state.agent_directory_root.join(receipt.plan.agent_id.as_str());
        return ProjectAuthority::for_folder(receipt.plan.agent_id.as_str().into(), receipt.plan.request.agent_name.clone(), root.to_str().ok_or("agent_spawn_project_path_invalid")?.into()).map_err(str::to_owned);
    }
    catalog.project(receipt.plan.authority.project_id.as_str()).ok_or_else(|| "agent_spawn_project_not_found".into())
}

fn place_projection(receipt: &AgentSpawnJournalReceiptV1, root: &Path) -> Value {
    if receipt.plan.authority.project_id.as_str() == receipt.plan.agent_id.as_str() {
        json!({"kind":"no_project", "path": root})
    } else {
        json!({"kind":"project", "path":root, "projectId":receipt.plan.authority.project_id})
    }
}

pub(crate) async fn add_status(state: &ServiceState, receipt: &AgentSpawnJournalReceiptV1, response: &mut Value) -> Result<(), String> {
    let catalog = crate::projects_catalog(state).await?;
    let project = execution_project(state, &catalog, receipt)?;
    response["place"] = place_projection(receipt, project.root());
    let (opened, _) = crate::phone_hub::personal_ops::opened(state, None).await.map_err(|_| "team_storage_failed")?;
    let client = note_client_id(receipt).map_err(|_| "agent_spawn_request_invalid")?;
    response["conversation"] = opened.start_note(client).await.map_err(|_| "team_storage_failed")?
        .map_or(Value::Null, |(conversation, seq)| json!({"conversation":conversation,"seq":seq}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_use_the_note_and_skip_occupied_names() {
        let occupied = BTreeSet::from(["write-the-release-notes".into(), "write-the-release-notes-2".into()]);
        assert_eq!(name_from_note("Write the release notes, please", &occupied), "write-the-release-notes-3");
        assert_eq!(name_from_note(" !!! ", &BTreeSet::new()), "agent");
    }
}
