//! A suggestion can use evidence already on this host. Preparation still
//! verifies its selected login on the ordinary launch path.
use crate::codex_structured_connection::SWITCH_LOGIN_PROBE;
use crate::provider_login_observation::supersedes_report;
use dure_provider_profile::login_evidence::{Identity, Login, ModelOwner};

use super::*;
use crate::SqliteDomainStore;
use crate::provider_credential_profile::ProviderCredentialProfileRegistry;
use crate::structured_provider_runtime::StructuredProviderRuntimeRegistry;
use std::sync::{Arc, OnceLock, Weak};

#[derive(Default)]
pub(super) struct Answer {
    pub(super) confirmed: bool,
    pub(super) timed_out: bool,
    pub(super) expiry: Option<i64>,
    pub(super) models: Option<Value>,
}

// A slow preparation leaves only its read in flight. A retry must still
// enumerate allowed accounts, check links, read usage and rank from scratch.
#[derive(Default)]
pub(super) struct LateChecks(std::sync::Mutex<Vec<LateCheck>>);

struct LateCheck {
    login: Weak<Login>,
    key: String,
    catalog: bool,
    until: Instant,
    read: tokio::task::JoinHandle<Result<Answer, Value>>,
    listing: Arc<OnceLock<Value>>,
}

impl LateCheck {
    fn matches(&self, login: &Weak<Login>, key: &str, catalog: bool) -> bool {
        self.login.ptr_eq(login) && self.key == key && self.catalog == catalog
    }
}

impl LateChecks {
    fn live(&self) -> std::sync::MutexGuard<'_, Vec<LateCheck>> {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        entries.retain(|entry| {
            entry.until > now
                && entry
                    .login
                    .upgrade()
                    .is_some_and(|login| !login.invalidated())
        });
        entries
    }

    fn take(&self, login: &Arc<Login>, key: &str, catalog: bool) -> Option<LateCheck> {
        let mut entries = self.live();
        let login = Arc::downgrade(login);
        let index = entries
            .iter()
            .position(|entry| entry.matches(&login, key, catalog))?;
        Some(entries.remove(index))
    }

    fn keep(&self, pending: LateCheck) {
        let mut entries = self.live();
        // Several queued starts can wait for the same login. Keep their
        // answers separate and bound the number of abandoned reads.
        entries.retain(|entry| !entry.matches(&pending.login, &pending.key, pending.catalog));
        if entries.len() == dure_app::MAX_QUEUED_AGENT_STARTS {
            entries.remove(0);
        }
        entries.push(pending);
    }
}

