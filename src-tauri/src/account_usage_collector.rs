//! The app's periodic account usage check.
//!
//! Session logs change only after an account is used. This owner reads every
//! registered account's current limits on a schedule, through that
//! provider's own usage reader and without opening a pane or a turn, so
//! inactive accounts stay current too: Codex through App Server
//! (`codex_usage_collector`), Claude through the account usage request Claude
//! Code's `/usage` view makes (`claude_usage_reader`). Each provider's latest
//! successful reading per account is kept owner-only in the app home, and a
//! failed check never erases it: the error describes only that attempt. A
//! result is recorded only while the account still holds the login it was
//! read under, so a request in flight when the person signs in again never
//! lands on the new login. A check that fails until the provider renews the
//! login asks the provider's own program to renew it, at most once every
//! few hours per account, and reads the account again.
//!
//! Each provider checks its accounts on its own schedule. Rounds back off
//! while no provider reads any account, so a broken setup is not retried
//! every interval. A round that read nothing because its service could not
//! be reached runs again in a minute instead, for about an hour, so readings
//! recover soon after the network comes back; and a provider that reads
//! again wakes the others still failing.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;

use crate::antigravity_usage_reader::AntigravityUsage;
use crate::claude_usage_reader::ClaudeUsage;
use crate::codex_usage_collector::CodexUsage;
use crate::usage::{
    AccountLoginUsage, AccountUsageSnapshot, LoginRenewal, LoginRenewalOutcome, UsageReport,
};
use crate::usage_recent_runtime::UsageRefreshProvider;

const CACHE_SCHEMA_VERSION: u32 = 1;
const POLL_INTERVAL: Duration = Duration::from_secs(15 * 60);
const MAX_POLL_JITTER: Duration = Duration::from_secs(60);
/// A scheduled round checks every account at least this often while it is
/// neither backing off nor retrying.
const CHECKED_WITHIN: Duration =
    Duration::from_secs(POLL_INTERVAL.as_secs() + MAX_POLL_JITTER.as_secs());
/// A round that could not reach the service runs again this soon, without
/// growing the backoff.
const UNREACHABLE_RETRY: Duration = Duration::from_secs(60);
const MAX_RETRY_JITTER: Duration = Duration::from_secs(15);
/// Unreachable rounds in a row that retry soon, about an hour of them. A
/// longer outage, or a service Dure is never let through to, waits the poll
/// interval instead.
const UNREACHABLE_RETRIES: u32 = 60;
const INACTIVE_PROBE_STAGGER: Duration = Duration::from_secs(2);
/// One read, and one more when the login changed under the first.
const READS_PER_CHECK: usize = 2;
/// How often one account's login may be renewed while its check keeps
/// failing for want of a renewal. A renewal starts the provider's program,
/// so an account nobody uses costs one start every few hours.
const RENEWAL_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
const MAX_CACHE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PROFILES: usize = 64;
const DEFAULT_CREDENTIAL_KEY: &str = "default";
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// One provider's usage reader, run by that provider's schedule.
pub(crate) trait AccountUsageReader: Send + Sync + 'static {
    /// The provider ID the account catalog names it by.
    const PROVIDER: &'static str;
    /// The cache in the app home that keeps this provider's readings.
    const CACHE_FILE_NAME: &'static str;
    /// The check failed before it could read any account.
    const HOME_UNAVAILABLE: &'static str;
    /// The account's registered profile directory did not validate.
    const CREDENTIAL_UNAVAILABLE: &'static str;
    /// Whether the person's own login, outside any Dure account, is read too.
    const READS_DEFAULT_LOGIN: bool = true;
    /// The failure codes that mean the provider's service could not be
    /// reached, as when the network is down. They clear when it comes back.
    const UNREACHABLE: &'static [&'static str] = &[];
    /// What one successful check observes.
    type Reading: Clone
        + Debug
        + Default
        + PartialEq
        + Serialize
        + DeserializeOwned
        + Send
        + Sync
        + 'static;
    /// What one collection prepares once for all of this provider's accounts.
    type Context: Send + Sync;
    /// Which login an account's directory holds. A sign-in, sign-out or
    /// account switch changes it; it is compared, never stored.
    type Login: PartialEq + Send;

    /// The provider's own state directory for its default login.
    fn default_directory(home: &Path) -> PathBuf;

    fn prepare(home: &Path) -> impl Future<Output = Result<Self::Context, &'static str>> + Send;

    /// The login the account's directory holds now, read without its secret.
    fn login<'a>(
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> impl Future<Output = Self::Login> + Send + 'a;

    fn read<'a>(
        context: &'a Self::Context,
        home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> impl Future<Output = Result<Self::Reading, &'static str>> + Send + 'a;

    /// The check failure that lasts until the provider renews the account's
    /// login, for a provider whose own program renews it on request.
    const RENEWABLE: Option<&'static str> = None;

    /// Whether any of the provider's programs uses the account's login now,
    /// or might: a renewal beside it could race it for the login. Unknown
    /// counts as in use.
    fn login_in_use<'a>(
        _home: &'a Path,
        _account: &'a UsageAccount,
        _directory: &'a Path,
    ) -> impl Future<Output = bool> + Send + 'a {
        std::future::ready(true)
    }

    /// What one renewal of an account's login runs, once prepared.
    type Renewal: Send;

    /// Everything a renewal needs before its program starts, such as the
    /// program and its environment; why not, when it cannot run.
    fn prepare_renewal<'a>(
        _home: &'a Path,
        _account: &'a UsageAccount,
        _directory: &'a Path,
    ) -> impl Future<Output = Result<Self::Renewal, &'static str>> + Send + 'a {
        std::future::ready(Err("account_usage_renewal_unsupported"))
    }

    /// Asks the provider's own program to renew the account's login, without
    /// starting a model turn. The collector calls it only after a
    /// `RENEWABLE` failure, while no program uses the login, at most once
    /// per `RENEWAL_INTERVAL` per account.
    fn renew<'a>(
        _context: &'a Self::Context,
        _renewal: Self::Renewal,
        _directory: &'a Path,
    ) -> impl Future<Output = RenewalRun> + Send + 'a {
        std::future::ready(RenewalRun::default())
    }
}

/// How the provider's program ran for one renewal: its exit code, when it
/// exited, and why it could not run or finish, if it did not.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RenewalRun {
    pub(crate) exit_code: Option<i32>,
    pub(crate) error: Option<&'static str>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsageProfileInput {
    pub provider_id: String,
    pub credential_id: Option<String>,
    pub directory: Option<String>,
}

/// One account the check reads: a registered credential with its validated
/// profile directory, or the provider's default login (`credential_id` is
/// `None`). `directory` is `None` when the registered one did not validate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UsageAccount {
    pub(crate) credential_id: Option<String>,
    pub(crate) directory: Option<PathBuf>,
}

impl UsageAccount {
    /// The name of a registered account's validated profile folder.
    fn profile_directory_name(&self) -> Option<String> {
        self.credential_id.as_ref()?;
        let name = self.directory.as_deref()?.file_name()?;
        Some(name.to_str()?.to_owned())
    }
}

struct AccountsInner<T> {
    loaded: bool,
    accounts: BTreeMap<String, UsageAccount>,
    snapshots: BTreeMap<String, AccountUsageSnapshot<T>>,
}

