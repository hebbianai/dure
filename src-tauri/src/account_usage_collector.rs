//! The app's periodic account usage check: the shared check
//! (`dure_provider_profile::usage_check::collector`) over the app's
//! providers, keeping its readings in the app home. Codex is read through
//! App Server (`codex_usage_reader`), Claude through the account usage
//! request Claude Code's `/usage` view makes (`claude_usage_reader`),
//! Antigravity through `agy usage` (`antigravity_usage_reader`), and Grok
//! Build through `grok usage` (`usage_check::grok_reader`).
//!
//! A backend that checks its own Dure home's accounts of a provider says so
//! with `account_usage.collect.<provider>.v1`. While the backend the app
//! runs here says so, the app checks none of that provider's accounts
//! itself and shows that backend's readings from the files they share
//! (#3202). A manual refresh of them asks that backend to check them now,
//! when it says `account_usage.refresh.v1`.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dure_provider_profile::usage_check::collector::{
    collect_capability, now_millis, now_secs, validate_accounts, AccountUsageProfileInput,
    AccountUsageReader, ProviderAccounts, ScheduleSignals, UsageHome, CHECKS_AFTER_ERRORS_APART,
};
use dure_provider_profile::usage_check::grok_reader;

use crate::antigravity_usage_reader::AntigravityUsage;
use crate::claude_usage_reader::ClaudeUsage;
use crate::codex_usage_reader::CodexUsage;
use crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle;
use crate::dure_backend_transport::{BackendProfile, ProfileTransport};
use crate::usage::{UsageRefreshOutcome, UsageReport};
use crate::usage_launch::DesktopLaunch;
use crate::usage_recent_runtime::UsageRefreshProvider;

/// What a backend that checks a provider's accounts says when it can be
/// asked to check them now.
const REFRESHES: &str = "account_usage.refresh.v1";
/// The operation that asks it, with `{"schemaVersion": 1, "provider": …}`.
pub(crate) const REFRESH_OPERATION: &str = "account_usage.refresh";
/// How long a refresh waits for that backend's answer, which comes within
/// the 60 s it waits for its own check.
pub(crate) const REFRESH_WITHIN: Duration = Duration::from_secs(70);

/// Grok Build's usage reader as the desktop runs it.
type GrokUsage = grok_reader::GrokUsage<DesktopLaunch>;

/// The app home, where the check keeps its readings, which its owner keeps
/// private.
struct AppHome;

impl UsageHome for AppHome {
    fn root(&self) -> Result<PathBuf, String> {
        Ok(crate::app_home::app_root_resolution()?.0)
    }

    fn keep_private(&self, root: &Path) -> std::io::Result<()> {
        crate::app_home::ensure_app_root(root)
    }

    fn person_home(&self) -> Option<PathBuf> {
        crate::app_home::person_home()
    }
}

struct CollectorShared {
    codex: ProviderAccounts<CodexUsage>,
    claude: ProviderAccounts<ClaudeUsage>,
    antigravity: ProviderAccounts<AntigravityUsage>,
    grok: ProviderAccounts<GrokUsage>,
    /// Whose accounts the catalog lists: the person's home, read the same
    /// way the checks read it.
    home: Arc<dyn UsageHome>,
    /// Whether the backend the app runs here can be asked to check the
    /// accounts it checks now ([`REFRESHES`]).
    backend_refreshes: AtomicBool,
    /// Whether the app knows which side checks each provider's accounts: not
    /// while the backend it runs starts.
    sides_known: AtomicBool,
    started: AtomicBool,
}

impl CollectorShared {
    fn in_home(home: Arc<dyn UsageHome>) -> Self {
        Self {
            codex: ProviderAccounts::new(Arc::clone(&home)),
            claude: ProviderAccounts::new(Arc::clone(&home)),
            antigravity: ProviderAccounts::new(Arc::clone(&home)),
            grok: ProviderAccounts::new(Arc::clone(&home)),
            home,
            backend_refreshes: AtomicBool::new(false),
            sides_known: AtomicBool::new(true),
            started: AtomicBool::new(false),
        }
    }

