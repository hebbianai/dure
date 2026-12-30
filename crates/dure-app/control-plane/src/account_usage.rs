//! The backend's own check of its accounts' usage, per provider (#3202). A
//! build whose capability list says `account_usage.collect.<provider>.v1`
//! ([`collect_capability`]) checks that provider's accounts registered in its
//! Dure home, and the person's own login where the provider reads one, while
//! it is the authority, as the app checks its own, and the app beside it
//! defers to it
//! (`src-tauri/src/account_usage_collector.rs`). The check runs
//! in the shared engine (`dure_provider_profile::usage_check`); this module
//! gives it the backend's home, catalog and authority. The app beside it
//! asks it to check now with [`REFRESH_OPERATION`].

mod antigravity_host;
pub(crate) mod by_agent;
mod claude_host;
mod codex_host;
mod launch;
pub(crate) mod lead_notices;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dure_app::ProviderIdV1;
use dure_provider_profile::usage_check::collector::{
    AccountUsageReader, MAX_PROFILES, ProviderAccounts, Round, ScheduleSignals, UsageAccount,
    UsageHome, collect_capability, credential_key,
};
use dure_provider_profile::usage_check::grok_reader;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::backend_log::{
    self,
    event::{FileStep, OwnFile, own_file_failed},
};
use crate::{BackendDispatchError, ServiceState};
use antigravity_host::AntigravityUsage;
pub(crate) use claude_host::BackendHttp;
use claude_host::ClaudeUsage;
use codex_host::CodexUsage;
use launch::BackendLaunch;

/// Grok Build reads the person's default login through the backend's own launches.
type GrokUsage = grok_reader::GrokUsage<BackendLaunch>;

/// Asks the backend to check one provider's accounts now, as the app's
/// refresh does (#3202). Every build serves it as
/// `account_usage.refresh.v1`; one that does not check that provider refuses
/// it.
pub(crate) const REFRESH_OPERATION: &str = "account_usage.refresh";
/// A refresh within this of a round's end answers with that round.
const REFRESH_WITHIN: Duration = Duration::from_secs(30);
/// How long a refresh waits for its round. Past it the answer is
/// `unreachable`, and the round goes on to its end: a login renewal in it is
/// never cut, and what it reads lands in the file. The request has this
/// beyond an ordinary one's deadline (`request_execution::policy_for`), so
/// the answer always comes.
pub(crate) const REFRESH_DEADLINE: Duration = Duration::from_secs(60);
/// Past it the Agent's next look finds what the round read.
const READ_AGAIN_DEADLINE: Duration = Duration::from_secs(15);
/// Within this every account that can be read has been: they are read every 15
/// minutes, whoever reads them.
pub(crate) const READ_WITHIN_MS: i64 = 17 * 60_000;
// Refusal harm (data): a backend that does not check the provider here, or stopped during the round, would answer as if it had checked, and the app would show the last round as a new check.
const NOT_CHECKED_HERE: &str = "account_usage_not_checked_here";

/// How often the backend looks again whether it is the authority, as the
/// phone hub does, and reads its registry again: nothing tells it of a
/// change.
const PACES: Paces = Paces {
    authority: Duration::from_secs(2),
    catalog: Duration::from_secs(30),
};

#[derive(Clone, Copy)]
struct Paces {
    authority: Duration,
    catalog: Duration,
}

type Catalog = BTreeMap<String, UsageAccount>;

/// Whether this build checks its accounts of `R`'s provider: exactly when
/// its own capability list says so.
pub(crate) fn checks<R: AccountUsageReader>() -> bool {
    crate::control_plane_capabilities().contains(&collect_capability::<R>())
}

/// The backend's check of its accounts, one schedule per provider, which a
/// refresh asks for too. Each is `None` in a build that does not check that
/// provider's ([`checks`]).
pub(crate) struct AccountUsage {
    lead_limits: crate::phone_hub::notice_record::NoticeRecord,
    calls: Arc<tokio::sync::Mutex<by_agent::CachedCalls>>,
    claude: Option<Arc<ProviderAccounts<ClaudeUsage>>>,
    codex: Option<Arc<ProviderAccounts<CodexUsage>>>,
    /// Registered accounts only: the person's own agy login is in their
    /// keychain, which Dure never has agy use.
    antigravity: Option<Arc<ProviderAccounts<AntigravityUsage>>>,
    grok: Option<Arc<ProviderAccounts<GrokUsage>>>,
    /// The person's home it was started with (`ServeOptions::person_home`).
    person_home: Option<PathBuf>,
}

