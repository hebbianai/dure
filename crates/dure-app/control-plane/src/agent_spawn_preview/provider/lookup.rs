//! A suggestion can use evidence already on this host. Preparation still
//! verifies its selected login on the ordinary launch path.
use crate::codex_structured_connection::SWITCH_LOGIN_PROBE;
use crate::provider_login_observation::supersedes_report;
use dure_provider_profile::login_evidence::{Identity, Login, ModelOwner};

use super::*;
use crate::SqliteDomainStore;
use crate::provider_credential_profile::ProviderCredentialProfileRegistry;
use crate::structured_provider_runtime::StructuredProviderRuntimeRegistry;
use std::sync::Arc;

fn unknown() -> Value {
    json!({"reason":"unconfirmed"})
}
fn signed_out() -> Value {
    json!({"reason":"signed_out"})
}

fn successful_reading(seen: &ProviderLoginObservationV1) -> Option<i64> {
    seen.usage.captured_at_ms.filter(|_| {
        seen.usage.source.is_some()
            && seen
                .usage
                .last_check
                .as_ref()
                .is_none_or(|check| check.error.is_none())
    })
}

/// Own only the read handles a check needs, never a pending question or
/// the service. A caller leaving or reaching its deadline drops its wait.
#[derive(Clone)]
pub(super) struct Source {
    store: Arc<SqliteDomainStore>,
    credentials: Arc<ProviderCredentialProfileRegistry<SqliteDomainStore>>,
    runtimes: Arc<StructuredProviderRuntimeRegistry>,
    provider: ProviderIdV1,
    profile: AgentExecutionProfileV1,
}

