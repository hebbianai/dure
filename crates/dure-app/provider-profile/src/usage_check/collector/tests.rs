use super::*;
use crate::login_usage::CLAUDE_USAGE_CHECK;
use crate::usage_check::{
    ClaudeExtraUsage, ClaudeUsageReading, ClaudeUsageWindow, ClaudeUsageWindowKind,
};

/// A Dure home in a test folder, kept owner-only as a host keeps its own,
/// and the person's home its owner gives: a folder of the test's, never the
/// `HOME` of the person running it.
struct TestHome {
    root: PathBuf,
    person: Option<PathBuf>,
}

/// The name of the person's home a test home gives, inside its own folder.
const PERSON_HOME: &str = "person-home";

impl UsageHome for TestHome {
    fn root(&self) -> Result<PathBuf, String> {
        Ok(self.root.clone())
    }

    fn person_home(&self) -> Option<PathBuf> {
        self.person.clone()
    }

    fn keep_private(&self, root: &Path) -> std::io::Result<()> {
        crate::platform::private_folders(root)?;
        crate::restrict_mode(root, 0o700)
    }
}

fn in_home<R: AccountUsageReader>(root: &Path) -> ProviderAccounts<R> {
    ProviderAccounts::new(Arc::new(TestHome {
        // A fresh Dure home, created by keep_private. The system temporary
        // directory can belong to Administrators on Windows.
        root: root.join(".dure"),
        person: Some(root.join(PERSON_HOME)),
    }))
}

/// A reader whose reading names the homes it was prepared and read with.
struct HomeUsage;

impl AccountUsageReader for HomeUsage {
    const PROVIDER: &'static str = "home";
    const CACHE_FILE_NAME: &'static str = "home-usage-snapshots.json";
    const HOME_UNAVAILABLE: &'static str = "home_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "home_usage_credential_unavailable";
    type Reading = GatedReading;
    type Context = PathBuf;
    type Login = ();
    type Renewal = ();

    fn default_directory(home: &Path) -> PathBuf {
        home.join(".home")
    }

    async fn prepare(home: &Path) -> Result<PathBuf, &'static str> {
        Ok(home.to_path_buf())
    }

    async fn login<'a>(_account: &'a UsageAccount, _directory: &'a Path) {}

    async fn read<'a>(
        prepared: &'a PathBuf,
        home: &'a Path,
        _account: &'a UsageAccount,
        _directory: &'a Path,
    ) -> Result<GatedReading, &'static str> {
        Ok(GatedReading {
            login: format!("{} {}", prepared.display(), home.display()),
        })
    }
}

/// A check is prepared and read with the person's home its owner gives,
/// never the process's `HOME` (#3202). An owner that gives none has no
/// account read: each says the home is unavailable.
#[tokio::test]
async fn a_check_reads_with_the_home_its_owner_gives_and_with_none_reads_nothing() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("home-a");
    std::fs::create_dir(&directory).unwrap();
    let account = UsageAccount {
        credential_id: Some("acc-a".into()),
        directory: Some(directory),
    };
    let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account)]);

    let given = in_home::<HomeUsage>(root.path());
    given.sync(catalog.clone()).1.unwrap();
    assert_eq!(given.refresh().await, Round::Read);
    let person = root.path().join(PERSON_HOME).display().to_string();
    let snapshot = given.snapshots().pop().unwrap();
    assert_eq!(snapshot.error, None);
    assert_eq!(snapshot.reading.login, format!("{person} {person}"));

    let none = ProviderAccounts::<HomeUsage>::new(Arc::new(TestHome {
        root: root.path().join("no-person"),
        person: None,
    }));
    none.sync(catalog).1.unwrap();
    assert_eq!(none.refresh().await, Round::Failed);
    let snapshot = none.snapshots().pop().unwrap();
    assert_eq!(snapshot.error.as_deref(), Some(HomeUsage::HOME_UNAVAILABLE));
    assert_eq!(snapshot.reading, GatedReading::default());
}

/// A reader shaped like the desktop's Claude reader: its reading, its cache
/// file and the failure it names when the service cannot be reached. It
/// reads nothing: these tests record each result themselves.
struct ClaudeShaped;

impl AccountUsageReader for ClaudeShaped {
    const PROVIDER: &'static str = "claude";
    const CACHE_FILE_NAME: &'static str = CLAUDE_USAGE_CHECK;
    const HOME_UNAVAILABLE: &'static str = "claude_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "claude_usage_credential_unavailable";
    const UNREACHABLE: &'static [&'static str] = &[crate::usage_check::claude::SERVICE_UNREACHABLE];
    fn comparable(_login: &Self::Login, reading: &Self::Reading, at: u64) -> UsageComparison {
        UsageComparison::claude(reading, at)
    }
    type Reading = ClaudeUsageReading;
    type Context = ();
    type Login = u8;
    type Renewal = ();

    fn default_directory(home: &Path) -> PathBuf {
        home.join(".claude")
    }

    async fn prepare(_home: &Path) -> Result<(), &'static str> {
        Ok(())
    }

    async fn login<'a>(_account: &'a UsageAccount, _directory: &'a Path) -> u8 {
        1
    }

    async fn read<'a>(
        _context: &'a (),
        _home: &'a Path,
        _account: &'a UsageAccount,
        _directory: &'a Path,
    ) -> Result<ClaudeUsageReading, &'static str> {
        Err("claude_usage_unavailable")
    }
}