impl AccountUsage {
    #[cfg(test)]
    pub(crate) async fn hold_call_cache(&self) -> impl Drop + '_ {
        self.calls.lock().await
    }

    pub(crate) fn person_home(&self) -> Option<&Path> {
        self.person_home.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn set_person_home(&mut self, person_home: Option<PathBuf>) {
        self.person_home = person_home;
    }

    pub(crate) fn new(home: &Path, person_home: Option<PathBuf>) -> Self {
        let home = Arc::new(BackendHome {
            root: home.to_path_buf(),
            person: person_home.clone(),
        });
        Self {
            lead_limits: crate::phone_hub::notice_record::NoticeRecord::lead_limits(&home.root),
            calls: Arc::default(),
            claude: accounts_of(&home),
            codex: accounts_of(&home),
            antigravity: accounts_of(&home),
            grok: accounts_of(&home),
            person_home,
        }
    }

    /// Every provider's schedule signals, for each schedule to wake the
    /// others when it reads again.
    fn signals(&self) -> Vec<&ScheduleSignals> {
        [
            self.claude.as_deref().map(ProviderAccounts::signals),
            self.codex.as_deref().map(ProviderAccounts::signals),
            self.antigravity.as_deref().map(ProviderAccounts::signals),
            self.grok.as_deref().map(ProviderAccounts::signals),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Checks `provider`'s accounts soon, for an agent that stopped on an
    /// error with no reason ([`ProviderAccounts::check_after_error`]). Where
    /// the app beside this backend checks them, it sees that error itself.
    pub(crate) fn check_after_error(&self, provider: &str) {
        if provider == AntigravityUsage::PROVIDER
            && let Some(accounts) = &self.antigravity
        {
            accounts.check_after_error();
        }
    }

    /// Runs a round of `provider`'s accounts now ([`refresh_now`]).
    async fn refresh(&self, provider: &str, deadline: Duration) -> Result<Round, &'static str> {
        if provider == ClaudeUsage::PROVIDER {
            refresh_now(self.claude.as_ref(), deadline).await
        } else if provider == CodexUsage::PROVIDER {
            refresh_now(self.codex.as_ref(), deadline).await
        } else if provider == AntigravityUsage::PROVIDER {
            refresh_now(self.antigravity.as_ref(), deadline).await
        } else if provider == GrokUsage::PROVIDER {
            refresh_now(self.grok.as_ref(), deadline).await
        } else {
            Err(NOT_CHECKED_HERE)
        }
    }
}

/// `R`'s accounts in `home`, when this build checks them. It checks once it
/// is the authority (`follow`), and no refresh runs a round before.
fn accounts_of<R: AccountUsageReader>(home: &Arc<BackendHome>) -> Option<Arc<ProviderAccounts<R>>> {
    checks::<R>().then(|| {
        let accounts = ProviderAccounts::new(Arc::clone(home) as Arc<dyn UsageHome>);
        accounts.check_here(false);
        Arc::new(accounts)
    })
}

/// The backend's Dure home, where the app beside it reads the readings, and
/// the person's home it was started with (`ServeOptions::person_home`).
struct BackendHome {
    root: PathBuf,
    person: Option<PathBuf>,
}

impl UsageHome for BackendHome {
    fn root(&self) -> Result<PathBuf, String> {
        Ok(self.root.clone())
    }

    fn person_home(&self) -> Option<PathBuf> {
        self.person.clone()
    }

    fn keep_private(&self, root: &Path) -> std::io::Result<()> {
        dure_session_runtime::application_home::ensure_application_home(root)?;
        Ok(())
    }
}

/// The accounts a round reads: those registered here, the one list of a
/// backend's accounts, and the person's own login in `home`. Without a
/// `home` that login is still listed, with no folder, as it always is: a
/// check with no person's home reads none of them. A folder is
/// read once, under the first ID registered for it, however many there
/// are: whoever reads a reading finds it by the folder it names (#2859).
/// An account whose folder is gone is kept under its own ID. At most
/// [`MAX_PROFILES`] in all, as the app's catalog.
fn catalog_of<R: AccountUsageReader>(
    registered: Vec<(String, Option<PathBuf>)>,
    home: Option<&Path>,
) -> Catalog {
    let mut catalog: Catalog = if R::READS_REGISTERED_LOGINS {
        let mut by_folder: BTreeMap<PathBuf, UsageAccount> = BTreeMap::new();
        let mut gone = Vec::new();
        for (credential_id, directory) in registered {
            let account = UsageAccount {
                credential_id: Some(credential_id),
                directory: directory.clone(),
            };
            match directory {
                Some(folder) => {
                    let kept = by_folder.entry(folder).or_insert_with(|| account.clone());
                    if account.credential_id < kept.credential_id {
                        *kept = account;
                    }
                }
                None => gone.push(account),
            }
        }
        let room = MAX_PROFILES - usize::from(R::READS_DEFAULT_LOGIN);
        by_folder
            .into_values()
            .chain(gone)
            .take(room)
            .map(|account| (credential_key(account.credential_id.as_deref()), account))
            .collect()
    } else {
        BTreeMap::new()
    };
    if R::READS_DEFAULT_LOGIN {
        catalog.insert(
            credential_key(None),
            UsageAccount {
                credential_id: None,
                directory: home.map(R::default_directory),
            },
        );
    }
    catalog
}

/// The registry's accounts of `R`'s provider and the login in
/// `person_home`, or `None` when the registry can't be read: a catalog read
/// as empty would drop every reading.
async fn read_catalog<R: AccountUsageReader>(
    state: Arc<ServiceState>,
    person_home: Option<&Path>,
) -> Option<Catalog> {
    let registered = if R::READS_REGISTERED_LOGINS {
        let provider = ProviderIdV1::new(R::PROVIDER).ok()?;
        let registered = state
            .credential_profiles
            .registered_folders(&provider)
            .await
            .ok()?;
        crate::agent_spawn_preview::lookup::on_catalog(&state, &provider).await;
        registered
    } else {
        Vec::new()
    };
    Some(catalog_of::<R>(registered, person_home))
}

/// Checks each provider's accounts this build checks, the login in the
/// person's home among them where the provider reads one, while this backend
/// is the authority, until
/// `closing` says to stop. With no person's home each account reads as the
/// home unavailable. Not among the tasks that are cut off: it is told to
/// close and ends once every login renewal under way has, so a renewal it
/// began is never cut.
pub(crate) async fn check_when_active(state: Arc<ServiceState>, closing: watch::Receiver<bool>) {
    let usage = &state.account_usage;
    let providers = usage.signals();
    tokio::join!(
        lead_notices::follow(&state, closing.clone()),
        check_provider_when_active(&state, usage.claude.as_deref(), &providers, closing.clone()),
        check_provider_when_active(&state, usage.codex.as_deref(), &providers, closing.clone()),
        check_provider_when_active(&state, usage.grok.as_deref(), &providers, closing.clone()),
        check_provider_when_active(&state, usage.antigravity.as_deref(), &providers, closing),
    );
}

/// [`check_when_active`] for one provider's `accounts`, `None` when this
/// build does not check them.
async fn check_provider_when_active<R: AccountUsageReader>(
    state: &Arc<ServiceState>,
    accounts: Option<&ProviderAccounts<R>>,
    providers: &[&ScheduleSignals],
    closing: watch::Receiver<bool>,
) {
    let Some(accounts) = accounts else {
        return;
    };
    let person_home = state.account_usage.person_home.as_deref();
    follow(
        accounts,
        providers,
        || read_catalog::<R>(Arc::clone(state), person_home),
        || state.is_mutation_authority(),
        closing,
        PACES,
    )
    .await;
}

/// Runs `accounts`' schedule, checking while `current` says this backend is
/// the authority, from the catalog read as it starts and then each
/// `paces.catalog` while it checks. `providers` holds every provider's
/// signals, this one's included. One look that says it is not changes
/// nothing: it lets go on the second, as the phone hub does. Once `closing`
/// says so it stops checking, and returns once a renewal under way has
/// ended; a read under way is dropped.
async fn follow<R: AccountUsageReader, Read: Future<Output = Option<Catalog>>>(
    accounts: &ProviderAccounts<R>,
    providers: &[&ScheduleSignals],
    catalog: impl Fn() -> Read,
    current: impl Fn() -> bool,
    mut closing: watch::Receiver<bool>,
    paces: Paces,
) {
    // A schedule starts out checking; this one checks once it is the
    // authority, from a catalog it has read.
    accounts.check_here(false);
    let run = accounts.run(providers);
    tokio::pin!(run);
    let watching = async {
        let mut was_current = false;
        let mut synced_at: Option<Instant> = None;
        while !*closing.borrow_and_update() {
            let is_current = current();
            let starting = is_current && !accounts.checks_here();
            let due = synced_at.is_none_or(|at| at.elapsed() >= paces.catalog);
            if starting || (is_current && due) {
                if let Some(catalog) = catalog().await {
                    let (changed, persisted) = accounts.sync(catalog);
                    if persisted.is_err() {
                        backend_log::record(own_file_failed(
                            OwnFile::AccountUsage,
                            FileStep::Write,
                            None,
                        ));
                    }
                    // A host about to start checking goes on from this catalog
                    // and the file's readings: a wake would only cut short
                    // what they hold for.
                    if starting {
                        accounts.check_here(true);
                    } else if changed {
                        accounts.wake();
                    }
                }
                synced_at = Some(Instant::now());
            }
            if !is_current && !was_current {
                accounts.check_here(false);
            }
            was_current = is_current;
            tokio::select! {
                () = tokio::time::sleep(paces.authority) => {}
                _ = closing.changed() => {}
            }
        }
    };
    tokio::select! {
        () = &mut run => {}
        () = watching => {}
    }
    accounts.check_here(false);
    tokio::select! {
        () = &mut run => {}
        () = accounts.renewal_ended() => {}
    }
}

/// `{"schemaVersion": 1, "provider": "claude"}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RefreshBodyV1 {
    schema_version: u32,
    provider: String,
}

