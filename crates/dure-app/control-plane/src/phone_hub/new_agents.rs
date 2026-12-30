//! The paired phone adapts New to the same Run owner as desktop and CLI.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::chats::BackendChats;
use crate::agent_start;
use crate::agent_start_queue;
use crate::refusal_record::AskedStart;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState};
use dure_app::{
    AGENT_START_QUEUE_ENQUEUE_OPERATION, AGENT_START_QUEUE_GET_OPERATION,
    AGENT_START_QUEUE_LIST_OPERATION, AGENT_START_QUEUE_REMOVE_OPERATION,
    AGENT_START_QUEUE_REORDER_OPERATION, AGENT_START_QUEUE_START_NOW_OPERATION,
    AgentExecutionProfileV1, AgentIdV1, AgentSpawnJournalStore, DomainStore,
    ProviderCredentialProfileStore, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderLaunchPermissionOverrideV1, ProviderRecoverySignedOutV1, ProviderRecoveryStore,
};
use dure_hub_protocol::HubCatalog;
use dure_hub_protocol::agent_spawn::{
    Ask, CAPABILITY, Failure, MAX_ANSWER_BYTES, MAX_CHOICES, QUEUE_CAPABILITY,
};
use dure_phone_hub::agent_spawn::AgentSpawnBackend;
use dure_phone_hub::permission::{Asks, ENDED};
use serde_json::{Value, json};

/// Time limit for live provider sign-in checks when building the phone's
/// New-agent account list; if a provider CLI stalls, the list falls back to
/// what this host's stored records already say.
const NEW_AGENT_LOGIN_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HELD_QUEUE_UNDOS: usize = 32;
const QUEUE_UNDO_TTL: Duration = Duration::from_secs(600);

struct HeldQueueUndo {
    token: String,
    queue_id: String,
    removed_answer: Value,
    restore: Value,
    previous_position: usize,
    created_at: Instant,
    used_by_key: Option<String>,
}

pub(super) struct NewAgents {
    phones: Arc<BackendChats>,
    undos: Arc<Mutex<VecDeque<HeldQueueUndo>>>,
}
impl NewAgents {
    pub(super) fn new(phones: Arc<BackendChats>) -> Self {
        Self {
            phones,
            undos: Arc::new(Mutex::new(VecDeque::new())),
        }
    }
}
impl AgentSpawnBackend for NewAgents {
    fn offered(&self) -> bool {
        self.phones.backend().is_ok()
            && crate::control_plane_capabilities()
                .iter()
                .any(|cap| cap == CAPABILITY)
    }
    fn queue_offered(&self) -> bool {
        self.offered()
            && crate::control_plane_capabilities()
                .iter()
                .any(|cap| cap == QUEUE_CAPABILITY)
    }
    fn request(
        &self,
        ask: Ask,
        mut body: Value,
        catalog: Option<HubCatalog>,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, Failure> {
        let permission = asks.permission();
        let undos = Arc::clone(&self.undos);
        let operation = match ask {
            Ask::Start => "agent_spawn.start",
            Ask::Status => "agent_spawn.status",
            Ask::Offer => "projects.list",
            Ask::QueueList => AGENT_START_QUEUE_LIST_OPERATION,
            Ask::QueueGet => AGENT_START_QUEUE_GET_OPERATION,
            Ask::QueueStartNow => AGENT_START_QUEUE_START_NOW_OPERATION,
            Ask::QueueReorder => AGENT_START_QUEUE_REORDER_OPERATION,
            Ask::QueueRemove => AGENT_START_QUEUE_REMOVE_OPERATION,
            Ask::QueueUndo => AGENT_START_QUEUE_ENQUEUE_OPERATION,
        };
        self.phones
            .run_full(operation, within, asks, |state| async move {
                let required = if ask.is_queue() {
                    QUEUE_CAPABILITY
                } else {
                    CAPABILITY
                };
                if !crate::control_plane_capabilities()
                    .iter()
                    .any(|cap| cap == required)
                {
                    return Err(BackendDispatchError::terminal(
                        "backend_expectation_mismatch",
                    ));
                }
                if permission
                    .as_ref()
                    .is_some_and(|permission| !permission.holds())
                {
                    return Err(
                        BackendDispatchError::terminal("phone_not_paired").with_message(ENDED)
                    );
                }
                match ask {
                    Ask::Start => {
                        // Construct the backend claim here. A phone supplies only
                        // the selected identity, never a session or bearer material.
                        if let Some(id) =
                            body.pointer("/parentClaim/agentId").and_then(Value::as_str)
                        {
                            let id = AgentIdV1::new(id).map_err(|_| {
                                BackendDispatchError::terminal("agent_spawn_request_invalid")
                            })?;
                            if state
                                .store
                                .agent(&id)
                                .await
                                .map_err(|error| BackendDispatchError::from(error.to_string()))?
                                .is_none()
                            {
                                return Err(BackendDispatchError::terminal(
                                    "agent_spawn_request_invalid",
                                ));
                            }
                            body["parentClaim"] = json!({ "agentId": id });
                        }
                        // No hub state lock is held across the Run. Its personal
                        // store can acquire the hub's workspace in the usual way.
                        let authority = BackendRequestAuthority {
                            backend_id: state.descriptor.backend_id.clone(),
                            generation: state.descriptor.generation.clone(),
                        };
                        let paired = || match &permission {
                            Some(permission) if !permission.holds() => {
                                Err(BackendDispatchError::terminal("phone_not_paired")
                                    .with_message(ENDED))
                            }
                            _ => Ok(()),
                        };
                        paired()?;
                        agent_start::end_refused(&state, &authority, &mut body).await?;
                        let place = agent_start::follow_choice(&state, &mut body).await;
                        // The checks can take a while.
                        paired()?;
                        let asked = AskedStart::of(agent_start::OPERATION, &body);
                        let mut answer = agent_start::start(
                            &state,
                            &authority,
                            agent_start::Source::Phone,
                            &body,
                        )
                        .await;
                        if let Some(asked) = asked {
                            asked.answered(&state, &answer);
                        }
                        if let Ok(answer) = &mut answer {
                            agent_start::tell_place(answer, place);
                            agent_start::tell_refusal(&state, answer).await;
                        }
                        answer
                    }
                    Ask::Status => {
                        let body = serde_json::from_value(body).map_err(|_| {
                            BackendDispatchError::terminal("agent_spawn_status_request_invalid")
                        })?;
                        let mut answer = crate::show_agent_spawn(&state, body)
                            .await
                            .map_err(BackendDispatchError::from)?;
                        agent_start::tell_refusal(&state, &mut answer).await;
                        Ok(answer)
                    }
                    Ask::Offer => offer(&state, body, catalog).await,
                    Ask::QueueList
                    | Ask::QueueGet
                    | Ask::QueueStartNow
                    | Ask::QueueReorder
                    | Ask::QueueRemove
                    | Ask::QueueUndo => {
                        let authority = BackendRequestAuthority {
                            backend_id: state.descriptor.backend_id.clone(),
                            generation: state.descriptor.generation.clone(),
                        };
                        queue_request(&state, &authority, ask, body, &undos, permission.as_ref())
                            .await
                    }
                }
            })
            .map_err(|error| Failure {
                code: error.code,
                message: error.message,
                details: error.details,
                disposition: serde_json::to_value(error.disposition)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "retry_same".into()),
            })
    }
}