/// One reading makes the round read. Without one, a single check that
/// could not reach the service makes it unreachable, whatever the other
/// accounts' checks found.
#[test]
fn a_round_is_read_or_unreachable_by_any_one_check() {
    let round = |checks: &[Option<Result<(), &'static str>>]| Round::of::<ClaudeShaped>(checks);
    let unreachable = Some(Err("claude_usage_unreachable"));
    let expired = Some(Err("claude_usage_login_expired"));
    assert_eq!(round(&[expired, unreachable, None]), Round::Unreachable);
    assert_eq!(round(&[expired, None]), Round::Failed);
    assert_eq!(round(&[unreachable, Some(Ok(()))]), Round::Read);
    // A reader that names no failure as one of reach.
    assert_eq!(
        Round::of::<GatedUsage>(&[Some(Err("gated_usage_unavailable"))]),
        Round::Failed
    );
}

#[tokio::test]
async fn concurrent_refresh_joins_the_running_collection_result() {
    let root = tempfile::tempdir().unwrap();
    let accounts = in_home::<ClaudeShaped>(root.path());
    let mut running = accounts.refresh.lock().await;
    running.round = Round::Unreachable;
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

/// However many refreshes come, at once or one after another, as a button
/// pressed again and again sends, one round runs per window: five join the
/// round under way, five more answer with the one that just ended. Past
/// the window, a refresh checks again.
#[tokio::test]
async fn ten_quick_refreshes_run_one_round() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(root.path(), &["counting-a"]);
    let hold = directories[0].join("hold");
    std::fs::write(&hold, b"").unwrap();
    let within = Duration::from_secs(30);
    let refresh = || accounts.refresh_unless_within(within);
    let release = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(reads(&directories), [0], "the round is under way");
        std::fs::remove_file(&hold).unwrap();
    };
    let (a, b, c, d, e, ()) = tokio::join!(
        refresh(),
        refresh(),
        refresh(),
        refresh(),
        refresh(),
        release
    );
    assert_eq!([a, b, c, d, e], [Some(Round::Read); 5]);
    for _ in 0..5 {
        assert_eq!(refresh().await, Some(Round::Read));
    }
    assert_eq!(reads(&directories), [1]);

    let short = Duration::from_millis(100);
    tokio::time::sleep(short * 2).await;
    assert_eq!(
        accounts.refresh_unless_within(short).await,
        Some(Round::Read)
    );
    assert_eq!(reads(&directories), [2]);
}

/// Agents that stop together share one check, a little apart from the last.
/// One that stops during a check may have run out after its account was read,
/// so it gets another. An error seen before this host checks is not lost.
#[tokio::test]
async fn an_agents_unexplained_error_is_checked_soon_and_agents_share_it() {
    let root = tempfile::tempdir().unwrap();
    let (mut accounts, directories) = counting_accounts(root.path(), &["counting-a"]);
    let apart = Duration::from_millis(300);
    accounts.error_pace = ErrorPace {
        together: Duration::from_millis(50),
        apart,
    };
    let accounts = &accounts;
    let hold = directories[0].join("hold");
    let read = |count: usize| {
        let directories = &directories;
        async move {
            while reads(directories) != [count] {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    let steps = async {
        read(1).await;
        // No error, no check.
        tokio::time::sleep(apart * 2).await;
        assert_eq!(reads(&directories), [1]);

        for _ in 0..3 {
            accounts.check_after_error();
        }
        read(2).await;
        // Right after a check it waits its time out.
        std::fs::write(&hold, b"").unwrap();
        accounts.check_after_error();
        while started_at(&directories)[0].len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let starts = started_at(&directories).remove(0);
        assert!(starts[2] - starts[1] >= apart.as_millis());
        // Under way since: this one gets a check of its own.
        accounts.check_after_error();
        std::fs::remove_file(&hold).unwrap();
        read(4).await;
        tokio::time::sleep(apart * 2).await;
        assert_eq!(reads(&directories), [4], "nothing is left to check");

        // Its fresh reading alone would start no round here again.
        accounts.check_here(false);
        accounts.check_after_error();
        tokio::time::sleep(apart * 2).await;
        assert_eq!(reads(&directories), [4], "the other host checks");
        accounts.check_here(true);
        read(5).await;

        // Nor would one after a round this host stopped checking in.
        std::fs::write(&hold, b"").unwrap();
        accounts.check_after_error();
        while started_at(&directories)[0].len() < 6 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        accounts.check_here(false);
        accounts.check_here(true);
        std::fs::remove_file(&hold).unwrap();
        read(7).await;
    };
    let signals = [accounts.signals()];
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::select! {
            () = accounts.run(&signals) => unreachable!("runs on"),
            () = steps => {}
        }
    })
    .await
    .expect("the checks took too long");
}

/// A host that stops checking during a round answers that it does not
/// check here, and that round stands for none: checking here again, the
/// next refresh runs a round of its own, however soon.
#[tokio::test]
async fn a_round_cut_by_a_host_that_stops_checking_stands_for_no_round() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(root.path(), &["counting-a"]);
    let hold = directories[0].join("hold");
    std::fs::write(&hold, b"").unwrap();
    let within = Duration::from_secs(30);
    let stop = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        accounts.check_here(false);
        std::fs::remove_file(&hold).unwrap();
    };
    let (cut, ()) = tokio::join!(accounts.refresh_unless_within(within), stop);
    assert_eq!(cut, None);
    assert_eq!(accounts.refresh_unless_within(within).await, None);
    assert_eq!(
        accounts.refresh().await,
        Round::Read,
        "as it always answered"
    );
    accounts.check_here(true);
    assert_eq!(
        accounts.refresh_unless_within(within).await,
        Some(Round::Read)
    );
    assert_eq!(reads(&directories), [2]);
}

