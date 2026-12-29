use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderLaunchDefaultsGetRequestV1 {
    schema_version: u16,
}

pub(super) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    match request.operation.as_str() {
        "provider_launch_defaults.get" => {
            // A reader asks in the version it reads; version 1 knows no
            // launch features.
            let body: ProviderLaunchDefaultsGetRequestV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "provider_launch_defaults_request_invalid".to_string())?;
            let document = state
                .store
                .provider_launch_defaults()
                .await
                .map_err(provider_launch_defaults_error)?
                .for_reader(body.schema_version)
                .map_err(|_| "provider_launch_defaults_request_invalid".to_string())?;
            Ok(json!({ "schemaVersion": 1, "document": document }))
        }
        "provider_launch_defaults.put" => {
            // Defaults have a strict wire shape. Give an actionable refusal
            // for this selection before deserialization rejects unknown fields.
            if request
                .body
                .pointer("/defaults/continue/model")
                .is_some_and(|model| !model.is_null())
            {
                return Err(dure_provider_adapter::CONTINUE_MODEL_UNSUPPORTED.into());
            }
            let body: ProviderLaunchDefaultsPutRequestV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "provider_launch_defaults_request_invalid".to_string())?;
            // A write turns on only features the reviewed adapter offers its
            // provider. One already stored may stay after its provider stops
            // offering it, so a writer that echoes it back can still change
            // the rest; a launch sets nothing for it.
            let current = state
                .store
                .provider_launch_defaults()
                .await
                .map_err(provider_launch_defaults_error)?;
            if !body.defaults.iter().all(|(provider_id, entry)| {
                entry.features.iter().all(|feature| {
                    dure_provider_adapter::native_provider_offers_launch_feature(
                        provider_id,
                        feature,
                    ) || current.launch_features(provider_id).contains(feature)
                })
            }) {
                return Err("provider_launch_defaults_feature_unsupported".into());
            }
            let updated_at_ms = now_ms().map_err(|_| {
                BackendDispatchError::from("provider_launch_defaults_clock_unavailable")
            })?;
            let receipt = state
                .store
                .put_provider_launch_defaults(&body, updated_at_ms)
                .await
                .map_err(provider_launch_defaults_error)?;
            Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
        }
        "provider_credential_profile.register" => {
            let body: provider_credential_profile::RegisterProviderCredentialProfileBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::from("provider_credential_profile_request_invalid")
                })?;
            let profile = state
                .credential_profiles
                .register(body)
                .await
                .map_err(provider_credential_profile_error)?;
            Ok(json!({ "schemaVersion": 1, "profile": profile }))
        }
        provider_account_name::RENAME_OPERATION => {
            provider_account_name::rename(state, &request.body).await
        }
        provider_account_name::CLEAR_NAME_OPERATION => {
            provider_account_name::clear_name(state, &request.body).await
        }
        // A backend that serves it declares `provider_credential_profile.forget.v1`.
        provider_credential_profile::FORGET_OPERATION => {
            let body: provider_credential_profile::ForgetProviderCredentialProfileBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::from("provider_credential_profile_request_invalid")
                })?;
            let forgotten = state
                .credential_profiles
                .forget(body)
                .await
                .map_err(provider_credential_profile_error)?;
            Ok(json!({ "schemaVersion": 1, "forgotten": forgotten }))
        }
        // Served with the sign-in, which a backend advertises as
        // `provider_credential_profile.sign_in.v1`.
        provider_sign_in::REMOVE_OPERATION => {
            let body: provider_credential_profile::RemoveProviderCredentialProfileBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::from("provider_credential_profile_request_invalid")
                })?;
            let removed = state
                .credential_profiles
                .remove(body)
                .await
                .map_err(provider_credential_launch_error)?;
            Ok(json!({ "schemaVersion": 1, "removed": removed }))
        }
        provider_credential_profile::servers::LIST_OPERATION => {
            let body = serde_json::from_value(request.body.clone()).map_err(|_| {
                BackendDispatchError::from("provider_credential_profile_request_invalid")
            })?;
            let servers = state.credential_profiles.account_servers(body).await;
            let servers = servers.map_err(provider_credential_launch_error)?;
            Ok(json!({ "schemaVersion": 1, "servers": servers }))
        }
        provider_credential_profile::servers::COPY_OPERATION => {
            let body = serde_json::from_value(request.body.clone()).map_err(|_| {
                BackendDispatchError::from("provider_credential_profile_request_invalid")
            })?;
            let servers = state.credential_profiles.copy_account_servers(body).await;
            let servers = servers.map_err(provider_credential_launch_error)?;
            Ok(json!({ "schemaVersion": 1, "servers": servers }))
        }
        provider_sign_in::START_OPERATION
        | provider_sign_in::READ_OPERATION
        | provider_sign_in::ANSWER_OPERATION
        | provider_sign_in::CANCEL_OPERATION => {
            let now_ms = now_ms()
                .map_err(|_| BackendDispatchError::from("provider_sign_in_clock_unavailable"))?;
            provider_sign_in::dispatch(
                &state.credential_profiles,
                &request.operation,
                &request.body,
                now_ms,
            )
            .await
        }
        // An app publishes the accounts it selected, so a Run started while
        // that app is closed uses them.
        "provider_credential_profile.select" => {
            let selection: dure_app::AppSelectedAccountsV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::from("provider_credential_profile_request_invalid")
                })?;
            state
                .store
                .put_app_selected_accounts(&selection)
                .await
                .map_err(|error| {
                    provider_credential_profile_error(provider_credential_profile::map_store_error(
                        error,
                    ))
                })?;
            Ok(json!({ "schemaVersion": 1 }))
        }
        "provider_catalog.read" => {
            provider_model_catalog::read(request.body.clone(), &state.structured_runtimes).await
        }
        _ => Err("provider_operation_unsupported".into()),
    }
}

/// A refused account removal, with the check that refused it as its reason.
/// The detail names the failed check, never the account's folder.
fn provider_credential_launch_error(
    failure: provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> BackendDispatchError {
    let mut error = provider_credential_profile_error(failure.error);
    if let Some(detail) = failure.detail {
        let reason = detail.split(':').next().unwrap_or_default().to_owned();
        error.message = detail;
        error.details = Some(json!({ "reasonCode": reason }));
    }
    error
}