impl<T> Default for AccountsInner<T> {
    fn default() -> Self {
        Self {
            loaded: false,
            accounts: BTreeMap::new(),
            snapshots: BTreeMap::new(),
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotCache<T> {
    schema_version: u32,
    snapshots: Vec<AccountUsageSnapshot<T>>,
}

/// What one round over a provider's accounts found, which sets when its
/// next one runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Round {
    /// Some account was read, or the catalog lists none.
    Read,
    /// No account was read, and some check could not reach the provider's
    /// service.
    Unreachable,
    /// No account was read for other reasons.
    Failed,
}

impl Round {
    /// The round from each account's check: the result it recorded, or
    /// `None` when it recorded none.
    fn of<R: AccountUsageReader>(checks: &[Option<Result<(), &'static str>>]) -> Self {
        if checks.contains(&Some(Ok(()))) {
            Self::Read
        } else if checks
            .iter()
            .any(|check| matches!(check, Some(Err(code)) if R::UNREACHABLE.contains(code)))
        {
            Self::Unreachable
        } else {
            Self::Failed
        }
    }
}

/// When a provider's next round runs.
#[derive(Default)]
struct Schedule {
    /// Rounds in a row in which no provider read an account, not counting
    /// this provider's rounds that could not reach its service.
    failure_streak: u32,
    /// This provider's rounds in a row that could not reach its service.
    unreachable_streak: u32,
}

impl Schedule {
    /// The wait after `round`. `some_provider_reads` is whether any
    /// provider's latest round, this one included, read an account. A round
    /// that could not reach the service runs again in a minute, up to
    /// `UNREACHABLE_RETRIES` in a row and then on the poll interval, and
    /// leaves the backoff where it was. Otherwise the wait doubles twice, up
    /// to an hour, while no provider reads.
    fn after(&mut self, round: Round, some_provider_reads: bool, now: u64) -> Duration {
        if round == Round::Unreachable {
            self.unreachable_streak = self.unreachable_streak.saturating_add(1);
            if self.unreachable_streak <= UNREACHABLE_RETRIES {
                return UNREACHABLE_RETRY + jitter(now, MAX_RETRY_JITTER);
            }
            return POLL_INTERVAL + jitter(now, MAX_POLL_JITTER);
        }
        self.unreachable_streak = 0;
        if some_provider_reads {
            self.failure_streak = 0;
        } else {
            self.failure_streak = self.failure_streak.saturating_add(1);
        }
        POLL_INTERVAL * (1_u32 << self.failure_streak.min(2)) + jitter(now, MAX_POLL_JITTER)
    }
}

/// What one provider's schedule shares with the others'.
#[derive(Default)]
struct ScheduleSignals {
    /// Wakes the schedule early: for a changed catalog, or when another
    /// provider reads again while this one is failing.
    wake: tokio::sync::Notify,
    /// The latest round read no account.
    failing: AtomicBool,
}

impl ScheduleSignals {
    fn failing(&self) -> bool {
        self.failing.load(Ordering::Relaxed)
    }
}

/// One provider's accounts and readings inside the shared owner.
pub(crate) struct ProviderAccounts<R: AccountUsageReader> {
    inner: Mutex<AccountsInner<R::Reading>>,
    refresh: AsyncMutex<Round>,
    signals: ScheduleSignals,
    /// The service could not be reached at the latest check that found out:
    /// a reading clears it, a check that could not reach the service sets
    /// it, and other failures leave it as it was.
    unreachable: AtomicBool,
    cache_path: Option<PathBuf>,
}

impl<R: AccountUsageReader> Default for ProviderAccounts<R> {
    fn default() -> Self {
        Self {
            inner: Mutex::new(AccountsInner::default()),
            refresh: AsyncMutex::new(Round::Failed),
            signals: ScheduleSignals::default(),
            unreachable: AtomicBool::new(false),
            cache_path: None,
        }
    }
}

impl<R: AccountUsageReader> ProviderAccounts<R> {
    #[cfg(test)]
    pub(crate) fn with_cache_path(cache_path: PathBuf) -> Self {
        Self {
            cache_path: Some(cache_path),
            ..Self::default()
        }
    }

    fn cache_path(&self) -> Result<PathBuf, String> {
        match &self.cache_path {
            Some(path) => Ok(path.clone()),
            None => Ok(crate::app_home::app_root_resolution()?
                .0
                .join(R::CACHE_FILE_NAME)),
        }
    }

    fn load_if_needed(&self, inner: &mut AccountsInner<R::Reading>) {
        if inner.loaded {
            return;
        }
        inner.loaded = true;
        let Ok(path) = self.cache_path() else { return };
        if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_CACHE_BYTES) {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let Ok(cache) = serde_json::from_slice::<SnapshotCache<R::Reading>>(&bytes) else {
            return;
        };
        if cache.schema_version != CACHE_SCHEMA_VERSION {
            return;
        }
        for snapshot in cache.snapshots {
            inner
                .snapshots
                .insert(credential_key(snapshot.credential_id.as_deref()), snapshot);
        }
    }

    /// Replace this provider's catalog and drop readings of removed
    /// accounts. Returns whether the catalog changed, and the cache write.
    fn sync(&self, accounts: BTreeMap<String, UsageAccount>) -> (bool, Result<(), String>) {
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        let changed = inner.accounts != accounts;
        inner.accounts = accounts;
        let current: BTreeSet<_> = inner.accounts.keys().cloned().collect();
        let snapshot_count = inner.snapshots.len();
        inner.snapshots.retain(|key, _| current.contains(key));
        let persisted = if inner.snapshots.len() == snapshot_count {
            Ok(())
        } else {
            self.persist(&inner.snapshots)
        };
        (changed, persisted)
    }

    pub(crate) fn snapshots(&self) -> Vec<AccountUsageSnapshot<R::Reading>> {
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        inner.snapshots.values().cloned().collect()
    }

    /// Each account's limits at `observed_at_ms`, as the backend reads them
    /// from the readings this check keeps in the app home and from what
    /// else this host recorded of the account's use there.
    pub(crate) fn login_usage(&self, observed_at_ms: i64) -> Vec<AccountLoginUsage> {
        use dure_provider_profile::login_usage::{read_login_usage, LoginUsageLocation};
        let accounts: Vec<UsageAccount> = {
            let mut inner = self.inner.lock().unwrap();
            self.load_if_needed(&mut inner);
            inner.accounts.values().cloned().collect()
        };
        let Some(application_home) = self
            .cache_path()
            .ok()
            .and_then(|cache| Some(cache.parent()?.to_path_buf()))
        else {
            return Vec::new();
        };
        accounts
            .into_iter()
            .map(|account| {
                let reference_ids = Vec::from_iter(account.credential_id.clone());
                let location = LoginUsageLocation {
                    application_home: &application_home,
                    // The default login has no profile folder of its own.
                    profile_directory: account
                        .credential_id
                        .as_ref()
                        .and(account.directory.as_deref()),
                    reference_ids: &reference_ids,
                };
                let usage = read_login_usage(R::PROVIDER, &location, observed_at_ms).usage;
                AccountLoginUsage {
                    credential_id: account.credential_id,
                    usage: Some(usage).filter(|usage| !usage.is_unknown()),
                }
            })
            .collect()
    }

    /// Whether the newest check of any account is older than a scheduled
    /// round's interval, or no account was checked yet: the schedule fell
    /// behind, as across a sleep (its timer does not run then) or a
    /// backoff. A catalog without accounts is never behind.
    fn behind(&self, now: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        if inner.accounts.is_empty() {
            return false;
        }
        let newest = inner
            .snapshots
            .values()
            .filter_map(|snapshot| snapshot.attempted_at)
            .max();
        newest
            .is_none_or(|attempted_at| now.saturating_sub(attempted_at) > CHECKED_WITHIN.as_secs())
    }

    /// Check every account now. A refresh requested while one is running
    /// shares that collection's result instead of starting another.
    pub(crate) async fn refresh(&self) -> Round {
        let mut result = match self.refresh.try_lock() {
            Ok(guard) => guard,
            Err(_) => return *self.refresh.lock().await,
        };
        *result = self.collect().await;
        self.signals
            .failing
            .store(*result != Round::Read, Ordering::Relaxed);
        *result
    }

    /// Check every account now and then on the schedule, for as long as the
    /// app runs. `providers` holds every provider's signals, this one's
    /// included.
    async fn run(&self, providers: &[&ScheduleSignals]) {
        let mut schedule = Schedule::default();
        let mut read = true;
        loop {
            let round = self.refresh().await;
            // Reading again after a round that read nothing means what
            // stopped it, most often the network, is back: providers still
            // failing check now instead of at the end of their backoff.
            if round == Round::Read && !read {
                for provider in providers.iter().filter(|provider| provider.failing()) {
                    provider.wake.notify_one();
                }
            }
            read = round == Round::Read;
            let some_provider_reads = providers.iter().any(|provider| !provider.failing());
            let delay = schedule.after(round, some_provider_reads, now_secs());
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = self.signals.wake.notified() => {}
            }
        }
    }

    async fn collect(&self) -> Round {
        let accounts: Vec<_> = self
            .inner
            .lock()
            .unwrap()
            .accounts
            .values()
            .cloned()
            .collect();
        if accounts.is_empty() {
            return Round::Read;
        }
        let home = match std::env::var("HOME") {
            Ok(home) => PathBuf::from(home),
            Err(_) => return self.record_all_failures(&accounts, R::HOME_UNAVAILABLE),
        };
        let context = match R::prepare(&home).await {
            Ok(context) => context,
            Err(code) => return self.record_all_failures(&accounts, code),
        };
        let mut checks = Vec::with_capacity(accounts.len());
        for (index, account) in accounts.iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(INACTIVE_PROBE_STAGGER).await;
            }
            checks.push(self.check(&context, &home, account).await);
        }
        Round::of::<R>(&checks)
    }

