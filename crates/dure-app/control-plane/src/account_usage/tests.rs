use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use dure_provider_profile::usage_check::collector::{AccountUsageReader, RenewalRun, UsageAccount};

use super::*;

/// Quick paces, so a test sees many looks.
const FAST: Paces = Paces {
    authority: Duration::from_millis(10),
    catalog: Duration::from_millis(40),
};

/// A reader that counts its reads in the account's folder, says it began
/// one, and holds it while the folder has a `hold` file. While the folder
/// has an `expired` file the login needs renewing: a renewal says it began,
/// holds while the folder has `hold-renewal`, and then renews it.
struct CountingUsage;

const EXPIRED: &str = "counting_expired";

/// The reads made so far, as one check finds them. A snapshot keeps its
/// reading's fields beside its own, so a reading is a struct.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Count {
    reads: u32,
}

impl AccountUsageReader for CountingUsage {
    const PROVIDER: &'static str = "counting";
    const CACHE_FILE_NAME: &'static str = "counting-usage-snapshots.json";
    const HOME_UNAVAILABLE: &'static str = "counting_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "counting_credential_unavailable";
    const RENEWABLE: Option<&'static str> = Some(EXPIRED);
    type Reading = Count;
    type Context = ();
    type Login = ();
    type Renewal = ();

    fn default_directory(home: &Path) -> PathBuf {
        home.join(".counting")
    }

    async fn prepare(_home: &Path) -> Result<(), &'static str> {
        Ok(())
    }

    async fn login(_account: &UsageAccount, _directory: &Path) {}

    async fn read(
        _context: &(),
        _home: &Path,
        _account: &UsageAccount,
        directory: &Path,
    ) -> Result<Count, &'static str> {
        std::fs::write(directory.join("started"), b"").unwrap();
        while directory.join("hold").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let reads = reads(directory) + 1;
        std::fs::write(directory.join("reads"), reads.to_string()).unwrap();
        if directory.join("expired").exists() {
            return Err(EXPIRED);
        }
        Ok(Count { reads })
    }

    async fn login_in_use(_home: &Path, _account: &UsageAccount, _directory: &Path) -> bool {
        false
    }

    async fn prepare_renewal(
        _home: &Path,
        _account: &UsageAccount,
        _directory: &Path,
    ) -> Result<(), &'static str> {
        Ok(())
    }

    async fn renew(_context: &(), _renewal: (), directory: &Path) -> RenewalRun {
        std::fs::write(directory.join("renewing"), b"").unwrap();
        while directory.join("hold-renewal").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        std::fs::remove_file(directory.join("expired")).unwrap();
        std::fs::write(directory.join("renewed"), b"").unwrap();
        RenewalRun::default()
    }
}

fn reads(directory: &Path) -> u32 {
    std::fs::read_to_string(directory.join("reads")).map_or(0, |reads| reads.parse().unwrap())
}

fn snapshot_file(root: &Path) -> PathBuf {
    root.join("dure").join(CountingUsage::CACHE_FILE_NAME)
}

fn account(root: &Path, name: &str) -> (String, UsageAccount) {
    let directory = root.join(name);
    std::fs::create_dir_all(&directory).unwrap();
    (
        credential_key(Some(name)),
        UsageAccount {
            credential_id: Some(name.to_owned()),
            directory: Some(directory),
        },
    )
}

fn accounts_in(root: &Path) -> ProviderAccounts<CountingUsage> {
    let home = root.join("dure");
    std::fs::create_dir_all(&home).unwrap();
    ProviderAccounts::new(Arc::new(BackendHome {
        person: Some(root.join("person")),
        root: home,
    }))
}

async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} never happened"));
}

/// A Linux build checks the accounts of every provider, now that the app
/// registers every account it lists and the registry is the one list
/// (#3202). A build for another platform leaves them to the app beside it.
#[test]
fn a_linux_build_checks_every_providers_accounts_and_another_build_none() {
    // Each platform's entry comes after a real run of the provider's
    // program there (#3202): `a_real_codex_app_server_answers_a_profile_with_no_login`
    // for Codex, `a_real_agy_reads_an_unusable_login_in_the_account_s_folder_alone`
    // for Antigravity.
    assert_eq!(checks::<ClaudeUsage>(), cfg!(target_os = "linux"));
    assert_eq!(checks::<CodexUsage>(), cfg!(target_os = "linux"));
    assert_eq!(checks::<AntigravityUsage>(), cfg!(target_os = "linux"));
    assert_eq!(checks::<GrokUsage>(), cfg!(target_os = "linux"));
}

