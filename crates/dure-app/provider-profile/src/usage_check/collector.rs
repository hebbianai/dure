//! The periodic account usage check: the schedule that reads every
//! registered account's current limits through its provider's own usage
//! reader, and the snapshot files it keeps in a Dure home. The desktop app
//! runs it, and so can a backend that holds logins of its own (#3202): each
//! supplies its readers ([`AccountUsageReader`]), its Dure home and the
//! person's home ([`UsageHome`]).
//!
//! Session logs change only after an account is used. This owner reads every
//! registered account's current limits on a schedule, without opening a pane
//! or a turn, so inactive accounts stay current too. Each provider's latest
//! successful reading per account is kept owner-only in the Dure home, and a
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
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::{
    AccountUsageSnapshot, LoginRenewal, LoginRenewalOutcome, SignedOutObservation,
    SnapshotSignedOut, UsageComparison, pace::History,
};
use crate::login_usage::{LoginUsageLocation, LoginUsageV1, read_login_usage};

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
/// The least time between the starts of two accounts' checks in a round.
/// A check's second read, after the login changed under the first or after
/// a renewal, follows at once.
const READ_SPACING: Duration = Duration::from_secs(2);
/// How many of a round's reads run at once. A read mostly waits on its
/// provider (a Codex read starts an App Server and takes about 3.5 s), so
/// with reads that overlap a round of N accounts takes about N spacings
/// (#3202). The bound keeps a provider that stopped answering from piling
/// up programs.
const READS_AT_ONCE: usize = 3;
/// One read, and one more when the login changed under the first.
const READS_PER_CHECK: usize = 2;
/// How often one account's login may be renewed while its check keeps
/// failing for want of a renewal. A renewal starts the provider's program,
/// so an account nobody uses costs one start every few hours.
const RENEWAL_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
const MAX_CACHE_BYTES: u64 = 4 * 1024 * 1024;
/// The most accounts of one provider a catalog holds, the person's own login
/// among them.
pub const MAX_PROFILES: usize = 64;
const DEFAULT_CREDENTIAL_KEY: &str = "default";
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// One provider's usage reader, run by that provider's schedule.
pub trait AccountUsageReader: Send + Sync + 'static {
    /// The provider ID the account catalog names it by.
    const PROVIDER: &'static str;
    /// The cache in the Dure home that keeps this provider's readings.
    const CACHE_FILE_NAME: &'static str;
    /// The check failed before it could read any account.
    const HOME_UNAVAILABLE: &'static str;
    /// The account's registered profile directory did not validate.
    const CREDENTIAL_UNAVAILABLE: &'static str;
    /// Whether the person's own login, outside any Dure account, is read too.
    const READS_DEFAULT_LOGIN: bool = true;
    /// Whether registered Dure accounts are read. Grok Build reads only the
    /// person's default login (`~/.grok`), so registered folders are ignored.
    const READS_REGISTERED_LOGINS: bool = true;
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
    /// account switch changes it. It is compared in memory only.
    type Login: PartialEq + Send;

    /// Only an identified login can join two successful usage checks.
    fn comparable(_login: &Self::Login, _reading: &Self::Reading, _at: u64) -> UsageComparison {
        UsageComparison::default()
    }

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
pub struct RenewalRun {
    pub exit_code: Option<i32>,
    pub error: Option<&'static str>,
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
pub struct UsageAccount {
    pub credential_id: Option<String>,
    pub directory: Option<PathBuf>,
}

impl UsageAccount {
    /// The name of a registered account's validated profile folder.
    fn profile_directory_name(&self) -> Option<String> {
        self.credential_id.as_ref()?;
        let name = self.directory.as_deref()?.file_name()?;
        Some(name.to_str()?.to_owned())
    }
}

struct AccountsInner<T, L> {
    histories: BTreeMap<String, History<L>>,
    loaded: bool,
    /// The file as last loaded, to load again only once it changed.
    loaded_stamp: Option<crate::platform::CacheStamp>,
    accounts: BTreeMap<String, UsageAccount>,
    snapshots: BTreeMap<String, AccountUsageSnapshot<T>>,
}

impl<T, L> Default for AccountsInner<T, L> {
    fn default() -> Self {
        Self {
            histories: BTreeMap::new(),
            loaded: false,
            loaded_stamp: None,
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

/// The Dure home a usage check keeps its snapshot files in, and the person's
/// home it reads the accounts with, as the app or backend that runs the check
/// finds them.
pub trait UsageHome: Send + Sync + 'static {
    /// The Dure home, or why it cannot be found.
    fn root(&self) -> Result<PathBuf, String>;

    /// Keeps `root` private to this account before anything is put in it.
    fn keep_private(&self, root: &Path) -> std::io::Result<()>;

    /// The person's home: where their own login is, and the `HOME` an
    /// account is read and renewed with. `None` checks no account; each
    /// reads as the home unavailable.
    fn person_home(&self) -> Option<PathBuf>;
}

/// One account of the catalog with what this host recorded about its limits,
/// read by the reader the backend observes logins with (`login_usage`), so
/// the app shows the numbers recovery and `dure recovery get` act on. Only
/// limits: Claude's accounts share one transcript store (~/.claude/projects,
/// linked into each account overlay), so tokens cannot be told apart by
/// account.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountLoginUsage {
    /// The registered account; `None` is the provider's default login.
    pub credential_id: Option<String>,
    /// `None` when nothing describes the account's use.
    pub usage: Option<LoginUsageV1>,
}

/// What one round over a provider's accounts found, which sets when its
/// next one runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Round {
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
pub struct ScheduleSignals {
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

/// The latest round's result, and when it ended (`now_millis`). By the wall
/// clock, since a monotonic one stops while the computer sleeps: a round
/// from before a night's sleep is never a moment ago.
struct LastRound {
    round: Round,
    ended: Option<i64>,
}

/// Whether a round that ended at `ended` ended less than `within` before
/// `now`. A clock that went back says no.
fn ended_within(ended: i64, now: i64, within: Duration) -> bool {
    now.checked_sub(ended)
        .and_then(|age| u128::try_from(age).ok())
        .is_some_and(|age| age < within.as_millis())
}

/// How the schedule checks after agents' errors
/// ([`ProviderAccounts::check_after_error`]).
#[derive(Clone, Copy)]
struct ErrorPace {
    /// Agents that stop within this share one check.
    together: Duration,
    /// Such a check starts at least this long after the last one ended.
    apart: Duration,
}

const ERROR_PACE: ErrorPace = ErrorPace {
    together: Duration::from_secs(5),
    apart: Duration::from_secs(60),
};

/// One provider's accounts and readings inside the shared owner.
pub struct ProviderAccounts<R: AccountUsageReader> {
    inner: Mutex<AccountsInner<R::Reading, R::Login>>,
    refresh: AsyncMutex<LastRound>,
    signals: ScheduleSignals,
    /// An agent stopped on an unexplained error since the last round began.
    error_unread: AtomicBool,
    error_noted: tokio::sync::Notify,
    error_pace: ErrorPace,
    /// The service could not be reached at the latest check that found out:
    /// a reading clears it, a check that could not reach the service sets
    /// it, and other failures leave it as it was.
    unreachable: AtomicBool,
    /// Whether this host checks the accounts. One that defers to another
    /// host's check of the same Dure home (#3202) runs no round, records no
    /// result and writes nothing: it reads that host's readings from the
    /// file each time instead.
    checks_here: watch::Sender<bool>,
    /// Where the readings are kept, and the person's home: `home` elsewhere
    /// is that one.
    dure_home: Arc<dyn UsageHome>,
    /// Held while the provider's program renews a login: the one step of a
    /// round that is never cut (see [`Self::renewal_ended`]).
    renewal: AsyncMutex<()>,
}

impl<R: AccountUsageReader> ProviderAccounts<R> {
    /// The provider's accounts, with readings kept in `home`.
    pub fn new(dure_home: Arc<dyn UsageHome>) -> Self {
        Self {
            inner: Mutex::new(AccountsInner::default()),
            refresh: AsyncMutex::new(LastRound {
                round: Round::Failed,
                ended: None,
            }),
            signals: ScheduleSignals::default(),
            error_unread: AtomicBool::new(false),
            error_noted: tokio::sync::Notify::new(),
            error_pace: ERROR_PACE,
            unreachable: AtomicBool::new(false),
            checks_here: watch::Sender::new(true),
            dure_home,
            renewal: AsyncMutex::new(()),
        }
    }