    /// Read one account and record the result. A failure that lasts until
    /// the provider renews the login asks the provider to renew it, when no
    /// renewal was asked for within `RENEWAL_INTERVAL` and no program uses
    /// the login now, and the service was reachable at the latest check that
    /// found out (otherwise a later pass tries again: offline, a renewal could
    /// not renew and would use up its interval), and reads again; the
    /// renewal and how it went are kept with the account's snapshot.
    /// Returns the latest result recorded, without its reading.
    async fn check(
        &self,
        context: &R::Context,
        home: &Path,
        account: &UsageAccount,
    ) -> Option<Result<(), &'static str>> {
        let Some(directory) = account.directory.as_deref() else {
            self.record_result(account, now_secs(), Err(R::CREDENTIAL_UNAVAILABLE));
            return Some(Err(R::CREDENTIAL_UNAVAILABLE));
        };
        let read = self
            .read_and_record(context, home, account, directory)
            .await;
        let renewable = matches!(read, Some(Err(code)) if R::RENEWABLE == Some(code));
        if !renewable
            || !self.renewal_due(account)
            || self.unreachable.load(Ordering::Relaxed)
            || R::login_in_use(home, account, directory).await
        {
            return read;
        }
        let requested_at = now_secs();
        let renewal = match R::prepare_renewal(home, account, directory).await {
            Ok(renewal) => renewal,
            Err(error) => {
                let failed = RenewalRun {
                    exit_code: None,
                    error: Some(error),
                };
                self.record_renewal(account, renewal_outcome::<R>(requested_at, failed, read));
                return read;
            }
        };
        // Preparing can take seconds (a login shell starts): a program that
        // started on the login meanwhile would race the renewal.
        if R::login_in_use(home, account, directory).await {
            return read;
        }
        let started = LoginRenewal {
            requested_at,
            outcome: LoginRenewalOutcome::Started,
            exit_code: None,
            error: None,
        };
        if !self.record_renewal(account, started) {
            return read;
        }
        let run = R::renew(context, renewal, directory).await;
        let read = self
            .read_and_record(context, home, account, directory)
            .await;
        self.record_renewal(account, renewal_outcome::<R>(requested_at, run, read));
        read
    }

    /// Read one account and record the result while the account still holds
    /// the login the read was made under. A person who signs in again, signs
    /// out or switches accounts during the read leaves a result about a login
    /// the account no longer holds, so the account is read again under its
    /// current one; if that changes too, the snapshot stays as it was and
    /// this returns `None`.
    async fn read_and_record(
        &self,
        context: &R::Context,
        home: &Path,
        account: &UsageAccount,
        directory: &Path,
    ) -> Option<Result<(), &'static str>> {
        for _ in 0..READS_PER_CHECK {
            let attempted_at = now_secs();
            let login = R::login(account, directory).await;
            let result = R::read(context, home, account, directory).await;
            if R::login(account, directory).await == login {
                let outcome = result.as_ref().map(|_| ()).map_err(|code| *code);
                match outcome {
                    Ok(()) => self.unreachable.store(false, Ordering::Relaxed),
                    Err(code) if R::UNREACHABLE.contains(&code) => {
                        self.unreachable.store(true, Ordering::Relaxed)
                    }
                    Err(_) => {}
                }
                self.record_result(account, attempted_at, result);
                return Some(outcome);
            }
        }
        None
    }

    /// Whether no renewal of the account's login was asked for within
    /// `RENEWAL_INTERVAL`. The time is kept with the account's snapshot, so a
    /// restart does not renew it again early.
    fn renewal_due(&self, account: &UsageAccount) -> bool {
        let now = now_secs();
        let key = credential_key(account.credential_id.as_deref());
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        inner.snapshots.get(&key).is_some_and(|snapshot| {
            snapshot.renewal.as_ref().is_none_or(|renewal| {
                now.saturating_sub(renewal.requested_at) >= RENEWAL_INTERVAL.as_secs()
            })
        })
    }

    /// Keeps one renewal of the account's login with its snapshot. Returns
    /// false when the catalog no longer holds the account in that directory.
    fn record_renewal(&self, account: &UsageAccount, renewal: LoginRenewal) -> bool {
        let key = credential_key(account.credential_id.as_deref());
        let mut inner = self.inner.lock().unwrap();
        if inner
            .accounts
            .get(&key)
            .is_none_or(|current| current.directory != account.directory)
        {
            return false;
        }
        let Some(snapshot) = inner.snapshots.get_mut(&key) else {
            return false;
        };
        snapshot.renewal = Some(renewal);
        let _ = self.persist(&inner.snapshots);
        true
    }

    fn record_all_failures(&self, accounts: &[UsageAccount], code: &'static str) -> Round {
        let attempted_at = now_secs();
        for account in accounts {
            self.record_result(account, attempted_at, Err(code));
        }
        Round::of::<R>(&[Some(Err(code))])
    }

    fn record_result(
        &self,
        account: &UsageAccount,
        attempted_at: u64,
        result: Result<R::Reading, &'static str>,
    ) {
        let key = credential_key(account.credential_id.as_deref());
        let mut inner = self.inner.lock().unwrap();
        let Some(current) = inner.accounts.get(&key) else {
            return;
        };
        // The catalog moved this account to another directory mid-check.
        if current.directory != account.directory {
            return;
        }
        let snapshot = inner
            .snapshots
            .entry(key)
            .or_insert_with(|| AccountUsageSnapshot {
                credential_id: account.credential_id.clone(),
                ..AccountUsageSnapshot::default()
            });
        // A folder that does not validate now still names the last reading's.
        if let Some(name) = account.profile_directory_name() {
            snapshot.profile_directory_name = Some(name);
        }
        apply_check(snapshot, attempted_at, result);
        let _ = self.persist(&inner.snapshots);
    }

    fn persist(
        &self,
        snapshots: &BTreeMap<String, AccountUsageSnapshot<R::Reading>>,
    ) -> Result<(), String> {
        persist_cache(
            &self.cache_path()?,
            &SnapshotCache {
                schema_version: CACHE_SCHEMA_VERSION,
                snapshots: snapshots.values().cloned().collect(),
            },
        )
    }
}

/// How a renewal went: the check right after it read the account, found the
/// login still expired, or could not tell, because the program did not run
/// or finish or the check failed for another reason.
fn renewal_outcome<R: AccountUsageReader>(
    requested_at: u64,
    run: RenewalRun,
    read: Option<Result<(), &'static str>>,
) -> LoginRenewal {
    let (outcome, error) = match (run.error, read) {
        (Some(error), _) => (LoginRenewalOutcome::Failed, Some(error)),
        (None, Some(Ok(()))) => (LoginRenewalOutcome::Renewed, None),
        (None, Some(Err(code))) if R::RENEWABLE == Some(code) => {
            (LoginRenewalOutcome::StillExpired, None)
        }
        (None, Some(Err(code))) => (LoginRenewalOutcome::Failed, Some(code)),
        (None, None) => (
            LoginRenewalOutcome::Failed,
            Some("account_usage_login_changed"),
        ),
    };
    LoginRenewal {
        requested_at,
        outcome,
        exit_code: run.exit_code,
        error: error.map(str::to_owned),
    }
}

/// Validate one provider's catalog. Registered directories go through the
/// same trust boundary as managed launches; a renderer-supplied path that
/// fails it is kept as an account the check reports unavailable.
fn validate_accounts<R: AccountUsageReader>(
    home: &str,
    profiles: &[&AccountUsageProfileInput],
) -> Result<BTreeMap<String, UsageAccount>, String> {
    if profiles.len() > MAX_PROFILES {
        return Err("account_usage_profile_limit_exceeded".to_string());
    }
    let mut validated = BTreeMap::new();
    for profile in profiles {
        let key = credential_key(profile.credential_id.as_deref());
        if validated.contains_key(&key) {
            return Err("account_usage_duplicate_credential".to_string());
        }
        let directory = match (&profile.credential_id, &profile.directory) {
            (None, None) if !R::READS_DEFAULT_LOGIN => {
                return Err("account_usage_default_login_unread".to_string());
            }
            (None, None) => Some(R::default_directory(Path::new(home))),
            (Some(credential_id), Some(directory)) => {
                crate::accounts::resolve_account_profile_directory(
                    R::PROVIDER,
                    home,
                    credential_id,
                    directory,
                )
                .ok()
            }
            _ => return Err("account_usage_invalid_credential_reference".to_string()),
        };
        validated.insert(
            key,
            UsageAccount {
                credential_id: profile.credential_id.clone(),
                directory,
            },
        );
    }
    Ok(validated)
}

pub(crate) fn apply_check<T>(
    snapshot: &mut AccountUsageSnapshot<T>,
    attempted_at: u64,
    result: Result<T, &'static str>,
) {
    snapshot.attempted_at = Some(attempted_at);
    match result {
        Ok(reading) => {
            snapshot.captured_at = Some(attempted_at);
            snapshot.error = None;
            snapshot.reading = reading;
        }
        Err(code) => {
            // 마지막 성공값은 절대 지우지 않는다. 오류는 이번 시도 상태만
            // 설명하며, UI가 capturedAt과 함께 stale로 표시한다.
            snapshot.error = Some(code.to_string());
        }
    }
}

#[derive(Default)]
struct CollectorShared {
    codex: ProviderAccounts<CodexUsage>,
    claude: ProviderAccounts<ClaudeUsage>,
    antigravity: ProviderAccounts<AntigravityUsage>,
    started: AtomicBool,
}

impl CollectorShared {
    fn signals(&self) -> [&ScheduleSignals; 3] {
        [
            &self.codex.signals,
            &self.claude.signals,
            &self.antigravity.signals,
        ]
    }
}

#[derive(Clone, Default)]
pub struct AccountUsageCollector {
    shared: Arc<CollectorShared>,
}

impl AccountUsageCollector {
    /// Check one provider's accounts now, for a manual refresh. It joins a
    /// collection already running for that provider.
    pub(crate) async fn refresh(&self, provider: UsageRefreshProvider) -> Round {
        match provider {
            UsageRefreshProvider::Codex => self.shared.codex.refresh().await,
            UsageRefreshProvider::Claude => self.shared.claude.refresh().await,
            UsageRefreshProvider::Antigravity => self.shared.antigravity.refresh().await,
        }
    }

    /// Whether a provider's account readings are behind its schedule.
    fn behind(&self, provider: UsageRefreshProvider) -> bool {
        let now = now_secs();
        match provider {
            UsageRefreshProvider::Codex => self.shared.codex.behind(now),
            UsageRefreshProvider::Claude => self.shared.claude.behind(now),
            UsageRefreshProvider::Antigravity => self.shared.antigravity.behind(now),
        }
    }

    /// Put every provider's latest account readings on each of `reports`.
    /// Each account's limits are read from the app home's files once for all
    /// of them, off the async runtime.
    pub(crate) async fn attach_snapshots(&self, reports: &mut [&mut UsageReport]) {
        let shared = Arc::clone(&self.shared);
        let (claude_logins, codex_logins, antigravity_logins) =
            tokio::task::spawn_blocking(move || {
                let observed_at_ms = now_millis();
                (
                    shared.claude.login_usage(observed_at_ms),
                    shared.codex.login_usage(observed_at_ms),
                    shared.antigravity.login_usage(observed_at_ms),
                )
            })
            .await
            .unwrap_or_default();
        for report in reports.iter_mut() {
            report.codex_account_snapshots = self.shared.codex.snapshots();
            report.claude_account_snapshots = self.shared.claude.snapshots();
            report.claude_logins = claude_logins.clone();
            report.codex_logins = codex_logins.clone();
            report.antigravity_logins = antigravity_logins.clone();
            report.antigravity_account_snapshots = self.shared.antigravity.snapshots();
        }
    }

