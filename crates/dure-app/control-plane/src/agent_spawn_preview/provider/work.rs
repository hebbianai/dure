//! A work level narrows the launch pool; it cannot grant a login, permission
//! or effort the execution host would not offer for this start.
use super::*;
pub(crate) use dure_app::WorkLevelRequestV1 as Request;
use dure_app::{ProviderLaunchSelectionV1, WorkEffortV1, WorkLevelsV1};

pub(crate) use dure_app::AGENT_SPAWN_WORK_LEVEL_CAPABILITY as CAPABILITY;

pub(super) struct Pool(Option<(Request, WorkLevelsV1)>);

pub(super) struct Row {
    pub(super) room: ProviderLaunchRoomV1,
    pub(super) notice: Value,
    candidate: Candidate,
    effort: Option<WorkEffortV1>,
    projection: Option<f64>,
    identity: Option<String>,
}

impl Pool {
    pub(super) async fn read(
        state: &ServiceState,
        settings: &Settings,
        level: Option<&Request>,
    ) -> Result<Self, BackendDispatchError> {
        let Some(wanted) = level else {
            return Ok(Self(None));
        };
        if !wanted.valid() || settings.model.is_some() {
            return Err("agent_spawn_request_invalid".into());
        }
        let seen = wanted
            .level_revision
            .map(|revision| (wanted.kind, revision));
        let document = state
            .store
            .work_levels(seen)
            .await
            .map_err(|err| match err {
                dure_app::DomainStoreErrorV1::IdentityConflict { .. } => {
                    BackendDispatchError::terminal("agent_spawn_revision_conflict")
                        .with_message(
                            "These work choices changed. Review the list before starting.",
                        )
                        .with_details(json!({"conflict":true,"workLevel":wanted.kind,"levelRevision":wanted.level_revision}))
                }
                err => BackendDispatchError::from(crate::agent_spawn_support::store_error(err)),
            })?;
        Ok(Self(Some((wanted.clone(), document))))
    }

    pub(super) fn includes(&self, id: &ProviderIdV1) -> bool {
        let Some((wanted, document)) = &self.0 else {
            return true;
        };
        if wanted
            .provider_id
            .as_ref()
            .is_some_and(|provider| provider != id)
        {
            return false;
        }
        match document.levels.get(wanted.kind.as_str()) {
            Some(entries) => entries.iter().any(|entry| entry.provider_id == *id),
            None => provider_model_catalog::work::has_recommendation(wanted.kind, id),
        }
    }

    pub(super) fn allows(&self, profile: &AgentExecutionProfileV1) -> bool {
        self.0
            .as_ref()
            .and_then(|(wanted, _)| wanted.execution_profile.as_ref())
            .is_none_or(|pin| pin == profile)
    }

    // Describe services only after a refusal. They neither affect the
    // single-login rule nor stand in for a launchable execution profile.
    pub(super) async fn refusal(
        &self,
        state: &ServiceState,
        mut logins: Vec<Value>,
        now: i64,
    ) -> BackendDispatchError {
        let Some((wanted, document)) = &self.0 else {
            return no_room(logins, now);
        };
        let mut missing = std::collections::BTreeSet::new();
        if let Some(pin) = &wanted.provider_id {
            if logins.is_empty() {
                let listed = self.includes(pin);
                if listed
                    && let Some(profile) = &wanted.execution_profile
                    && let AgentExecutionProfileV1::CredentialReference {
                        reference_id,
                        credential_generation: Some(generation),
                    } = profile
                    && let Ok(Some(registration)) = state
                        .store
                        .provider_credential_profile(pin, reference_id)
                        .await
                    && registration.profile.credential_generation == *generation
                {
                    let reason = if checks_registered_login(pin) {
                        "not_allowed"
                    } else {
                        "unconfirmed"
                    };
                    logins
                        .push(json!({"providerId":pin,"executionProfile":profile,"reason":reason}));
                } else {
                    missing.insert((
                        pin.as_str(),
                        if listed { "unconfirmed" } else { "not_listed" },
                    ));
                }
            }
        } else {
            let mut add = |id| {
                if !logins.iter().any(|row| row["providerId"] == id) {
                    missing.insert((id, "unconfirmed"));
                }
            };
            if let Some(entries) = document.levels.get(wanted.kind.as_str()) {
                for entry in entries {
                    add(entry.provider_id.as_str());
                }
            } else {
                for id in provider_model_catalog::work::suggested_services(wanted.kind) {
                    add(id);
                }
            }
        }
        let services: Vec<_> = missing
            .into_iter()
            .map(|(id, reason)| json!({"providerId":id,"reason":reason}))
            .collect();
        let mut refused = no_room(logins, now);
        if let Some(details) = &mut refused.details {
            details["services"] = json!(services);
        }
        refused
    }