/// The window is by the wall clock, and a clock that went back is outside
/// it.
#[test]
fn a_round_ended_within_the_window_by_the_wall_clock() {
    let within = Duration::from_secs(30);
    assert!(ended_within(1_000, 1_000, within));
    assert!(ended_within(1_000, 30_999, within));
    assert!(!ended_within(1_000, 31_000, within));
    assert!(!ended_within(1_000, 999, within));
    assert!(!ended_within(1_000, 1_000, Duration::ZERO));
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
    let cache = root.path().join(".dure").join(CLAUDE_USAGE_CHECK);
    let accounts = in_home::<ClaudeShaped>(root.path());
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
    dure_private_files::assert_owner_directory(cache.parent().unwrap()).unwrap();
    dure_private_files::assert_owner_regular_file(&cache).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let restarted = in_home::<ClaudeShaped>(root.path());
    assert_eq!(restarted.snapshots(), vec![snapshot]);
    // Signed-out check failures preserve the first sign-out time and prefer
    // an active refusal over a subsequent missing-login poll, and clear on read.
    restarted.sync(catalog.clone()).1.unwrap();
    restarted.record_result(&account, 250, Err("claude_usage_login_rejected"));
    restarted.record_result(&account, 350, Err("claude_usage_not_signed_in"));
    assert_eq!(
        restarted.snapshots()[0].signed_out,
        Some(crate::usage_check::SnapshotSignedOut {
            since: 250,
            last_seen: crate::usage_check::SignedOutObservation::LoginRefused,
        })
    );
    restarted.record_result(&account, 400, Ok(reading(20.0)));
    assert_eq!(restarted.snapshots()[0].signed_out, None);
    // A result for a directory the catalog no longer holds is dropped,
    // and removing the account drops its reading.
    restarted.sync(catalog).1.unwrap();
    restarted.record_result(
        &UsageAccount {
            directory: Some(root.path().join("moved")),
            ..account
        },
        500,
        Ok(reading(1.0)),
    );
    assert_eq!(restarted.snapshots()[0].captured_at, Some(400));
    restarted.sync(BTreeMap::new()).1.unwrap();
    assert!(restarted.snapshots().is_empty());
}