async fn queue_request(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    ask: Ask,
    body: Value,
    undos: &Mutex<VecDeque<HeldQueueUndo>>,
    permission: Option<&dure_phone_hub::permission::PhonePermission>,
) -> Result<Value, BackendDispatchError> {
    let caps = vec![QUEUE_CAPABILITY.to_string()];
    let paired = || match permission {
        Some(permission) if !permission.holds() => {
            Err(BackendDispatchError::terminal("phone_not_paired").with_message(ENDED))
        }
        _ => Ok(()),
    };
    match ask {
        Ask::QueueList => {
            agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_LIST_OPERATION,
                &caps,
                &body,
            )
            .await
        }
        Ask::QueueGet => {
            let mut result = agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_GET_OPERATION,
                &caps,
                &body,
            )
            .await?;
            // Keep desktop-only restore fields (attachments, setupCommand) on the computer.
            if let Some(item) = result.get_mut("item").and_then(Value::as_object_mut) {
                item.remove("restore");
            }
            Ok(result)
        }
        Ask::QueueStartNow => {
            paired()?;
            let result = agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_START_NOW_OPERATION,
                &caps,
                &body,
            )
            .await?;
            Ok(project_phone_start_now(&result))
        }
        Ask::QueueReorder => {
            paired()?;
            agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_REORDER_OPERATION,
                &caps,
                &body,
            )
            .await
        }
        Ask::QueueRemove => {
            paired()?;
            let queue_id = body["queueId"].as_str().unwrap_or("").to_owned();
            // Generate the Undo token before removing so a removal without a token cannot happen.
            let token = generate_undo_token().map_err(BackendDispatchError::from)?;
            let previous_position = state
                .store
                .queued_agent_starts()
                .await
                .ok()
                .and_then(|items| {
                    items
                        .iter()
                        .position(|entry| entry.queue_id().as_str() == queue_id)
                        .map(|index| index + 1)
                })
                .unwrap_or(0);
            let removed = agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_REMOVE_OPERATION,
                &caps,
                &body,
            )
            .await;
            let mut result = match removed {
                Ok(result) => result,
                Err(error) if error.code == "agent_start_queue_not_found" => {
                    let mut guard = undos.lock().unwrap_or_else(|e| e.into_inner());
                    prune_undos(&mut guard);
                    if let Some(held) = guard
                        .iter()
                        .rev()
                        .find(|entry| entry.queue_id == queue_id && entry.used_by_key.is_none())
                    {
                        return Ok(held.removed_answer.clone());
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            };
            if let Some(obj) = result.as_object_mut()
                && let Some(restore) = obj.remove("restore").filter(Value::is_object)
            {
                obj.insert("undoToken".into(), json!(token));
                let removed_answer = Value::Object(obj.clone());
                let mut guard = undos.lock().unwrap_or_else(|e| e.into_inner());
                prune_undos(&mut guard);
                guard.retain(|entry| entry.queue_id != queue_id);
                while guard.len() >= MAX_HELD_QUEUE_UNDOS {
                    guard.pop_front();
                }
                guard.push_back(HeldQueueUndo {
                    token,
                    queue_id,
                    removed_answer,
                    restore,
                    previous_position,
                    created_at: Instant::now(),
                    used_by_key: None,
                });
            }
            Ok(result)
        }
        Ask::QueueUndo => {
            paired()?;
            let Some(idempotency_key) = body["idempotencyKey"].as_str().map(str::to_owned) else {
                return Err(BackendDispatchError::terminal(
                    "agent_spawn_request_invalid",
                ));
            };
            let Some(undo_token) = body["undoToken"].as_str().map(str::to_owned) else {
                return Err(BackendDispatchError::terminal(
                    "agent_spawn_request_invalid",
                ));
            };
            let held = {
                let mut guard = undos.lock().unwrap_or_else(|e| e.into_inner());
                prune_undos(&mut guard);
                if let Some(entry) = guard.iter_mut().find(|entry| entry.token == undo_token) {
                    if let Some(existing) = &entry.used_by_key
                        && existing != &idempotency_key
                    {
                        return Err(
                            BackendDispatchError::terminal("agent_start_queue_not_found")
                                .with_message("That undo was already used."),
                        );
                    }
                    entry
                        .used_by_key
                        .get_or_insert_with(|| idempotency_key.clone());
                    Some((entry.restore.clone(), entry.previous_position))
                } else {
                    None
                }
            };
            let Some((restore, previous_position)) = held else {
                // After a backend restart, the in-memory undo token is gone, but a
                // previous Undo that succeeded already persisted the item (or its
                // launch receipt) under `queue_id_for_key(backend_id, idempotency_key)`.
                if let Some(existing) =
                    existing_undo_outcome(state, authority, &caps, &idempotency_key).await?
                {
                    return Ok(existing);
                }
                return Err(
                    BackendDispatchError::terminal("agent_start_queue_not_found")
                        .with_message("That undo is no longer available. Start it again in New."),
                );
            };
            paired()?;
            let enqueue_body = build_undo_enqueue_body(&restore, &idempotency_key)?;
            let caps = if enqueue_body["issue"].is_null() {
                caps
            } else {
                dure_app::agent_start_queue_capabilities(
                    AGENT_START_QUEUE_ENQUEUE_OPERATION,
                    &enqueue_body,
                )
                .map(str::to_owned)
                .collect()
            };
            let mut result = agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_ENQUEUE_OPERATION,
                &caps,
                &enqueue_body,
            )
            .await?;
            if result["alreadyStarted"] != Value::Bool(true)
                && previous_position > 0
                && let Some(queue_id) = result
                    .pointer("/item/queueId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                && let Some(current_position) = result
                    .pointer("/item/position")
                    .and_then(Value::as_u64)
                    .and_then(|pos| usize::try_from(pos).ok())
                && current_position > previous_position
            {
                restore_queue_position(
                    state,
                    authority,
                    &caps,
                    &queue_id,
                    previous_position,
                    current_position,
                    &mut result,
                )
                .await;
            }
            Ok(result)
        }
        Ask::Offer | Ask::Start | Ask::Status => {
            unreachable!("non-queue ask routed to queue_request")
        }
    }
}

