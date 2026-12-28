//! A task sent from the phone follows the person's choice for its project
//! (#4429). The phone names no place, and it says that it can show where the
//! task went: without that word a start stays on this computer.
use super::*;
use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;
use crate::agent_spawn_discard;
use dure_app::{AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AgentSpawnStageV1};
use std::time::Duration;

/// The phone waits about twice as long for the whole start.
const CHECKS: Duration = Duration::from_secs(8);

/// Sends the start in `body` to the cloud where the person chose that and it
/// suits the task. What the phone says about it; none for an ordinary start.
pub(crate) async fn follow_choice(state: &ServiceState, body: &mut Value) -> Option<Value> {
    let follows = body.as_object_mut()?.remove("cloudIfChosen")? == json!(true);
    let picked = ["model", "effort", "permissionOverride"]
        .iter()
        .any(|pick| body.get(pick).is_some());
    if !follows || picked {
        return None;
    }
    let named = body.get("executionProfile").cloned();
    let mut question = json!({
        "schemaVersion": 1,
        "idempotencyKey": body["idempotencyKey"],
        "providerId": body["providerId"],
        // The phone doesn't know the account that the app has selected.
        "executionProfile": named.clone().unwrap_or_else(|| json!({ "kind": "provider_default" })),
        "accountFixed": named.is_some(),
        "place": body["place"],
        "onlyIfChosen": true,
    });
    if let Some(parent) = body.get("parentClaim") {
        question["parentClaim"] = parent.clone();
    }
    let place = match tokio::time::timeout(CHECKS, choose_place(state, &question)).await {
        Ok(answer) => answer.ok()?["destination"].take(),
        Err(_) => json!({ "kind": "here", "why": { "reason": "unreadable" } }),
    };
    let mut told = json!({});
    if place["kind"] == "cloud" {
        body["worktree"] = json!({ "kind": "cloud" });
        if let Some(environment) = place.get("environmentId") {
            body["worktree"]["environmentId"] = environment.clone();
        }
        if let Some(login) = place.get("executionProfile") {
            body["executionProfile"] = login.clone();
        }
        if let Some(id) = body.pointer("/executionProfile/reference_id") {
            told["account"] = json!(account_name(state, body, id.as_str()?).await);
        }
    } else if place["why"]["reason"] == "not_chosen" {
        return None;
    } else if let Some(id) = place.pointer("/why/id") {
        told["account"] = json!(account_name(state, body, id.as_str()?).await);
    }
    for told_to in ["kind", "why", "leftPercent", "resetsAtMs", "setFor"] {
        if let Some(value) = place.get(told_to) {
            told[told_to] = value.clone();
        }
    }
    Some(told)
}

/// What the person calls the account `id` of the start's provider.
async fn account_name(state: &ServiceState, body: &Value, id: &str) -> String {
    let name = async {
        let provider = dure_app::ProviderIdV1::new(body["providerId"].as_str()?).ok()?;
        let store = &state.store;
        let profile = (store.provider_credential_profile(&provider, id).await).ok()??;
        let names = store.provider_account_names(&provider).await.ok()?;
        let generation = Some(profile.credential_generation.as_str());
        Some(account_label(&names, id, generation).to_owned())
    };
    name.await.unwrap_or_else(|| id.to_owned())
}

/// Adds why the cloud surely took nothing of a start that failed there. A
/// failed one without it may have its task there.
pub(crate) async fn tell_refusal(state: &ServiceState, answer: &mut Value) {
    let Ok(receipt) = serde_json::from_value(answer["receipt"].clone()) else {
        return;
    };
    if let Ok(Some(code)) = state.store.refused_cloud_start(&receipt).await {
        answer["cloudRefused"] = json!(code);
    }
}

/// Ends the start that the cloud refused before another takes its task here,
/// so nothing can send the task there any more. Its history stays.
pub(crate) async fn end_refused(
    state: &ServiceState,
    body: &mut Value,
) -> Result<(), BackendDispatchError> {
    let instead = body
        .as_object_mut()
        .and_then(|body| body.remove("insteadOf"));
    let Some(key) = instead.as_ref().and_then(Value::as_str) else {
        return Ok(());
    };
    let store = &state.store;
    let receipt = async |key: &str| {
        store
            .agent_spawn_receipt_by_idempotency_key(key)
            .await
            .map_err(crate::agent_spawn_support::store_error)
    };
    // Sent again: the first time ended it.
    if receipt(body["idempotencyKey"].as_str().ok_or_else(invalid)?)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let unproven = || BackendDispatchError::terminal("agent_spawn_cloud_unproven");
    let refused = receipt(key).await?.ok_or_else(unproven)?;
    let proven = async || {
        let code = store.refused_cloud_start(&refused).await;
        code.map_err(crate::agent_spawn_support::store_error)?
            .map(drop)
            .ok_or_else(unproven)
    };
    proven().await?;
    let agent_id = refused.plan.agent_id.clone();
    if refused.state != AgentSpawnJournalStateV1::Failed {
        let launched = (refused.completed.iter())
            .any(|step| step.stage == AgentSpawnStageV1::StructuredLaunch);
        if launched {
            let stop = AgentRuntimeStopBodyV1 {
                schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                agent_id,
            };
            let attempt = json!(["phone-refused", key]).to_string();
            crate::agent_runtime_remove_apply::apply_from(state, &attempt, stop, None).await?;
        } else {
            let _guard = state.agent_operations.acquire(&agent_id).await;
            agent_spawn_discard::discard_locked(
                state,
                refused.clone(),
                agent_spawn_discard::DISCARDED,
            )
            .await?;
        }
    }
    // Somebody may have sent the task there before its agent ended.
    proven().await
}