    fn signals(&self) -> [&ScheduleSignals; 4] {
        [
            self.codex.signals(),
            self.claude.signals(),
            self.antigravity.signals(),
            self.grok.signals(),
        ]
    }
}

#[derive(Clone)]
pub struct AccountUsageCollector {
    shared: Arc<CollectorShared>,
}

/// Whether the app checks its accounts of `R`'s provider itself beside
/// `local`, the backend it runs here: unless that backend checks the same
/// Dure home's accounts of the provider. A backend on another machine checks
/// its own home's. `None` is no backend the app runs, as when the person
/// picked another, or one that did not start.
fn checks_beside<R: AccountUsageReader>(local: Option<&BackendProfile>) -> bool {
    local.is_none_or(|profile| {
        !matches!(profile.transport, ProfileTransport::Local { .. })
            || !profile
                .expected
                .capabilities
                .contains(&collect_capability::<R>())
    })
}

impl Default for AccountUsageCollector {
    fn default() -> Self {
        Self {
            shared: Arc::new(CollectorShared::in_home(Arc::new(AppHome))),
        }
    }
}

impl AccountUsageCollector {
    /// Check each provider's accounts here, or leave them to the backend the
    /// app runs here, as that backend's capabilities say each time it can be
    /// used: once it starts, and after every recovery or hand-over to a
    /// replacement, so an old backend beside a new app, or the reverse, never
    /// leaves the accounts checked twice or not at all. Checks nothing from
    /// now until the backend says; the future ends with the coordinator.
    pub(crate) fn follow(
        &self,
        backend: ManagedBackendCoordinatorHandle,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.shared.sides_known.store(false, Ordering::Release);
        self.shared.codex.check_here(false);
        self.shared.claude.check_here(false);
        self.shared.antigravity.check_here(false);
        self.shared.grok.check_here(false);
        let collector = self.clone();
        async move {
            backend
                .each_time_usable(|local| collector.check_beside(local))
                .await;
        }
    }

    fn check_beside(&self, local: Option<&BackendProfile>) {
        let shared = &self.shared;
        shared.backend_refreshes.store(
            local.is_some_and(|profile| {
                matches!(profile.transport, ProfileTransport::Local { .. })
                    && profile
                        .expected
                        .capabilities
                        .iter()
                        .any(|capability| capability == REFRESHES)
            }),
            Ordering::Relaxed,
        );
        shared.codex.check_here(checks_beside::<CodexUsage>(local));
        shared
            .claude
            .check_here(checks_beside::<ClaudeUsage>(local));
        shared
            .antigravity
            .check_here(checks_beside::<AntigravityUsage>(local));
        shared.grok.check_here(checks_beside::<GrokUsage>(local));
        shared.sides_known.store(true, Ordering::Release);
    }

    /// Check one provider's accounts now, for a manual refresh. It joins a
    /// collection already running for that provider. Accounts the backend
    /// here checks, it asks that backend to check with `ask` (the backend's
    /// answer to [`REFRESH_OPERATION`] with this body, if it gave one), or
    /// shows that backend's last check when it can't be asked. Nothing is
    /// said while the app doesn't know yet which side checks them.
    pub(crate) async fn refresh<F, Fut>(
        &self,
        provider: UsageRefreshProvider,
        ask: F,
    ) -> Option<UsageRefreshOutcome>
    where
        F: FnOnce(serde_json::Value) -> Fut,
        Fut: Future<Output = Option<serde_json::Value>>,
    {
        match provider {
            UsageRefreshProvider::Codex => self.refresh_of(&self.shared.codex, ask).await,
            UsageRefreshProvider::Claude => self.refresh_of(&self.shared.claude, ask).await,
            UsageRefreshProvider::Antigravity => {
                self.refresh_of(&self.shared.antigravity, ask).await
            }
            UsageRefreshProvider::Grok => self.refresh_of(&self.shared.grok, ask).await,
        }
    }