fn project_phone_start_now(result: &Value) -> Value {
    let mut out = json!({
        "schemaVersion": 1,
        "queueId": result["queueId"],
        "alreadyStarted": result["alreadyStarted"] == Value::Bool(true),
    });
    let Some(obj) = out.as_object_mut() else {
        return out;
    };
    if result["alreadyStarted"] == Value::Bool(true) {
        if let Some(agent_id) = result["agentId"].as_str() {
            obj.insert("agentId".into(), json!(agent_id));
        }
        if let Some(operation_id) = result["operationId"].as_str() {
            obj.insert("operationId".into(), json!(operation_id));
        }
        return out;
    }
    if let Some(receipt) = result.pointer("/started/receipt") {
        if let Some(agent_id) = receipt.pointer("/plan/agentId").and_then(Value::as_str) {
            obj.insert("agentId".into(), json!(agent_id));
        }
        if let Some(operation_id) = receipt.get("operationId").and_then(Value::as_str) {
            obj.insert("operationId".into(), json!(operation_id));
            if receipt["state"] == "retry_required"
                && receipt
                    .pointer("/recovery/error_code")
                    .and_then(Value::as_str)
                    == Some(crate::folder_questions::WAITING)
            {
                obj.insert("folderQuestion".into(), json!(operation_id));
            }
        }
    }
    out
}

fn build_undo_enqueue_body(
    restore: &Value,
    idempotency_key: &str,
) -> Result<Value, BackendDispatchError> {
    let mut start = restore.get("start").cloned().unwrap_or(Value::Null);
    let Some(start_obj) = start.as_object_mut() else {
        return Err(BackendDispatchError::terminal(
            "agent_spawn_request_invalid",
        ));
    };
    start_obj.insert("idempotencyKey".into(), json!(idempotency_key));
    let mut body = json!({
        "schemaVersion": 1,
        "idempotencyKey": idempotency_key,
        "start": start,
        "source": restore.get("source").cloned().unwrap_or_else(|| json!("desktop_or_cli")),
    });
    if let Some(obj) = body.as_object_mut() {
        if let Some(issue) = restore["issue"].as_str() {
            obj.insert("issue".into(), json!(issue));
        }
        if restore["permissionInherited"] == Value::Bool(true) {
            obj.insert("permissionInherited".into(), json!(true));
        }
        if let Some(notify) = restore["notify"].as_str() {
            obj.insert("notify".into(), json!(notify));
        }
        if restore["noRecovery"] == Value::Bool(true) {
            obj.insert("noRecovery".into(), json!(true));
        }
        if restore["ephemeral"] == Value::Bool(true) {
            obj.insert("ephemeral".into(), json!(true));
        }
    }
    Ok(body)
}

async fn restore_queue_position(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    caps: &[String],
    queue_id: &str,
    target_position: usize,
    mut current_position: usize,
    enqueue_result: &mut Value,
) {
    let mut last_items: Option<Value> = None;
    if target_position == 1 {
        let body = json!({ "schemaVersion": 1, "queueId": queue_id, "move": "first" });
        if let Ok(moved) = agent_start_queue::invoke_operation(
            state,
            authority,
            AGENT_START_QUEUE_REORDER_OPERATION,
            caps,
            &body,
        )
        .await
        {
            last_items = moved.get("items").cloned();
        }
    } else {
        let steps = (current_position - target_position).min(128);
        for _ in 0..steps {
            if current_position <= target_position {
                break;
            }
            let body = json!({ "schemaVersion": 1, "queueId": queue_id, "move": "up" });
            let Ok(moved) = agent_start_queue::invoke_operation(
                state,
                authority,
                AGENT_START_QUEUE_REORDER_OPERATION,
                caps,
                &body,
            )
            .await
            else {
                break;
            };
            let next_pos = moved["position"]
                .as_u64()
                .and_then(|pos| usize::try_from(pos).ok())
                .unwrap_or(current_position);
            last_items = moved.get("items").cloned();
            if next_pos >= current_position {
                break;
            }
            current_position = next_pos;
        }
    }
    if let Some(updated) = last_items
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|items| items.iter().find(|item| item["queueId"] == queue_id))
        .cloned()
    {
        enqueue_result["item"] = updated;
    }
}

async fn existing_undo_outcome(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    caps: &[String],
    idempotency_key: &str,
) -> Result<Option<Value>, BackendDispatchError> {
    let Ok(queue_id) = dure_app::queue_id_for_key(&authority.backend_id, idempotency_key) else {
        return Ok(None);
    };
    let get_body = json!({ "schemaVersion": 1, "queueId": queue_id.as_str() });
    if let Ok(mut found) = agent_start_queue::invoke_operation(
        state,
        authority,
        AGENT_START_QUEUE_GET_OPERATION,
        caps,
        &get_body,
    )
    .await
        && found
            .pointer("/item/idempotencyKey")
            .and_then(Value::as_str)
            == Some(idempotency_key)
    {
        if let Some(item) = found.get_mut("item").and_then(Value::as_object_mut) {
            item.remove("restore");
            item.remove("note");
        }
        return Ok(Some(found));
    }
    if let Ok(Some(receipt)) = state
        .store
        .agent_spawn_receipt_by_idempotency_key(idempotency_key)
        .await
    {
        let already_started = matches!(
            receipt.state,
            dure_app::AgentSpawnJournalStateV1::Succeeded
                | dure_app::AgentSpawnJournalStateV1::PromptDeliveryUncertain
        ) || (receipt.state
            == dure_app::AgentSpawnJournalStateV1::RetryRequired
            && matches!(
                &receipt.recovery,
                dure_app::AgentSpawnRecoveryDirectiveV1::RetryRequired { error_code, .. }
                    if error_code == crate::folder_questions::WAITING
            ));
        if already_started {
            return Ok(Some(json!({
                "schemaVersion": 1,
                "alreadyStarted": true,
                "queueId": queue_id,
                "agentId": receipt.plan.agent_id,
                "operationId": receipt.operation_id,
            })));
        }
    }
    Ok(None)
}

