//! Which of a child Run's outcomes its parent is told about. The policy is a
//! fact of the Run: `dure run --notify` sets it before the child starts and
//! `dure runs notify` changes it later. Child-result delivery reads it on
//! every pass, so a change applies from the child's next outcome.
use dure_app::{
    AgentSpawnJournalStore, CHILD_RESULT_POLICY_SCHEMA_VERSION_V1, ChildResultNotifyV1,
    ChildResultPolicyV1, OperationIdV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::run_links::LinkedParent;
use crate::{BackendDispatchError, ServiceState, now_ms};

pub(crate) const GET_OPERATION: &str = "agent_spawn.child_result_policy.get";
pub(crate) const PUT_OPERATION: &str = "agent_spawn.child_result_policy.put";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    schema_version: u16,
    operation_id: OperationIdV1,
    /// The policy to record; only `put` carries one.
    #[serde(default)]
    notify: Option<ChildResultNotifyV1>,
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("child_result_policy_request_invalid")
}

/// The policy the Run's parent is told under now.
pub(crate) async fn notify(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<ChildResultNotifyV1, BackendDispatchError> {
    Ok(state
        .store
        .child_result_policy(operation_id)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_policy_unavailable"))?
        .map(|policy| policy.notify)
        .unwrap_or_default())
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: Body = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let put = operation == PUT_OPERATION;
    if body.schema_version != CHILD_RESULT_POLICY_SCHEMA_VERSION_V1 || body.notify.is_some() != put
    {
        return Err(request_invalid());
    }
    let receipt = state
        .store
        .agent_spawn_receipt(&body.operation_id)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_policy_unavailable"))?
        .ok_or_else(|| BackendDispatchError::terminal("child_result_policy_run_not_found"))?;
    // Only a Run with a parent reports to anyone.
    if LinkedParent::of(&receipt.plan.request).is_none() {
        return Err(BackendDispatchError::terminal(
            "child_result_policy_parent_missing",
        ));
    }
    let recorded = match body.notify {
        Some(notify) => {
            let policy = ChildResultPolicyV1 {
                schema_version: CHILD_RESULT_POLICY_SCHEMA_VERSION_V1,
                operation_id: body.operation_id.clone(),
                notify,
                updated_at_ms: now_ms()
                    .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
            };
            state
                .store
                .put_child_result_policy(&policy)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_policy_unavailable"))?;
            state.agent_manager_changes.announce(&receipt.plan.agent_id);
            Some(policy)
        }
        None => state
            .store
            .child_result_policy(&body.operation_id)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_policy_unavailable"))?,
    };
    Ok(json!({
        "schemaVersion": 1,
        "operationId": body.operation_id.as_str(),
        "agentId": receipt.plan.agent_id.as_str(),
        "notify": recorded.as_ref().map(|policy| policy.notify).unwrap_or_default().as_str(),
        "updatedAtMs": recorded.map(|policy| policy.updated_at_ms),
    }))
}