/// The catalog is the registered accounts, a folder once under its first
/// ID, an account whose folder is gone under its own, and the person's own
/// login; never more than the app's catalog holds.
#[test]
fn the_catalog_is_the_registry_with_each_folder_once_and_the_persons_own_login() {
    let work = PathBuf::from("/accounts/claude-work");
    let catalog = catalog_of::<CountingUsage>(
        vec![
            ("claude-work".into(), Some(work.clone())),
            ("acc-work".into(), Some(work.clone())),
            ("acc-gone".into(), None),
        ],
        Some(Path::new("/home/person")),
    );
    let account = |id: Option<&str>, directory: Option<PathBuf>| {
        (
            credential_key(id),
            UsageAccount {
                credential_id: id.map(str::to_owned),
                directory,
            },
        )
    };
    assert_eq!(
        catalog,
        BTreeMap::from([
            account(Some("acc-work"), Some(work)),
            account(Some("acc-gone"), None),
            account(None, Some(PathBuf::from("/home/person/.counting"))),
        ])
    );
    let homeless = catalog_of::<CountingUsage>(Vec::new(), None);
    assert_eq!(homeless[&credential_key(None)].directory, None);
    let many = (0..MAX_PROFILES + 5)
        .map(|index| {
            let name = format!("claude-{index:03}");
            (name.clone(), Some(PathBuf::from("/accounts").join(name)))
        })
        .collect();
    assert_eq!(catalog_of::<CountingUsage>(many, None).len(), MAX_PROFILES);
    // The person's own Codex login is their `~/.codex`.
    assert_eq!(
        catalog_of::<CodexUsage>(Vec::new(), Some(Path::new("/home/person")))
            [&credential_key(None)]
            .directory,
        Some(PathBuf::from("/home/person/.codex"))
    );
    // Antigravity's own login is in the person's keychain: registered
    // accounts only.
    assert!(catalog_of::<AntigravityUsage>(Vec::new(), Some(Path::new("/home/person"))).is_empty());
    let person = Path::new("/home/person");
    let grok = catalog_of::<GrokUsage>(
        vec![("grok-registered".into(), Some(PathBuf::from("/acc/grok")))],
        Some(person),
    );
    assert_eq!(grok.len(), 1);
    assert_eq!(grok[&credential_key(None)].credential_id, None);
    assert_eq!(
        grok[&credential_key(None)].directory,
        Some(person.join(".grok"))
    );
    // Without a person's home no folder is available, even for the default login.
    let homeless = catalog_of::<GrokUsage>(Vec::new(), None);
    assert_eq!(homeless[&credential_key(None)].directory, None);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_active_backend_checks_grok_without_registration_or_a_login_file() {
    let (root, mut state) = crate::service_fixture::goal_runtime_fixture().await;
    let provider = ProviderIdV1::new("grok").unwrap();
    let registered = state
        .credential_profiles
        .registered_folders(&provider)
        .await
        .unwrap();
    assert!(registered.is_empty());
    // Only Grok runs. Its reader checks for the file before finding either program.
    state.account_usage = AccountUsage {
        claude: None,
        codex: None,
        antigravity: None,
        ..AccountUsage::new(root.path(), Some(root.path().to_owned()))
    };
    let state = Arc::new(state);
    let grok = state.account_usage.grok.as_ref().unwrap();
    assert!(!grok.checks_here());
    let (close, closing) = watch::channel(false);
    tokio::join!(check_when_active(Arc::clone(&state), closing), async {
        until("Grok's first check", || !grok.snapshots().is_empty()).await;
        close.send_replace(true);
    });
    assert!(!grok.checks_here());
    let snapshots = grok.snapshots();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].credential_id, None);
    assert_eq!(
        snapshots[0].error.as_deref(),
        Some("grok_usage_not_signed_in")
    );
    let login = state
        .credential_profiles
        .observe_profile_login(
            &provider,
            &dure_app::AgentExecutionProfileV1::ProviderDefault,
            crate::now_ms().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.signed_in, Some(false));
    assert_eq!(login.usage.captured_at_ms, None);
}

