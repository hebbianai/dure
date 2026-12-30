//! Catalog metadata only. It neither verifies sign-in nor reads saved
//! choices. Settings needs independent current evidence of the same login.

use super::*;
use dure_app::{WorkLevelV1, WorkLevelsV1};

#[derive(PartialEq)]
pub(crate) struct Scope {
    provider: ProviderIdV1,
    profile: AgentExecutionProfileV1,
    account: Option<String>,
}

/// Compare the authority before and after listing models. Do not take a
/// reference or folder from a client as proof of an allowed registration.
pub(crate) async fn scope(state: &ServiceState, body: &Value) -> Result<Scope, &'static str> {
    let provider = ProviderIdV1::new(body["providerId"].as_str().ok_or("unconfirmed")?)
        .map_err(|_| "unconfirmed")?;
    let requested = &body["credentialProfile"];
    let now = crate::now_ms().map_err(|_| "unconfirmed")?;
    let allowed =
        crate::project_accounts::effective_set_in(&state.home, None).map_err(|_| "unconfirmed")?;
    let logins = allowed_logins(state, &provider, &allowed, now)
        .await
        .map_err(|_| "unconfirmed")?;
    // No checkable login is different from a restriction or a different
    // selected login. The client needs to account for an unanswered service.
    if logins.is_empty() && !allowed.is_restricted() {
        return Err("unconfirmed");
    }
    let mut matching = logins
        .into_iter()
        .filter(|(profile, _)| match profile.reference_id() {
            None => requested.is_null(),
            Some(id) => requested["referenceId"] == id,
        });
    let (profile, _) = matching.next().ok_or("not_allowed")?;
    if matching.next().is_some() {
        return Err("unconfirmed");
    }
    if let Some(id) = profile.reference_id() {
        let registration = state
            .store
            .provider_credential_profile(&provider, id)
            .await
            .map_err(|_| "unconfirmed")?
            .ok_or("unconfirmed")?;
        if requested["profileDirectoryName"] != registration.profile_directory_name.as_str()
            || profile
                != (AgentExecutionProfileV1::CredentialReference {
                    reference_id: registration.profile.reference_id,
                    credential_generation: Some(registration.profile.credential_generation),
                })
        {
            return Err("unconfirmed");
        }
    }
    let login = state
        .credential_profiles
        .observe_profile_login(&provider, &profile, now)
        .await
        .ok_or("unconfirmed")?;
    if login.signed_in == Some(false) || login.signed_out.is_some() {
        return Err("signed_out");
    }
    // System credentials can lack an account ID. Compare it when known.
    // The client still needs separate, current evidence of sign-in.
    Ok(Scope {
        provider,
        profile,
        account: login.account,
    })
}

pub(crate) fn metadata(
    before: Result<Scope, &'static str>,
    after: Result<Scope, &'static str>,
    catalog: &Value,
) -> Value {
    let provider = match (before, after) {
        (Ok(first), Ok(last)) if first == last => last.provider,
        (_, Err(reason)) | (Err(reason), _) => {
            return json!({"state":"unavailable","reason":reason});
        }
        _ => return json!({"state":"unavailable","reason":"unconfirmed"}),
    };
    let defaults = WorkLevelsV1::empty();
    let mut levels = json!({});
    for level in [WorkLevelV1::Hard, WorkLevelV1::Medium, WorkLevelV1::Easy] {
        let choices =
            provider_model_catalog::work::choices(&defaults, level, &provider, catalog, true);
        levels[level.as_str()] = json!(choices);
    }
    json!({"state":"ready","levels":levels})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(id: &str) -> Scope {
        Scope {
            provider: ProviderIdV1::new("codex").unwrap(),
            profile: AgentExecutionProfileV1::ProviderDefault,
            account: Some(id.into()),
        }
    }

    #[test]
    fn work_levels_metadata_requires_the_same_allowed_login_and_never_names_it() {
        let catalog = json!({"models":[{"displayName":"GPT-6.3-Astra","value":"gpt-6.3-astra",
            "supportedEffortLevels":["medium","high","xhigh"]}]});
        for reason in ["signed_out", "unconfirmed", "not_allowed"] {
            assert_eq!(
                metadata(Err(reason), Ok(login("other")), &catalog),
                json!({"state":"unavailable","reason":reason})
            );
        }
        assert_eq!(
            metadata(Ok(login("a")), Ok(login("b")), &catalog)["state"],
            "unavailable"
        );
        let result = metadata(Ok(login("same")), Ok(login("same")), &catalog);
        assert_eq!(result["state"], "ready");
        assert_eq!(result["levels"]["easy"], json!([]));
        assert_eq!(result["levels"]["medium"][0]["model"], "gpt-6.3-astra");
        assert_eq!(
            result["levels"]["medium"],
            json!(provider_model_catalog::work::choices(
                &WorkLevelsV1::empty(),
                WorkLevelV1::Medium,
                &login("same").provider,
                &catalog,
                true
            ))
        );
        assert!(!result.to_string().contains("same"));
    }
}