/// A host that keeps an account under another ID than the one its
/// folder's reading has goes on from that reading, renewal included, and
/// keeps it under its own ID; an account of another folder takes nothing,
/// and removing the account still drops it.
#[test]
fn an_account_kept_under_another_id_goes_on_from_its_folders_reading() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join(".dure").join(CLAUDE_USAGE_CHECK);
    let account = |id: &str, folder: &str| UsageAccount {
        credential_id: Some(id.into()),
        directory: Some(root.path().join(folder)),
    };
    let catalog = |accounts: &[&UsageAccount]| {
        accounts
            .iter()
            .map(|account| {
                (
                    credential_key(account.credential_id.as_deref()),
                    (*account).clone(),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let (by_backend, other) = (
        account("claude-work", "claude-work"),
        account("claude-home", "claude-home"),
    );
    let backend = in_home::<ClaudeShaped>(root.path());
    backend.sync(catalog(&[&by_backend, &other])).1.unwrap();
    backend.record_result(&by_backend, 100, Ok(reading(60.0)));
    let renewal = LoginRenewal {
        requested_at: 90,
        outcome: LoginRenewalOutcome::Renewed,
        exit_code: Some(0),
        error: None,
    };
    assert!(backend.record_renewal(&by_backend, renewal.clone()));

    let by_app = account("acc-work", "claude-work");
    let newcomer = account("acc-new", "claude-new");
    let app = in_home::<ClaudeShaped>(root.path());
    app.sync(catalog(&[&by_app, &newcomer])).1.unwrap();
    let snapshots = app.snapshots();
    assert_eq!(snapshots.len(), 1, "{snapshots:?}");
    assert_eq!(snapshots[0].credential_id.as_deref(), Some("acc-work"));
    assert_eq!(snapshots[0].captured_at, Some(100));
    assert_eq!(snapshots[0].reading, reading(60.0));
    assert_eq!(snapshots[0].renewal, Some(renewal));
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(stored["snapshots"].as_array().unwrap().len(), 1);
    assert_eq!(stored["snapshots"][0]["credentialId"], "acc-work");

    app.sync(BTreeMap::new()).1.unwrap();
    assert!(app.snapshots().is_empty());
}

/// Readings are behind the schedule when no account was checked yet or
/// the newest check is older than one round's interval; an empty
/// catalog never is.
#[test]
fn readings_are_behind_when_the_newest_check_is_older_than_a_round() {
    let root = tempfile::tempdir().unwrap();
    let accounts = in_home::<ClaudeShaped>(root.path());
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
        pace: Default::default(),
        signed_out: None,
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
    let accounts = in_home::<OfflineUsage>(root.path());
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
    let accounts = in_home::<OfflineUsage>(root.path());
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
fn gated_account(root: &Path, login: Option<&str>) -> (ProviderAccounts<GatedUsage>, UsageAccount) {
    let directory = root.join("gated-a");
    std::fs::create_dir(&directory).unwrap();
    if let Some(login) = login {
        std::fs::write(directory.join("login"), login).unwrap();
    }
    let accounts = in_home::<GatedUsage>(root);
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
    let account = UsageAccount {
        credential_id: Some("acc-a".into()),
        directory: Some(directory.clone()),
    };
    let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
    let accounts = in_home::<RenewingUsage>(root.path());
    accounts.sync(catalog.clone()).1.unwrap();
    let renewals = Renewals::default();
    let expire = || std::fs::write(directory.join("expired"), "").unwrap();
    let snapshot = |accounts: &ProviderAccounts<RenewingUsage>| accounts.snapshots().pop().unwrap();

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
    let restarted = in_home::<RenewingUsage>(root.path());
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
        &std::fs::read(
            root.path()
                .join(".dure")
                .join("renewing-usage-snapshots.json"),
        )
        .unwrap(),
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
    let accounts = in_home::<RenewingUsage>(root.path());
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

/// A host that defers to another host's check of the same Dure home shows
/// that host's latest readings, and writes none of its own over them.
#[test]
fn a_host_that_defers_reads_the_other_hosts_readings_and_writes_none() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join(".dure").join(CLAUDE_USAGE_CHECK);
    let checking = in_home::<ClaudeShaped>(root.path());
    let deferring = in_home::<ClaudeShaped>(root.path());
    let account = UsageAccount {
        credential_id: Some("acc-a".into()),
        directory: Some(root.path().join("claude-a")),
    };
    let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
    checking.sync(catalog.clone()).1.unwrap();
    deferring.sync(catalog.clone()).1.unwrap();
    deferring.check_here(false);
    let captured = |accounts: &ProviderAccounts<ClaudeShaped>| {
        accounts
            .snapshots()
            .iter()
            .map(|snapshot| snapshot.captured_at)
            .collect::<Vec<_>>()
    };
    let stored = || -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap()
    };

    checking.record_result(&account, 100, Ok(reading(10.0)));
    assert_eq!(captured(&deferring), [Some(100)]);
    // Its own result, as from a check under way when it began to defer,
    // never reaches the file.
    deferring.record_result(&account, 300, Ok(reading(90.0)));
    assert_eq!(stored()["snapshots"][0]["capturedAt"], 100);
    // Each read is the other host's latest.
    checking.record_result(&account, 200, Ok(reading(20.0)));
    assert_eq!(captured(&deferring), [Some(200)]);
    // The other host keeps its own schedule, and its catalog's file.
    assert!(!deferring.behind(u64::MAX));
    assert_eq!(deferring.sync(BTreeMap::new()), (true, Ok(())));
    assert_eq!(stored()["snapshots"].as_array().unwrap().len(), 1);

    // Checking again, it goes on from the file's readings and writes them.
    deferring.sync(catalog).1.unwrap();
    deferring.check_here(true);
    assert_eq!(captured(&deferring), [Some(200)]);
    deferring.record_result(&account, 400, Ok(reading(40.0)));
    assert_eq!(stored()["snapshots"][0]["capturedAt"], 400);
    assert!(deferring.behind(u64::MAX));
}

/// A host that checks here again goes on from the other host's latest file,
/// read or not while it deferred, and keeps nothing of its own from then.
#[test]
fn a_host_that_checks_here_again_goes_on_from_the_other_hosts_latest_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join(".dure").join(CLAUDE_USAGE_CHECK);
    let checking = in_home::<ClaudeShaped>(root.path());
    let deferring = in_home::<ClaudeShaped>(root.path());
    let account = |name: &str| UsageAccount {
        credential_id: Some(name.into()),
        directory: Some(root.path().join(name)),
    };
    let (a, b) = (account("acc-a"), account("acc-b"));
    let catalog = BTreeMap::from([
        (credential_key(Some("acc-a")), a.clone()),
        (credential_key(Some("acc-b")), b.clone()),
    ]);
    checking.sync(catalog.clone()).1.unwrap();
    deferring.sync(catalog).1.unwrap();
    deferring.record_result(&a, 100, Ok(reading(10.0)));
    deferring.record_result(&b, 100, Ok(reading(10.0)));
    deferring.check_here(false);
    // The other host checks, with nothing here reading the file meanwhile.
    checking.record_result(&a, 200, Ok(reading(20.0)));
    checking.record_result(&b, 300, Ok(reading(30.0)));
    let started = LoginRenewal {
        requested_at: 300,
        outcome: LoginRenewalOutcome::Started,
        exit_code: None,
        error: None,
    };
    assert!(!deferring.record_renewal(&b, started), "no renewal starts");

    deferring.check_here(true);
    deferring.record_result(&a, 400, Ok(reading(40.0)));
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    let captured: BTreeMap<_, _> = stored["snapshots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|snapshot| {
            (
                snapshot["credentialId"].as_str().unwrap().to_string(),
                snapshot["capturedAt"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        captured,
        BTreeMap::from([("acc-a".to_string(), 400), ("acc-b".to_string(), 300)])
    );
    let renewals: Vec<_> = deferring
        .snapshots()
        .into_iter()
        .map(|snapshot| snapshot.renewal)
        .collect();
    assert_eq!(renewals, [None, None]);
}

/// A reader that counts its reads in the account's directory.
struct CountingUsage;

impl AccountUsageReader for CountingUsage {
    const PROVIDER: &'static str = "counting";
    const CACHE_FILE_NAME: &'static str = "counting-usage-snapshots.json";
    const HOME_UNAVAILABLE: &'static str = "counting_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "counting_usage_credential_unavailable";
    type Reading = GatedReading;
    type Context = ();
    type Login = ();
    type Renewal = ();

    fn default_directory(home: &Path) -> PathBuf {
        home.join(".counting")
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
        use std::io::Write as _;
        let started_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join("starts"))
            .unwrap()
            .write_all(format!("{started_at}\n").as_bytes())
            .unwrap();
        while directory.join("hold").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut reads = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join("reads"))
            .unwrap();
        reads.write_all(b"x").unwrap();
        Ok(GatedReading::default())
    }
}

/// Reads in each of `directories`, as [`CountingUsage`] counts them.
fn reads(directories: &[PathBuf]) -> Vec<usize> {
    counted(directories, "reads")
}

/// When each read in each of `directories` began, ended or not, in
/// milliseconds since the epoch.
fn started_at(directories: &[PathBuf]) -> Vec<Vec<u128>> {
    directories
        .iter()
        .map(|directory| {
            std::fs::read_to_string(directory.join("starts"))
                .unwrap_or_default()
                .lines()
                .map(|line| line.parse().unwrap())
                .collect()
        })
        .collect()
}

/// Reads begun in each of `directories`, ended or not.
fn starts(directories: &[PathBuf]) -> Vec<usize> {
    started_at(directories).iter().map(Vec::len).collect()
}

fn counted(directories: &[PathBuf], file: &str) -> Vec<usize> {
    directories
        .iter()
        .map(|directory| {
            std::fs::read(directory.join(file))
                .map(|marks| marks.len())
                .unwrap_or(0)
        })
        .collect()
}

/// Polls `run` until `until` holds of the reads begun in `directories`, for
/// at most ten seconds; else fails naming `what` and the reads begun and
/// ended.
async fn run_until_started(
    run: &mut std::pin::Pin<&mut impl Future<Output = ()>>,
    directories: &[PathBuf],
    what: &str,
    until: impl Fn(&[usize]) -> bool,
) {
    let held = async {
        while !until(&starts(directories)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = run.as_mut() => unreachable!(),
        held = tokio::time::timeout(Duration::from_secs(10), held) => if held.is_err() {
            panic!(
                "{what}: begun {:?}, ended {:?}",
                starts(directories),
                reads(directories)
            );
        },
    }
}

/// A counting provider with one account in each of `names`.
fn counting_accounts(
    root: &Path,
    names: &[&str],
) -> (ProviderAccounts<CountingUsage>, Vec<PathBuf>) {
    let accounts = in_home::<CountingUsage>(root);
    let mut catalog = BTreeMap::new();
    let mut directories = Vec::new();
    for name in names {
        let directory = root.join(name);
        std::fs::create_dir(&directory).unwrap();
        let account = UsageAccount {
            credential_id: Some((*name).into()),
            directory: Some(directory.clone()),
        };
        catalog.insert(credential_key(Some(name)), account);
        directories.push(directory);
    }
    accounts.sync(catalog).1.unwrap();
    (accounts, directories)
}

/// Polls `run` until `until` holds, for at most ten seconds.
async fn run_until(
    run: &mut std::pin::Pin<&mut impl Future<Output = ()>>,
    until: impl Fn() -> bool,
) {
    let until = async {
        while !until() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = run.as_mut() => unreachable!(),
        held = tokio::time::timeout(Duration::from_secs(10), until) => held.unwrap(),
    }
}

/// Polls `run` for `period`.
async fn run_for(run: &mut std::pin::Pin<&mut impl Future<Output = ()>>, period: Duration) {
    tokio::select! {
        _ = run.as_mut() => unreachable!(),
        _ = tokio::time::sleep(period) => {}
    }
}

/// A schedule that defers runs no round and a refresh checks nothing. Each
/// time it checks here again it goes on from the file's readings: it checks
/// at once only when they are a round old, and saying it checks here once
/// more checks nothing.
#[tokio::test]
async fn a_schedule_that_defers_runs_no_round_and_checks_here_again_from_the_files_readings() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(root.path(), &["counting-a"]);
    accounts.check_here(false);
    let providers = [&accounts.signals];
    let run = accounts.run(&providers);
    tokio::pin!(run);
    run_for(&mut run, Duration::from_millis(200)).await;
    assert_eq!(reads(&directories), [0]);
    assert_eq!(accounts.refresh().await, Round::Read);
    assert_eq!(reads(&directories), [0]);
    // Wakes for its rounds, as a changed catalog sends, start none later.
    accounts.wake();
    accounts.wake();
    run_for(&mut run, Duration::from_millis(50)).await;
    assert_eq!(reads(&directories), [0]);

    accounts.check_here(true);
    run_until(&mut run, || reads(&directories) == [1]).await;
    accounts.check_here(true);
    run_for(&mut run, Duration::from_millis(200)).await;
    assert_eq!(reads(&directories), [1]);

    accounts.check_here(false);
    run_for(&mut run, Duration::from_millis(200)).await;
    assert_eq!(reads(&directories), [1]);
    // The reading is a moment old: the round it holds for is a round away.
    accounts.check_here(true);
    run_for(&mut run, Duration::from_millis(200)).await;
    assert_eq!(reads(&directories), [1]);

    // The other host checked last a round ago.
    let account = UsageAccount {
        credential_id: Some("counting-a".into()),
        directory: Some(directories[0].clone()),
    };
    let round_ago = now_secs() - POLL_INTERVAL.as_secs();
    accounts.record_result(&account, round_ago, Ok(GatedReading::default()));
    accounts.check_here(false);
    accounts.check_here(true);
    run_until(&mut run, || reads(&directories) == [2]).await;
}

/// A schedule that goes on from the file's readings checks once the oldest
/// is a round old, and at once when a changed catalog wakes it; one that
/// stops and checks again unseen, between rounds or while it holds, goes on
/// holding. While it holds, its provider is not failing.
#[tokio::test]
async fn a_hold_ends_when_its_reading_is_a_round_old_or_a_wake_comes() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(root.path(), &["counting-a"]);
    let account = UsageAccount {
        credential_id: Some("counting-a".into()),
        directory: Some(directories[0].clone()),
    };
    // Four seconds short of a round old: it holds for three or four, by a
    // clock of whole seconds, so a busy machine's pause before the schedule
    // starts leaves it holding still.
    let nearly_a_round_ago = now_secs() - (POLL_INTERVAL.as_secs() - 4);
    accounts.record_result(&account, nearly_a_round_ago, Ok(GatedReading::default()));
    accounts.signals.failing.store(true, Ordering::Relaxed);
    let providers = [&accounts.signals];
    let run = accounts.run(&providers);
    tokio::pin!(run);
    run_for(&mut run, Duration::from_millis(300)).await;
    assert_eq!(reads(&directories), [0]);
    assert!(!accounts.signals.failing());
    run_until(&mut run, || reads(&directories) == [1]).await;

    // Between rounds.
    run_for(&mut run, Duration::from_millis(100)).await;
    accounts.check_here(false);
    accounts.check_here(true);
    run_for(&mut run, Duration::from_millis(300)).await;
    assert_eq!(reads(&directories), [1]);
    // While it holds.
    accounts.check_here(false);
    accounts.check_here(true);
    run_for(&mut run, Duration::from_millis(300)).await;
    assert_eq!(reads(&directories), [1]);

    accounts.wake();
    run_until(&mut run, || reads(&directories) == [2]).await;
}

/// The file's readings hold until the oldest is a round old, while the
/// last check of every account read it; an account never read, or whose
/// last check failed, is checked now.
#[test]
fn the_files_readings_hold_until_the_oldest_is_a_round_old() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(root.path(), &["counting-a", "counting-b"]);
    let account = |index: usize| UsageAccount {
        credential_id: Some(["counting-a", "counting-b"][index].into()),
        directory: Some(directories[index].clone()),
    };
    let now = 100_000;
    let read_at = |index: usize, at: u64| {
        accounts.record_result(&account(index), at, Ok(GatedReading::default()));
    };
    assert_eq!(accounts.readings_hold_for(now), None);
    read_at(0, now - 60);
    assert_eq!(accounts.readings_hold_for(now), None, "b was never read");
    read_at(1, now - 300);
    assert_eq!(
        accounts.readings_hold_for(now),
        Some(POLL_INTERVAL - Duration::from_secs(300))
    );
    accounts.record_result(&account(1), now - 30, Err("counting_usage_unavailable"));
    assert_eq!(
        accounts.readings_hold_for(now),
        None,
        "b's last check failed"
    );
    read_at(1, now - POLL_INTERVAL.as_secs());
    assert_eq!(accounts.readings_hold_for(now), None, "b is a round old");
    read_at(1, now - 300);
    assert!(accounts.readings_hold_for(now).is_some());
    // The same account in another folder: its reading is the old folder's.
    let moved = root.path().join("counting-moved");
    std::fs::create_dir(&moved).unwrap();
    let mut catalog: BTreeMap<_, _> = (0..2)
        .map(|index| {
            (
                credential_key(account(index).credential_id.as_deref()),
                account(index),
            )
        })
        .collect();
    catalog
        .get_mut(&credential_key(Some("counting-b")))
        .unwrap()
        .directory = Some(moved);
    accounts.sync(catalog).1.unwrap();
    assert_eq!(accounts.readings_hold_for(now), None, "b moved");
    // A catalog without accounts has nothing to hold for.
    accounts.sync(BTreeMap::new()).1.unwrap();
    assert_eq!(accounts.readings_hold_for(now), None);
}