#[tokio::test]
async fn observing_grok_reads_the_default_plan_from_the_backend_snapshot() {
    use dure_provider_profile::usage_check::GrokUsageReading;
    use dure_provider_profile::usage_check::collector::now_secs;

    let (root, state) = crate::service_fixture::goal_runtime_fixture().await;
    let state = Arc::new(state);
    let home = root.path();
    let provider = ProviderIdV1::new("grok").unwrap();
    let catalog = read_catalog::<GrokUsage>(Arc::clone(&state), Some(home))
        .await
        .unwrap();
    assert_eq!(catalog, catalog_of::<GrokUsage>(Vec::new(), Some(home)));
    let login = catalog[&credential_key(None)].clone();
    let grok = ProviderAccounts::<GrokUsage>::new(Arc::new(BackendHome {
        root: home.to_owned(),
        person: Some(home.to_owned()),
    }));
    grok.sync(catalog).1.unwrap();
    let now = now_secs();
    grok.record_result(
        &login,
        now - 60,
        Ok(GrokUsageReading {
            email: Some("person@example.com".into()),
            period: Some("weekly".into()),
            used_percent: Some(27.5),
            resets_at: Some(now + 3600),
            ..GrokUsageReading::default()
        }),
    );
    let observed = state
        .credential_profiles
        .observe_profile_login(
            &provider,
            &dure_app::AgentExecutionProfileV1::ProviderDefault,
            crate::now_ms().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(observed.signed_in, None);
    assert_eq!(observed.signed_out, None);
    assert_eq!(
        json!(observed.usage.weekly),
        json!({
            "usedPercent": 27.5,
            "capturedAtMs": (now - 60) * 1000,
            "resetsAtMs": (now + 3600) * 1000,
        })
    );
}

/// It checks only while it is the authority, once as it starts, and stops
/// once it is not; before, it writes nothing.
#[tokio::test]
async fn it_checks_only_while_this_backend_is_the_authority() {
    let root = tempfile::tempdir().unwrap();
    let accounts = accounts_in(root.path());
    let providers = [accounts.signals()];
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    let catalog = BTreeMap::from([(key, work)]);
    let authority = AtomicBool::new(false);
    let listings = AtomicUsize::new(0);
    let (close, closing) = watch::channel(false);
    let test = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(reads(&directory), 0);
        assert!(!accounts.checks_here());
        assert_eq!(listings.load(Ordering::SeqCst), 0, "it read the registry");
        assert!(!snapshot_file(root.path()).exists());
        authority.store(true, Ordering::SeqCst);
        until("a read as the authority", || reads(&directory) == 1).await;
        assert!(accounts.checks_here());
        // One round as it starts, not a second right after it.
        tokio::time::sleep(FAST.catalog * 5).await;
        assert_eq!(reads(&directory), 1);
        assert!(snapshot_file(root.path()).exists());
        authority.store(false, Ordering::SeqCst);
        until("letting go", || !accounts.checks_here()).await;
        close.send_replace(true);
    };
    tokio::join!(
        follow(
            &accounts,
            &providers,
            || {
                listings.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Some(catalog.clone()))
            },
            || authority.load(Ordering::SeqCst),
            closing,
            FAST,
        ),
        test,
    );
}

/// One look that says it is not the authority changes nothing; a second
/// in a row lets go.
#[tokio::test]
async fn one_look_that_it_is_not_the_authority_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let accounts = accounts_in(root.path());
    let providers = [accounts.signals()];
    let answers = Mutex::new(VecDeque::from([true, false, true, false, false]));
    let seen = Mutex::new(Vec::new());
    let (close, closing) = watch::channel(false);
    let current = || {
        // What the previous look left, before this one answers.
        seen.lock().unwrap().push(accounts.checks_here());
        let answer = answers.lock().unwrap().pop_front();
        if answer.is_none() {
            close.send_replace(true);
        }
        answer.unwrap_or(false)
    };
    follow(
        &accounts,
        &providers,
        || std::future::ready(Some(BTreeMap::new())),
        current,
        closing,
        FAST,
    )
    .await;
    assert_eq!(
        seen.into_inner().unwrap(),
        [false, true, true, true, true, false]
    );
}