    async fn refresh_of<R, F, Fut>(
        &self,
        accounts: &ProviderAccounts<R>,
        ask: F,
    ) -> Option<UsageRefreshOutcome>
    where
        R: AccountUsageReader,
        F: FnOnce(serde_json::Value) -> Fut,
        Fut: Future<Output = Option<serde_json::Value>>,
    {
        // A round the app's check stops during, as the backend here takes
        // the accounts over, stands for none: the backend is asked instead.
        if accounts.checks_here()
            && accounts
                .refresh_unless_within(Duration::ZERO)
                .await
                .is_some()
        {
            return Some(UsageRefreshOutcome::Checked);
        }
        if !self.shared.sides_known.load(Ordering::Acquire) {
            return None;
        }
        let answer = match self.shared.backend_refreshes.load(Ordering::Relaxed) {
            true => ask(serde_json::json!({ "schemaVersion": 1, "provider": R::PROVIDER })).await,
            false => None,
        };
        // Its answer is the round's state alone: each check's own result is
        // in the readings, which the app reads as it always does.
        Some(
            match answer
                .as_ref()
                .and_then(|answer| answer.get("round"))
                .and_then(serde_json::Value::as_str)
            {
                Some("read" | "failed") => UsageRefreshOutcome::Checked,
                Some("unreachable") => UsageRefreshOutcome::Unreachable,
                // A backend that can't be asked, stopped checking here, or
                // gave no answer: the app shows that backend's last check.
                _ => UsageRefreshOutcome::ShowedLast,
            },
        )
    }

    /// Whether a provider's account readings are behind its schedule.
    fn behind(&self, provider: UsageRefreshProvider) -> bool {
        let now = now_secs();
        match provider {
            UsageRefreshProvider::Codex => self.shared.codex.behind(now),
            UsageRefreshProvider::Claude => self.shared.claude.behind(now),
            UsageRefreshProvider::Antigravity => self.shared.antigravity.behind(now),
            UsageRefreshProvider::Grok => self.shared.grok.behind(now),
        }
    }

    /// Put every provider's accounts, read as the backend reads them, on each
    /// of `reports`: their limits and how their latest check went. They are
    /// read from the app home's files once for all of them, off the async
    /// runtime.
    pub(crate) async fn attach_logins(&self, reports: &mut [&mut UsageReport]) {
        let shared = Arc::clone(&self.shared);
        let (claude_logins, codex_logins, antigravity_logins, grok_logins) =
            tokio::task::spawn_blocking(move || {
                let observed_at_ms = now_millis();
                (
                    shared.claude.login_usage(observed_at_ms),
                    shared.codex.login_usage(observed_at_ms),
                    shared.antigravity.login_usage(observed_at_ms),
                    shared.grok.login_usage(observed_at_ms),
                )
            })
            .await
            .unwrap_or_default();
        for report in reports.iter_mut() {
            report.claude_logins = claude_logins.clone();
            report.codex_logins = codex_logins.clone();
            report.antigravity_logins = antigravity_logins.clone();
            report.grok_logins = grok_logins.clone();
        }
    }