/// A round's reads overlap, so one that waits on its provider holds up no
/// other: each starts a spacing after the one before, and no more than
/// three run at once. The next starts as soon as one ends.
#[tokio::test]
async fn a_rounds_reads_overlap_a_spacing_apart_and_three_at_most() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(
        root.path(),
        &["counting-a", "counting-b", "counting-c", "counting-d"],
    );
    for directory in &directories {
        std::fs::write(directory.join("hold"), b"").unwrap();
    }
    let providers = [&accounts.signals];
    let run = accounts.run(&providers);
    tokio::pin!(run);
    let begun = |starts: &[usize]| starts.iter().sum::<usize>();
    run_until_started(&mut run, &directories, "three reads", |s| begun(s) == 3).await;
    assert_eq!(starts(&directories), [1, 1, 1, 0]);
    assert_eq!(
        reads(&directories),
        [0, 0, 0, 0],
        "every read is still held"
    );
    let at = started_at(&directories);
    let spacing = READ_SPACING.as_millis();
    assert!(at[1][0] >= at[0][0] + spacing - 20, "b began {:?}", at);
    assert!(at[2][0] >= at[1][0] + spacing - 20, "c began {:?}", at);
    run_for(&mut run, READ_SPACING + Duration::from_millis(500)).await;
    assert_eq!(starts(&directories), [1, 1, 1, 0], "three at most");
    std::fs::remove_file(directories[0].join("hold")).unwrap();
    run_until_started(&mut run, &directories, "d once a ended", |s| s[3] == 1).await;
    for directory in &directories[1..] {
        std::fs::remove_file(directory.join("hold")).unwrap();
    }
    run_until(&mut run, || reads(&directories) == [1, 1, 1, 1]).await;
}

