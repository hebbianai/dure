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
            register(
                state,
                &request.body,
                dure_provider_profile::can_have_several_accounts,
            )
            .await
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
            let forgotten = state.credential_profiles.forget(body).await?;
            crate::agent_recovery::other_reset::settings_changed(state);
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
            crate::agent_recovery::other_reset::settings_changed(state);
            Ok(json!({ "schemaVersion": 1, "removed": removed }))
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
                .map_err(provider_credential_profile::map_store_error)?;
            Ok(json!({ "schemaVersion": 1 }))
        }
        "provider_extension.gemini" => gemini_extension::dispatch(state, &request.body).await,
        "provider_catalog.read" => {
            use crate::agent_spawn_preview::catalog_levels;
            let before = catalog_levels::scope(state, &request.body).await;
            let mut result =
                provider_model_catalog::read(request.body.clone(), &state.structured_runtimes)
                    .await?;
            let after = catalog_levels::scope(state, &request.body).await;
            result["workLevels"] = catalog_levels::metadata(before, after, &result);
            Ok(result)
        }
        _ => Err("provider_operation_unsupported".into()),
    }
}

async fn register(
    state: &ServiceState,
    body: &Value,
    can_have_several_accounts: fn(&str) -> bool,
) -> Result<Value, BackendDispatchError> {
    let body: provider_credential_profile::RegisterProviderCredentialProfileBodyV1 =
        serde_json::from_value(body.clone()).map_err(|_| {
            BackendDispatchError::from("provider_credential_profile_request_invalid")
        })?;
    // Registration publishes a generation in the folder and in the store.
    // Refuse before either is opened, leaving existing logins available to list and forget.
    if !can_have_several_accounts(body.provider_id.as_str()) {
        return Err(BackendDispatchError::terminal(
            provider_credential_profile::MULTIPLE_ACCOUNTS_UNSUPPORTED,
        ));
    }
    let folder = body.profile_directory_name.clone();
    let registered = state.credential_profiles.register(body).await;
    let profile = registered.map_err(|error| registration_refusal(state, &folder, error))?;
    Ok(json!({ "schemaVersion": 1, "profile": profile }))
}

/// Why `folder` couldn't be registered. The app registers the account a person
/// picks before it starts an agent there, so a folder that other accounts may
/// change is refused in the words of a start. Unlike a start, the same request
/// may be sent again: it succeeds once the person closed the folder, and the app
/// never repeats one that is refused for good.
fn registration_refusal(
    state: &ServiceState,
    folder: &str,
    error: provider_credential_profile::ProviderCredentialProfileErrorV1,
) -> BackendDispatchError {
    use provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable;
    let changeable = matches!(error, Unavailable)
        .then(|| {
            dure_provider_profile::account_folder_others_may_change(
                state.credential_profiles.dure_home(),
                folder,
            )
        })
        .flatten();
    match changeable {
        Some(refusal) => crate::agent_spawn_preview::account_refusal(refusal)
            .with_disposition(BackendFailureDispositionV1::RetrySame),
        None => error.into(),
    }
}

/// A refused account removal, with the check that refused it as its reason.
/// The detail names the failed check, never the account's folder.
fn provider_credential_launch_error(
    failure: provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> BackendDispatchError {
    let mut error = BackendDispatchError::from(failure.error);
    if let Some(detail) = failure.detail {
        let reason = detail.split(':').next().unwrap_or_default().to_owned();
        error.message = detail;
        error.details = Some(json!({ "reasonCode": reason }));
    }
    error
}

#[cfg(test)]
mod provider_credential_profile_tests {
    use super::*;
    use dure_app::ProviderCredentialProfileStore as _;

    fn registration(provider: &str) -> Value {
        let account = format!("{provider}-work");
        json!({
            "schemaVersion": 1, "providerId": provider,
            "referenceId": account, "profileDirectoryName": account
        })
    }

    #[tokio::test]
    async fn unsupported_registration_leaves_the_folder_and_store_empty() {
        let (_root, state, _, _) = crate::service_fixture::fixture(Vec::new()).await;
        let accounts = state.credential_profiles.dure_home().join("accounts");
        let folder = accounts.join("codex-work");
        dure_private_files::create_private_directory(&accounts).unwrap();
        dure_private_files::create_private_directory(&folder).unwrap();

        let error = register(&state, &registration("codex"), |_| false)
            .await
            .unwrap_err();
        assert_eq!(error.code, "credential_multiple_accounts_unsupported");
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        let provider = ProviderIdV1::new("codex").unwrap();
        assert!(
            state
                .store
                .provider_credential_profiles(&provider)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_refuses_an_antigravity_registration_before_looking_for_the_folder() {
        let (_root, state, _, _) = crate::service_fixture::fixture(Vec::new()).await;
        let operation = "provider_credential_profile.register";
        let request = crate::service_fixture::test_request(
            &state,
            operation,
            &[operation],
            registration("antigravity"),
        );
        let error = super::dispatch(&state, &serde_json::from_value(request).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code, "credential_multiple_accounts_unsupported");
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
        assert!(
            !state
                .credential_profiles
                .dure_home()
                .join("accounts")
                .exists()
        );
    }
}
