//! The app's periodic account usage check: the shared check
//! (`dure_provider_profile::usage_check::collector`) over the app's
//! providers, keeping its readings in the app home. Codex is read through
//! App Server (`codex_usage_collector`), Claude through the account usage
//! request Claude Code's `/usage` view makes (`claude_usage_reader`), and
//! Antigravity through its own reader (`antigravity_usage_reader`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use dure_provider_profile::usage_check::collector::{
    now_millis, now_secs, validate_accounts, AccountUsageProfileInput, AccountUsageReader,
    ProviderAccounts, Round, ScheduleSignals, UsageHome,
};

use crate::antigravity_usage_reader::AntigravityUsage;
use crate::claude_usage_reader::ClaudeUsage;
use crate::codex_usage_collector::CodexUsage;
use crate::usage::UsageReport;
use crate::usage_recent_runtime::UsageRefreshProvider;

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
}

struct CollectorShared {
    codex: ProviderAccounts<CodexUsage>,
    claude: ProviderAccounts<ClaudeUsage>,
    antigravity: ProviderAccounts<AntigravityUsage>,
    started: AtomicBool,
}

impl CollectorShared {
    fn in_home(home: Arc<dyn UsageHome>) -> Self {
        Self {
            codex: ProviderAccounts::new(Arc::clone(&home)),
            claude: ProviderAccounts::new(Arc::clone(&home)),
            antigravity: ProviderAccounts::new(home),
            started: AtomicBool::new(false),
        }
    }

    fn signals(&self) -> [&ScheduleSignals; 3] {
        [
            self.codex.signals(),
            self.claude.signals(),
            self.antigravity.signals(),
        ]
    }
}

#[derive(Clone)]
pub struct AccountUsageCollector {
    shared: Arc<CollectorShared>,
}

impl Default for AccountUsageCollector {
    fn default() -> Self {
        Self {
            shared: Arc::new(CollectorShared::in_home(Arc::new(AppHome))),
        }
    }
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
                self.shared.codex.wake();
            }
            if claude_changed {
                self.shared.claude.wake();
            }
            if antigravity_changed {
                self.shared.antigravity.wake();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{
        AntigravityUsageBucket, AntigravityUsageReading, CodexRateLimitUsage, CodexUsageReading,
    };
    use dure_provider_profile::usage_check::collector::{credential_key, UsageAccount};
    use dure_provider_profile::usage_check::{
        ClaudeExtraUsage, ClaudeUsageReading, ClaudeUsageWindow, ClaudeUsageWindowKind,
    };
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
}