    /// Whether this host checks the accounts (`true`, as at the start), or
    /// defers to another host that checks the same Dure home. A round under
    /// way stops before its next account, and nothing more of it is kept; a
    /// host that checks here again goes on from the readings as the file
    /// holds them, checking once they are a round old
    /// ([`Self::readings_hold_for`]), so the accounts are never checked twice
    /// over nor left unchecked across the change. Saying the same again
    /// changes nothing.
    pub fn check_here(&self, here: bool) {
        // Under the lock, a record either lands before the change or sees it.
        let mut inner = self.inner.lock().unwrap();
        let switched = self.checks_here.send_if_modified(|checks_here| {
            let switched = *checks_here != here;
            *checks_here = here;
            switched
        });
        if switched {
            inner.loaded = false;
            self.load_if_needed(&mut inner);
        }
    }

    /// Whether this host checks the accounts, as [`Self::check_here`] said.
    pub fn checks_here(&self) -> bool {
        *self.checks_here.borrow()
    }

    /// What this provider's schedule shares with the others'.
    pub fn signals(&self) -> &ScheduleSignals {
        &self.signals
    }

    /// Checks the accounts now instead of at the end of the wait, as for a
    /// changed catalog.
    pub fn wake(&self) {
        self.signals.wake.notify_one();
    }