fn prune_undos(undos: &mut VecDeque<HeldQueueUndo>) {
    undos.retain(|entry| entry.created_at.elapsed() <= QUEUE_UNDO_TTL);
}

fn generate_undo_token() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|err| format!("failed to generate undo token: {err}"))?;
    let mut token = String::with_capacity(5 + bytes.len() * 2);
    token.push_str("undo-");
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut token, "{byte:02x}");
    }
    Ok(token)
}

fn offer_permissions(
    result: &mut Value,
    provider: &ProviderIdV1,
    saved: ProviderLaunchPermissionOverrideV1,
) {
    let permissions = dure_provider_adapter::native_provider_launch_overrides(provider);
    let mode = if permissions.contains(&saved) {
        saved
    } else {
        ProviderLaunchPermissionOverrideV1::RequireApprovals
    };
    if permissions.contains(&mode) {
        result["defaults"]["permissionOverride"] = json!(mode);
    }
    result["permissions"] = json!(permissions);
    result["commandApproval"] = json!(dure_provider_adapter::native_provider_command_approval(
        provider
    ));
    // Present only while the questions stay in the provider's own terminal.
    if dure_provider_adapter::terminal_approval_option(provider.as_str()).is_some() {
        result["commandApprovalInTerminal"] = json!(true);
    }
}

