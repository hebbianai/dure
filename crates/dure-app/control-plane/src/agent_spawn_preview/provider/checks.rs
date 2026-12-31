use super::*;

pub(super) async fn observe(
    state: &ServiceState,
    candidate: &Candidate,
    account: Option<&ProviderRecoveryAccountV1>,
    now: i64,
) -> Result<ProviderLoginObservationV1, Value> {
    let provider = &candidate.provider_id;
    let profile = &candidate.execution_profile;
    if state.credential_profiles.program_missing(provider) {
        return Err(json!({"reason":"not_installed"}));
    }
    let unconfirmed = || json!({"reason":"unconfirmed"});
    let signed_out = || json!({"reason":"signed_out"});
    let unsupported = || json!({"reason":"unsupported"});
    if profile.reference_id().is_some() && account.is_none() {
        return Err(unconfirmed());
    }
    // In a terminal the task would wait behind the provider's own questions.
    if candidate.settings.interaction_preference.is_some()
        && state
            .credential_profiles
            .first_setup_open(provider, profile)
            .await
    {
        return Err(json!({"reason":"first_setup_open"}));
    }
    if !reports_turn_end(provider.as_str(), cfg!(windows)) {
        return Err(unsupported());
    }
    let login = state
        .credential_profiles
        .observe_profile_login(provider, profile, now)
        .await
        .ok_or_else(unconfirmed)?;
    if login.signed_in == Some(false) {
        return Err(signed_out());
    }
    Ok(login)
}

pub(super) enum Catalog {
    Skip,
    Hint,
    Required,
}

/// One result covers all listed models on the same login.
#[derive(Default)]
pub(super) struct CheckedLogin {
    pub(super) listing: Option<Value>,
    pub(super) inconclusive: Option<Value>,
    pub(super) refreshing: bool,
    superseded_sign_out_at_ms: Option<i64>,
    login_expires_at_ms: Option<i64>,
}

impl CheckedLogin {
    pub(super) fn apply(&self, room: &mut ProviderLaunchRoomV1) {
        room.superseded_sign_out_at_ms = self.superseded_sign_out_at_ms;
        room.login_expires_at_ms = self.login_expires_at_ms;
    }
}

pub(super) async fn verify(
    state: &ServiceState,
    candidate: &Candidate,
    login: &ProviderLoginObservationV1,
    now: i64,
    deadline: Instant,
    start_key: Option<&str>,
    catalog: Catalog,
) -> Result<CheckedLogin, Value> {
    let provider = &candidate.provider_id;
    let profile = &candidate.execution_profile;
    let unconfirmed = || json!({"reason":"unconfirmed"});
    state
        .credential_profiles
        .check_launch_links(provider, profile)
        .await
        .map_err(|_| unconfirmed())?;
    if Instant::now() >= deadline {
        return Ok(CheckedLogin {
            inconclusive: Some(pending_check()),
            ..Default::default()
        });
    }
    let needs_catalog = !matches!(catalog, Catalog::Skip);
    let mut inconclusive = None;
    let mut refreshing = false;
    let source = lookup::Source::new(state, provider, profile);
    let superseded_sign_out_at_ms = source.check_report(login, now).await?;
    let mut login_expires_at_ms = None;
    let listing = if let Some(key) = start_key {
        let answer = source
            .prepare(
                &state.provider_suggestions.late,
                login,
                key,
                needs_catalog,
                now,
                deadline,
            )
            .await?;
        login_expires_at_ms = answer.expiry;
        if answer.timed_out {
            inconclusive = Some(pending_check());
        } else if !answer.confirmed || (needs_catalog && answer.models.is_none()) {
            inconclusive = Some(unconfirmed());
        }
        answer.models
    } else {
        // A managed profile's old list can only hint at an unnamed model.
        // Explicit choices and the actual launch require their own checks.
        let allow_hint = matches!(catalog, Catalog::Hint);
        let models = source
            .suggest(
                login,
                now,
                needs_catalog,
                allow_hint,
                &mut login_expires_at_ms,
                deadline,
            )
            .await;
        match models {
            Ok(Some(ModelList::Current(list))) => Some(list),
            Ok(Some(ModelList::Refreshing(list))) => {
                refreshing = true;
                Some(list)
            }
            Ok(None) => {
                inconclusive = needs_catalog.then(unconfirmed);
                None
            }
            Err(reason) if reason["reason"] == "checking" => {
                inconclusive = Some(reason);
                None
            }
            Err(reason) => return Err(reason),
        }
    };
    Ok(CheckedLogin {
        listing,
        inconclusive,
        refreshing,
        superseded_sign_out_at_ms,
        login_expires_at_ms,
    })
}