    fn cache_path(&self) -> Result<PathBuf, String> {
        Ok(self.dure_home.root()?.join(R::CACHE_FILE_NAME))
    }

    /// Loads the readings from the file: once while this host checks, as
    /// only it writes them then, and again each time the other host wrote
    /// them while this host defers.
    fn load_if_needed(&self, inner: &mut AccountsInner<R::Reading, R::Login>) {
        if inner.loaded && self.checks_here() {
            return;
        }
        let Ok(path) = self.cache_path() else {
            inner.loaded = true;
            return;
        };
        let stamp = crate::platform::cache_stamp(&path).ok();
        if inner.loaded && stamp == inner.loaded_stamp {
            return;
        }
        inner.loaded = true;
        inner.loaded_stamp = stamp;
        inner.histories.clear();
        inner.snapshots.clear();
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
    /// accounts. An account kept under another ID than the one its folder's
    /// reading has, as another host keys it, goes on from that reading, its
    /// renewal included: each host finds a reading by its folder (#2859).
    /// Returns whether the catalog changed, and the cache write.
    pub fn sync(&self, accounts: BTreeMap<String, UsageAccount>) -> (bool, Result<(), String>) {
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        let changed = inner.accounts != accounts;
        // A changed directory, ownership handoff or different account ID
        // cannot carry evidence of a continuous login across the change.
        let mut dropped = false;
        if changed {
            let previous = std::mem::replace(&mut inner.accounts, accounts);
            for (id, account) in &previous {
                if inner.accounts.get(id) != Some(account) {
                    inner.histories.remove(id);
                }
            }
            if self.checks_here() {
                let AccountsInner {
                    snapshots,
                    accounts,
                    ..
                } = &mut *inner;
                for (id, snapshot) in snapshots {
                    if previous.get(id) != accounts.get(id) && !snapshot.pace.is_empty() {
                        snapshot.pace = UsageComparison::default();
                        dropped = true;
                    }
                }
            }
        }
        let current: BTreeSet<_> = inner.accounts.keys().cloned().collect();
        let mut taken_over = false;
        let without_reading: Vec<_> = inner
            .accounts
            .iter()
            .filter(|(key, _)| !inner.snapshots.contains_key(*key))
            .filter_map(|(key, account)| {
                Some((
                    key.clone(),
                    account.clone(),
                    account.profile_directory_name()?,
                ))
            })
            .collect();
        for (key, account, folder) in without_reading {
            let earlier = inner
                .snapshots
                .iter()
                .find(|(other, snapshot)| {
                    !current.contains(*other)
                        && snapshot.profile_directory_name.as_deref() == Some(folder.as_str())
                })
                .map(|(other, _)| other.clone());
            if let Some(mut snapshot) = earlier.and_then(|other| inner.snapshots.remove(&other)) {
                snapshot.pace = UsageComparison::default();
                snapshot.credential_id = account.credential_id;
                inner.snapshots.insert(key, snapshot);
                taken_over = true;
            }
        }
        let snapshot_count = inner.snapshots.len();
        inner.snapshots.retain(|key, _| current.contains(key));
        let unchanged = inner.snapshots.len() == snapshot_count && !taken_over && !dropped;
        let persisted = if unchanged || !self.checks_here() {
            Ok(())
        } else {
            self.persist(&inner.snapshots)
        };
        (changed, persisted)
    }

    pub fn snapshots(&self) -> Vec<AccountUsageSnapshot<R::Reading>> {
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        inner.snapshots.values().cloned().collect()
    }

    /// Each account's limits at `observed_at_ms`, as the backend reads them
    /// from the readings this check keeps in the Dure home and from what
    /// else this host recorded of the account's use there.
    pub fn login_usage(&self, observed_at_ms: i64) -> Vec<AccountLoginUsage> {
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
    pub fn behind(&self, now: u64) -> bool {
        // The host that checks keeps its own schedule.
        if !self.checks_here() {
            return false;
        }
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

    /// How long the readings in the file still hold, when the last check of
    /// every account here read it less than a round ago. A host that starts,
    /// or checks here again after the other host checked, goes on from them
    /// and checks once the oldest is a round old, instead of checking every
    /// account again at once (#3202). `None`, to check every account now,
    /// when one has no such reading: never read, read in another folder, a
    /// round old, or its last check failed.
    fn readings_hold_for(&self, now: u64) -> Option<Duration> {
        let mut inner = self.inner.lock().unwrap();
        self.load_if_needed(&mut inner);
        let oldest = inner
            .accounts
            .iter()
            .map(|(key, account)| {
                inner
                    .snapshots
                    .get(key)
                    .filter(|snapshot| {
                        snapshot.error.is_none()
                            && snapshot.profile_directory_name == account.profile_directory_name()
                    })
                    .and_then(|snapshot| snapshot.attempted_at)
            })
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .min()?;
        let left = POLL_INTERVAL
            .as_secs()
            .saturating_sub(now.saturating_sub(oldest));
        (left > 0).then(|| Duration::from_secs(left))
    }

    /// Check every account now. A refresh requested while one is running
    /// shares that collection's result instead of starting another. A host
    /// that defers checks nothing: its readings are the other host's.
    pub async fn refresh(&self) -> Round {
        self.refresh_unless_within(Duration::ZERO)
            .await
            .unwrap_or(Round::Read)
    }

    /// [`Self::refresh`], unless a round ended less than `within` ago: that
    /// round's result answers instead. However many refreshes are asked for,
    /// as by a button pressed again and again, at most one round runs per
    /// `within` (#3202). `None` when this host does not check here, or
    /// stopped during the round: the other host reads the rest, and the
    /// round stands for no check.
    pub async fn refresh_unless_within(&self, within: Duration) -> Option<Round> {
        let deferred = self.checks_here.subscribe();
        if !self.checks_here() {
            return None;
        }
        let mut last = match self.refresh.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                let round = self.refresh.lock().await.round;
                return self.checks_here().then_some(round);
            }
        };
        if last
            .ended
            .is_some_and(|ended| ended_within(ended, now_millis(), within))
        {
            return Some(last.round);
        }
        // An error from here on asks for a check of its own.
        let asked = self.error_unread.swap(false, Ordering::Relaxed);
        let round = self.collect().await;
        // A round this host stopped checking in may lack accounts, also when
        // it checks here again by now: its error still asks.
        if deferred.has_changed().unwrap_or(false) {
            self.error_unread.fetch_or(asked, Ordering::Relaxed);
        }
        if !self.checks_here() {
            // Not failing here either: the other host checks it.
            self.signals.failing.store(false, Ordering::Relaxed);
            return None;
        }
        *last = LastRound {
            round,
            ended: Some(now_millis()),
        };
        self.signals
            .failing
            .store(round != Round::Read, Ordering::Relaxed);
        Some(round)
    }

    /// An agent stopped on an error its provider gave no reason for: a check
    /// that starts from now on may say it was a limit. The schedule runs one
    /// soon ([`ERROR_PACE`]), or once this host checks here.
    pub fn check_after_error(&self) {
        self.error_unread.store(true, Ordering::Relaxed);
        self.error_noted.notify_one();
    }

    /// Returns once an agent's error is due a check.
    async fn error_due(&self) {
        loop {
            while !self.error_unread.load(Ordering::Relaxed) {
                self.error_noted.notified().await;
            }
            tokio::time::sleep(self.error_pace.together).await;
            let ended = self.refresh.lock().await.ended;
            let apart = self.error_pace.apart;
            if !ended.is_some_and(|ended| ended_within(ended, now_millis(), apart)) {
                return;
            }
        }
    }

    /// Returns once a login renewal under way, if any, has ended. A host that
    /// stops checking says [`Self::check_here`]`(false)` first and keeps
    /// [`Self::run`] polled meanwhile: a round then starts no renewal and
    /// reads nothing after one, so dropping the run once this returns cuts
    /// the reads under way at most, never a renewal.
    pub async fn renewal_ended(&self) {
        drop(self.renewal.lock().await);
    }

    /// Check every account now and then on the schedule, for as long as the
    /// host runs, the first time once the readings in the file are a round
    /// old ([`Self::readings_hold_for`]). `providers` holds every provider's
    /// signals, this one's included.
    pub async fn run(&self, providers: &[&ScheduleSignals]) {
        let mut schedule = Schedule::default();
        let mut read = true;
        let mut checks_here = self.checks_here.subscribe();
        // As it starts, and each time it checks here again, it goes on from
        // the readings in the file.
        let mut from_file = true;
        let mut for_error = false;
        loop {
            // A host that defers waits, taking in the wakes meant for its
            // rounds: none is left to start a second round right after the
            // one it runs when it checks here again.
            // Marked seen, so a change it took in here starts nothing later.
            while !*checks_here.borrow_and_update() {
                from_file = true;
                tokio::select! {
                    _ = checks_here.changed() => {}
                    _ = self.signals.wake.notified() => {}
                }
            }
            if std::mem::take(&mut from_file)
                && let Some(hold) = self.readings_hold_for(now_secs())
            {
                // Every account read last time: this provider is not failing,
                // whatever it was before it deferred.
                self.signals.failing.store(false, Ordering::Relaxed);
                tokio::select! {
                    _ = tokio::time::sleep(hold) => {}
                    // A changed catalog checks now.
                    _ = self.signals.wake.notified() => {}
                    () = self.error_due() => for_error = true,
                    _ = checks_here.changed() => {
                        from_file = true;
                        continue;
                    }
                }
            }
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
            // A round an agent's error asked for comes on top of the
            // schedule, so its failure doesn't back the schedule off further.
            if std::mem::take(&mut for_error) && round == Round::Failed {
                schedule.failure_streak = schedule.failure_streak.saturating_sub(1);
            }
            let delay = schedule.after(round, some_provider_reads, now_secs());
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = self.signals.wake.notified() => {}
                () = self.error_due() => for_error = true,
                // It stopped checking, or stopped and checks again: it goes
                // on from the file's readings either way.
                _ = checks_here.changed() => from_file = true,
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
        let Some(home) = self.dure_home.person_home() else {
            return self.record_all_failures(&accounts, R::HOME_UNAVAILABLE);
        };
        let home = dunce::simplified(&home);
        let context = match R::prepare(home).await {
            Ok(context) => context,
            Err(code) => return self.record_all_failures(&accounts, code),
        };
        // Each read waits for one of the slots, then for its turn to start.
        let slots = tokio::sync::Semaphore::new(READS_AT_ONCE);
        let next_start = AsyncMutex::new(tokio::time::Instant::now());
        let (slots, next_start, context) = (&slots, &next_start, &context);
        let reads = accounts.iter().map(|account| {
            Box::pin(async move {
                // Never closed.
                let _slot = slots.acquire().await.ok()?;
                {
                    let mut next = next_start.lock().await;
                    // A host that stopped checking gives every turn left
                    // back at once.
                    if !self.checks_here() {
                        return None;
                    }
                    tokio::time::sleep_until(*next).await;
                    *next = tokio::time::Instant::now() + READ_SPACING;
                }
                // The host that checks now reads the rest.
                if !self.checks_here() {
                    return None;
                }
                Some(self.check(context, home, account).await)
            })
        });
        let Some(checks) = each(reads.collect())
            .await
            .into_iter()
            .collect::<Option<Vec<_>>>()
        else {
            return Round::Read;
        };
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
        // A host that stopped checking starts no renewal: it waits only for
        // one under way.
        let renewing = self.renewal.lock().await;
        if !self.checks_here() {
            return read;
        }
        // Preparing can take seconds (a login shell starts), and so can
        // another account's renewal this one waited for: a program that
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
        drop(renewing);
        // Nor does it read after one: the other host reads the account now.
        if !self.checks_here() {
            return read;
        }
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
                self.record_checked(account, attempted_at, result, Some(login));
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
    /// false when the catalog no longer holds the account in that directory,
    /// or while this host defers, so no renewal starts then.
    fn record_renewal(&self, account: &UsageAccount, renewal: LoginRenewal) -> bool {
        let key = credential_key(account.credential_id.as_deref());
        let Some(mut inner) = self.writable() else {
            return false;
        };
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

    /// Records `result` for `account` while the catalog holds the account
    /// in the same directory. A check records through this only after its
    /// login fence and reach flag (`check`); a caller of its own, such as a
    /// host's test, records without them.
    pub fn record_result(
        &self,
        account: &UsageAccount,
        attempted_at: u64,
        result: Result<R::Reading, &'static str>,
    ) {
        self.record_checked(account, attempted_at, result, None);
    }

    fn record_checked(
        &self,
        account: &UsageAccount,
        attempted_at: u64,
        result: Result<R::Reading, &'static str>,
        login: Option<R::Login>,
    ) {
        let key = credential_key(account.credential_id.as_deref());
        let Some(mut inner) = self.writable() else {
            return;
        };
        let Some(current) = inner.accounts.get(&key) else {
            return;
        };
        // The catalog moved this account to another directory mid-check.
        if current.directory != account.directory {
            return;
        }
        // The last successful reading and its comparison belong together.
        // A failed check adds no evidence. A different login, if observed
        // even during a failure, invalidates the old history immediately.
        let pace = match result.as_ref() {
            Ok(reading) => {
                let samples = login
                    .as_ref()
                    .map(|login| R::comparable(login, reading, attempted_at))
                    .unwrap_or_default();
                Some(History::observe(&mut inner.histories, &key, login, samples))
            }
            Err(_)
                if login
                    .as_ref()
                    .zip(inner.histories.get(&key))
                    .is_some_and(|(login, history)| !history.belongs_to(login)) =>
            {
                inner.histories.remove(&key);
                Some(UsageComparison::default())
            }
            Err(_) => None,
        };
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
        if let Some(pace) = pace {
            snapshot.pace = pace;
        }
        apply_check(snapshot, attempted_at, result);
        let _ = self.persist(&inner.snapshots);
    }

    /// The readings, to change and write, unless this host defers: the
    /// other host's then, they are never changed here. Decided under the
    /// lock [`Self::check_here`] changes it under.
    fn writable(&self) -> Option<std::sync::MutexGuard<'_, AccountsInner<R::Reading, R::Login>>> {
        let inner = self.inner.lock().unwrap();
        self.checks_here().then_some(inner)
    }

    fn persist(
        &self,
        snapshots: &BTreeMap<String, AccountUsageSnapshot<R::Reading>>,
    ) -> Result<(), String> {
        persist_cache(
            self.dure_home.as_ref(),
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
pub fn validate_accounts<R: AccountUsageReader>(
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
            (None, None) => Some(R::default_directory(dunce::simplified(Path::new(home)))),
            (Some(credential_id), Some(directory)) if R::READS_REGISTERED_LOGINS => {
                crate::resolve_account_profile_directory(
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

pub fn apply_check<T>(
    snapshot: &mut AccountUsageSnapshot<T>,
    attempted_at: u64,
    result: Result<T, &'static str>,
) {
    snapshot.attempted_at = Some(attempted_at);
    match result {
        Ok(reading) => {
            snapshot.captured_at = Some(attempted_at);
            snapshot.error = None;
            snapshot.signed_out = None;
            snapshot.reading = reading;
        }
        Err(code) => {
            // The last success is never erased. The error describes only this
            // attempt, which the app shows as stale beside `captured_at`.
            snapshot.error = Some(code.to_string());
            if let Some(observation) = SignedOutObservation::from_check_error(code) {
                snapshot.signed_out = Some(match snapshot.signed_out {
                    Some(existing) => SnapshotSignedOut {
                        since: existing.since.min(attempted_at),
                        last_seen: existing.last_seen.prefer(observation),
                    },
                    None => SnapshotSignedOut {
                        since: attempted_at,
                        last_seen: observation,
                    },
                });
            }
        }
    }
}

/// The capability of a backend that checks its own Dure home's accounts of
/// `R`'s provider: `account_usage.collect.<provider>.v1` (#3202).
pub fn collect_capability<R: AccountUsageReader>() -> String {
    format!("account_usage.collect.{}.v1", R::PROVIDER)
}

/// The catalog key of an account: its credential, or the default login.
pub fn credential_key(credential_id: Option<&str>) -> String {
    credential_id
        .map(|credential_id| format!("credential:{credential_id}"))
        .unwrap_or_else(|| DEFAULT_CREDENTIAL_KEY.to_string())
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub fn now_millis() -> i64 {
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

/// The outputs of `futures`, in their order, once each is ready. They run
/// together in the caller's task, so dropping the call drops all of them.
async fn each<F: Future>(mut futures: Vec<std::pin::Pin<Box<F>>>) -> Vec<F::Output> {
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            if output.is_none() {
                match future.as_mut().poll(context) {
                    std::task::Poll::Ready(value) => *output = Some(value),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

fn persist_cache<T: Serialize>(home: &dyn UsageHome, path: &Path, cache: &T) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "account_usage_cache_path_invalid".to_string())?;
    // The cache sits in the Dure home, which its owner keeps private first.
    home.keep_private(parent)
        .map_err(|_| "account_usage_cache_unavailable".to_string())?;
    let bytes =
        serde_json::to_vec(cache).map_err(|_| "account_usage_cache_encode_failed".to_string())?;
    let temporary = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    let result = (|| {
        let mut file = dure_private_files::create_private_file(&temporary)
            .map_err(|_| "account_usage_cache_unavailable".to_string())?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "account_usage_cache_write_failed".to_string())?;
        #[cfg(windows)]
        drop(file);
        std::fs::rename(&temporary, path)
            .map_err(|_| "account_usage_cache_publish_failed".to_string())?;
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
mod tests;