/// Told to close, it drops a read under way at once: the next host reads
/// the account again.
#[tokio::test]
async fn closing_drops_a_read_under_way() {
    let root = tempfile::tempdir().unwrap();
    let accounts = accounts_in(root.path());
    let providers = [accounts.signals()];
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    std::fs::write(directory.join("hold"), b"").unwrap();
    let catalog = BTreeMap::from([(key, work)]);
    let (close, closing) = watch::channel(false);
    let test = async {
        until("a read", || directory.join("started").exists()).await;
        close.send_replace(true);
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            follow(
                &accounts,
                &providers,
                || std::future::ready(Some(catalog.clone())),
                || true,
                closing,
                FAST,
            ),
            test,
        )
    })
    .await
    .expect("it waited for the read");
    assert_eq!(reads(&directory), 0);
    assert!(!accounts.checks_here());
}

/// Told to close, it lets a login renewal under way finish, and reads
/// nothing after it.
#[tokio::test]
async fn closing_waits_for_a_renewal_under_way() {
    let root = tempfile::tempdir().unwrap();
    let accounts = accounts_in(root.path());
    let providers = [accounts.signals()];
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    std::fs::write(directory.join("expired"), b"").unwrap();
    std::fs::write(directory.join("hold-renewal"), b"").unwrap();
    let catalog = BTreeMap::from([(key, work)]);
    let (close, closing) = watch::channel(false);
    let following = follow(
        &accounts,
        &providers,
        || std::future::ready(Some(catalog.clone())),
        || true,
        closing,
        FAST,
    );
    tokio::pin!(following);
    let renewing = async {
        until("a renewal", || directory.join("renewing").exists()).await;
        close.send_replace(true);
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    tokio::select! {
        () = &mut following => panic!("it returned while a renewal was under way"),
        () = renewing => {}
    }
    std::fs::remove_file(directory.join("hold-renewal")).unwrap();
    tokio::time::timeout(Duration::from_secs(10), following)
        .await
        .expect("it never returned after the renewal ended");
    assert!(directory.join("renewed").exists());
    // The read that found the login expired, and none after the renewal.
    assert_eq!(reads(&directory), 1);
    assert!(!accounts.checks_here());
}

#[tokio::test(start_paused = true)]
async fn a_refresh_cannot_claim_a_check_before_the_registry_can_be_read() {
    let root = tempfile::tempdir().unwrap();
    let accounts = Arc::new(accounts_in(root.path()));
    let providers = [accounts.signals()];
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    let registry = Mutex::new(None);
    let (close, closing) = watch::channel(false);
    let test = async {
        tokio::time::sleep(FAST.authority).await;
        assert_eq!(
            refresh_now(Some(&accounts), REFRESH_DEADLINE).await,
            Err(NOT_CHECKED_HERE)
        );
        assert_eq!(reads(&directory), 0);

        *registry.lock().unwrap() = Some(BTreeMap::from([(key, work)]));
        until("the first check", || reads(&directory) == 1).await;
        assert_eq!(
            refresh_now(Some(&accounts), REFRESH_DEADLINE).await,
            Ok(Round::Read)
        );
        assert_eq!(reads(&directory), 1);
        close.send_replace(true);
    };
    tokio::join!(
        follow(
            &accounts,
            &providers,
            || std::future::ready(registry.lock().unwrap().clone()),
            || true,
            closing,
            FAST,
        ),
        test,
    );
}

/// A registry it can't read leaves the catalog as it was, readings
/// included; an account registered later is checked without waiting out
/// the schedule.
#[tokio::test]
async fn the_catalog_follows_the_registry_and_survives_a_failed_read() {
    let root = tempfile::tempdir().unwrap();
    let accounts = accounts_in(root.path());
    let providers = [accounts.signals()];
    let (work_key, work) = account(root.path(), "acc-work");
    let (home_key, home) = account(root.path(), "acc-home");
    let work_directory = work.directory.clone().unwrap();
    let home_directory = home.directory.clone().unwrap();
    let registry = Mutex::new(Some(BTreeMap::from([(work_key.clone(), work.clone())])));
    let (close, closing) = watch::channel(false);
    let test = async {
        until("the first read", || reads(&work_directory) == 1).await;
        *registry.lock().unwrap() = None;
        tokio::time::sleep(FAST.catalog * 4).await;
        assert!(
            accounts
                .snapshots()
                .iter()
                .any(|snapshot| snapshot.credential_id.as_deref() == Some("acc-work")),
            "a failed read of the registry dropped the account's reading"
        );
        *registry.lock().unwrap() = Some(BTreeMap::from([(work_key, work), (home_key, home)]));
        until("the new account's read", || reads(&home_directory) == 1).await;
        close.send_replace(true);
    };
    tokio::join!(
        follow(
            &accounts,
            &providers,
            || std::future::ready(registry.lock().unwrap().clone()),
            || true,
            closing,
            FAST,
        ),
        test,
    );
}

/// A refresh runs a round now and answers with its state, and one right
/// after answers with that round; a backend that does not check the
/// provider here refuses it and reads nothing.
#[tokio::test]
async fn a_refresh_checks_now_and_only_where_the_provider_is_checked() {
    let root = tempfile::tempdir().unwrap();
    let accounts = Arc::new(accounts_in(root.path()));
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    accounts.sync(BTreeMap::from([(key, work)])).1.unwrap();
    accounts.check_here(false);
    let not_here = Err("account_usage_not_checked_here");
    assert_eq!(
        refresh_now(Some(&accounts), REFRESH_DEADLINE).await,
        not_here
    );
    assert_eq!(
        refresh_now::<CountingUsage>(None, REFRESH_DEADLINE).await,
        not_here
    );
    assert_eq!(reads(&directory), 0);

    accounts.check_here(true);
    for _ in 0..2 {
        assert_eq!(
            refresh_now(Some(&accounts), REFRESH_DEADLINE).await,
            Ok(Round::Read)
        );
    }
    assert_eq!(reads(&directory), 1);
}

/// Past its deadline a refresh answers `unreachable`, never hanging, and its
/// round goes on to its end: what it reads lands in the file.
#[tokio::test]
async fn a_refresh_past_its_deadline_is_unreachable_and_its_round_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let accounts = Arc::new(accounts_in(root.path()));
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    std::fs::write(directory.join("hold"), b"").unwrap();
    accounts.sync(BTreeMap::from([(key, work)])).1.unwrap();
    assert_eq!(
        refresh_now(Some(&accounts), Duration::from_millis(200)).await,
        Ok(Round::Unreachable)
    );
    assert!(directory.join("started").exists());
    std::fs::remove_file(directory.join("hold")).unwrap();
    until("the round's read", || reads(&directory) == 1).await;
    until("the reading in the file", || {
        std::fs::read_to_string(snapshot_file(root.path()))
            .is_ok_and(|file| file.contains("\"reads\":1"))
    })
    .await;
}