    fn sync_profiles(&self, profiles: Vec<AccountUsageProfileInput>) -> Result<(), String> {
        let home =
            std::env::var("HOME").map_err(|_| "account_usage_home_unavailable".to_string())?;
        let providers = [
            CodexUsage::PROVIDER,
            ClaudeUsage::PROVIDER,
            AntigravityUsage::PROVIDER,
        ];
        if profiles
            .iter()
            .any(|profile| !providers.contains(&profile.provider_id.as_str()))
        {
            return Err("account_usage_unknown_provider".to_string());
        }
        let of = |provider: &str| {
            profiles
                .iter()
                .filter(|profile| profile.provider_id == provider)
                .collect::<Vec<_>>()
        };
        let codex = validate_accounts::<CodexUsage>(&home, &of(CodexUsage::PROVIDER))?;
        let claude = validate_accounts::<ClaudeUsage>(&home, &of(ClaudeUsage::PROVIDER))?;
        let antigravity =
            validate_accounts::<AntigravityUsage>(&home, &of(AntigravityUsage::PROVIDER))?;
        let (codex_changed, codex_persisted) = self.shared.codex.sync(codex);
        let (claude_changed, claude_persisted) = self.shared.claude.sync(claude);
        let (antigravity_changed, antigravity_persisted) =
            self.shared.antigravity.sync(antigravity);
        // A schedule that just started checks its catalog first anyway.
        if !self.start() {
            if codex_changed {
                self.shared.codex.signals.wake.notify_one();
            }
            if claude_changed {
                self.shared.claude.signals.wake.notify_one();
            }
            if antigravity_changed {
                self.shared.antigravity.signals.wake.notify_one();
            }
        }
        codex_persisted
            .and(claude_persisted)
            .and(antigravity_persisted)
    }

    fn start(&self) -> bool {
        if self
            .shared
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let shared = self.shared.clone();
        tauri::async_runtime::spawn(async move { shared.codex.run(&shared.signals()).await });
        let shared = self.shared.clone();
        tauri::async_runtime::spawn(async move { shared.claude.run(&shared.signals()).await });
        let shared = self.shared.clone();
        tauri::async_runtime::spawn(async move { shared.antigravity.run(&shared.signals()).await });
        true
    }
}

/// Whether the provider's account readings are behind the check's schedule,
/// so that showing them can start a check. Off the main thread: it waits for
/// the readings while a check records one.
#[tauri::command(async)]
pub fn account_usage_check_behind(
    state: tauri::State<'_, AccountUsageCollector>,
    provider: UsageRefreshProvider,
) -> bool {
    state.behind(provider)
}

#[tauri::command(async)]
pub fn account_usage_profiles_sync(
    state: tauri::State<'_, AccountUsageCollector>,
    profiles: Vec<AccountUsageProfileInput>,
) -> Result<(), String> {
    state.sync_profiles(profiles)
}