async fn offer(
    state: &ServiceState,
    body: Value,
    catalog: Option<HubCatalog>,
) -> Result<Value, BackendDispatchError> {
    let projects = crate::projects_catalog(state).await?;
    let mut result = json!({
        "schemaVersion": 1, "projects": [], "agents": [], "providers": [], "accounts": [],
        "models": [], "efforts": [], "permissions": [],
        "defaults": {}, "truncated": false,
    });
    let listed: Vec<_> = projects
        .projects()
        .take(MAX_CHOICES + 1)
        .map(|project| {
            json!({
                "projectId": project.projection().id, "name": project.projection().display_name,
                "pathHint": project.root().to_string_lossy(),
            })
        })
        .collect();
    result["projects"] = json!(listed);
    result["providers"] = json!(
        dure_provider_adapter::reviewed_native_provider_ids()
            .map(|provider| json!({
                "providerId": provider, "label": provider,
            }))
            .collect::<Vec<_>>()
    );
    if let Some(catalog) = catalog {
        let (agents, incomplete) = agents(state, &catalog).await?;
        result["agents"] = agents;
        result["truncated"] = json!(incomplete);
    }
    // Without a provider selection these defaults are inherited, as in Run.
    // No desktop frontend preferences or alternate defaults are consulted.
    if let Some(provider) = body["providerId"].as_str()
        && dure_provider_adapter::provider_shutdown_message(provider).is_none()
    {
        let provider = ProviderIdV1::new(provider)
            .map_err(|_| BackendDispatchError::terminal("agent_spawn_request_invalid"))?;
        let roots = (projects.projects().take(MAX_CHOICES))
            .map(|project| (project.projection().id.clone(), project.root().into()))
            .collect();
        let chosen = agent_start::chosen_projects(state, &provider, roots).await;
        if !chosen.is_empty() {
            result["cloudProjects"] = json!(chosen);
        }
        let defaults = state
            .store
            .provider_launch_defaults()
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let saved = ProviderLaunchPermissionOverrideV1::from_concrete(
            &defaults.resolve_permission_mode(&provider, None),
        );
        offer_permissions(&mut result, &provider, saved);
        let registered = state
            .store
            .provider_credential_profiles(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let names = state
            .store
            .provider_account_names(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let signed_out_reports = state
            .store
            .provider_recovery_signed_out(&provider)
            .await
            .unwrap_or_default();
        let chosen: Vec<_> = registered.iter().take(MAX_CHOICES).cloned().collect();
        let observed_by_generation = observe_accounts_for_offer(
            &state.credential_profiles,
            &provider,
            &chosen,
            signed_out_reports,
            crate::now_ms().unwrap_or_default(),
            NEW_AGENT_LOGIN_OBSERVATION_TIMEOUT,
        )
        .await;
        let mut accounts = vec![
            json!({"label": "Provider default", "executionProfile": {"kind": "provider_default"}}),
        ];
        let mut seen_accounts = BTreeSet::new();
        for profile in &chosen {
            if !seen_accounts.insert(&profile.credential_generation) {
                continue;
            }
            let label = agent_start::account_label(
                &names,
                &profile.reference_id,
                Some(&profile.credential_generation),
            );
            let observed = observed_by_generation.get(&profile.credential_generation);
            let is_signed_out = observed.is_some_and(|login| login.signed_in == Some(false));
            let signed_out_detail = is_signed_out
                .then(|| observed.and_then(|login| login.signed_out))
                .flatten();
            let login_expires_at_ms = (!is_signed_out)
                .then(|| observed.and_then(|login| login.login_expires_at_ms))
                .flatten();
            let usage = observed
                .and_then(|login| login.usage.as_ref())
                .and_then(|usage| usage.limiting_window())
                .map(|window| window.used_percent);
            let availability = if is_signed_out {
                "signed_out"
            } else if usage.is_some_and(|used| used >= 100.0) {
                "limit_reached"
            } else {
                "unknown"
            };
            let mut row = json!({"label": label, "executionProfile": {"kind":"credential_reference", "reference_id":profile.reference_id},
                "availability": availability, "usage":usage.map(|used|format!("{used:.0}%"))});
            if let Some(detail) = signed_out_detail {
                row["signedOut"] = json!(detail);
            }
            if let Some(expires_at_ms) = login_expires_at_ms {
                row["loginExpiresAtMs"] = json!(expires_at_ms);
            }
            accounts.push(row);
        }
        result["accounts"] = json!(accounts);
        let project_ids: Vec<dure_app::ProjectIdV1> = projects
            .projects()
            .take(MAX_CHOICES)
            .filter_map(|project| dure_app::ProjectIdV1::new(project.projection().id.clone()).ok())
            .collect();
        let project_accounts = offer_project_accounts(
            state,
            &provider,
            &project_ids,
            &chosen,
            &observed_by_generation,
            &projects
                .projects()
                .map(|p| {
                    (
                        p.projection().id.clone(),
                        p.projection().display_name.clone(),
                    )
                })
                .collect(),
            crate::now_ms().unwrap_or_default(),
        )
        .await;
        if !project_accounts.is_empty() {
            result["projectAccounts"] = json!(project_accounts);
        }
        if registered.len() > MAX_CHOICES {
            result["truncated"] = json!(true);
        }
        let mut request = json!({"schemaVersion":1,"providerId":provider});
        if let Some(reference) = body
            .pointer("/executionProfile/reference_id")
            .and_then(Value::as_str)
        {
            let profile = state
                .store
                .provider_credential_profile(&provider, reference)
                .await
                .map_err(|error| BackendDispatchError::from(error.to_string()))?
                .ok_or_else(|| {
                    BackendDispatchError::terminal("provider_credential_profile_unavailable")
                })?;
            // This locator stays inside the backend. The phone sees only the
            // registered reference and the public model projection below.
            request["credentialProfile"] = json!({"referenceId":reference,"profileDirectoryName":profile.profile_directory_name.as_str()});
        }
        {
            let catalog =
                crate::provider_model_catalog::read(request, &state.structured_runtimes).await?;
            let mut efforts = BTreeSet::new();
            let mut models = Vec::new();
            for model in catalog["models"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_CHOICES + 1)
            {
                if let Some(id) = model["value"].as_str() {
                    models
                        .push(json!({"id":id,"label":model["displayName"].as_str().unwrap_or(id)}));
                }
                for effort in model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    efforts.insert(effort.to_owned());
                }
            }
            result["models"] = json!(models);
            result["efforts"] = json!(efforts);
        }
    }
    bound_offer(&mut result);
    Ok(result)
}

/// Work's existing catalog supplies current rows. Relations still come from
/// the backend's manager owner; an unreachable box is never treated as ended.
async fn agents(
    state: &ServiceState,
    catalog: &HubCatalog,
) -> Result<(Value, bool), BackendDispatchError> {
    let mut incomplete = catalog
        .unreachable
        .iter()
        .any(|row| row.box_id == super::THIS_BOX_ID);
    let mut identities = BTreeMap::new();
    for row in catalog
        .sessions
        .iter()
        .filter(|row| row.box_id == super::THIS_BOX_ID)
    {
        let id = match row
            .presentation
            .as_ref()
            .and_then(|shown| shown.agent_id.as_deref())
        {
            Some(id) => AgentIdV1::new(id).ok(),
            None => {
                crate::agent_runtime_session_lookup::session_agent(
                    state,
                    &row.session_id,
                    &row.workspace_id,
                )
                .await
            }
        };
        if let Some(id) = id {
            identities.insert(
                id,
                (
                    row.presentation
                        .as_ref()
                        .and_then(|shown| shown.project_id.clone()),
                    !matches!(row.lifecycle.as_str(), "ended" | "exited"),
                ),
            );
        }
        if identities.len() > MAX_CHOICES {
            incomplete = true;
            break;
        }
    }
    for row in catalog
        .chat_sessions
        .iter()
        .filter(|row| row.box_id == super::THIS_BOX_ID && row.runs_on.is_none())
    {
        if identities.len() > MAX_CHOICES {
            incomplete = true;
            break;
        }
        if let Ok(id) = AgentIdV1::new(&row.agent_id) {
            identities.insert(
                id,
                (
                    row.presentation
                        .as_ref()
                        .and_then(|shown| shown.project_id.clone()),
                    true,
                ),
            );
        }
    }
    let mut leads = BTreeSet::new();
    for id in identities.keys() {
        if let Some(manager) = crate::agent_manager::manager_of(&state.store, id).await? {
            leads.insert(manager);
        }
    }
    let mut agents = Vec::new();
    for (id, (project, current)) in identities.into_iter().take(MAX_CHOICES + 1) {
        if let Some(agent) = state
            .store
            .agent(&id)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?
        {
            let project = match project {
                Some(project) => Some(project),
                None => state
                    .store
                    .workspace(&agent.workspace_id)
                    .await
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?
                    .map(|workspace| workspace.project_id.to_string()),
            };
            let name = state.phone_hub.agent_name(&state.store, agent).await;
            agents.push(json!({"agentId":id,"name":name,"projectId":project,"current":current,"leads":leads.contains(&id)}));
        }
    }
    Ok((json!(agents), incomplete))
}

/// Count bounds and an encoded-byte bound both apply. No identifier is cut.
fn bound_offer(offer: &mut Value) {
    const LISTS: [&str; 7] = [
        "projects",
        "agents",
        "providers",
        "accounts",
        "models",
        "efforts",
        "permissions",
    ];
    for key in LISTS {
        if let Some(list) = offer[key].as_array_mut() {
            if list.len() > MAX_CHOICES {
                list.truncate(MAX_CHOICES);
                offer["truncated"] = json!(true);
            }
        }
    }
    while serde_json::to_vec(offer).map_or(usize::MAX, |bytes| bytes.len())
        > MAX_ANSWER_BYTES - 1024
    {
        let key = LISTS
            .iter()
            .filter(|key| offer[**key].as_array().is_some_and(|list| !list.is_empty()))
            .max_by_key(|key| serde_json::to_vec(&offer[**key]).map_or(0, |bytes| bytes.len()));
        let Some(key) = key else {
            break;
        };
        offer[*key].as_array_mut().expect("list selected").pop();
        offer["truncated"] = json!(true);
    }
    // Prune projectAccounts entries for any projects dropped during bounding.
    if let Some(map) = offer.get("projectAccounts").and_then(Value::as_object) {
        let kept: BTreeSet<&str> = offer["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.get("projectId").and_then(Value::as_str))
            .collect();
        let filtered: serde_json::Map<String, Value> = map
            .iter()
            .filter(|(id, _)| id.is_empty() || kept.contains(id.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if filtered.is_empty() {
            if let Some(obj) = offer.as_object_mut() {
                obj.remove("projectAccounts");
            }
        } else {
            offer["projectAccounts"] = Value::Object(filtered);
        }
    }
}

/// Computes per-project allowed accounts (or unreadable state) for `provider`
/// across all listed projects, so the phone's New screen never works out sets
/// itself or issues a second request when the project changes (#4643).
async fn offer_project_accounts(
    state: &ServiceState,
    provider: &ProviderIdV1,
    project_ids: &[dure_app::ProjectIdV1],
    chosen: &[ProviderCredentialProfileV1],
    observed_by_generation: &BTreeMap<
        String,
        crate::provider_login_observation::RegisteredLoginObservationV1,
    >,
    project_names: &BTreeMap<String, String>,
    now_ms: i64,
) -> BTreeMap<String, Value> {
    match crate::project_accounts::any_records_exist(&state.home) {
        Ok(false) => return BTreeMap::new(),
        Err(_) => {
            return unreadable_project_accounts(project_ids);
        }
        Ok(true) => {}
    }
    let default_identity = if dure_app::provider_reports_account_identity(provider) {
        state
            .credential_profiles
            .observe_profile_login(provider, &AgentExecutionProfileV1::ProviderDefault, now_ms)
            .await
            .and_then(|login| login.group_identity)
    } else {
        None
    };
    offer_project_accounts_in(
        &state.home,
        provider,
        project_ids,
        chosen,
        observed_by_generation,
        project_names,
        default_identity.as_deref(),
    )
}

fn unreadable_project_accounts(project_ids: &[dure_app::ProjectIdV1]) -> BTreeMap<String, Value> {
    project_ids
        .iter()
        .map(ToString::to_string)
        .chain(std::iter::once(String::new()))
        .map(|id| (id, json!({ "unreadable": true })))
        .collect()
}

fn offer_project_accounts_in(
    home: &std::path::Path,
    provider: &ProviderIdV1,
    project_ids: &[dure_app::ProjectIdV1],
    chosen: &[ProviderCredentialProfileV1],
    observed_by_generation: &BTreeMap<
        String,
        crate::provider_login_observation::RegisteredLoginObservationV1,
    >,
    project_names: &BTreeMap<String, String>,
    default_identity: Option<&str>,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    match crate::project_accounts::any_records_exist(home) {
        Ok(false) => return out,
        Err(_) => return unreadable_project_accounts(project_ids),
        Ok(true) => {}
    }
    let mut identities = dure_app::ProviderRecoveryAccountIdentitiesV1::default();
    if let Some(id) = default_identity {
        identities.insert(dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1, id);
    }
    for profile in chosen {
        if let Some(id) = observed_by_generation
            .get(&profile.credential_generation)
            .and_then(|login| login.provider_identity.as_deref())
        {
            identities.insert_profile(
                profile.reference_id.clone(),
                profile.credential_generation.clone(),
                id,
            );
        }
    }
    // Project IDs are nonempty. The empty key covers No project and folders
    // whose project isn't known until the computer resolves the start.
    for project in project_ids.iter().map(Some).chain(std::iter::once(None)) {
        let project_id = project.map_or("", dure_app::ProjectIdV1::as_str);
        let set = match crate::project_accounts::effective_set_in(home, project) {
            Ok(set) if !set.needs_check() => continue,
            Ok(set) => set,
            Err(_) => {
                out.insert(project_id.to_string(), json!({ "unreadable": true }));
                continue;
            }
        };

        let mut allowed = Vec::new();
        if dure_app::decide_account_start(
            &set,
            provider,
            &AgentExecutionProfileV1::ProviderDefault,
            chosen,
            &identities,
        ) == dure_app::ProjectAccountDecisionV1::Allowed
        {
            allowed.push(dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1.to_owned());
        }
        let mut seen = BTreeSet::new();
        for profile in chosen {
            if !seen.insert(&profile.credential_generation) {
                continue;
            }
            if dure_app::decide_account_start(
                &set,
                provider,
                &profile.execution_profile(),
                chosen,
                &identities,
            ) == dure_app::ProjectAccountDecisionV1::Allowed
            {
                allowed.push(profile.reference_id.clone());
            }
        }
        let mut result = json!({"allowed":allowed});
        if !set.is_restricted() {
            // Only keeps narrow this project. Without this field it has a set.
            result["restricted"] = json!(false);
        }
        // An account outside the project's own set isn't missing for its keep.
        let own_set = set.clone().without_keeps();
        let mut seen = BTreeSet::new();
        let mut kept = Vec::new();
        for login in std::iter::once(AgentExecutionProfileV1::ProviderDefault).chain(
            chosen
                .iter()
                .filter(|p| seen.insert(&p.credential_generation))
                .map(|p| p.execution_profile()),
        ) {
            if dure_app::decide_account_start(&own_set, provider, &login, chosen, &identities)
                != dure_app::ProjectAccountDecisionV1::Allowed
            {
                continue;
            }
            let Some(reason) = set.keep_refusal(provider, &login, chosen, &identities) else {
                continue;
            };
            let projects = match reason {
                dure_app::KeepRefusal::KeptFor(ids) => ids,
                dure_app::KeepRefusal::Unreadable => &[],
            };
            // Names, never IDs: the phone's list of projects can be cut.
            let names: Vec<_> = projects
                .iter()
                .filter_map(|id| project_names.get(id.as_str()))
                .collect();
            kept.push(json!({
                "accountId":login.reference_id().unwrap_or(dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1),
                "keptFor":names
            }));
        }
        if !kept.is_empty() {
            result["keptAccounts"] = json!(kept);
        }
        out.insert(project_id.to_string(), result);
    }
    out
}

/// Observes registered logins for the New-agent account list within `timeout`.
/// If live provider sign-in checks do not answer in time, falls back to what
/// this host's stored usage records and Agent sign-out reports already say.
async fn observe_accounts_for_offer<S: ProviderCredentialProfileStore>(
    profiles: &crate::provider_credential_profile::ProviderCredentialProfileRegistry<S>,
    provider: &ProviderIdV1,
    chosen: &[ProviderCredentialProfileV1],
    signed_out_reports: Vec<ProviderRecoverySignedOutV1>,
    now_ms: i64,
    timeout: Duration,
) -> BTreeMap<String, crate::provider_login_observation::RegisteredLoginObservationV1> {
    if let Ok((observed_logins, _)) = tokio::time::timeout(
        timeout,
        profiles.observe_registered_logins_with_reports(
            provider,
            chosen,
            signed_out_reports.clone(),
            true,
            now_ms,
        ),
    )
    .await
    {
        return observed_logins
            .into_iter()
            .map(|login| (login.credential_generation.clone(), login))
            .collect();
    }
    let mut fallback = BTreeMap::new();
    for profile in chosen {
        if fallback.contains_key(&profile.credential_generation) {
            continue;
        }
        let execution = AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id.clone(),
            credential_generation: None,
        };
        let observed = profiles
            .observe_profile_login(provider, &execution, now_ms)
            .await;
        let mut entry = crate::provider_login_observation::RegisteredLoginObservationV1 {
            first_setup_open: None,
            credential_generation: profile.credential_generation.clone(),
            signed_in: observed.as_ref().and_then(|login| login.signed_in),
            signed_out: observed
                .as_ref()
                .filter(|login| login.signed_in == Some(false))
                .and_then(|login| login.signed_out),
            login_expires_at_ms: None,
            confirmed: false,
            renewed_at_ms: observed
                .as_ref()
                .and_then(|login| login.usage.captured_at_ms),
            usage: observed
                .as_ref()
                .map(|login| login.usage.clone())
                .filter(|usage| !usage.is_unknown()),
            organization: observed
                .as_ref()
                .and_then(|login| login.organization.clone()),
            provider_identity: observed.and_then(|login| login.group_identity),
        };
        for report in &signed_out_reports {
            entry.apply_signed_out_report(report);
        }
        fallback.insert(profile.credential_generation.clone(), entry);
    }
    fallback
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_credential_profile::{
        NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
        ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
        RegisterProviderCredentialProfileBodyV1,
    };
    use crate::provider_login_observation::{
        LoginSignedOutV1, ProviderLoginObservationV1, SignedOutObservation, StoredLoginV1,
    };
    use dure_app_sqlite::SqliteDomainStore;
    use hmux_client::ProviderStateEnvironment;
    use std::path::Path;
    use std::pin::Pin;

    #[test]
    fn undo_without_an_issue_keeps_the_original_enqueue_shape() {
        let restore =
            json!({"start":{"idempotencyKey":"old","note":"task"},"permissionInherited":true});
        assert_eq!(
            build_undo_enqueue_body(&restore, "undo").unwrap(),
            json!({
                "schemaVersion":1, "idempotencyKey":"undo", "source":"desktop_or_cli",
                "start":{"idempotencyKey":"undo","note":"task"}, "permissionInherited":true
            })
        );
    }

    #[test]
    fn approval_switch_capability_is_published() {
        assert!(
            crate::control_plane_capabilities()
                .contains(&"agent_spawn.command_approval.v1".to_owned())
        );
    }

    #[test]
    fn approval_offer_preserves_saved_choices_and_says_where_questions_appear() {
        use ProviderLaunchPermissionOverrideV1::*;
        for (id, saved, in_terminal) in [
            ("oh-my-pi", RequireApprovals, json!(true)),
            ("oh-my-pi", BypassApprovals, json!(true)),
            ("cline", RequireApprovals, Value::Null),
        ] {
            let mut offer = json!({});
            offer_permissions(&mut offer, &ProviderIdV1::new(id).unwrap(), saved);
            assert_eq!(offer["defaults"]["permissionOverride"], json!(saved));
            assert_eq!(offer["commandApproval"], "asks");
            assert_eq!(
                offer["permissions"],
                json!([RequireApprovals, BypassApprovals])
            );
            assert_eq!(offer["commandApprovalInTerminal"], in_terminal, "{id}");
        }
    }

    struct HangingSignInCheck {
        native: NativeProviderCredentialProfileLaunchPreparer,
    }

    impl ProviderCredentialProfileLaunchPreparer for HangingSignInCheck {
        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.native.prepare(provider_id, directory)
        }

        fn observe_login(
            &self,
            provider_id: &ProviderIdV1,
            directory: Option<&Path>,
            reference_ids: &[String],
            observed_at_ms: i64,
        ) -> ProviderLoginObservationV1 {
            self.native
                .observe_login(provider_id, directory, reference_ids, observed_at_ms)
        }

        fn stored_login<'a>(
            &'a self,
            _: &'a ProviderIdV1,
            _: &'a ProviderStateEnvironment,
        ) -> Pin<Box<dyn std::future::Future<Output = StoredLoginV1> + Send + 'a>> {
            Box::pin(async {
                StoredLoginV1 {
                    present: Some(true),
                    written_at_ms: None,
                    covers_every_store: false,
                }
            })
        }

        fn login_signed_in<'a>(
            &'a self,
            _: &'a ProviderIdV1,
            _: &'a ProviderStateEnvironment,
            _: i64,
        ) -> Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn new_agent_account_observation_falls_back_to_records_when_provider_check_hangs() {
        let root = tempfile::tempdir().unwrap();
        let dure_home = root.path().to_path_buf();
        dure_private_files::create_private_directory(&dure_home.join("accounts")).unwrap();
        dure_private_files::create_private_directory(&dure_home.join("accounts/claude-work"))
            .unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(dure_home.join("store.sqlite"))
                .await
                .unwrap(),
        );
        let service = ProviderCredentialProfileRegistry::with_launch_preparer(
            dure_home.clone(),
            store,
            Arc::new(HangingSignInCheck {
                native: NativeProviderCredentialProfileLaunchPreparer::new(
                    dure_home.clone(),
                    Some(dure_home),
                ),
            }),
        );
        let provider = ProviderIdV1::new("claude").unwrap();
        let profile = service
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "claude-work".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        let generation = profile.credential_generation.clone();
        let reports = vec![ProviderRecoverySignedOutV1 {
            profile: profile.clone(),
            signed_out_at_ms: 1_700_000_000_000,
        }];
        let observed = observe_accounts_for_offer(
            &service,
            &provider,
            &[profile],
            reports,
            1_700_000_060_000,
            Duration::from_millis(50),
        )
        .await;
        let work = observed.get(&generation).expect("work account");
        assert_eq!(work.signed_in, Some(false));
        assert_eq!(
            work.signed_out,
            Some(LoginSignedOutV1 {
                since_ms: Some(1_700_000_000_000),
                last_seen: Some(SignedOutObservation::LoginRefused),
            })
        );
    }

    #[test]
    fn oversized_choice_lists_are_bounded_and_report_the_omission() {
        let mut offer = json!({"schemaVersion":1,"truncated":false,
            "agents":(0..MAX_CHOICES + 2).map(|id| json!({"agentId":format!("agent-{id}"),"name":"x".repeat(8192)})).collect::<Vec<_>>(),
            "models":(0..MAX_CHOICES + 2).map(|id| json!({"id":format!("model-{id}")})).collect::<Vec<_>>()});
        bound_offer(&mut offer);
        assert_eq!(offer["truncated"], true);
        assert!(offer["agents"].as_array().unwrap().len() <= MAX_CHOICES);
        assert!(offer["models"].as_array().unwrap().len() <= MAX_CHOICES);
        assert!(serde_json::to_vec(&offer).unwrap().len() <= MAX_ANSWER_BYTES - 1024);
        assert_eq!(offer["agents"][0]["agentId"], "agent-0");
    }

    #[test]
    fn bound_offer_prunes_project_accounts_for_trimmed_projects() {
        let mut projects = Vec::new();
        let mut project_accounts = serde_json::Map::new();
        for id in 0..(MAX_CHOICES + 2) {
            let pid = format!("proj-{id}");
            projects.push(json!({"projectId": pid, "name": pid, "pathHint": "/tmp"}));
            project_accounts.insert(pid, json!({"allowed": ["work"]}));
        }
        let mut offer = json!({
            "schemaVersion": 1,
            "truncated": false,
            "projects": projects,
            "projectAccounts": project_accounts,
        });
        bound_offer(&mut offer);
        let kept_ids: BTreeSet<&str> = offer["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["projectId"].as_str())
            .collect();
        let map = offer["projectAccounts"].as_object().unwrap();
        assert_eq!(map.len(), kept_ids.len());
        for key in map.keys() {
            assert!(kept_ids.contains(key.as_str()));
        }
    }

    #[test]
    fn offer_project_accounts_reports_allowed_empty_unreadable_and_omits_unrestricted() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let provider = ProviderIdV1::new("claude").unwrap();
        let p_restricted = dure_app::ProjectIdV1::new("proj-restricted").unwrap();
        let p_empty = dure_app::ProjectIdV1::new("proj-empty").unwrap();
        let p_unreadable = dure_app::ProjectIdV1::new("proj-unreadable").unwrap();
        let p_open = dure_app::ProjectIdV1::new("proj-open").unwrap();

        let profile_work = ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: provider.clone(),
            reference_id: "acct-work".into(),
            credential_generation: "gen-work".into(),
        };
        let profile_resigned = ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: provider.clone(),
            reference_id: "acct-resigned".into(),
            credential_generation: "gen-resigned".into(),
        };
        let chosen = vec![profile_work.clone(), profile_resigned.clone()];

        let obs = |generation: &str, id: Option<&str>| {
            crate::provider_login_observation::RegisteredLoginObservationV1 {
                first_setup_open: None,
                credential_generation: generation.into(),
                signed_in: Some(true),
                signed_out: None,
                login_expires_at_ms: None,
                confirmed: true,
                renewed_at_ms: None,
                usage: None,
                organization: None,
                provider_identity: id.map(str::to_owned),
            }
        };
        let mut observed = BTreeMap::new();
        observed.insert("gen-work".into(), obs("gen-work", Some("u-work\0org-co")));
        observed.insert(
            "gen-resigned".into(),
            obs("gen-resigned", Some("u-other\0org-personal")),
        );

        let all_ids = vec![
            p_restricted.clone(),
            p_empty.clone(),
            p_unreadable.clone(),
            p_open.clone(),
        ];

        let names = BTreeMap::from([("proj-restricted".into(), "Client App".into())]);

        // No records on disk -> empty map (field omitted).
        assert!(
            offer_project_accounts_in(home, &provider, &all_ids, &chosen, &observed, &names, None)
                .is_empty()
        );

        let path =
            crate::project_accounts::keep_for(home, "claude", "acct-work", "proj-restricted");
        let kept =
            offer_project_accounts_in(home, &provider, &all_ids, &chosen, &observed, &names, None);
        assert_eq!(
            kept["proj-open"]["allowed"],
            json!(["default", "acct-resigned"])
        );
        assert!(!kept.contains_key("proj-restricted"));
        assert_eq!(kept[""], kept["proj-open"]);
        // The phone gets the names, and that the project has no set of its own.
        assert_eq!(kept["proj-open"]["restricted"], false);
        assert_eq!(
            kept["proj-open"]["keptAccounts"],
            json!([{"accountId": "acct-work", "keptFor": ["Client App"]}])
        );
        // A project the computer can't name is left out, never sent as its ID.
        let unnamed = offer_project_accounts_in(
            home,
            &provider,
            &all_ids,
            &chosen,
            &observed,
            &BTreeMap::new(),
            None,
        );
        assert_eq!(
            unnamed["proj-open"]["keptAccounts"],
            json!([{"accountId": "acct-work", "keptFor": []}])
        );
        std::fs::remove_file(path).unwrap();
        // Write restricted, empty, and corrupt (unreadable) records; leave proj-open unrestricted.
        dure_provider_profile::write_project_accounts(
            home,
            &dure_app::ProjectAllowedAccountsRecordV1 {
                schema_version: dure_app::PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
                project_id: p_restricted.clone(),
                accounts: vec![
                    dure_app::ProjectAllowedAccountV1 {
                        provider_id: provider.clone(),
                        account_id: "acct-work".into(),
                        provider_identity: Some("u-work\0org-co".into()),
                    },
                    dure_app::ProjectAllowedAccountV1 {
                        provider_id: provider.clone(),
                        account_id: "acct-resigned".into(),
                        provider_identity: Some("u-old\0org-co".into()),
                    },
                ],
                updated_at_ms: 100,
            },
        )
        .unwrap();
        dure_provider_profile::write_project_accounts(
            home,
            &dure_app::ProjectAllowedAccountsRecordV1 {
                schema_version: dure_app::PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
                project_id: p_empty.clone(),
                accounts: vec![],
                updated_at_ms: 100,
            },
        )
        .unwrap();
        let bad_path = dure_provider_profile::project_accounts_path(home, &p_unreadable);
        std::fs::write(&bad_path, b"{not json").unwrap();

        let map =
            offer_project_accounts_in(home, &provider, &all_ids, &chosen, &observed, &names, None);
        // acct-work matches its saved identity; acct-resigned does NOT match u-old\0org-co.
        assert_eq!(
            map.get("proj-restricted"),
            Some(&json!({"allowed": ["acct-work"]}))
        );
        assert_eq!(map.get("proj-empty"), Some(&json!({"allowed": []})));
        assert_eq!(
            map.get("proj-unreadable"),
            Some(&json!({"unreadable": true}))
        );
        assert!(!map.contains_key("proj-open"));

        // Kept elsewhere, but only the accounts of its own set are named.
        for account in ["acct-work", "acct-resigned"] {
            crate::project_accounts::keep_for(home, "claude", account, "proj-open");
        }
        let names = BTreeMap::from([("proj-open".into(), "notes".into())]);
        let map =
            offer_project_accounts_in(home, &provider, &all_ids, &chosen, &observed, &names, None);
        assert_eq!(
            map["proj-restricted"],
            json!({"allowed": [], "keptAccounts": [{"accountId": "acct-work", "keptFor": ["notes"]}]})
        );
    }
}