impl Source {
    pub(super) fn new(
        state: &ServiceState,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Self {
        Self {
            store: Arc::clone(&state.store),
            credentials: Arc::clone(&state.credential_profiles),
            runtimes: Arc::clone(&state.structured_runtimes),
            provider: provider.clone(),
            profile: profile.clone(),
        }
    }

    /// Only a sign-in newer than this exact report can supersede it.
    /// Ranking checks its timestamp again, in case another report arrived
    /// while the provider answered. Nothing is written back to recovery.
    pub(super) async fn check_report(
        &self,
        seen: &ProviderLoginObservationV1,
        now: i64,
    ) -> Result<Option<i64>, Value> {
        let AgentExecutionProfileV1::CredentialReference {
            credential_generation: Some(generation),
            ..
        } = &self.profile
        else {
            return Ok(None);
        };
        let Some(report) = self
            .store
            .provider_recovery_signed_out(&self.provider)
            .await
            .map_err(|_| unknown())?
            .into_iter()
            .find(|report| report.profile.credential_generation == *generation)
        else {
            return Ok(None);
        };
        let (stored, _) = self
            .credentials
            .suggestion_stamp(&self.provider, &self.profile)
            .await
            .map_err(|_| unknown())?;
        let reading = match successful_reading(seen) {
            Some(at) if at <= now && self.same_generation_at(at).await => Some(at),
            _ => None,
        };
        let renewed = stored.written_at_ms.filter(|at| *at <= now).max(reading);
        if stored.present != Some(false) && supersedes_report(generation, renewed, &report) {
            return Ok(Some(report.signed_out_at_ms));
        }
        self.credentials
            .lookup
            .revoke(&self.provider, &self.profile, now);
        Err(signed_out())
    }

    async fn identity(
        &self,
        seen: &ProviderLoginObservationV1,
        now: i64,
    ) -> Result<Identity, Value> {
        let (stored, files) = self
            .credentials
            .suggestion_stamp(&self.provider, &self.profile)
            .await
            .map_err(|_| unknown())?;
        let renewed = successful_reading(seen)
            .max(stored.written_at_ms)
            .filter(|at| *at <= now);
        if seen.signed_in == Some(false)
            || seen.signed_out.is_some_and(|detail| {
                let check = seen
                    .usage
                    .last_check
                    .as_ref()
                    .map(|check| check.checked_at_ms)
                    .max(detail.since_ms);
                renewed.is_none() || check >= renewed
            })
            || stored.present == Some(false)
        {
            self.credentials
                .lookup
                .revoke(&self.provider, &self.profile, now);
            return Err(signed_out());
        }
        Ok(Identity {
            provider: self.provider.clone(),
            profile: self.profile.clone(),
            account: seen.account.clone(),
            model_owner: seen
                .group_identity
                .clone()
                .map(ModelOwner::AccountGroup)
                .or(files),
            paid: seen.pay_by_use,
            written: stored.written_at_ms,
        })
    }

    async fn current(&self, login: &Login) -> bool {
        let Ok(now) = crate::now_ms() else {
            return false;
        };
        let Some(seen) = self
            .credentials
            .observe_profile_login(&self.provider, &self.profile, now)
            .await
        else {
            return false;
        };
        self.check_report(&seen, now).await.is_ok()
            && self
                .identity(&seen, now)
                .await
                .is_ok_and(|identity| identity == login.identity)
            && !login.invalidated()
    }

    async fn bind(&self, seen: &ProviderLoginObservationV1, now: i64) -> Result<Arc<Login>, Value> {
        let identity = self.identity(seen, now).await?;
        let login = self.credentials.lookup.bind(identity, now);
        if let Some(at) = successful_reading(seen)
            && login.accepts(at, now)
            && self.same_generation_at(at).await
        {
            login.confirm(at, now);
        }
        Ok(login)
    }

    /// A usage snapshot names a reference, not its generation. A reused
    /// reference cannot carry a reading across a replacement of its folder.
    async fn same_generation_at(&self, at: i64) -> bool {
        match &self.profile {
            AgentExecutionProfileV1::ProviderDefault => true,
            AgentExecutionProfileV1::CredentialReference {
                reference_id,
                credential_generation: Some(generation),
            } => {
                let reference = AgentExecutionProfileV1::CredentialReference {
                    reference_id: reference_id.clone(),
                    credential_generation: None,
                };
                self.credentials
                    .generation_at_start(&self.provider, &reference, at.try_into().ok())
                    .await
                    .as_ref()
                    == Some(generation)
            }
            _ => false,
        }
    }

    pub(super) async fn suggest(
        &self,
        seen: &ProviderLoginObservationV1,
        now: i64,
        needs_models: bool,
        allow_hint: bool,
        room: &mut ProviderLaunchRoomV1,
    ) -> Result<Option<ModelList>, Value> {
        let login = self.bind(seen, now).await?;
        if !login.confirmed(now) && !self.ask(&login, now).await? {
            return Err(unknown());
        }
        room.login_expires_at_ms = login.expires_at_ms();
        if login.invalidated() {
            return Err(unknown());
        }
        if !needs_models {
            return Ok(None);
        }
        Ok(self.models(&login, now, allow_hint))
    }

    async fn ask(&self, login: &Arc<Login>, now: i64) -> Result<bool, Value> {
        let source = self.clone();
        let initial = Arc::clone(login);
        login
            .check(async move {
                // The caller still stops at CHECK_TIME. Use the bounded account
                // switch probe budget for this one shared, read-only check so
                // Codex can finish even after the last waiter has gone.
                let result =
                    tokio::time::timeout(SWITCH_LOGIN_PROBE, source.probe(now, SWITCH_LOGIN_PROBE))
                        .await
                        .unwrap_or_else(|_| Err(unknown()));
                if !source.current(&initial).await {
                    return Err(unknown());
                }
                if let Ok((true, _)) = &result {
                    // Never date a previous answer with a later failed attempt.
                    if let Ok(finished) = crate::now_ms() {
                        initial.confirm(finished, finished);
                    }
                } else if result.as_ref().is_err_and(|e| e["reason"] == "signed_out") {
                    source.credentials.lookup.revoke(
                        &source.provider,
                        &source.profile,
                        crate::now_ms().unwrap_or(now),
                    );
                }
                result
            })
            .await
            .ok_or_else(unknown)?
    }

    /// Never wait for model discovery on the suggestion's deadline.
    fn models(&self, login: &Arc<Login>, now: i64, allow_hint: bool) -> Option<ModelList> {
        let source = self.clone();
        let initial = Arc::clone(login);
        login.models(now, allow_hint, async move {
            let answer = source.catalog().await.ok()??;
            source.current(&initial).await.then_some(answer)
        })
    }

    pub(super) async fn prepare(&self, now: i64) -> Result<(bool, Option<i64>), Value> {
        let answer = self.probe(now, super::super::LOGIN_PROBE).await;
        if answer.as_ref().is_err_and(|e| e["reason"] == "signed_out") {
            self.credentials.lookup.revoke(
                &self.provider,
                &self.profile,
                crate::now_ms().unwrap_or(now),
            );
        }
        answer
    }

    async fn probe(
        &self,
        now: i64,
        within: std::time::Duration,
    ) -> Result<(bool, Option<i64>), Value> {
        let (provider, profile) = (&self.provider, &self.profile);
        match self
            .credentials
            .launch_sign_in(provider, profile, now)
            .await
            .map_err(|_| unknown())?
        {
            Some(status) if status.is_signed_in() => Ok((true, status.login_expires_at_ms())),
            Some(_) => Err(signed_out()),
            None if provider.as_str() != "codex" => Ok((false, None)),
            None => {
                let Some(runtime) = self.runtimes.resolve(provider) else {
                    return Ok((false, None));
                };
                match runtime.confirm_login(provider, profile, within).await {
                    Ok(confirmed) => Ok((confirmed, None)),
                    Err(error) if error.code == "codex_app_server_credential_unavailable" => {
                        Err(signed_out())
                    }
                    _ => Err(unknown()),
                }
            }
        }
    }

    pub(super) async fn catalog(&self) -> Result<Option<Value>, Value> {
        let mut body = json!({"schemaVersion":1,"providerId":self.provider});
        if let Some(reference) = self.profile.reference_id() {
            let Ok(Some(registration)) = self
                .store
                .provider_credential_profile(&self.provider, reference)
                .await
            else {
                return Err(unknown());
            };
            if registration.profile.execution_profile() != self.profile {
                return Err(unknown());
            }
            body["credentialProfile"] = json!({"referenceId":reference,
                "profileDirectoryName":registration.profile_directory_name.as_str()});
        }
        match provider_model_catalog::read(body, &self.runtimes).await {
            Ok(listing) => Ok(Some(listing)),
            Err(error) if crate::provider_executable::provider_executable_missing(&error) => {
                Err(json!({"reason":"not_installed"}))
            }
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "provider_catalog_credential_invalid"
                        | "provider_catalog_home_unavailable"
                        | "provider_catalog_request_invalid"
                ) =>
            {
                Err(json!({"reason":"unconfirmed"}))
            }
            // The program failed to answer. Only a sole ordinary login can
            // proceed without the listing, just as when the check times out.
            Err(_) => Ok(None),
        }
    }
}

