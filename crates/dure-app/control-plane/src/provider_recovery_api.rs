//! Recovery configuration and observations shared by desktop and headless clients.

use dure_app::{
    AgentIdV1, AgentRecoveryStore, DomainStoreErrorV1, ProviderCredentialProfileStore,
    ProviderIdV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore, ProviderRecoveryUsageV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{BackendDispatchError, ServiceState, now_ms};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Get {
    schema_version: u16,
    provider_id: ProviderIdV1,
    /// Also observe each registered login on this host. That asks the
    /// provider about every login, so only a caller that shows it asks.
    #[serde(default)]
    observe_logins: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Read {
    schema_version: u16,
    agent_id: AgentIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Waits {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observe {
    schema_version: u16,
    observations: Vec<ProviderRecoveryUsageV1>,
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::IdentityConflict { .. }
        | DomainStoreErrorV1::IdempotencyConflict { .. } => {
            BackendDispatchError::terminal("provider_recovery_conflict")
        }
        DomainStoreErrorV1::InvalidRecord { .. } => "provider_recovery_request_invalid".into(),
        _ => "provider_recovery_store_failed".into(),
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        "provider_recovery.get" => {
            let request: Get = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            let policy = state
                .store
                .provider_recovery_policy(&request.provider_id)
                .await
                .map_err(store_error)?;
            let profiles = state
                .store
                .provider_credential_profiles(&request.provider_id)
                .await
                .map_err(store_error)?;
            // Logins an Agent found signed out since their last usage
            // reading, so an account picker can skip them as recovery does.
            let signed_out = state
                .store
                .provider_recovery_signed_out(&request.provider_id)
                .await
                .map_err(store_error)?;
            // Logins Dure ran an Agent on. Clients say which one no Agent ran
            // on yet: it may open on its provider's one-time notices.
            let agent_ran = state
                .store
                .provider_recovery_agent_ran(&request.provider_id)
                .await
                .map_err(store_error)?;
            let mut result = json!({
                "schemaVersion": 1,
                "policy": policy,
                "profiles": profiles,
                "signedOut": signed_out,
                "agentRan": agent_ran,
            });
            if request.observe_logins {
                result["logins"] = json!(
                    state
                        .credential_profiles
                        .observe_registered_logins(
                            &request.provider_id,
                            &profiles,
                            now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
                        )
                        .await
                );
            }
            Ok(result)
        }
        "provider_recovery.put" => {
            let request: ProviderRecoveryPolicyPutV1 = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            let policy = state
                .store
                .put_provider_recovery_policy(
                    &request,
                    now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
                )
                .await
                .map_err(store_error)?;
            state.goal_wakeup.notify_one();
            Ok(json!({ "schemaVersion": 1, "policy": policy }))
        }
        "provider_recovery.observe_usage" => {
            let request: Observe = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            for observation in request.observations {
                state
                    .store
                    .observe_provider_recovery_usage(&observation)
                    .await
                    .map_err(store_error)?;
            }
            Ok(json!({ "schemaVersion": 1 }))
        }
        "agent_recovery.read" => {
            let request: Read = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            let recovery = state
                .store
                .latest_agent_recovery(&request.agent_id)
                .await
                .map_err(store_error)?;
            // A terminal Agent has no conversation observation, so its wait
            // is reported on its own; omitted when the Agent does not wait.
            let wait = state
                .store
                .agent_recovery_waits()
                .await
                .map_err(store_error)?
                .into_iter()
                .find(|wait| wait.agent_id == request.agent_id);
            let mut result = json!({ "schemaVersion": 1, "recovery": recovery });
            if let Some(wait) = wait {
                result["wait"] = json!(wait);
            }
            Ok(result)
        }
        "agent_recovery.waits" => {
            let request: Waits = serde_json::from_value(body.clone())
                .map_err(|_| "provider_recovery_request_invalid")?;
            if request.schema_version != 1 {
                return Err("provider_recovery_request_invalid".into());
            }
            // Only the process whose native scanner runs can say what it
            // moves. Another one does not know, which is not "nothing": it
            // refuses as any mutation is refused while authority switches
            // generations, so a client keeps the lists it last read. An older
            // backend omits the list, which clients read as no move.
            if !state.is_mutation_authority() {
                return Err("recovering".into());
            }
            let waits = state
                .store
                .agent_recovery_waits()
                .await
                .map_err(store_error)?;
            let signed_out_switches = state
                .store
                .agent_signed_out_switches(
                    now_ms().map_err(|_| "provider_recovery_clock_unavailable")?,
                )
                .await
                .map_err(store_error)?;
            Ok(json!({
                "schemaVersion": 1,
                "waits": waits,
                "signedOutSwitches": signed_out_switches,
            }))
        }
        _ => Err("provider_recovery_operation_unsupported".into()),
    }
}