/// A refresh's body names the provider, and one this build does not check
/// asks for no accounts; a body it can't read is refused.
#[test]
fn a_refresh_names_the_provider_its_body_asks_for() {
    for provider in ["claude", "codex", "antigravity", "grok"] {
        let body = json!({ "schemaVersion": 1, "provider": provider });
        assert_eq!(requested(&body), Ok(provider.to_owned()));
    }
    for unreadable in [
        json!({}),
        json!({ "schemaVersion": 2, "provider": "claude" }),
        json!({ "schemaVersion": 1, "provider": "claude", "account": "acc-work" }),
        json!({ "schemaVersion": 1 }),
    ] {
        assert_eq!(
            requested(&unreadable).err(),
            Some("provider_recovery_request_invalid"),
            "{unreadable}"
        );
    }
}

/// A refresh checks the accounts of the provider it names, and is refused
/// for a provider this build does not check. No program runs: Claude has no
/// account to read, and the others have no person's home to read in.
#[tokio::test]
async fn a_refresh_checks_the_provider_it_names_and_no_other() {
    let root = tempfile::tempdir().unwrap();
    let home = Arc::new(BackendHome {
        root: root.path().into(),
        person: None,
    });
    let claude = Arc::new(ProviderAccounts::<ClaudeUsage>::new(home.clone()));
    let codex = Arc::new(ProviderAccounts::<CodexUsage>::new(home.clone()));
    let antigravity = Arc::new(ProviderAccounts::<AntigravityUsage>::new(home.clone()));
    let grok = Arc::new(ProviderAccounts::<GrokUsage>::new(home));
    let (key, work) = account(root.path(), "acc-work");
    codex
        .sync(BTreeMap::from([(key.clone(), work.clone())]))
        .1
        .unwrap();
    antigravity.sync(BTreeMap::from([(key, work)])).1.unwrap();
    let default_login = catalog_of::<GrokUsage>(Vec::new(), None);
    grok.sync(default_login).1.unwrap();
    let all = AccountUsage {
        lead_limits: crate::phone_hub::notice_record::NoticeRecord::lead_limits(root.path()),
        calls: Arc::default(),
        claude: Some(claude),
        codex: Some(Arc::clone(&codex)),
        antigravity: Some(Arc::clone(&antigravity)),
        grok: Some(Arc::clone(&grok)),
        person_home: None,
    };
    assert_eq!(
        all.refresh("claude", REFRESH_DEADLINE).await,
        Ok(Round::Read)
    );
    assert_eq!(
        all.refresh("codex", REFRESH_DEADLINE).await,
        Ok(Round::Failed)
    );
    assert_eq!(
        codex.snapshots()[0].error.as_deref(),
        Some("codex_usage_home_unavailable")
    );
    assert_eq!(
        all.refresh("antigravity", REFRESH_DEADLINE).await,
        Ok(Round::Failed)
    );
    assert_eq!(
        antigravity.snapshots()[0].error.as_deref(),
        Some("antigravity_usage_home_unavailable")
    );
    assert!(grok.snapshots().is_empty());
    assert_eq!(
        all.refresh("grok", REFRESH_DEADLINE).await,
        Ok(Round::Failed)
    );
    assert_eq!(
        grok.snapshots()[0].error.as_deref(),
        Some("grok_usage_home_unavailable")
    );
    assert_eq!(
        all.refresh("gemini", REFRESH_DEADLINE).await,
        Err("account_usage_not_checked_here")
    );
    // Each schedule wakes every other one.
    assert_eq!(all.signals().len(), 4);
    let claude_only = AccountUsage {
        codex: None,
        antigravity: None,
        grok: None,
        ..all
    };
    for provider in ["codex", "antigravity", "grok"] {
        assert_eq!(
            claude_only.refresh(provider, REFRESH_DEADLINE).await,
            Err("account_usage_not_checked_here"),
            "{provider}"
        );
    }
    assert_eq!(claude_only.signals().len(), 1);
}

/// A backend that stops being the authority during a refresh's round
/// refuses it: the round checked nothing it can answer for.
#[tokio::test]
async fn a_refresh_whose_backend_stops_checking_during_the_round_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let accounts = Arc::new(accounts_in(root.path()));
    let (key, work) = account(root.path(), "acc-work");
    let directory = work.directory.clone().unwrap();
    std::fs::write(directory.join("hold"), b"").unwrap();
    accounts.sync(BTreeMap::from([(key, work)])).1.unwrap();
    let stop = async {
        until("the round's read", || directory.join("started").exists()).await;
        accounts.check_here(false);
        std::fs::remove_file(directory.join("hold")).unwrap();
    };
    let (refused, ()) = tokio::join!(refresh_now(Some(&accounts), REFRESH_DEADLINE), stop);
    assert_eq!(refused, Err("account_usage_not_checked_here"));
}

/// The answer carries the round's state alone.
#[test]
fn a_refresh_answers_with_the_rounds_state_alone() {
    for (round, word) in [
        (Round::Read, "read"),
        (Round::Failed, "failed"),
        (Round::Unreachable, "unreachable"),
    ] {
        assert_eq!(answer(round), json!({ "schemaVersion": 1, "round": word }));
    }
}