    pub(super) async fn check_login(
        &self,
        state: &ServiceState,
        candidate: &mut Candidate,
        account: Option<&ProviderRecoveryAccountV1>,
        now: i64,
        deadline: Instant,
        start_key: Option<&str>,
    ) -> Result<Vec<Row>, Value> {
        let Some((wanted, document)) = &self.0 else {
            let (room, notice) = check(state, candidate, account, now, deadline, start_key).await?;
            return Ok(vec![Row {
                room,
                notice,
                candidate: candidate.clone(),
                effort: None,
                projection: None,
                identity: None,
            }]);
        };
        // Exactly one sign-in check and one catalog for all of this login's entries.
        let login = checks::observe(state, candidate, account, now).await?;
        let checked = checks::verify(
            state,
            candidate,
            &login,
            now,
            deadline,
            start_key,
            checks::Catalog::Required,
        )
        .await?;
        if let Some(reason) = &checked.inconclusive {
            return Err(reason.clone());
        }
        let catalog = checked
            .listing
            .as_ref()
            .ok_or_else(|| json!({"reason":"unconfirmed"}))?;
        let provider = &candidate.provider_id;
        let chat = candidate.settings.interaction_preference.is_none();
        let choices =
            provider_model_catalog::work::choices(document, wanted.kind, provider, catalog, chat);
        let mut rows = Vec::new();
        let mut refused = if checked.refreshing {
            json!({"reason":"unconfirmed"})
        } else {
            json!({"reason":"unsupported"})
        };
        for choice in choices {
            let Some(saved) = choice.effort.known() else {
                continue;
            };
            let id = choice.model.as_str();
            if quota_model(provider, Some(id)).is_err() {
                continue;
            }
            let explicit = candidate.settings.effort.as_ref();
            let mut resolved = candidate.clone();
            resolved.settings.model = Some(choice.model.clone());
            let mut valid = true;
            for high in [false, true] {
                let (effort, _) = effort::choose(&saved, explicit, high);
                if !offers(catalog, Some(id), Some(effort.as_str()), chat) {
                    valid = false;
                    break;
                }
                resolved.settings.effort = Some(effort);
                if !supported(state, &resolved) {
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            match included_room(provider, account, &login, Some(id), now) {
                Ok((mut room, notice)) => {
                    checked.apply(&mut room);
                    let projection = room.reading.and_then(|_| login.projected_room(id, now));
                    rows.push(Row {
                        room,
                        notice,
                        candidate: resolved,
                        effort: Some(saved),
                        projection,
                        identity: login.account.clone(),
                    });
                }
                Err(reason) => {
                    if refused["reason"] == "unsupported"
                        || reason["limit"]["resetsAtMs"].as_i64().is_some_and(|at| {
                            at < refused["limit"]["resetsAtMs"].as_i64().unwrap_or(i64::MAX)
                        })
                    {
                        refused = reason;
                    }
                }
            }
        }
        if rows.is_empty() {
            Err(refused)
        } else {
            Ok(rows)
        }
    }

    pub(super) fn resolve(
        &self,
        mut rows: Vec<Row>,
        allocation: &ProviderLaunchSelectionV1,
        settings: &Settings,
    ) -> (Candidate, Value) {
        let Some((wanted, document)) = &self.0 else {
            let row = rows.swap_remove(allocation.index);
            return (row.candidate, row.notice);
        };
        let plenty = effort::plenty(allocation.eligible.iter().map(|index| {
            let row = &rows[*index];
            let id = match (&row.identity, &row.room.account) {
                (Some(identity), _) => Some((true, identity.as_str())),
                (None, Some(account)) => {
                    Some((false, account.profile.credential_generation.as_str()))
                }
                _ => None,
            };
            ((row.room.provider_id.as_str(), id), id.and(row.projection))
        }));
        let mut chosen = rows.swap_remove(allocation.index);
        if let Some(saved) = chosen.effort {
            let (effort, reason) = effort::choose(&saved, settings.effort.as_ref(), plenty);
            chosen.notice["workLevel"] = json!({"kind":wanted.kind,"levelRevision":document.level_revisions[wanted.kind.as_str()],
                "effort":effort,"reason":reason});
            chosen.candidate.settings.effort = Some(effort);
        }
        (chosen.candidate, chosen.notice)
    }
}