/// Has the provider's accounts read again, for an Agent about to go on there,
/// and waits a little for it. Where the app beside this backend reads them, its
/// next round does.
pub(crate) async fn read_again(state: &ServiceState, provider: &ProviderIdV1) {
    let _ = state
        .account_usage
        .refresh(provider.as_str(), READ_AGAIN_DEADLINE)
        .await;
}

/// [`REFRESH_OPERATION`]: checks the provider's accounts now and answers with
/// the round's state alone, `{"schemaVersion": 1, "round": "read" |
/// "failed" | "unreachable"}`. The app then reads the readings as it always
/// does.
pub(crate) async fn refresh(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let provider = requested(body)?;
    Ok(answer(
        state
            .account_usage
            .refresh(&provider, REFRESH_DEADLINE)
            .await?,
    ))
}

/// The provider a refresh's body asks for.
fn requested(body: &Value) -> Result<String, &'static str> {
    serde_json::from_value::<RefreshBodyV1>(body.clone())
        .ok()
        .filter(|body| body.schema_version == 1)
        .map(|body| body.provider)
        // Refused as `provider_recovery.get` refuses a body it can't read:
        // the readings it serves are the ones this checks (#2877).
        .ok_or("provider_recovery_request_invalid")
}

/// The round's state, and nothing the provider said.
fn answer(round: Round) -> Value {
    let round = match round {
        Round::Read => "read",
        Round::Failed => "failed",
        Round::Unreachable => "unreachable",
    };
    json!({ "schemaVersion": 1, "round": round })
}

/// Runs a round of `accounts` now, or answers with one under way or just
/// ended ([`REFRESH_WITHIN`]), within `deadline`, else `Unreachable`. The
/// round runs in a task of its own, so a refresh that stops waiting never
/// cuts it. Refused when this backend does not check them, or stopped
/// during the round.
async fn refresh_now<R: AccountUsageReader>(
    accounts: Option<&Arc<ProviderAccounts<R>>>,
    deadline: Duration,
) -> Result<Round, &'static str> {
    let Some(accounts) = accounts.filter(|accounts| accounts.checks_here()) else {
        return Err(NOT_CHECKED_HERE);
    };
    let accounts = Arc::clone(accounts);
    let round = tokio::spawn(async move { accounts.refresh_unless_within(REFRESH_WITHIN).await });
    match tokio::time::timeout(deadline, round).await {
        Ok(Ok(Some(round))) => Ok(round),
        Ok(Ok(None)) => Err(NOT_CHECKED_HERE),
        Ok(Err(_)) | Err(_) => Ok(Round::Unreachable),
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
#[path = "account_usage/tests.rs"]
mod tests;
