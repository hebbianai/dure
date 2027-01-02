//! A task sent from the phone follows the person's choice for its project
//! (#4429). The phone names no place, and it says that it can show where the
//! task went: without that word a start stays on this computer.
use super::*;
use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;
use crate::{agent_spawn_discard, child_result_policy};
use dure_app::{
    AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AgentSpawnStageV1, ProviderCredentialProfileStore as _,
};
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
        "note": body["note"],
    });
    if let Some(parent) = body.get("parentClaim") {
        question["parentClaim"] = parent.clone();
    }
    let place = match tokio::time::timeout(CHECKS, choose_place(state, &question)).await {
        Ok(answer) => answer.ok()?["destination"].take(),
        Err(_) => json!({ "kind": "here", "why": { "reason": "unreadable" } }),
    };
    let mut told = shown(&place);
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
    } else if place["why"]["reason"] == "not_chosen" || place["why"]["reason"] == "planned" {
        // The phone repeats a start by itself and keeps what it was told first.
        return None;
    } else if let Some(id) = place.pointer("/why/id") {
        told["account"] = json!(account_name(state, body, id.as_str()?).await);
    }
    Some(told)
}

/// What the phone's line is made from: no login and no environment.
fn shown(place: &Value) -> Value {
    let picked = |from: &Value, fields: &[&str]| -> Value {
        let given = |field: &&str| Some((field.to_string(), from.get(*field)?.clone()));
        Value::Object(fields.iter().filter_map(given).collect())
    };
    let mut shown = picked(place, &["kind", "leftPercent", "resetsAtMs", "setFor"]);
    if let Some(why) = place.get("why") {
        shown["why"] = picked(
            why,
            &["reason", "code", "files", "commits", "name", "kind", "line"],
        );
    }
    shown
}

/// Adds the place to the answer, unless the start keeps another one from the
/// first time it was sent.
pub(crate) fn tell_place(answer: &mut Value, place: Option<Value>) {
    let kept = answer.pointer("/receipt/plan/request/worktree/kind");
    let in_cloud = kept.is_some_and(|kind| kind == "cloud");
    if let Some(place) = place.filter(|place| (place["kind"] == "cloud") == in_cloud) {
        answer["placeNotice"] = place;
    }
}

/// What the person calls the account `id` of the start's provider.
async fn account_name(state: &ServiceState, body: &Value, id: &str) -> String {
    let name = async {
        let provider = dure_app::ProviderIdV1::new(body["providerId"].as_str()?).ok()?;
        let store = &state.store;
        let profile = (store.provider_credential_profile(&provider, id).await).ok()??;
        let names = store.provider_account_names(&provider).await.ok()?;
        let generation = Some(profile.profile.credential_generation.as_str());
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
    authority: &BackendRequestAuthority,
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
    let unproven = || {
        BackendDispatchError::terminal("agent_spawn_cloud_unproven")
            .with_message("The cloud may have the task by now, so nothing was started.")
    };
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
        // The lead hears of the agent that has the task, not of this one's end.
        if refused.plan.request.parent_agent.is_some() {
            let quiet = json!({ "schemaVersion": 1, "operationId": refused.operation_id, "notify": "none" });
            let _ = child_result_policy::invoke(state, child_result_policy::PUT_OPERATION, &quiet)
                .await;
        }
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
            let reason = agent_spawn_discard::DISCARDED;
            agent_spawn_discard::discard_as(state, authority, &refused.operation_id, reason)
                .await?;
        }
    }
    // Somebody may have sent the task there before its agent ended.
    proven().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_hears_no_login_and_no_environment() {
        let cloud = json!({ "kind": "cloud", "environmentId": "e", "executionProfile": {},
            "leftPercent": 62, "setFor": "owner/name" });
        let told = json!({ "kind": "cloud", "leftPercent": 62, "setFor": "owner/name" });
        assert_eq!(shown(&cloud), told);
        let here = json!({ "kind": "here", "why": { "reason": "account", "id": "acc" } });
        let told = json!({ "kind": "here", "why": { "reason": "account" } });
        assert_eq!(shown(&here), told);
    }

    #[test]
    fn a_start_that_kept_its_place_is_told_no_other() {
        let mut answer = json!({ "receipt": { "plan": { "request": {
            "worktree": { "kind": "cloud" } } } } });
        tell_place(&mut answer, Some(json!({ "kind": "here" })));
        assert_eq!(answer.get("placeNotice"), None);
        tell_place(&mut answer, Some(json!({ "kind": "cloud" })));
        assert_eq!(answer["placeNotice"]["kind"], "cloud");
    }
}