/// The usage owner already sees each service when this Host becomes active.
/// Prime eligible, recently confirmed logins once. Later catalog misses
/// request a background read on demand; there is no refresh timer.
pub(crate) async fn on_catalog(state: &Arc<ServiceState>, provider: &ProviderIdV1) {
    if !state
        .provider_suggestions
        .warmed
        .lock()
        .await
        .insert(provider.clone())
    {
        return;
    }
    let state = Arc::clone(state);
    let provider = provider.clone();
    tokio::spawn(async move {
        if !state
            .agent_providers
            .provider_ids()
            .any(|id| id == &provider)
            || state.credential_profiles.program_missing(&provider)
        {
            return;
        }
        let Ok(now) = crate::now_ms() else { return };
        let Ok(logins) = allowed_logins(
            &state,
            &provider,
            &dure_app::EffectiveAccountSetV1::Unrestricted,
            now,
        )
        .await
        else {
            return;
        };
        for (profile, account) in logins {
            if profile.reference_id().is_some() && account.is_none() {
                continue;
            }
            let Ok(now) = crate::now_ms() else { return };
            let source = Source::new(&state, &provider, &profile);
            if let Some(seen) = source
                .credentials
                .observe_profile_login(&provider, &profile, now)
                .await
                && source.check_report(&seen, now).await.is_ok()
                && let Ok(login) = source.bind(&seen, now).await
                && login.confirmed(now)
                && source
                    .credentials
                    .check_launch_links(&provider, &profile)
                    .await
                    .is_ok()
            {
                source.models(&login, now, false);
            }
        }
    });
}

/// Capture the login before a real launch. The registration must remain
/// the same until success; neither a plan nor a replay renews confirmation.
pub(crate) struct Launch {
    source: Source,
    login: Arc<Login>,
}

pub(crate) async fn launching(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<Launch> {
    let request = &receipt.plan.request;
    if !receipt.completed.is_empty()
        || matches!(&request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
        || !matches!(
            request.provider_id.as_str(),
            "codex" | "claude" | "antigravity"
        )
    {
        return None;
    }
    let now = crate::now_ms().ok()?;
    let source = Source::new(state, &request.provider_id, &request.execution_profile);
    let seen = source
        .credentials
        .observe_profile_login(&source.provider, &source.profile, now)
        .await?;
    source.check_report(&seen, now).await.ok()?;
    let identity = source.identity(&seen, now).await.ok()?;
    let login = source.credentials.lookup.bind(identity, now);
    Some(Launch { source, login })
}

impl Launch {
    pub(crate) fn succeeded(self, at: i64) {
        tokio::spawn(async move {
            if self.source.current(&self.login).await
                && let Ok(now) = crate::now_ms()
            {
                self.login.confirm(at, now);
            }
        });
    }
}