/// A host that stops checking gives the rest of its round's turns back at
/// once: the round ends once the read under way and the turn already
/// waiting have, never a spacing for each account left.
#[tokio::test]
async fn a_round_whose_host_stops_checking_ends_without_waiting_out_its_turns() {
    let root = tempfile::tempdir().unwrap();
    let names: Vec<String> = (0..8).map(|index| format!("counting-{index}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (accounts, directories) = counting_accounts(root.path(), &names);
    let hold = directories[0].join("hold");
    std::fs::write(&hold, b"").unwrap();
    let began = std::time::Instant::now();
    let stop = async {
        while starts(&directories)[0] == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        accounts.check_here(false);
        std::fs::remove_file(&hold).unwrap();
    };
    let (cut, ()) = tokio::join!(accounts.refresh_unless_within(Duration::ZERO), stop);
    assert_eq!(cut, None);
    assert!(
        began.elapsed() < READ_SPACING * 2,
        "the round ended after {:?}",
        began.elapsed()
    );
    assert_eq!(starts(&directories), [1, 0, 0, 0, 0, 0, 0, 0]);
}

/// A round under way when its host begins to defer reads no further account.
#[tokio::test]
async fn a_round_stops_before_its_next_account_when_its_host_defers() {
    let root = tempfile::tempdir().unwrap();
    let (accounts, directories) = counting_accounts(root.path(), &["counting-a", "counting-b"]);
    let providers = [&accounts.signals];
    let run = accounts.run(&providers);
    tokio::pin!(run);
    run_until(&mut run, || reads(&directories) == [1, 0]).await;
    accounts.check_here(false);
    // Past the spacing before the next account's check.
    run_for(&mut run, READ_SPACING + Duration::from_millis(500)).await;
    assert_eq!(reads(&directories), [1, 0]);
}

#[test]
fn pace_stays_on_the_host_and_leaves_the_usage_readable_when_malformed() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join(".dure").join(CLAUDE_USAGE_CHECK);
    let accounts = in_home::<ClaudeShaped>(root.path());
    let account = UsageAccount {
        credential_id: Some("acc-a".into()),
        directory: Some(root.path().join("claude-a")),
    };
    let catalog = BTreeMap::from([(credential_key(Some("acc-a")), account.clone())]);
    accounts.sync(catalog.clone()).1.unwrap();
    let observe = |at, percent| {
        let mut value = reading(percent);
        value.windows[0].resets_at = Some(100_000);
        accounts.record_checked(&account, at, Ok(value), Some(1));
    };
    observe(1, 10.0);
    observe(30_001, 20.0);
    let mut file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(
        file["snapshots"][0]["pace"],
        serde_json::json!([
            [{"modelWeekly":"Fable"},{"capturedAt":1,"usedPercent":10.0,"resetsAt":100_000}]
        ])
    );
    let usage = accounts
        .login_usage(30_001_000)
        .pop()
        .unwrap()
        .usage
        .unwrap();
    assert!(
        usage
            .pace
            .model_weekly("Fable", usage.model_weekly[0].window, 30_001_000)
            .is_some()
    );
    assert!(serde_json::to_value(&usage).unwrap().get("pace").is_none());
    file["snapshots"][0]["pace"] = serde_json::json!({"unexpected":2});
    std::fs::write(&cache, serde_json::to_vec(&file).unwrap()).unwrap();
    let restarted = in_home::<ClaudeShaped>(root.path());
    restarted.sync(catalog.clone()).1.unwrap();
    let snapshot = restarted.snapshots().pop().unwrap();
    assert!(snapshot.pace.is_empty());
    assert_eq!(snapshot.reading.windows[0].used_percent, 20.0);
    accounts.sync(BTreeMap::new()).1.unwrap();
    accounts.sync(catalog).1.unwrap();
    observe(60_001, 30.0);
    assert!(accounts.snapshots()[0].pace.is_empty());
}

#[test]
fn pace_survives_a_failed_check_only_until_a_different_login_answers() {
    let root = tempfile::tempdir().unwrap();
    let accounts = in_home::<ClaudeShaped>(root.path());
    let account = UsageAccount {
        credential_id: Some("acc-a".into()),
        directory: Some(root.path().join("claude-a")),
    };
    let key = credential_key(account.credential_id.as_deref());
    accounts
        .sync(BTreeMap::from([(key, account.clone())]))
        .1
        .unwrap();
    let success = |at, login, percent| {
        let mut value = reading(percent);
        value.windows[0].resets_at = Some(100_000);
        accounts.record_checked(&account, at, Ok(value), Some(login));
    };
    let fail = |at| accounts.record_checked(&account, at, Err("unreachable"), Some(1));
    let pace = || accounts.snapshots().pop().unwrap().pace;
    success(1, 1, 10.0);
    fail(10_000);
    success(30_001, 1, 20.0);
    let before = pace();
    assert!(!before.is_empty());
    fail(30_101);
    assert_eq!(pace(), before);
    success(30_201, 1, 21.0);
    assert_eq!(pace(), before);
    fail(30_301);
    success(30_401, 2, 22.0);
    assert!(pace().is_empty());
    success(60_401, 2, 30.0);
    assert!(!pace().is_empty());
    // Even an unsuccessful read can observe a different login.
    fail(60_501);
    assert!(pace().is_empty());
}
