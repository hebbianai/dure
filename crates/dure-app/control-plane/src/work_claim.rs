//! Advisory work claims: declare, list and release what a holder works on.

use dure_app::{
    DomainStoreErrorV1, WORK_CLAIM_SCHEMA_VERSION_V1, WorkClaimAgentV1, WorkClaimPutRequestV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState, agent_process, now_ms};

pub(crate) const PUT: &str = "work_claim.put";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    schema_version: u16,
    #[serde(default)]
    repository: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Release {
    schema_version: u16,
    repository: String,
    holder: String,
}

fn request_invalid(detail: &str) -> BackendDispatchError {
    BackendDispatchError::from(format!("work_claim_request_invalid: {detail}"))
        .with_disposition(BackendFailureDispositionV1::Terminal)
}

fn parse<T: for<'de> Deserialize<'de>>(body: Value) -> Result<T, BackendDispatchError> {
    serde_json::from_value(body).map_err(|error| request_invalid(&error.to_string()))
}

fn put_request(mut body: Value) -> Result<WorkClaimPutRequestV1, BackendDispatchError> {
    // The record's agentId is output only. Keep rejecting other unknown fields.
    if let Some(fields) = body.as_object_mut() {
        fields.remove("agentId");
        if let Some(claim) = fields.get_mut("claim").and_then(Value::as_object_mut) {
            claim.remove("agentId");
        }
    }
    parse(body)
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { field, reason } => {
            request_invalid(&format!("{field} {reason}"))
        }
        _ => "work_claim_store_failed".into(),
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    match operation {
        PUT => {
            let request = put_request(body.clone())?;
            let claim = &request.claim;
            // `dure run --issue` records the new worker's session from the
            // launcher's process. That issue-only row belongs to the worker.
            let agent = if claim.branch.is_none()
                && claim.issue.is_some()
                && claim.worktree.is_none()
                && claim.paths.is_empty()
                && claim.session_id.as_ref() == Some(&claim.holder)
                && claim.workspace_id.is_some()
            {
                WorkClaimAgentV1::Session
            } else if let Some(peer) = peer
                && let Some(agent) = agent_process::calling_agent(state, peer).await
            {
                WorkClaimAgentV1::Verified(agent)
            } else {
                WorkClaimAgentV1::Unattributed
            };
            let receipt = state
                .store
                .put_work_claim(
                    &request,
                    now_ms().map_err(|_| "work_claim_clock_unavailable")?,
                    agent,
                )
                .await
                .map_err(store_error)?;
            if receipt.recorded {
                state.pull_requests.run_changed();
            }
            serde_json::to_value(receipt).map_err(|_| "work_claim_receipt_invalid".into())
        }
        "work_claim.list" => {
            let request: List = parse(body.clone())?;
            if request.schema_version != WORK_CLAIM_SCHEMA_VERSION_V1 {
                return Err(request_invalid("unsupported schemaVersion"));
            }
            let (claims, complete) = state
                .store
                .work_claims(request.repository.as_deref())
                .await
                .map_err(store_error)?;
            Ok(json!({ "schemaVersion": 1, "claims": claims, "complete": complete }))
        }
        "work_claim.release" => {
            let request: Release = parse(body.clone())?;
            if request.schema_version != WORK_CLAIM_SCHEMA_VERSION_V1 {
                return Err(request_invalid("unsupported schemaVersion"));
            }
            let released = state
                .store
                .release_work_claim(&request.repository, &request.holder)
                .await
                .map_err(store_error)?;
            if released.is_some() {
                state.pull_requests.run_changed();
            }
            Ok(json!({ "schemaVersion": 1, "released": released }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}