    fn sync_profiles(&self, profiles: Vec<AccountUsageProfileInput>) -> Result<(), String> {
        let home = self
            .shared
            .home
            .person_home()
            .and_then(|home| home.into_os_string().into_string().ok())
            .ok_or_else(|| "account_usage_home_unavailable".to_string())?;
        let providers = [
            CodexUsage::PROVIDER,
            ClaudeUsage::PROVIDER,
            AntigravityUsage::PROVIDER,
            GrokUsage::PROVIDER,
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
        let grok = validate_accounts::<GrokUsage>(&home, &of(GrokUsage::PROVIDER))?;
        let (codex_changed, codex_persisted) = self.shared.codex.sync(codex);
        let (claude_changed, claude_persisted) = self.shared.claude.sync(claude);
        let (antigravity_changed, antigravity_persisted) =
            self.shared.antigravity.sync(antigravity);
        let (grok_changed, grok_persisted) = self.shared.grok.sync(grok);
        // A schedule that just started goes from this catalog and the file's
        // readings anyway.
        if !self.start() {
            if codex_changed {
                self.shared.codex.wake();
            }
            if claude_changed {
                self.shared.claude.wake();
            }
            if antigravity_changed {
                self.shared.antigravity.wake();
            }
            if grok_changed {
                self.shared.grok.wake();
            }
        }
        codex_persisted
            .and(claude_persisted)
            .and(antigravity_persisted)
            .and(grok_persisted)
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
        let shared = self.shared.clone();
        tauri::async_runtime::spawn(async move { shared.grok.run(&shared.signals()).await });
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

/// Checks Antigravity's accounts for an agent here that stopped on an error
/// with no reason: the reading may say it was a limit. Returns at once. Where
/// the backend checks them, it sees that error itself.
#[tauri::command]
pub async fn antigravity_usage_check_after_error(
    state: tauri::State<'_, AccountUsageCollector>,
) -> Result<(), String> {
    let shared = Arc::clone(&state.shared);
    if shared.antigravity.checks_here() {
        tauri::async_runtime::spawn(async move {
            shared
                .antigravity
                .check_after_error(CHECKS_AFTER_ERRORS_APART)
                .await;
        });
    }
    Ok(())
}

#[tauri::command(async)]
pub fn account_usage_profiles_sync(
    state: tauri::State<'_, AccountUsageCollector>,
    profiles: Vec<AccountUsageProfileInput>,
) -> Result<(), String> {
    state.sync_profiles(profiles)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::usage::CodexRateLimitUsage;
    use dure_provider_profile::usage_check::collector::{credential_key, UsageAccount};
    use dure_provider_profile::usage_check::{
        AntigravityUsageBucket, AntigravityUsageReading, ClaudeExtraUsage, ClaudeUsageReading,
        ClaudeUsageWindow, ClaudeUsageWindowKind, CodexUsageReading, GrokUsageReading,
    };
    use serde_json::{json, Value};
    use std::collections::BTreeMap;

    /// A test folder for the app home, kept private as the app keeps its own.
    struct TestHome(PathBuf);

    impl UsageHome for TestHome {
        fn root(&self) -> Result<PathBuf, String> {
            Ok(self.0.clone())
        }

        fn keep_private(&self, root: &Path) -> std::io::Result<()> {
            crate::app_home::ensure_app_root(root)
        }

        /// A folder of the test's, never the `HOME` of the person running
        /// it. On macOS a default login is read from the person's own
        /// Keychain whatever the home: no test here checks one.
        fn person_home(&self) -> Option<PathBuf> {
            Some(self.0.join("person"))
        }
    }

    /// Claude's check names its failure to reach the service, which makes
    /// a round unreachable; Codex names no failure as one of reach.
    #[test]
    fn claude_names_its_failure_to_reach_the_service_and_codex_none() {
        assert_eq!(
            ClaudeUsage::UNREACHABLE,
            [dure_provider_profile::usage_check::claude::SERVICE_UNREACHABLE]
        );
        assert!(CodexUsage::UNREACHABLE.is_empty());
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

    fn collector_in(root: &Path) -> AccountUsageCollector {
        AccountUsageCollector {
            shared: Arc::new(CollectorShared::in_home(Arc::new(TestHome(
                root.to_path_buf(),
            )))),
        }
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
        collector.attach_logins(&mut [&mut report]).await;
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
        assert_eq!(work["source"], "statusLine");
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
        collector.attach_logins(&mut [&mut report]).await;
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
        collector.attach_logins(&mut [&mut report]).await;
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

    /// The report serves each account's check through its login, read as the
    /// backend reads it: which reading the limits are and how the latest
    /// attempt went. The check's own entries are not served.
    #[tokio::test]
    async fn a_usage_report_serves_each_check_through_its_login() {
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
        collector.attach_logins(&mut [&mut report]).await;
        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(wire["claudeLogins"][0]["credentialId"], "acc-a");
        let usage = &wire["claudeLogins"][0]["usage"];
        assert_eq!(usage["capturedAtMs"], 100_000);
        assert_eq!(usage["source"], "check");
        assert_eq!(
            usage["lastCheck"],
            serde_json::json!({"checkedAtMs": 100_000, "error": null})
        );
        for key in [
            "claudeAccountSnapshots",
            "codexAccountSnapshots",
            "antigravityAccountSnapshots",
            "grokAccountSnapshots",
        ] {
            assert!(wire.get(key).is_none(), "{key}");
        }
    }

    /// The person's own Grok Build login carries its plan's use, and none
    /// before a check read it.
    #[tokio::test]
    async fn the_grok_login_carries_its_plan_once_it_was_read() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let now = now_secs();
        let account = UsageAccount {
            credential_id: None,
            directory: Some(root.path().join("person/.grok")),
        };
        let catalog = BTreeMap::from([(credential_key(None), account.clone())]);
        collector.shared.grok.sync(catalog).1.unwrap();
        let served = |collector: AccountUsageCollector| async move {
            let mut report = UsageReport::default();
            collector.attach_logins(&mut [&mut report]).await;
            serde_json::to_value(&report).unwrap()["grokLogins"][0].clone()
        };
        collector
            .shared
            .grok
            .record_result(&account, now - 90, Err("grok_usage_timeout"));
        let unread = served(collector.clone()).await;
        assert_eq!(unread["usage"]["capturedAtMs"], Value::Null);
        assert_eq!(unread["usage"]["weekly"], Value::Null);

        collector.shared.grok.record_result(
            &account,
            now - 60,
            Ok(GrokUsageReading {
                period: Some("weekly".into()),
                used_percent: Some(27.5),
                resets_at: Some(now + 86_400),
                ..GrokUsageReading::default()
            }),
        );
        let read = served(collector).await;
        assert_eq!(read["credentialId"], Value::Null);
        assert_eq!(
            read["usage"]["weekly"],
            json!({
                "usedPercent": 27.5,
                "resetsAtMs": (now + 86_400) * 1000,
                "capturedAtMs": (now - 60) * 1000,
            })
        );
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
            collector
                .refresh(UsageRefreshProvider::Claude, not_asked)
                .await,
            Some(UsageRefreshOutcome::Checked)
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
        let grok_own = [AccountUsageProfileInput {
            provider_id: "grok".into(),
            credential_id: None,
            directory: None,
        }];
        let grok_accounts =
            validate_accounts::<GrokUsage>(home, &grok_own.iter().collect::<Vec<_>>()).unwrap();
        assert_eq!(
            grok_accounts["default"].directory.as_deref(),
            Some(Path::new(home).join(".grok").as_path())
        );
        let grok_registered = [AccountUsageProfileInput {
            provider_id: "grok".into(),
            credential_id: Some("acc-grok".into()),
            directory: account.to_str().map(str::to_owned),
        }];
        assert_eq!(
            validate_accounts::<GrokUsage>(home, &grok_registered.iter().collect::<Vec<_>>()),
            Err("account_usage_invalid_credential_reference".to_string())
        );
    }

    /// The backend here, when it must not be asked.
    async fn not_asked(_body: Value) -> Option<Value> {
        panic!("the app asks the backend here nothing");
    }

    /// What the backend says when it can be asked to check its accounts now.
    const REFRESHES_NOW: &str = "account_usage.refresh.v1";

    /// One Claude account, read at 100 before the app leaves its accounts
    /// to the backend it runs here, which says `capabilities`.
    fn deferring_to(root: &Path, capabilities: &[&str]) -> AccountUsageCollector {
        let collector = collector_in(root);
        let account = UsageAccount {
            credential_id: Some("claude-a".into()),
            directory: None,
        };
        let catalog = BTreeMap::from([(credential_key(Some("claude-a")), account.clone())]);
        collector.shared.claude.sync(catalog).1.unwrap();
        let failed = Err(ClaudeUsage::CREDENTIAL_UNAVAILABLE);
        collector.shared.claude.record_result(&account, 100, failed);
        collector.check_beside(Some(&local_backend(capabilities)));
        assert!(!collector.shared.claude.checks_here());
        collector
    }

    /// A refresh of the accounts the backend here checks asks it to check
    /// them, naming the provider alone, and says what its answer did: the
    /// app checks none of them itself. With no answer, as from a backend
    /// that stopped checking here or did not answer in time, the refresh
    /// shows that backend's last check. What the app checks itself asks the
    /// backend nothing.
    #[tokio::test]
    async fn a_refresh_of_what_the_backend_here_checks_asks_it_and_says_what_it_did() {
        let root = tempfile::tempdir().unwrap();
        let collector = deferring_to(root.path(), &[COLLECTS_CLAUDE, REFRESHES_NOW, OLDER]);
        let asked = std::sync::Mutex::new(Vec::new());
        for (round, outcome) in [
            ("read", UsageRefreshOutcome::Checked),
            ("failed", UsageRefreshOutcome::Checked),
            ("unreachable", UsageRefreshOutcome::Unreachable),
        ] {
            let refreshed = collector
                .refresh(UsageRefreshProvider::Claude, |body| {
                    asked.lock().unwrap().push(body);
                    async move { Some(json!({ "schemaVersion": 1, "round": round })) }
                })
                .await;
            assert_eq!(refreshed, Some(outcome), "{round}");
        }
        assert_eq!(
            *asked.lock().unwrap(),
            vec![json!({ "schemaVersion": 1, "provider": "claude" }); 3]
        );
        let unanswered = collector
            .refresh(UsageRefreshProvider::Claude, |_| async { None })
            .await;
        assert_eq!(unanswered, Some(UsageRefreshOutcome::ShowedLast));
        let snapshots = collector.shared.claude.snapshots();
        assert_eq!(snapshots[0].attempted_at, Some(100), "checked nothing here");

        assert_eq!(
            collector
                .refresh(UsageRefreshProvider::Codex, not_asked)
                .await,
            Some(UsageRefreshOutcome::Checked)
        );
    }

    /// A backend here that checks the accounts and can't be asked to now,
    /// as one from before it could, is not asked: the refresh shows its last
    /// check.
    #[tokio::test]
    async fn a_backend_here_that_cannot_be_asked_shows_its_last_check() {
        let root = tempfile::tempdir().unwrap();
        let collector = deferring_to(root.path(), &[COLLECTS_CLAUDE, OLDER]);
        assert_eq!(
            collector
                .refresh(UsageRefreshProvider::Claude, not_asked)
                .await,
            Some(UsageRefreshOutcome::ShowedLast)
        );
    }

    /// The outcome reaches the screen as `{"outcome": …}`.
    #[test]
    fn a_refresh_outcome_is_named_for_the_screen() {
        let named = |outcome| serde_json::to_value(outcome).unwrap();
        assert_eq!(
            named(UsageRefreshOutcome::Checked),
            json!({ "outcome": "checked" })
        );
        assert_eq!(
            named(UsageRefreshOutcome::Unreachable),
            json!({ "outcome": "unreachable" })
        );
        assert_eq!(
            named(UsageRefreshOutcome::ShowedLast),
            json!({ "outcome": "showedLast" })
        );
    }

    /// The backend the app runs here, saying `capabilities` (sorted), as its
    /// catalog pins them.
    fn local_backend(capabilities: &[&str]) -> BackendProfile {
        let mut profile =
            dure_backend_client::test_support::local_profile(Path::new("/tmp/dure.sock"));
        profile["expected"]["capabilities"] = serde_json::json!(capabilities);
        serde_json::from_value(profile).unwrap()
    }

    /// A capability every backend says, the older ones too.
    const OLDER: &str = "backend.connection.persistent";

    /// What the backend says when it checks its Dure home's Claude accounts.
    const COLLECTS_CLAUDE: &str = "account_usage.collect.claude.v1";
    const COLLECTS_GROK: &str = "account_usage.collect.grok.v1";

    /// Whether the app checks each provider's accounts beside `local`.
    fn checked_beside(local: Option<&BackendProfile>) -> [bool; 4] {
        [
            checks_beside::<CodexUsage>(local),
            checks_beside::<ClaudeUsage>(local),
            checks_beside::<AntigravityUsage>(local),
            checks_beside::<GrokUsage>(local),
        ]
    }

    /// The app checks each provider's accounts itself unless the backend it
    /// runs here checks that provider's: a backend that does not say it does
    /// (as on macOS, or from before backends checked), one on another
    /// machine, and none leave them to the app. No backend says the one name
    /// for every provider an earlier plan had, and the app does not act on it.
    #[test]
    fn the_app_checks_each_providers_accounts_unless_its_backend_here_checks_them() {
        assert_eq!(
            collect_capability::<CodexUsage>(),
            "account_usage.collect.codex.v1"
        );
        assert_eq!(collect_capability::<ClaudeUsage>(), COLLECTS_CLAUDE);
        assert_eq!(
            collect_capability::<AntigravityUsage>(),
            "account_usage.collect.antigravity.v1"
        );
        assert_eq!(checked_beside(None), [true; 4]);
        assert_eq!(checked_beside(Some(&local_backend(&[OLDER]))), [true; 4]);
        assert_eq!(
            checked_beside(Some(&local_backend(&[COLLECTS_CLAUDE, OLDER]))),
            [true, false, true, true]
        );
        assert_eq!(
            checked_beside(Some(&local_backend(&["account_usage.collect.v1", OLDER]))),
            [true; 4]
        );
        let mut remote = dure_backend_client::test_support::remote_profile("build", true);
        remote["expected"]["capabilities"] = serde_json::json!([COLLECTS_CLAUDE, OLDER]);
        assert_eq!(
            checked_beside(Some(&serde_json::from_value(remote).unwrap())),
            [true; 4]
        );
    }

    /// Whether each provider's accounts are checked here.
    fn checks_here(collector: &AccountUsageCollector) -> [bool; 4] {
        [
            collector.shared.codex.checks_here(),
            collector.shared.claude.checks_here(),
            collector.shared.antigravity.checks_here(),
            collector.shared.grok.checks_here(),
        ]
    }

    #[tokio::test]
    async fn only_a_local_linux_backend_takes_over_the_apps_grok_check() {
        assert_eq!(collect_capability::<GrokUsage>(), COLLECTS_GROK);
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let linux = [COLLECTS_GROK, REFRESHES_NOW, OLDER];
        collector.check_beside(Some(&local_backend(&linux)));
        assert_eq!(checks_here(&collector), [true, true, true, false]);
        let refreshed = collector
            .refresh(UsageRefreshProvider::Grok, |body| async move {
                assert_eq!(body, json!({"schemaVersion": 1, "provider": "grok"}));
                Some(json!({"schemaVersion": 1, "round": "read"}))
            })
            .await;
        assert_eq!(refreshed, Some(UsageRefreshOutcome::Checked));

        let mut remote = dure_backend_client::test_support::remote_profile("build", true);
        remote["expected"]["capabilities"] = json!(linux);
        collector.check_beside(Some(&serde_json::from_value(remote).unwrap()));
        assert!(collector.shared.grok.checks_here());

        let macos = local_backend(&[REFRESHES_NOW, OLDER]);
        collector.check_beside(Some(&macos));
        assert!(collector.shared.grok.checks_here());
    }

    /// Polls `following` until `until` holds, for at most ten seconds.
    async fn follow_until(
        following: &mut std::pin::Pin<&mut impl std::future::Future<Output = ()>>,
        until: impl Fn() -> bool,
    ) {
        let until = async {
            while !until() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            _ = following.as_mut() => unreachable!("the coordinator lives on"),
            held = tokio::time::timeout(std::time::Duration::from_secs(10), until) => held.unwrap(),
        }
    }

    /// Polls `following` a while, as a moment passes.
    async fn follow_a_moment(
        following: &mut std::pin::Pin<&mut impl std::future::Future<Output = ()>>,
    ) {
        tokio::select! {
            _ = following.as_mut() => unreachable!("the coordinator lives on"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
        }
    }

    /// The app checks nothing of its own while the backend it runs starts,
    /// and checks itself once that backend fails to start. A refresh
    /// meanwhile says nothing of who checks the accounts, and asks nothing.
    #[tokio::test]
    async fn the_app_waits_for_its_backend_to_start_and_checks_itself_when_none_did() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let backend = ManagedBackendCoordinatorHandle::starting_for_test();
        let following = collector.follow(backend.clone());
        assert_eq!(checks_here(&collector), [false; 4]);
        tokio::pin!(following);
        follow_a_moment(&mut following).await;
        assert_eq!(checks_here(&collector), [false; 4]);
        for provider in [
            UsageRefreshProvider::Codex,
            UsageRefreshProvider::Claude,
            UsageRefreshProvider::Antigravity,
            UsageRefreshProvider::Grok,
        ] {
            assert_eq!(collector.refresh(provider, not_asked).await, None);
        }
        backend.start_attempt_failed_for_test();
        follow_until(&mut following, || checks_here(&collector) == [true; 4]).await;
        assert_eq!(
            collector
                .refresh(UsageRefreshProvider::Claude, not_asked)
                .await,
            Some(UsageRefreshOutcome::Checked)
        );
    }

    /// The app goes by each backend it runs as that backend can be used: at
    /// its start and after each hand-over to a replacement, in both
    /// directions between an older backend and one that checks the Claude
    /// accounts, which leaves the other providers' to the app throughout.
    /// While a replacement starts, the app keeps to the last backend's word.
    #[tokio::test]
    async fn the_app_goes_by_each_backend_it_is_handed_over_to() {
        let root = tempfile::tempdir().unwrap();
        let collector = collector_in(root.path());
        let older = local_backend(&[OLDER]);
        let checking = local_backend(&[COLLECTS_CLAUDE, OLDER]);
        let (backend, mut requests) =
            ManagedBackendCoordinatorHandle::ready_for_test(older.clone());
        let following = collector.follow(backend.clone());
        tokio::pin!(following);
        follow_until(&mut following, || checks_here(&collector) == [true; 4]).await;

        let ticket = backend.begin_recovery(&older).unwrap();
        assert_eq!(requests.recv().await.unwrap().ticket, ticket);
        follow_a_moment(&mut following).await;
        assert_eq!(checks_here(&collector), [true; 4]);
        backend.complete_for_test(&ticket, checking.clone());
        follow_until(&mut following, || {
            checks_here(&collector) == [true, false, true, true]
        })
        .await;

        // Back to an older backend, as when the person runs an older app.
        let ticket = backend.begin_recovery(&checking).unwrap();
        assert_eq!(requests.recv().await.unwrap().ticket, ticket);
        follow_a_moment(&mut following).await;
        assert_eq!(checks_here(&collector), [true, false, true, true]);
        backend.complete_for_test(&ticket, older);
        follow_until(&mut following, || checks_here(&collector) == [true; 4]).await;
    }
}