fn credential_key(credential_id: Option<&str>) -> String {
    credential_id
        .map(|credential_id| format!("credential:{credential_id}"))
        .unwrap_or_else(|| DEFAULT_CREDENTIAL_KEY.to_string())
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

/// Up to `max` more, spread by the clock so clients do not retry together.
fn jitter(now: u64, max: Duration) -> Duration {
    Duration::from_secs(now % (max.as_secs() + 1))
}

#[cfg(unix)]
fn owner_only(options: &mut std::fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
}

#[cfg(not(unix))]
fn owner_only(_options: &mut std::fs::OpenOptions) {}

#[cfg(not(windows))]
fn replace_cache_file(temporary: &Path, destination: &Path) -> Result<(), String> {
    std::fs::rename(temporary, destination)
        .map_err(|_| "account_usage_cache_publish_failed".to_string())
}

#[cfg(windows)]
fn replace_cache_file(temporary: &Path, destination: &Path) -> Result<(), String> {
    if !destination.exists() {
        return std::fs::rename(temporary, destination)
            .map_err(|_| "account_usage_cache_publish_failed".to_string());
    }
    let backup = destination.with_extension("backup");
    let _ = std::fs::remove_file(&backup);
    std::fs::rename(destination, &backup)
        .map_err(|_| "account_usage_cache_publish_failed".to_string())?;
    match std::fs::rename(temporary, destination) {
        Ok(()) => {
            let _ = std::fs::remove_file(backup);
            Ok(())
        }
        Err(_) => {
            let _ = std::fs::rename(backup, destination);
            Err("account_usage_cache_publish_failed".to_string())
        }
    }
}

fn persist_cache<T: Serialize>(path: &Path, cache: &T) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "account_usage_cache_path_invalid".to_string())?;
    // The cache sits in the app root, which its owner keeps private first.
    crate::app_home::ensure_app_root(parent)
        .map_err(|_| "account_usage_cache_unavailable".to_string())?;
    let bytes =
        serde_json::to_vec(cache).map_err(|_| "account_usage_cache_encode_failed".to_string())?;
    let temporary = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        owner_only(&mut options);
        let mut file = options
            .open(&temporary)
            .map_err(|_| "account_usage_cache_unavailable".to_string())?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "account_usage_cache_write_failed".to_string())?;
        replace_cache_file(&temporary, path)?;
        #[cfg(unix)]
        std::fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| "account_usage_cache_publish_failed".to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{
        AntigravityUsageBucket, AntigravityUsageReading, CodexRateLimitUsage, CodexUsageReading,
    };
    use dure_provider_profile::usage_check::{
        ClaudeExtraUsage, ClaudeUsageReading, ClaudeUsageWindow, ClaudeUsageWindowKind,
    };

    #[tokio::test]
    async fn concurrent_refresh_joins_the_running_collection_result() {
        let accounts = ProviderAccounts::<CodexUsage>::default();
        let mut running = accounts.refresh.lock().await;
        *running = Round::Unreachable;
        let joined = accounts.refresh();
        tokio::pin!(joined);
        tokio::select! {
            biased;
            _ = &mut joined => panic!("refresh must wait for the running collection"),
            _ = tokio::task::yield_now() => {}
        }
        drop(running);
        // An extra pass over the empty catalog would find nothing to read.
        assert_eq!(joined.await, Round::Unreachable);
        assert_eq!(accounts.refresh().await, Round::Read);
    }

    /// A round that could not reach the service runs again in a minute,
    /// never backing off to an hour, and leaves the backoff of other
    /// failures where it was (#1939).
    #[test]
    fn a_round_that_could_not_reach_the_service_runs_again_in_a_minute() {
        let mut schedule = Schedule::default();
        for _ in 0..UNREACHABLE_RETRIES {
            assert_eq!(
                schedule.after(Round::Unreachable, false, 0),
                UNREACHABLE_RETRY
            );
        }
        // An outage past the retries waits the poll interval.
        assert_eq!(schedule.after(Round::Unreachable, false, 0), POLL_INTERVAL);
        assert_eq!(schedule.after(Round::Unreachable, false, 0), POLL_INTERVAL);
        assert_eq!(schedule.after(Round::Failed, false, 0), POLL_INTERVAL * 2);
        assert_eq!(schedule.after(Round::Failed, false, 0), POLL_INTERVAL * 4);
        assert_eq!(schedule.after(Round::Failed, false, 0), POLL_INTERVAL * 4);
        // A new outage retries soon again, and the backoff stays.
        assert_eq!(
            schedule.after(Round::Unreachable, false, 0),
            UNREACHABLE_RETRY
        );
        assert_eq!(schedule.after(Round::Failed, false, 0), POLL_INTERVAL * 4);
        // A reading by any provider ends the backoff.
        assert_eq!(schedule.after(Round::Failed, true, 0), POLL_INTERVAL);
        assert_eq!(schedule.after(Round::Read, true, 0), POLL_INTERVAL);
    }

    #[test]
    fn jitter_spreads_each_wait_without_shortening_it() {
        let mut schedule = Schedule::default();
        assert_eq!(
            schedule.after(Round::Read, true, 60),
            POLL_INTERVAL + MAX_POLL_JITTER
        );
        assert_eq!(schedule.after(Round::Read, true, 61), POLL_INTERVAL);
        assert_eq!(
            schedule.after(Round::Unreachable, false, 15),
            UNREACHABLE_RETRY + MAX_RETRY_JITTER
        );
        assert_eq!(
            schedule.after(Round::Unreachable, false, 16),
            UNREACHABLE_RETRY
        );
    }

    /// One reading makes the round read. Without one, a single check that
    /// could not reach the service makes it unreachable, whatever the other
    /// accounts' checks found.
    #[test]
    fn a_round_is_read_or_unreachable_by_any_one_check() {
        let round = |checks: &[Option<Result<(), &'static str>>]| Round::of::<ClaudeUsage>(checks);
        let unreachable = Some(Err("claude_usage_unreachable"));
        let expired = Some(Err("claude_usage_login_expired"));
        assert_eq!(round(&[expired, unreachable, None]), Round::Unreachable);
        assert_eq!(round(&[expired, None]), Round::Failed);
        assert_eq!(round(&[unreachable, Some(Ok(()))]), Round::Read);
        // Codex names no failure as one of reach.
        assert_eq!(
            Round::of::<CodexUsage>(&[Some(Err("codex_usage_unavailable"))]),
            Round::Failed
        );
    }

    fn reading(used: f64) -> ClaudeUsageReading {
        ClaudeUsageReading {
            windows: vec![ClaudeUsageWindow {
                id: "seven_day_fable".into(),
                kind: ClaudeUsageWindowKind::ModelWeekly,
                model: Some("Fable".into()),
                used_percent: used,
                resets_at: Some(500),
            }],
            extra_usage: Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(25.0),
            }),
        }
    }

    /// The owner keeps each Claude account's last success through later
    /// failed checks, persists it owner-only, and reloads it after a restart.
    #[test]
    fn claude_readings_survive_failures_and_restarts() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("claude-usage-snapshots.json");
        let accounts = ProviderAccounts::<ClaudeUsage>::with_cache_path(cache.clone());
        let account = UsageAccount {
            credential_id: Some("acc-a".into()),
            directory: Some(root.path().join("claude-a")),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
        assert_eq!(accounts.sync(catalog.clone()), (true, Ok(())));
        assert_eq!(accounts.sync(catalog.clone()), (false, Ok(())));

        accounts.record_result(&account, 100, Ok(reading(100.0)));
        accounts.record_result(&account, 200, Err("claude_usage_login_expired"));
        let snapshot = accounts.snapshots().pop().unwrap();
        assert_eq!(snapshot.credential_id.as_deref(), Some("acc-a"));
        assert_eq!(snapshot.captured_at, Some(100));
        assert_eq!(snapshot.attempted_at, Some(200));
        assert_eq!(
            snapshot.error.as_deref(),
            Some("claude_usage_login_expired")
        );
        assert_eq!(snapshot.reading, reading(100.0));

        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(stored["schemaVersion"], 1);
        assert_eq!(stored["snapshots"][0]["profileDirectoryName"], "claude-a");
        assert_eq!(stored["snapshots"][0]["windows"][0]["kind"], "modelWeekly");
        assert_eq!(stored["snapshots"][0]["windows"][0]["usedPercent"], 100.0);
        assert_eq!(stored["snapshots"][0]["extraUsage"]["isEnabled"], true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let restarted = ProviderAccounts::<ClaudeUsage>::with_cache_path(cache.clone());
        assert_eq!(restarted.snapshots(), vec![snapshot]);
        // A result for a directory the catalog no longer holds is dropped,
        // and removing the account drops its reading.
        restarted.sync(catalog).1.unwrap();
        restarted.record_result(
            &UsageAccount {
                directory: Some(root.path().join("moved")),
                ..account
            },
            300,
            Ok(reading(1.0)),
        );
        assert_eq!(restarted.snapshots()[0].captured_at, Some(100));
        restarted.sync(BTreeMap::new()).1.unwrap();
        assert!(restarted.snapshots().is_empty());
    }

    fn collector_in(root: &Path) -> AccountUsageCollector {
        AccountUsageCollector {
            shared: Arc::new(CollectorShared {
                codex: ProviderAccounts::with_cache_path(root.join("codex-usage-snapshots.json")),
                claude: ProviderAccounts::with_cache_path(root.join("claude-usage-snapshots.json")),
                antigravity: ProviderAccounts::with_cache_path(
                    root.join("antigravity-usage-snapshots.json"),
                ),
                ..CollectorShared::default()
            }),
        }
    }

    /// Readings are behind the schedule when no account was checked yet or
    /// the newest check is older than one round's interval; an empty
    /// catalog never is.
    #[test]
    fn readings_are_behind_when_the_newest_check_is_older_than_a_round() {
        let root = tempfile::tempdir().unwrap();
        let accounts = ProviderAccounts::<ClaudeUsage>::with_cache_path(
            root.path().join("claude-usage-snapshots.json"),
        );
        assert!(!accounts.behind(10_000));
        let account = |id: &str| UsageAccount {
            credential_id: Some(id.into()),
            directory: Some(root.path().join(id)),
        };
        let (a, b) = (account("acc-a"), account("acc-b"));
        let catalog = [&a, &b].map(|account| {
            let key = credential_key(account.credential_id.as_deref());
            (key, account.clone())
        });
        accounts.sync(BTreeMap::from(catalog)).1.unwrap();
        assert!(accounts.behind(10_000));

        let within = CHECKED_WITHIN.as_secs();
        accounts.record_result(&a, 1_000, Ok(reading(10.0)));
        accounts.record_result(&b, 2_000, Err("claude_usage_unreachable"));
        // The newest check, failed or not, counts.
        assert!(!accounts.behind(2_000 + within));
        assert!(accounts.behind(2_000 + within + 1));
    }

    /// Each Claude account of the catalog carries its limits as the backend
    /// reads them: the check, with a newer statusLine reading's 5-hour and
    /// weekly windows, and the default login under its own reading.
    #[tokio::test]
    async fn each_claude_account_carries_its_limits_as_the_backend_reads_them() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let now = now_secs();
        let window = |kind, id: &str, used_percent, resets_at| ClaudeUsageWindow {
            id: id.into(),
            kind,
            model: None,
            used_percent,
            resets_at: Some(resets_at),
        };
        let work = UsageAccount {
            credential_id: Some("acc-work".into()),
            directory: Some(root.path().join("accounts/claude-work")),
        };
        let default = UsageAccount {
            credential_id: None,
            directory: Some(root.path().join("home/.claude")),
        };
        let catalog = BTreeMap::from([
            (credential_key(Some("acc-work")), work.clone()),
            (credential_key(None), default),
        ]);
        collector.shared.claude.sync(catalog).1.unwrap();
        collector.shared.claude.record_result(
            &work,
            now - 600,
            Ok(ClaudeUsageReading {
                windows: vec![
                    window(
                        ClaudeUsageWindowKind::FiveHour,
                        "five_hour",
                        30.0,
                        now + 3600,
                    ),
                    window(
                        ClaudeUsageWindowKind::Weekly,
                        "seven_day",
                        50.0,
                        now + 86_400,
                    ),
                ],
                extra_usage: None,
            }),
        );
        let readings = root
            .path()
            .join(dure_provider_profile::login_usage::CLAUDE_STATUS_LINE_READINGS);
        std::fs::create_dir_all(&readings).unwrap();
        let status_line = |used: f64| {
            serde_json::to_vec(&serde_json::json!({
                "captured_at": now - 60,
                "rate_limits": {
                    "five_hour": {"used_percentage": used, "resets_at": now + 3600},
                    "seven_day": {"used_percentage": 55.0, "resets_at": now + 86_400},
                },
            }))
            .unwrap()
        };
        std::fs::write(readings.join("claude-work.json"), status_line(45.0)).unwrap();
        std::fs::write(readings.join("default.json"), status_line(10.0)).unwrap();

        let mut report = UsageReport::default();
        collector.attach_snapshots(&mut [&mut report]).await;
        let wire = serde_json::to_value(&report).unwrap();
        let logins = wire["claudeLogins"].as_array().unwrap();
        assert_eq!(logins.len(), 2);
        let login = |credential_id: serde_json::Value| {
            logins
                .iter()
                .find(|login| login["credentialId"] == credential_id)
                .unwrap()["usage"]
                .clone()
        };
        let work = login(serde_json::json!("acc-work"));
        assert_eq!(work["capturedAtMs"], (now - 60) * 1000);
        assert_eq!(work["fiveHour"]["usedPercent"], 45.0);
        assert_eq!(work["weekly"]["usedPercent"], 55.0);
        assert_eq!(work["lastCheck"]["checkedAtMs"], (now - 600) * 1000);
        let default = login(serde_json::Value::Null);
        assert_eq!(default["fiveHour"]["usedPercent"], 10.0);
        assert_eq!(default["lastCheck"], serde_json::Value::Null);
    }

    /// The backend reads the limits a Codex check stored, each model's own
    /// beside the general one, from the file the collector writes.
    #[tokio::test]
    async fn each_codex_account_carries_its_limits_as_the_backend_reads_them() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let now = now_secs();
        let account = UsageAccount {
            credential_id: Some("acc-codex".into()),
            directory: Some(root.path().join("accounts/codex-work")),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-codex")), account.clone())]);
        collector.shared.codex.sync(catalog).1.unwrap();
        collector.shared.codex.record_result(
            &account,
            now - 60,
            Ok(CodexUsageReading {
                rate_limits: vec![
                    CodexRateLimitUsage {
                        limit_id: "codex".into(),
                        used_percent: Some(20.0),
                        resets_at: Some(now + 3600),
                        ..CodexRateLimitUsage::default()
                    },
                    CodexRateLimitUsage {
                        limit_id: "codex_spark".into(),
                        limit_name: Some("GPT-5.3-Codex-Spark".into()),
                        used_percent: Some(70.0),
                        resets_at: Some(now + 3600),
                        used_percent_weekly: Some(40.0),
                        weekly_resets_at: Some(now + 86_400),
                        ..CodexRateLimitUsage::default()
                    },
                ],
                rate_limit_resets_available: None,
            }),
        );

        let mut report = UsageReport::default();
        collector.attach_snapshots(&mut [&mut report]).await;
        let wire = serde_json::to_value(&report).unwrap();
        let usage = &wire["codexLogins"][0]["usage"];
        assert_eq!(wire["codexLogins"][0]["credentialId"], "acc-codex");
        assert_eq!(usage["fiveHour"]["usedPercent"], 20.0);
        assert_eq!(
            usage["separateLimits"],
            serde_json::json!([{
                "name": "GPT-5.3-Codex-Spark",
                "fiveHour": {"usedPercent": 70.0, "resetsAtMs": (now + 3600) * 1000,
                    "capturedAtMs": (now - 60) * 1000},
                "weekly": {"usedPercent": 40.0, "resetsAtMs": (now + 86_400) * 1000,
                    "capturedAtMs": (now - 60) * 1000},
            }])
        );
    }

    /// Each Dure Antigravity account carries its quotas, one window over a
    /// group of models each, as the backend reads them.
    #[tokio::test]
    async fn each_antigravity_account_carries_its_quotas_as_the_backend_reads_them() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let now = now_secs();
        let account = UsageAccount {
            credential_id: Some("acc-agy".into()),
            directory: Some(root.path().join("accounts/agy-work")),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-agy")), account.clone())]);
        collector.shared.antigravity.sync(catalog).1.unwrap();
        let bucket =
            |window: &str, used_percent: f64, resets_at: Option<u64>| AntigravityUsageBucket {
                id: format!("gemini-{window}"),
                name: "Quota".into(),
                group: "Gemini Models".into(),
                window: window.into(),
                used_percent,
                resets_at,
            };
        collector.shared.antigravity.record_result(
            &account,
            now - 60,
            Ok(AntigravityUsageReading {
                buckets: vec![
                    bucket("weekly", 40.0, Some(now + 86_400)),
                    // Reset since the check read it.
                    bucket("5h", 90.0, Some(now - 1)),
                ],
            }),
        );

        let mut report = UsageReport::default();
        collector.attach_snapshots(&mut [&mut report]).await;
        let wire = serde_json::to_value(&report).unwrap();
        let usage = &wire["antigravityLogins"][0]["usage"];
        assert_eq!(wire["antigravityLogins"][0]["credentialId"], "acc-agy");
        assert_eq!(usage["quotaGroups"], serde_json::json!(["Gemini Models"]));
        assert_eq!(
            usage["groupWindows"],
            serde_json::json!([{
                "group": "Gemini Models",
                "window": "weekly",
                "usedPercent": 40.0,
                "resetsAtMs": (now + 86_400) * 1000,
                "capturedAtMs": (now - 60) * 1000,
            }])
        );
    }

    /// A usage report carries every provider's account readings, each window
    /// typed, in the shape the desktop reads.
    #[tokio::test]
    async fn a_usage_report_carries_every_providers_account_readings() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let account = UsageAccount {
            credential_id: Some("acc-a".into()),
            directory: Some(root.path().join("claude-a")),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
        collector.shared.claude.sync(catalog).1.unwrap();
        collector
            .shared
            .claude
            .record_result(&account, 100, Ok(reading(100.0)));

        let mut report = UsageReport::default();
        collector.attach_snapshots(&mut [&mut report]).await;
        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(
            wire["claudeAccountSnapshots"],
            serde_json::json!([{
                "credentialId": "acc-a",
                "profileDirectoryName": "claude-a",
                "capturedAt": 100,
                "attemptedAt": 100,
                "error": null,
                "windows": [{
                    "id": "seven_day_fable",
                    "kind": "modelWeekly",
                    "model": "Fable",
                    "usedPercent": 100.0,
                    "resetsAt": 500,
                }],
                "extraUsage": {"isEnabled": true, "usedPercent": 25.0},
            }])
        );
        assert_eq!(wire["codexAccountSnapshots"], serde_json::json!([]));
        assert_eq!(wire["antigravityAccountSnapshots"], serde_json::json!([]));
    }

    /// A manual Claude refresh checks the Claude accounts, not Codex's.
    #[tokio::test]
    async fn a_manual_refresh_checks_only_the_provider_asked_for() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        // A directory that did not validate fails the check without a request.
        let unavailable = |id: &str| {
            BTreeMap::from([(
                credential_key(Some(id)),
                UsageAccount {
                    credential_id: Some(id.into()),
                    directory: None,
                },
            )])
        };
        collector
            .shared
            .claude
            .sync(unavailable("claude-a"))
            .1
            .unwrap();
        collector
            .shared
            .codex
            .sync(unavailable("codex-a"))
            .1
            .unwrap();

        assert_eq!(
            collector.refresh(UsageRefreshProvider::Claude).await,
            Round::Failed
        );
        let claude = collector.shared.claude.snapshots();
        assert_eq!(claude.len(), 1);
        assert_eq!(
            claude[0].error.as_deref(),
            Some(ClaudeUsage::CREDENTIAL_UNAVAILABLE)
        );
        assert!(collector.shared.codex.snapshots().is_empty());
    }

    #[test]
    fn the_catalog_splits_by_provider_and_validates_each_reference() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().to_str().unwrap();
        let input =
            |provider: &str, id: Option<&str>, directory: Option<&str>| AccountUsageProfileInput {
                provider_id: provider.into(),
                credential_id: id.map(str::to_owned),
                directory: directory.map(str::to_owned),
            };
        let claude = [
            input("claude", None, None),
            input("claude", Some("acc-a"), Some("/outside/claude-a")),
        ];
        let accounts =
            validate_accounts::<ClaudeUsage>(home, &claude.iter().collect::<Vec<_>>()).unwrap();
        assert_eq!(
            accounts["default"].directory,
            Some(Path::new(home).join(".claude"))
        );
        // A path outside the account root never becomes a credential source.
        assert_eq!(accounts["credential:acc-a"].directory, None);
        let duplicate = [input("claude", None, None), input("claude", None, None)];
        assert!(
            validate_accounts::<ClaudeUsage>(home, &duplicate.iter().collect::<Vec<_>>()).is_err()
        );
        let half = [input("claude", Some("acc-a"), None)];
        assert!(validate_accounts::<ClaudeUsage>(home, &half.iter().collect::<Vec<_>>()).is_err());
    }

    /// Antigravity's catalog holds Dure accounts only: the person's own agy
    /// login is in their keychain, which the check never has agy use.
    #[cfg(unix)]
    #[test]
    fn antigravity_reads_dure_accounts_and_never_the_person_s_own_login() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let dure = home.path().join(".dure");
        let account = dure.join("accounts").join("antigravity-work");
        std::fs::create_dir_all(&account).unwrap();
        for directory in [&dure, &dure.join("accounts"), &account] {
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let home = home.path().to_str().unwrap();
        let input = |id: Option<&str>, directory: Option<&str>| AccountUsageProfileInput {
            provider_id: "antigravity".into(),
            credential_id: id.map(str::to_owned),
            directory: directory.map(str::to_owned),
        };
        let registered = [input(Some("acc-g"), account.to_str())];
        let accounts =
            validate_accounts::<AntigravityUsage>(home, &registered.iter().collect::<Vec<_>>())
                .unwrap();
        assert_eq!(
            accounts["credential:acc-g"].directory.as_deref(),
            Some(std::fs::canonicalize(&account).unwrap().as_path())
        );
        let own = [input(None, None)];
        assert_eq!(
            validate_accounts::<AntigravityUsage>(home, &own.iter().collect::<Vec<_>>()),
            Err("account_usage_default_login_unread".to_string())
        );
    }

    #[test]
    fn explicit_default_named_credential_does_not_alias_the_implicit_default() {
        assert_ne!(credential_key(None), credential_key(Some("default")));
    }

    #[test]
    fn failure_keeps_the_last_success_reading() {
        let mut snapshot = AccountUsageSnapshot {
            credential_id: Some("acc-a".into()),
            profile_directory_name: None,
            captured_at: Some(100),
            attempted_at: Some(100),
            error: None,
            renewal: None,
            reading: reading(30.0),
        };
        apply_check(&mut snapshot, 200, Err("claude_usage_unavailable"));
        assert_eq!(snapshot.captured_at, Some(100));
        assert_eq!(snapshot.attempted_at, Some(200));
        assert_eq!(snapshot.reading, reading(30.0));
        apply_check(&mut snapshot, 300, Ok(reading(40.0)));
        assert_eq!(snapshot.captured_at, Some(300));
        assert_eq!(snapshot.error, None);
        assert_eq!(snapshot.reading, reading(40.0));
    }

    /// A reader whose login is the `login` file in the account's directory
    /// and whose reading names the login it read when it started. Each read
    /// waits for the test to let it return.
    struct GatedUsage;

    #[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
    struct GatedReading {
        login: String,
    }

    struct Gate {
        reading: tokio::sync::Notify,
        finish: tokio::sync::Semaphore,
    }

    impl Default for Gate {
        fn default() -> Self {
            Self {
                reading: tokio::sync::Notify::new(),
                finish: tokio::sync::Semaphore::new(0),
            }
        }
    }

    impl AccountUsageReader for GatedUsage {
        const PROVIDER: &'static str = "gated";
        const CACHE_FILE_NAME: &'static str = "gated-usage-snapshots.json";
        const HOME_UNAVAILABLE: &'static str = "gated_usage_home_unavailable";
        const CREDENTIAL_UNAVAILABLE: &'static str = "gated_usage_credential_unavailable";
        type Reading = GatedReading;
        type Context = Gate;
        type Login = Option<String>;
        type Renewal = ();

        fn default_directory(home: &Path) -> PathBuf {
            home.join(".gated")
        }

        async fn prepare(_home: &Path) -> Result<Gate, &'static str> {
            Ok(Gate::default())
        }

        async fn login<'a>(_account: &'a UsageAccount, directory: &'a Path) -> Option<String> {
            std::fs::read_to_string(directory.join("login")).ok()
        }

        async fn read<'a>(
            gate: &'a Gate,
            _home: &'a Path,
            _account: &'a UsageAccount,
            directory: &'a Path,
        ) -> Result<GatedReading, &'static str> {
            let login = std::fs::read_to_string(directory.join("login"))
                .map(|login| GatedReading { login })
                .map_err(|_| "gated_usage_not_signed_in");
            gate.reading.notify_one();
            gate.finish.acquire().await.unwrap().forget();
            login
        }
    }

    /// A reader that cannot reach its service while the account's directory
    /// holds an `offline` file.
    struct OfflineUsage;

    impl AccountUsageReader for OfflineUsage {
        const PROVIDER: &'static str = "offline";
        const CACHE_FILE_NAME: &'static str = "offline-usage-snapshots.json";
        const HOME_UNAVAILABLE: &'static str = "offline_usage_home_unavailable";
        const CREDENTIAL_UNAVAILABLE: &'static str = "offline_usage_credential_unavailable";
        const UNREACHABLE: &'static [&'static str] = &["offline_usage_unreachable"];
        type Reading = GatedReading;
        type Context = ();
        type Login = ();
        type Renewal = ();

        fn default_directory(home: &Path) -> PathBuf {
            home.join(".offline")
        }

        async fn prepare(_home: &Path) -> Result<(), &'static str> {
            Ok(())
        }

        async fn login<'a>(_account: &'a UsageAccount, _directory: &'a Path) {}

        async fn read<'a>(
            _context: &'a (),
            _home: &'a Path,
            _account: &'a UsageAccount,
            directory: &'a Path,
        ) -> Result<GatedReading, &'static str> {
            if directory.join("offline").exists() {
                return Err("offline_usage_unreachable");
            }
            Ok(GatedReading::default())
        }
    }

    /// A round whose check could not reach the service says so and leaves
    /// the provider failing; once the service answers, the round reads.
    #[tokio::test]
    async fn a_round_reports_a_check_that_could_not_reach_the_service() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("offline-a");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("offline"), "").unwrap();
        let accounts = ProviderAccounts::<OfflineUsage>::with_cache_path(
            root.path().join("offline-usage-snapshots.json"),
        );
        let account = UsageAccount {
            credential_id: Some("acc-a".into()),
            directory: Some(directory.clone()),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account)]);
        accounts.sync(catalog).1.unwrap();

        assert_eq!(accounts.refresh().await, Round::Unreachable);
        assert!(accounts.signals.failing());
        assert_eq!(
            accounts.snapshots()[0].error.as_deref(),
            Some("offline_usage_unreachable")
        );
        std::fs::remove_file(directory.join("offline")).unwrap();
        assert_eq!(accounts.refresh().await, Round::Read);
        assert!(!accounts.signals.failing());
        assert_eq!(accounts.snapshots()[0].error, None);
    }

    /// A provider that reads again after reading nothing wakes the
    /// providers still failing, and only those, so they check now instead of
    /// at the end of their backoff.
    #[tokio::test]
    async fn reading_again_wakes_the_providers_still_failing() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("offline-a");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("offline"), "").unwrap();
        let accounts = ProviderAccounts::<OfflineUsage>::with_cache_path(
            root.path().join("offline-usage-snapshots.json"),
        );
        let account = UsageAccount {
            credential_id: Some("acc-a".into()),
            directory: Some(directory.clone()),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account)]);
        accounts.sync(catalog).1.unwrap();
        let failing = ScheduleSignals::default();
        failing.failing.store(true, Ordering::Relaxed);
        let reading = ScheduleSignals::default();
        let providers = [&accounts.signals, &failing, &reading];
        let run = accounts.run(&providers);
        tokio::pin!(run);

        let unreachable = async {
            while !accounts.signals.failing() {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = &mut run => unreachable!(),
            _ = unreachable => {}
        }
        // The network is back; wake the schedule instead of waiting a minute.
        std::fs::remove_file(directory.join("offline")).unwrap();
        accounts.signals.wake.notify_one();
        tokio::select! {
            _ = &mut run => unreachable!(),
            woken = tokio::time::timeout(Duration::from_secs(10), failing.wake.notified()) => {
                woken.expect("the failing provider is woken");
            }
        }
        assert!(!accounts.signals.failing());
        let woken = tokio::time::timeout(Duration::from_millis(50), reading.wake.notified());
        assert!(woken.await.is_err(), "a provider that reads is left alone");
        // Reading again after a reading wakes no one.
        accounts.signals.wake.notify_one();
        tokio::select! {
            _ = &mut run => unreachable!(),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        let woken = tokio::time::timeout(Duration::from_millis(50), failing.wake.notified());
        assert!(woken.await.is_err(), "only a recovery wakes the others");
    }

    /// One Dure account whose directory holds `login`, if any, in the catalog
    /// of a gated provider with a reading recorded at 100.
    fn gated_account(
        root: &Path,
        login: Option<&str>,
    ) -> (ProviderAccounts<GatedUsage>, UsageAccount) {
        let directory = root.join("gated-a");
        std::fs::create_dir(&directory).unwrap();
        if let Some(login) = login {
            std::fs::write(directory.join("login"), login).unwrap();
        }
        let accounts = ProviderAccounts::<GatedUsage>::with_cache_path(
            root.join("gated-usage-snapshots.json"),
        );
        let account = UsageAccount {
            credential_id: Some("acc-a".into()),
            directory: Some(directory),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
        accounts.sync(catalog).1.unwrap();
        let earlier = GatedReading {
            login: "earlier account".into(),
        };
        accounts.record_result(&account, 100, Ok(earlier));
        (accounts, account)
    }

    /// Drive a check until its read is waiting on the gate.
    async fn until_reading(
        check: &mut (impl Future<Output = Option<Result<(), &'static str>>> + Unpin),
        gate: &Gate,
    ) {
        tokio::select! {
            _ = check => panic!("the read must wait for the gate"),
            _ = gate.reading.notified() => {}
        }
    }

    /// A usage read that started under one login and returns after the
    /// person signed in again, from another account or from signed out, is
    /// never recorded: the account is read again under the new login, and
    /// the snapshot holds the new login's state.
    #[tokio::test]
    async fn a_read_from_before_a_new_sign_in_never_lands_on_the_new_login() {
        for old_login in [Some("old account"), None] {
            let root = tempfile::tempdir().unwrap();
            let (accounts, account) = gated_account(root.path(), old_login);
            let gate = Gate::default();
            let check = accounts.check(&gate, root.path(), &account);
            tokio::pin!(check);
            until_reading(&mut check, &gate).await;

            let login = account.directory.as_ref().unwrap().join("login");
            std::fs::write(login, "new account").unwrap();
            gate.finish.add_permits(READS_PER_CHECK);
            assert_eq!(check.await, Some(Ok(())), "{old_login:?}");

            let snapshot = accounts.snapshots().pop().unwrap();
            assert_eq!(snapshot.reading.login, "new account", "{old_login:?}");
            assert_eq!(snapshot.error, None, "{old_login:?}");
            assert!(snapshot.captured_at > Some(100), "{old_login:?}");
        }
    }

    /// A reader whose login is expired while `expired` is in the account's
    /// directory, signed out while `signed-out` is, and in use by one of its
    /// programs while `in-use` is. Its renewal clears `expired` unless
    /// `stays-expired` is there too, and fails when `cannot-run` is.
    struct RenewingUsage;

    #[derive(Default)]
    struct Renewals(std::sync::atomic::AtomicUsize);

    impl Renewals {
        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    const RENEWING_EXPIRED: &str = "renewing_usage_login_expired";

    impl AccountUsageReader for RenewingUsage {
        const PROVIDER: &'static str = "renewing";
        const CACHE_FILE_NAME: &'static str = "renewing-usage-snapshots.json";
        const HOME_UNAVAILABLE: &'static str = "renewing_usage_home_unavailable";
        const CREDENTIAL_UNAVAILABLE: &'static str = "renewing_usage_credential_unavailable";
        const UNREACHABLE: &'static [&'static str] = &["renewing_usage_unreachable"];
        const RENEWABLE: Option<&'static str> = Some(RENEWING_EXPIRED);
        type Reading = GatedReading;
        type Context = Renewals;
        type Login = ();
        type Renewal = PathBuf;

        fn default_directory(home: &Path) -> PathBuf {
            home.join(".renewing")
        }

        async fn prepare(_home: &Path) -> Result<Renewals, &'static str> {
            Ok(Renewals::default())
        }

        async fn login<'a>(_account: &'a UsageAccount, _directory: &'a Path) {}

        async fn read<'a>(
            _renewals: &'a Renewals,
            _home: &'a Path,
            _account: &'a UsageAccount,
            directory: &'a Path,
        ) -> Result<GatedReading, &'static str> {
            if directory.join("offline").exists() {
                return Err("renewing_usage_unreachable");
            }
            if directory.join("signed-out").exists() {
                return Err("renewing_usage_not_signed_in");
            }
            if directory.join("expired").exists() {
                return Err(RENEWING_EXPIRED);
            }
            Ok(GatedReading {
                login: "renewed".into(),
            })
        }

        async fn login_in_use<'a>(
            _home: &'a Path,
            _account: &'a UsageAccount,
            directory: &'a Path,
        ) -> bool {
            directory.join("in-use").exists()
        }

        async fn prepare_renewal<'a>(
            _home: &'a Path,
            _account: &'a UsageAccount,
            directory: &'a Path,
        ) -> Result<PathBuf, &'static str> {
            if directory.join("cannot-run").exists() {
                return Err("renewing_usage_renewal_unavailable");
            }
            // A program that starts on the login while this one prepares.
            if directory.join("starts-in-use").exists() {
                std::fs::rename(directory.join("starts-in-use"), directory.join("in-use")).unwrap();
            }
            Ok(directory.to_path_buf())
        }

        async fn renew<'a>(
            renewals: &'a Renewals,
            prepared: PathBuf,
            _directory: &'a Path,
        ) -> RenewalRun {
            let directory = prepared;
            renewals.0.fetch_add(1, Ordering::SeqCst);
            if !directory.join("stays-expired").exists() {
                let _ = std::fs::remove_file(directory.join("expired"));
            }
            RenewalRun {
                exit_code: Some(0),
                error: None,
            }
        }
    }

    /// An expired login is renewed through the provider's own program and
    /// read again at once, at most once per `RENEWAL_INTERVAL` per account,
    /// a restart included, never while a program uses the login; any other
    /// failure is never renewed. Each renewal and how it went is kept with
    /// the account's snapshot.
    #[tokio::test]
    async fn an_expired_login_is_renewed_at_most_once_per_interval_and_read_again() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("renewing-a");
        std::fs::create_dir(&directory).unwrap();
        let cache = root.path().join("renewing-usage-snapshots.json");
        let account = UsageAccount {
            credential_id: Some("acc-a".into()),
            directory: Some(directory.clone()),
        };
        let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
        let accounts = ProviderAccounts::<RenewingUsage>::with_cache_path(cache.clone());
        accounts.sync(catalog.clone()).1.unwrap();
        let renewals = Renewals::default();
        let expire = || std::fs::write(directory.join("expired"), "").unwrap();
        let snapshot =
            |accounts: &ProviderAccounts<RenewingUsage>| accounts.snapshots().pop().unwrap();

        let outcome = |accounts: &ProviderAccounts<RenewingUsage>| {
            let renewal = snapshot(accounts).renewal.unwrap();
            (renewal.outcome, renewal.exit_code, renewal.error)
        };

        // While one of the provider's programs uses the login, no renewal
        // runs and none is used up: the next pass tries again.
        expire();
        let in_use = directory.join("in-use");
        std::fs::write(&in_use, "").unwrap();
        assert_ne!(
            accounts.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 0);
        assert_eq!(snapshot(&accounts).renewal, None);
        std::fs::remove_file(&in_use).unwrap();

        assert_eq!(
            accounts.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 1);
        let renewed = snapshot(&accounts);
        assert_eq!(renewed.error, None);
        assert_eq!(renewed.reading.login, "renewed");
        assert_eq!(
            outcome(&accounts),
            (LoginRenewalOutcome::Renewed, Some(0), None)
        );
        let requested = renewed.renewal.unwrap().requested_at;

        // Expired again within the interval: the failure stands, no renewal.
        expire();
        assert_ne!(
            accounts.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 1);
        assert_eq!(snapshot(&accounts).error.as_deref(), Some(RENEWING_EXPIRED));

        // The time is kept with the snapshot across a restart.
        let restarted = ProviderAccounts::<RenewingUsage>::with_cache_path(cache);
        restarted.sync(catalog).1.unwrap();
        assert_eq!(
            snapshot(&restarted)
                .renewal
                .map(|renewal| renewal.requested_at),
            Some(requested)
        );
        assert_ne!(
            restarted.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 1);

        let age_renewal = |accounts: &ProviderAccounts<RenewingUsage>| {
            let mut inner = accounts.inner.lock().unwrap();
            let snapshot = inner
                .snapshots
                .get_mut(&credential_key(Some("acc-a")))
                .unwrap();
            if let Some(renewal) = snapshot.renewal.as_mut() {
                renewal.requested_at = requested - RENEWAL_INTERVAL.as_secs();
            }
        };
        // Past the interval it is renewed again.
        age_renewal(&restarted);
        assert_eq!(
            restarted.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 2);

        // A renewal that leaves the login expired leaves the failure.
        expire();
        std::fs::write(directory.join("stays-expired"), "").unwrap();
        age_renewal(&restarted);
        assert_ne!(
            restarted.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 3);
        assert_eq!(
            snapshot(&restarted).error.as_deref(),
            Some(RENEWING_EXPIRED)
        );
        assert_eq!(
            outcome(&restarted),
            (LoginRenewalOutcome::StillExpired, Some(0), None)
        );

        // A program that starts on the login while the renewal prepares
        // leaves it to a later pass, as if it had been running already.
        let before = snapshot(&restarted).renewal;
        age_renewal(&restarted);
        let aged = snapshot(&restarted).renewal;
        std::fs::write(directory.join("starts-in-use"), "").unwrap();
        assert_ne!(
            restarted.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 3);
        assert_eq!(snapshot(&restarted).renewal, aged);
        assert_ne!(aged, before);
        std::fs::remove_file(directory.join("in-use")).unwrap();

        // A program that cannot run is a failed renewal, with why.
        std::fs::write(directory.join("cannot-run"), "").unwrap();
        age_renewal(&restarted);
        assert_ne!(
            restarted.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 3);
        assert_eq!(
            outcome(&restarted),
            (
                LoginRenewalOutcome::Failed,
                None,
                Some("renewing_usage_renewal_unavailable".into())
            )
        );
        let stored: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join("renewing-usage-snapshots.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stored["snapshots"][0]["renewal"]["outcome"], "failed");
        assert_eq!(
            stored["snapshots"][0]["renewal"]["error"],
            "renewing_usage_renewal_unavailable"
        );

        // Another failure is never renewed.
        std::fs::write(directory.join("signed-out"), "").unwrap();
        age_renewal(&restarted);
        assert_ne!(
            restarted.check(&renewals, root.path(), &account).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 3);
    }

    /// While the service cannot be reached, an expired login waits for its
    /// renewal without using up the interval, since offline it could not
    /// renew. Once a check reads again, the login is renewed.
    #[tokio::test]
    async fn an_expired_login_waits_for_its_renewal_while_the_service_is_unreachable() {
        let root = tempfile::tempdir().unwrap();
        let account = |id: &str| {
            let directory = root.path().join(id);
            std::fs::create_dir(&directory).unwrap();
            UsageAccount {
                credential_id: Some(id.into()),
                directory: Some(directory),
            }
        };
        let (a, b) = (account("acc-a"), account("acc-b"));
        let accounts = ProviderAccounts::<RenewingUsage>::with_cache_path(
            root.path().join("renewing-usage-snapshots.json"),
        );
        let catalog = [&a, &b].map(|account| {
            let key = credential_key(account.credential_id.as_deref());
            (key, account.clone())
        });
        accounts.sync(BTreeMap::from(catalog)).1.unwrap();
        let renewals = Renewals::default();
        let a_directory = a.directory.clone().unwrap();

        std::fs::write(a_directory.join("offline"), "").unwrap();
        assert_eq!(
            accounts.check(&renewals, root.path(), &a).await,
            Some(Err("renewing_usage_unreachable"))
        );
        // A's token expires while the network is still down.
        std::fs::remove_file(a_directory.join("offline")).unwrap();
        std::fs::write(a_directory.join("expired"), "").unwrap();
        assert_eq!(
            accounts.check(&renewals, root.path(), &a).await,
            Some(Err(RENEWING_EXPIRED))
        );
        assert_eq!(renewals.count(), 0);
        let renewal = |accounts: &ProviderAccounts<RenewingUsage>| {
            accounts
                .snapshots()
                .into_iter()
                .find(|snapshot| snapshot.credential_id.as_deref() == Some("acc-a"))
                .unwrap()
                .renewal
        };
        assert_eq!(renewal(&accounts), None);

        // The network is back: B reads, then A is renewed and read.
        assert_eq!(
            accounts.check(&renewals, root.path(), &b).await,
            Some(Ok(()))
        );
        assert_eq!(
            accounts.check(&renewals, root.path(), &a).await,
            Some(Ok(()))
        );
        assert_eq!(renewals.count(), 1);
        assert_eq!(
            renewal(&accounts).map(|renewal| renewal.outcome),
            Some(LoginRenewalOutcome::Renewed)
        );
    }

    /// A renewal outcome a newer app records reads as `Other`, and the rest
    /// of the snapshot still loads.
    #[test]
    fn a_renewal_outcome_from_a_newer_app_still_loads() {
        let snapshot: AccountUsageSnapshot<GatedReading> = serde_json::from_value(
            serde_json::json!({"credentialId": "acc-a", "capturedAt": 1, "attemptedAt": 2,
                "error": null, "login": "a",
                "renewal": {"requestedAt": 3, "outcome": "deferred", "exitCode": 1}}),
        )
        .unwrap();
        assert_eq!(
            snapshot.renewal.map(|renewal| renewal.outcome),
            Some(LoginRenewalOutcome::Other)
        );
        assert_eq!(snapshot.captured_at, Some(1));
    }

    /// A login that changes under every read leaves the snapshot as it was:
    /// neither reading is known to describe the login the account holds.
    #[tokio::test]
    async fn a_login_that_keeps_changing_leaves_the_snapshot_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let (accounts, account) = gated_account(root.path(), Some("first account"));
        let before = accounts.snapshots();
        let gate = Gate::default();
        let check = accounts.check(&gate, root.path(), &account);
        tokio::pin!(check);
        let login = account.directory.as_ref().unwrap().join("login");
        for next in ["second account", "third account"] {
            until_reading(&mut check, &gate).await;
            std::fs::write(&login, next).unwrap();
            gate.finish.add_permits(1);
        }
        assert_eq!(check.await, None);
        assert_eq!(accounts.snapshots(), before);
    }
}