async fn suggested_models(
    login: &Arc<Login>,
    now: i64,
    allow_hint: bool,
    deadline: Instant,
    sign_in: impl Future<Output = Result<bool, Value>> + Send + 'static,
    catalog: Option<impl Future<Output = Option<Value>> + Send + 'static>,
) -> Result<Option<ModelList>, Value> {
    let needs_models = catalog.is_some();
    let initial = Arc::clone(login);
    let list = move || catalog.and_then(|read| initial.models(now, allow_hint, read));
    let listing = if login.confirmed(now) {
        list()
    } else {
        // A named question can leave before sign-in finishes. Attach
        // its one catalog read to that exact check so a single repeat
        // can join it, even when both reads are cold.
        tokio::spawn(async move {
            if sign_in.await? {
                Ok(list())
            } else {
                Err(unknown())
            }
        })
        .await
        .map_err(|_| unknown())??
    };
    if needs_models && listing.is_none() {
        return timeout_at(deadline, login.current_models(now))
            .await
            .map_err(|_| pending_check());
    }
    Ok(listing)
}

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
            // A managed home clears inherited credentials. The system
            // default can still authenticate without a stored login.
            || (stored.present == Some(false) && self.profile.reference_id().is_some())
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
        deadline: Instant,
    ) -> Result<Option<ModelList>, Value> {
        let login = self.bind(seen, now).await?;
        let source = self.clone();
        let initial = Arc::clone(&login);
        let listing = suggested_models(
            &login,
            now,
            allow_hint,
            deadline,
            async move { source.ask(&initial, now).await },
            needs_models.then(|| self.read_models(&login)),
        )
        .await?;
        room.login_expires_at_ms = login.expires_at_ms();
        if login.invalidated() {
            return Err(unknown());
        }
        Ok(listing)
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

    fn read_models(
        &self,
        login: &Arc<Login>,
    ) -> impl Future<Output = Option<Value>> + Send + 'static {
        let source = self.clone();
        let initial = Arc::clone(login);
        async move {
            let answer = source.catalog().await.ok()??;
            source.current(&initial).await.then_some(answer)
        }
    }

    pub(super) async fn prepare(
        &self,
        late: &LateChecks,
        seen: &ProviderLoginObservationV1,
        key: &str,
        catalog: bool,
        now: i64,
        deadline: Instant,
    ) -> Result<Answer, Value> {
        let identity = self.identity(seen, now).await?;
        let identified = identity.account.is_some() || identity.profile.reference_id().is_some();
        let login = self.credentials.lookup.bind(identity, now);
        if let Some(mut pending) = late.take(&login, key, catalog) {
            match timeout_at(deadline, &mut pending.read).await {
                // An inconclusive answer is finished too. Let the ordinary
                // check classify it once instead of restarting a slow probe.
                Ok(Ok(Ok(answer))) => {
                    return if self.current(&login).await {
                        Ok(answer)
                    } else {
                        Err(unknown())
                    };
                }
                Ok(Ok(Err(reason))) if reason["reason"] != "checking" => return Err(reason),
                Err(_) => {
                    let models = pending.listing.get().cloned();
                    late.keep(pending);
                    return Ok(Answer {
                        timed_out: true,
                        models,
                        ..Default::default()
                    });
                }
                _ => {}
            }
        }
        let source = self.clone();
        // A catalog can rule out the requested model even when sign-in
        // is slow. Keep that veto under the sole-login exception too.
        let listing = Arc::new(OnceLock::new());
        let partial = Arc::clone(&listing);
        let mut read = Box::pin(async move { source.read_for_start(now, catalog, partial).await });
        if let Ok(result) = timeout_at(deadline, &mut read).await {
            return result;
        }
        let models = listing.get().cloned();
        if identified && !login.invalidated() {
            // Long enough for the next queue tick. The result can be taken
            // only once, by the same start and exact credential generation.
            late.keep(LateCheck {
                login: Arc::downgrade(&login),
                key: key.to_owned(),
                listing,
                catalog,
                until: deadline + std::time::Duration::from_secs(30),
                read: tokio::spawn(async move {
                    timeout_at(deadline - CHECK_TIME + SWITCH_LOGIN_PROBE, read)
                        .await
                        .unwrap_or_else(|_| Err(pending_check()))
                }),
            });
        }
        Ok(Answer {
            timed_out: true,
            models,
            ..Default::default()
        })
    }

    async fn read_for_start(
        &self,
        now: i64,
        catalog: bool,
        partial: Arc<OnceLock<Value>>,
    ) -> Result<Answer, Value> {
        let (provider, profile) = (&self.provider, &self.profile);
        if catalog && provider.as_str() == "codex" {
            let runtime = self.runtimes.resolve(provider).ok_or_else(unknown)?;
            let models = runtime
                .login_catalog(provider, profile)
                .await
                .map_err(|error| {
                    self.credentials.runtime_error(provider, profile, &error);
                    if error.code == "codex_app_server_credential_unavailable" {
                        signed_out()
                    } else {
                        unknown()
                    }
                })?;
            return Ok(Answer {
                timed_out: false,
                confirmed: models.is_some(),
                expiry: None,
                models: models.map(|models| {
                    provider_model_catalog::catalog_response(
                        models,
                        self.runtimes.runtime_version(provider),
                    )
                }),
            });
        }
        let sign_in = async {
            let answer = self.probe(now, SWITCH_LOGIN_PROBE).await;
            if answer.as_ref().is_err_and(|e| e["reason"] == "signed_out") {
                self.credentials
                    .lookup
                    .revoke(provider, profile, crate::now_ms().unwrap_or(now));
            }
            answer
        };
        let listing = async {
            if catalog && let Some(models) = self.catalog().await? {
                let _ = partial.set(models);
            }
            Ok(())
        };
        let ((confirmed, expiry), ()) = tokio::try_join!(sign_in, listing)?;
        Ok(Answer {
            timed_out: false,
            confirmed,
            expiry,
            models: partial.get().cloned(),
        })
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
                login.models(now, false, source.read_models(&login));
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

#[tokio::test]
async fn provider_suggestion_one_repeat_joins_the_list_started_after_late_sign_in() {
    use tokio::sync::oneshot;
    let login = dure_provider_profile::login_evidence::Memory::default().bind(
        Identity {
            provider: ProviderIdV1::new("codex").unwrap(),
            profile: AgentExecutionProfileV1::ProviderDefault,
            account: Some("fixture".into()),
            model_owner: None,
            paid: false,
            written: None,
        },
        1,
    );
    let (confirm, signed_in) = oneshot::channel();
    let (started, listing) = oneshot::channel();
    let (finish, models) = oneshot::channel();
    let first = suggested_models(
        &login,
        1,
        false,
        Instant::now() + CHECK_TIME,
        async move {
            signed_in.await.unwrap();
            Ok(true)
        },
        Some(async move {
            started.send(()).unwrap();
            models.await.ok()
        }),
    );
    assert!(
        timeout_at(Instant::now() + std::time::Duration::from_millis(20), first)
            .await
            .is_err()
    );
    login.confirm(2, 2);
    confirm.send(()).unwrap();
    timeout_at(Instant::now() + CHECK_TIME, listing)
        .await
        .unwrap()
        .unwrap();
    let second = suggested_models(
        &login,
        3,
        false,
        Instant::now() + CHECK_TIME,
        async { panic!("duplicate login check") },
        Some(async { panic!("duplicate catalog read") }),
    );
    let expected = json!({"models":[{"value":"fixture"}]});
    let (answer, ()) = tokio::join!(second, async {
        tokio::task::yield_now().await;
        finish.send(expected.clone()).unwrap();
    });
    assert_eq!(answer.unwrap(), Some(ModelList::Current(expected)));
}
