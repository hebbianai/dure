use crate::observation::*;
use dure_app::{
    AgentExecutionProfileV1, ProviderOrganizationKindV1, ProviderOrganizationV1,
    ProviderRecoverySignedOutV1,
};
use dure_provider_profile::login_usage::{
    ANTIGRAVITY_NOT_SIGNED_IN, ANTIGRAVITY_USAGE_CHECK, CLAUDE_STATUS_LINE_READINGS,
    CLAUDE_USAGE_CHECK, CODEX_LOGIN_EXPIRED, CODEX_NOT_SIGNED_IN, CODEX_USAGE_CHECK,
    GROK_NOT_SIGNED_IN, GROK_USAGE_CHECK, GroupUsageWindowV1, LoginRenewalV1, ModelUsageWindowV1,
    OtherUsageWindowV1, ResetUsageWindowV1, ResetWindowKindV1, SeparateLimitV1, UsageCreditsV1,
    UsageSourceV1, UsageWindowV1,
};
use serde_json::{Value, json};
use std::{fs, path::Path};

const NOW_MS: i64 = 2_000_000_000_000;
const NOW_S: i64 = NOW_MS / 1000;

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

/// Sets when the file at `path` was last written, in seconds.
fn written_at(path: &Path, at_s: i64) {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at_s.try_into().unwrap());
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

fn window(used_percent: f64, resets_at_s: Option<i64>, captured_at_s: i64) -> UsageWindowV1 {
    UsageWindowV1 {
        used_percent,
        resets_at_ms: resets_at_s.map(|at| at * 1000),
        captured_at_ms: captured_at_s * 1000,
    }
}

#[test]
fn account_switch_windows_match_launch_limits() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../testdata/account-switch-limit.json")).unwrap();
    for row in cases {
        let home = tempfile::tempdir().unwrap();
        let provider = row["provider"].as_str().unwrap();
        let cache = if provider == "codex" {
            CODEX_USAGE_CHECK
        } else {
            CLAUDE_USAGE_CHECK
        };
        let reset = NOW_S + 3600;
        let weekly_reset = reset + row["weeklyDelaySeconds"].as_i64().unwrap_or_default();
        let captured = NOW_S - row["ageSeconds"].as_i64().unwrap_or_default();
        write(
            &home.path().join(cache),
            &json!({"schemaVersion": 1, "snapshots": [{
                "credentialId": "work", "capturedAt": captured, "attemptedAt": captured,
                "rateLimits": [{"limitId": "codex", "usedPercent": row["fiveHour"],
                    "resetsAt": reset - 1, "usedPercentWeekly": row["weekly"],
                    "weeklyResetsAt": weekly_reset, "credits": {"balance": row["balance"].to_string()}}],
                "windows": [
                    {"kind": "weekly", "usedPercent": row["weekly"], "resetsAt": weekly_reset},
                    {"kind": "modelWeekly", "model": "Opus", "usedPercent": row["opus"], "resetsAt": reset}
                ]
            }]}),
        );
        let login = observe(
            provider,
            &ProviderLoginLocationV1 {
                application_home: home.path(),
                platform_home: home.path(),
                profile_directory: None,
                reference_ids: &["work".into()],
            },
            NOW_MS,
        );
        let limit = json!(login.launch_limit(row["model"].as_str(), NOW_MS));
        assert_eq!(limit["window"], row["window"], "{row}");
        assert_eq!(limit["scope"], row["scope"], "{row}");
        if !limit.is_null() {
            let at = if row["window"] == "5h" {
                reset - 1
            } else if row["scope"].is_null() {
                weekly_reset
            } else {
                reset
            };
            assert_eq!(limit["resetsAtMs"], at * 1000, "{row}");
        }
    }
}

#[test]
fn claude_reads_the_profile_cache_and_its_own_account() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let profile = application_home.join("accounts/claude-work");
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-work.json"),
        &json!({"captured_at": NOW_S - 60, "rate_limits": {
            "five_hour": {"used_percentage": 30.0, "resets_at": NOW_S + 600},
            "seven_day": {"used_percentage": 72.5, "resets_at": NOW_S + 6000}}}),
    );
    write(
        &profile.join(".claude.json"),
        &json!({"oauthAccount": {"accountUuid": "account-work", "emailAddress": "a@b"}}),
    );
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("default.json"),
        &json!({"captured_at": NOW_S - 60, "rate_limits": {
            "five_hour": {"used_percentage": 99.0, "resets_at": NOW_S - 1},
            "seven_day": {"used_percentage": 10.0, "resets_at": NOW_S + 6000}}}),
    );
    write(
        &home.join(".claude.json"),
        &json!({"oauthAccount": {"accountUuid": "account-work"}}),
    );
    let observe_at = |profile_directory| {
        observe(
            "claude",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory,
                reference_ids: &[],
            },
            NOW_MS,
        )
    };
    // Both windows describe use; the fuller one says when the limit resets.
    assert_eq!(
        observe_at(Some(&profile)),
        ProviderLoginObservationV1 {
            pay_by_use: false,
            usage: LoginUsageV1 {
                captured_at_ms: Some((NOW_S - 60) * 1000),
                source: Some(UsageSourceV1::StatusLine),
                five_hour: Some(window(30.0, Some(NOW_S + 600), NOW_S - 60)),
                weekly: Some(window(72.5, Some(NOW_S + 6000), NOW_S - 60)),
                ..LoginUsageV1::default()
            },
            account: Some("account-work".into()),
            group_identity: None,
            organization: None,
            signed_in: None,
            signed_out: None,
        }
    );
    let work = observe_at(Some(&profile));
    assert_eq!(
        work.limit_reading(),
        Some((Some(72.5), (NOW_S - 60) * 1000))
    );
    assert_eq!(work.limit_resets_at_ms(), Some((NOW_S + 6000) * 1000));
    // A window that reset after the capture no longer describes use.
    let default = observe_at(None);
    assert_eq!(default.usage.five_hour, None);
    assert_eq!(
        default.limit_reading(),
        Some((Some(10.0), (NOW_S - 60) * 1000))
    );
    assert_eq!(default.limit_resets_at_ms(), Some((NOW_S + 6000) * 1000));
    assert_eq!(default.account.as_deref(), Some("account-work"));
    let missing = application_home.join("accounts/claude-other");
    assert_eq!(
        observe_at(Some(&missing)),
        ProviderLoginObservationV1::default()
    );
    assert!(observe_at(Some(&missing)).usage.is_unknown());
}

/// The statusLine readings are read where the app keeps them, in the
/// application home (`DURE_HOME` when it is set), not under the platform
/// home's `.dure`.
#[test]
fn claude_reads_the_statusline_cache_from_the_application_home() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let application_home = root.path().join("dure");
    let reading = |used: f64| {
        json!({"captured_at": NOW_S - 60, "rate_limits": {
            "seven_day": {"used_percentage": used, "resets_at": NOW_S + 6000}}})
    };
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("default.json"),
        &reading(25.0),
    );
    write(
        &home
            .join(".dure")
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("default.json"),
        &reading(90.0),
    );
    let observed = observe(
        "claude",
        &ProviderLoginLocationV1 {
            application_home: &application_home,
            platform_home: &home,
            profile_directory: None,
            reference_ids: &[],
        },
        NOW_MS,
    );
    assert_eq!(
        observed.usage.weekly,
        Some(window(25.0, Some(NOW_S + 6000), NOW_S - 60))
    );
}

/// The app's account usage check reads every window; the statusLine
/// reading stays the fallback and wins while it is newer.
#[test]
fn claude_reads_the_app_check_by_account_id_with_its_model_windows() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let profile = application_home.join("accounts/claude-work");
    let entry = |id: &str, kind: &str, model: Value, used: f64, reset: Value| json!({"id": id, "kind": kind, "model": model, "usedPercent": used, "resetsAt": reset});
    let window_of =
        |kind: &str, model: Value, used: f64, reset: Value| entry("w", kind, model, used, reset);
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-work", "capturedAt": NOW_S - 7200, "attemptedAt": NOW_S - 30,
                "error": "claude_usage_login_expired", "windows": [
                window_of("fiveHour", Value::Null, 99.0, json!(NOW_S - 1)),
                window_of("weekly", Value::Null, 40.0, json!(NOW_S + 6000)),
                window_of("modelWeekly", json!("Fable 5.1"), 100.0, json!(NOW_S + 6000)),
                window_of("modelWeekly", json!("Opus"), 100.0, json!(NOW_S - 1)),
                window_of("modelWeekly", json!("Sonnet"), 80.0, json!(NOW_S + 6000)),
                window_of("modelWeekly", json!("Haiku"), 100.0, Value::Null),
                // A name a client cannot show is kept for matching, not served.
                window_of("modelWeekly", json!("\u{1b}[31mred"), 100.0, json!(NOW_S + 6000)),
                entry("seven_day_lantern", "other", Value::Null, 100.0, json!(NOW_S + 6000)),
                entry("Not A Name", "other", Value::Null, 3.0, json!(NOW_S + 6000)),
            ]},
            {"credentialId": null, "capturedAt": NOW_S - 30, "attemptedAt": NOW_S - 30,
                "error": null, "windows": [window_of("weekly", Value::Null, 15.0, Value::Null)]},
        ]}),
    );
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("default.json"),
        &json!({"captured_at": NOW_S - 600, "rate_limits": {
            "seven_day": {"used_percentage": 70.0, "resets_at": NOW_S + 6000}}}),
    );
    let observe_at = |profile_directory, ids: &[&str]| {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        observe(
            "claude",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory,
                reference_ids: &ids,
            },
            NOW_MS,
        )
    };
    // A later failed check keeps the last reading and records its error.
    let work = observe_at(Some(&profile), &["acc-work"]);
    let captured = NOW_S - 7200;
    assert_eq!(
        work.usage,
        LoginUsageV1 {
            captured_at_ms: Some(captured * 1000),
            source: Some(UsageSourceV1::Check),
            five_hour: None,
            weekly: Some(window(40.0, Some(NOW_S + 6000), captured)),
            model_weekly: [
                ("Fable 5.1", 100.0, Some(NOW_S + 6000)),
                ("Sonnet", 80.0, Some(NOW_S + 6000)),
                ("Haiku", 100.0, None),
                ("\u{1b}[31mred", 100.0, Some(NOW_S + 6000)),
            ]
            .map(|(model, used, reset)| ModelUsageWindowV1 {
                model: model.into(),
                window: window(used, reset, captured),
            })
            .to_vec(),
            other_windows: [("seven_day_lantern", 100.0), ("Not A Name", 3.0)]
                .map(|(name, used)| OtherUsageWindowV1 {
                    name: name.into(),
                    window: window(used, Some(NOW_S + 6000), captured),
                })
                .to_vec(),
            // The windows that reset since say when, without a share.
            reset_windows: vec![
                ResetUsageWindowV1 {
                    kind: ResetWindowKindV1::FiveHour,
                    name: None,
                    reset_at_ms: (NOW_S - 1) * 1000,
                    captured_at_ms: captured * 1000,
                },
                ResetUsageWindowV1 {
                    kind: ResetWindowKindV1::ModelWeekly,
                    name: Some("Opus".into()),
                    reset_at_ms: (NOW_S - 1) * 1000,
                    captured_at_ms: captured * 1000,
                },
            ],
            last_check: Some(UsageCheckV1 {
                checked_at_ms: (NOW_S - 30) * 1000,
                error: Some("claude_usage_login_expired".into()),
            }),
            ..LoginUsageV1::default()
        }
    );
    assert_eq!(work.limit_reading(), Some((Some(40.0), captured * 1000)));
    assert_eq!(work.limit_resets_at_ms(), Some((NOW_S + 6000) * 1000));
    let served = serde_json::to_value(&work.usage).unwrap();
    let names = |key: &str, name: &str| {
        served[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|window| window[name].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names("modelWeekly", "model"),
        ["Fable 5.1", "Sonnet", "Haiku"]
    );
    assert_eq!(names("otherWindows", "name"), ["seven_day_lantern"]);
    // Only a full model window that has not reset sets the login aside
    // for that model.
    assert!(work.exhausted_for_model(Some("fable")));
    assert!(work.exhausted_for_model(Some("claude-fable-5-2")));
    assert!(work.exhausted_for_model(Some("FABLE[1m]")));
    assert!(!work.exhausted_for_model(Some("sonnet")));
    assert!(!work.exhausted_for_model(Some("opus")));
    assert!(!work.exhausted_for_model(Some("haiku")));
    assert!(!work.exhausted_for_model(Some("fables")));
    assert!(!work.exhausted_for_model(None));
    // The check is newer than the statusLine reading, so it wins.
    let default = observe_at(None, &[]);
    assert_eq!(
        default.limit_reading(),
        Some((Some(15.0), (NOW_S - 30) * 1000))
    );
    assert!(default.usage.model_weekly.is_empty());
    // Without a check the statusLine reading still answers.
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-other.json"),
        &json!({"captured_at": NOW_S - 60, "rate_limits": {
            "seven_day": {"used_percentage": 55.0, "resets_at": NOW_S + 6000}}}),
    );
    let other = application_home.join("accounts/claude-other");
    assert_eq!(
        observe_at(Some(&other), &["acc-other"]).limit_reading(),
        Some((Some(55.0), (NOW_S - 60) * 1000))
    );
}

/// A login whose stored token expired keeps its last reading. Once its
/// windows reset, it is served as when each reset, never as a share used:
/// recovery reads no use from it, so it counts as unknown, not as 0%.
#[test]
fn an_expired_logins_windows_that_reset_are_served_as_when_they_reset() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let profile = application_home.join("accounts/claude-idle");
    let captured = NOW_S - 4 * 86_400;
    let window_of = |id: &str, kind: &str, model: Value, used: f64, reset: i64| json!({"id": id, "kind": kind, "model": model, "usedPercent": used, "resetsAt": reset});
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-idle", "capturedAt": captured, "attemptedAt": NOW_S - 60,
                "error": "claude_usage_login_expired",
                "renewal": {"requestedAt": NOW_S - 60, "outcome": "stillExpired", "exitCode": 0},
                "windows": [
                window_of("five_hour", "fiveHour", Value::Null, 40.0, captured + 3600),
                window_of("seven_day", "weekly", Value::Null, 88.0, NOW_S - 3600),
                window_of("seven_day_fable", "modelWeekly", json!("Fable 5.1"), 100.0, NOW_S - 3600),
                window_of("seven_day_opus", "modelWeekly", json!("Opus"), 0.0, NOW_S - 3600),
                // The server's weekly_all row is the weekly window again.
                window_of("weekly_all", "other", Value::Null, 88.0, NOW_S - 3600),
                window_of("seven_day_lantern", "other", Value::Null, 12.0, NOW_S - 3600),
            ]},
        ]}),
    );
    let observe_now = || {
        observe(
            "claude",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory: Some(&profile),
                reference_ids: &["acc-idle".into()],
            },
            NOW_MS,
        )
    };
    let idle = observe_now();
    let reset = |kind, name: Option<&str>, at: i64| ResetUsageWindowV1 {
        kind,
        name: name.map(str::to_owned),
        reset_at_ms: at * 1000,
        captured_at_ms: captured * 1000,
    };
    // A model window at 0% says no more after its reset than before it.
    assert_eq!(
        idle.usage.reset_windows,
        [
            reset(ResetWindowKindV1::FiveHour, None, captured + 3600),
            reset(ResetWindowKindV1::Weekly, None, NOW_S - 3600),
            reset(
                ResetWindowKindV1::ModelWeekly,
                Some("Fable 5.1"),
                NOW_S - 3600
            ),
            reset(
                ResetWindowKindV1::Other,
                Some("seven_day_lantern"),
                NOW_S - 3600
            ),
        ]
    );
    assert_eq!(idle.usage.five_hour, None);
    assert_eq!(idle.usage.weekly, None);
    assert!(idle.usage.model_weekly.is_empty());
    assert!(!idle.usage.is_unknown());
    // How the app's renewal of the login went is served with it.
    assert_eq!(
        idle.usage.last_renewal,
        Some(LoginRenewalV1 {
            requested_at_ms: (NOW_S - 60) * 1000,
            outcome: "stillExpired".into(),
            exit_code: Some(0),
            error: None,
        })
    );
    assert_eq!(
        serde_json::to_value(&idle.usage).unwrap()["lastRenewal"],
        json!({"requestedAtMs": (NOW_S - 60) * 1000, "outcome": "stillExpired",
            "exitCode": 0, "error": null})
    );
    assert_eq!(idle.limit_reading(), Some((None, captured * 1000)));
    assert_eq!(idle.limit_resets_at_ms(), None);
    assert!(!idle.exhausted_for_model(Some("fable")));
    assert_eq!(
        serde_json::to_value(&idle.usage).unwrap()["resetWindows"],
        json!([
            {"kind": "fiveHour", "resetAtMs": (captured + 3600) * 1000, "capturedAtMs": captured * 1000},
            {"kind": "weekly", "resetAtMs": (NOW_S - 3600) * 1000, "capturedAtMs": captured * 1000},
            {"kind": "modelWeekly", "name": "Fable 5.1", "resetAtMs": (NOW_S - 3600) * 1000,
                "capturedAtMs": captured * 1000},
            {"kind": "other", "name": "seven_day_lantern", "resetAtMs": (NOW_S - 3600) * 1000,
                "capturedAtMs": captured * 1000},
        ])
    );
    // A newer statusLine reading describes the 5-hour and weekly windows,
    // so the check's resets of them no longer stand.
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-idle.json"),
        &json!({"captured_at": NOW_S - 120, "rate_limits": {
            "seven_day": {"used_percentage": 5.0, "resets_at": NOW_S + 6 * 86_400}}}),
    );
    let used = observe_now();
    assert_eq!(
        used.usage
            .reset_windows
            .iter()
            .map(|reset| reset.kind)
            .collect::<Vec<_>>(),
        [ResetWindowKindV1::ModelWeekly, ResetWindowKindV1::Other]
    );
    assert_eq!(
        used.limit_reading(),
        Some((Some(5.0), (NOW_S - 120) * 1000))
    );
    // Once that newer reading's own windows reset too, it says when; the
    // login never reads as nothing known.
    let line_captured = NOW_S - 2 * 86_400;
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-idle.json"),
        &json!({"captured_at": line_captured, "rate_limits": {
            "five_hour": {"used_percentage": 30.0, "resets_at": line_captured + 3600},
            "seven_day": {"used_percentage": 60.0, "resets_at": NOW_S - 600}}}),
    );
    let lapsed = observe_now();
    assert_eq!(lapsed.usage.five_hour, None);
    assert_eq!(lapsed.usage.weekly, None);
    assert_eq!(
        lapsed.usage.reset_windows[..2],
        [
            ResetUsageWindowV1 {
                kind: ResetWindowKindV1::FiveHour,
                name: None,
                reset_at_ms: (line_captured + 3600) * 1000,
                captured_at_ms: line_captured * 1000,
            },
            ResetUsageWindowV1 {
                kind: ResetWindowKindV1::Weekly,
                name: None,
                reset_at_ms: (NOW_S - 600) * 1000,
                captured_at_ms: line_captured * 1000,
            },
        ]
    );
    assert_eq!(
        lapsed.usage.reset_windows[2..]
            .iter()
            .map(|reset| reset.kind)
            .collect::<Vec<_>>(),
        [ResetWindowKindV1::ModelWeekly, ResetWindowKindV1::Other]
    );
    assert!(!lapsed.usage.is_unknown());
}

/// The server's `session` and `weekly_all` rows are its meter kinds for the
/// 5-hour and weekly windows over every model: read as those windows, once,
/// never as windows Dure does not know.
#[test]
fn the_servers_general_meter_rows_are_the_windows_over_every_model() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let row = |id: &str, kind: &str, used: f64| json!({"id": id, "kind": kind, "model": null, "usedPercent": used, "resetsAt": NOW_S + 6000});
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": null, "capturedAt": NOW_S - 60, "attemptedAt": NOW_S - 60,
                "error": null, "windows": [
                row("seven_day", "weekly", 40.0),
                row("session", "other", 21.0),
                row("weekly_all", "other", 41.0),
                row("seven_day_lantern", "other", 3.0),
            ]},
        ]}),
    );
    let usage = observe(
        "claude",
        &ProviderLoginLocationV1 {
            application_home: &application_home,
            platform_home: home,
            profile_directory: None,
            reference_ids: &[],
        },
        NOW_MS,
    )
    .usage;
    assert_eq!(
        usage.five_hour,
        Some(window(21.0, Some(NOW_S + 6000), NOW_S - 60))
    );
    // The response's own report of a window wins over the row repeating it.
    assert_eq!(
        usage.weekly,
        Some(window(40.0, Some(NOW_S + 6000), NOW_S - 60))
    );
    assert_eq!(
        usage
            .other_windows
            .iter()
            .map(|other| other.name.as_str())
            .collect::<Vec<_>>(),
        ["seven_day_lantern"]
    );
}

/// An active session's newer statusLine reading gives the 5-hour and
/// weekly windows; each model's window keeps the check's capture time.
#[test]
fn a_newer_status_line_reading_gives_the_windows_over_every_model() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let profile = application_home.join("accounts/claude-busy");
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-busy", "capturedAt": NOW_S - 600, "attemptedAt": NOW_S - 600,
                "error": null, "windows": [
                {"id": "w", "kind": "weekly", "model": null, "usedPercent": 30.0, "resetsAt": NOW_S + 6000},
                {"id": "w", "kind": "modelWeekly", "model": "Fable", "usedPercent": 80.0, "resetsAt": NOW_S + 6000},
            ]},
        ]}),
    );
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-busy.json"),
        &json!({"captured_at": NOW_S - 60, "rate_limits": {
            "five_hour": {"used_percentage": 64.0, "resets_at": NOW_S + 3600},
            "seven_day": {"used_percentage": 33.0, "resets_at": NOW_S + 6000}}}),
    );
    let usage = observe(
        "claude",
        &ProviderLoginLocationV1 {
            application_home: &application_home,
            platform_home: home,
            profile_directory: Some(&profile),
            reference_ids: &["acc-busy".into()],
        },
        NOW_MS,
    )
    .usage;
    assert_eq!(usage.captured_at_ms, Some((NOW_S - 60) * 1000));
    assert_eq!(
        usage.five_hour,
        Some(window(64.0, Some(NOW_S + 3600), NOW_S - 60))
    );
    assert_eq!(
        usage.weekly,
        Some(window(33.0, Some(NOW_S + 6000), NOW_S - 60))
    );
    assert_eq!(
        usage.model_weekly,
        [ModelUsageWindowV1 {
            model: "Fable".into(),
            window: window(80.0, Some(NOW_S + 6000), NOW_S - 600),
        }]
    );
}

/// Extra usage keeps a Claude account working past a full 5-hour or
/// weekly window, as credits do for Codex, while it is enabled and short
/// of its spend limit; it covers a newer statusLine reading too.
#[test]
fn claude_extra_usage_keeps_a_full_window_from_stopping_the_login() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let window_of = |kind: &str, model: Value, used: f64| {
        json!({"id": "w", "kind": kind, "model": model, "usedPercent": used,
            "resetsAt": NOW_S + 6000})
    };
    let full = json!([
        window_of("fiveHour", Value::Null, 30.0),
        window_of("weekly", Value::Null, 100.0),
        window_of("modelWeekly", json!("Fable"), 100.0),
    ]);
    let entry = |id: &str, captured_at: i64, windows: &Value, extra: Value| {
        let mut entry = json!({"credentialId": id, "capturedAt": captured_at,
            "attemptedAt": captured_at, "error": null, "windows": windows});
        if !extra.is_null() {
            entry["extraUsage"] = extra;
        }
        entry
    };
    let enabled = json!({"isEnabled": true, "usedPercent": 20.0});
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            entry("acc-extra", NOW_S - 60, &full, enabled.clone()),
            entry("acc-unlimited", NOW_S - 60, &full,
                json!({"isEnabled": true, "usedPercent": null})),
            entry("acc-spent", NOW_S - 60, &full,
                json!({"isEnabled": true, "usedPercent": 100.0})),
            entry("acc-off", NOW_S - 60, &full,
                json!({"isEnabled": false, "usedPercent": null})),
            entry("acc-older", NOW_S - 60, &full, Value::Null),
            entry("acc-room", NOW_S - 60, &json!([window_of("weekly", Value::Null, 60.0)]),
                enabled.clone()),
            entry("acc-line", NOW_S - 600, &json!([window_of("weekly", Value::Null, 70.0)]),
                enabled),
        ]}),
    );
    write(
        &application_home
            .join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-line.json"),
        &json!({"captured_at": NOW_S - 60, "rate_limits": {
            "seven_day": {"used_percentage": 100.0, "resets_at": NOW_S + 6000}}}),
    );
    let observe_as = |id: &str| {
        let profile = application_home
            .join("accounts")
            .join(id.replace("acc-", "claude-"));
        observe(
            "claude",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory: Some(&profile),
                reference_ids: &[id.to_owned()],
            },
            NOW_MS,
        )
    };
    let reset_ms = (NOW_S + 6000) * 1000;
    for id in ["acc-extra", "acc-unlimited"] {
        let login = observe_as(id);
        assert_eq!(
            login.limit_reading(),
            Some((None, (NOW_S - 60) * 1000)),
            "{id}"
        );
        assert_eq!(login.limit_resets_at_ms(), None, "{id}");
        assert_eq!(login.used_up_until(NOW_MS), None, "{id}");
        assert_eq!(
            login.launch_window(Some("opus")).unwrap().used_percent,
            100.0
        );
        // The full window still shows; it just does not stop the login.
        assert_eq!(
            login.usage.weekly.map(|window| window.used_percent),
            Some(100.0)
        );
        // Paid usage is no room for a start that Dure sends to the cloud.
        assert!(!login.has_included_room(15.0), "{id}");
        // A model's own weekly window is not the account's limit.
        assert!(login.exhausted_for_model(Some("fable")), "{id}");
    }
    // Spent or disabled extra usage, or a reading without it, stops
    // the login until the window resets.
    for id in ["acc-spent", "acc-off", "acc-older"] {
        let login = observe_as(id);
        assert_eq!(
            login.limit_reading(),
            Some((Some(100.0), (NOW_S - 60) * 1000)),
            "{id}"
        );
        assert_eq!(login.used_up_until(NOW_MS), Some(reset_ms), "{id}");
    }
    // A window short of full still describes use.
    let room = observe_as("acc-room");
    assert_eq!(
        room.limit_reading(),
        Some((Some(60.0), (NOW_S - 60) * 1000))
    );
    assert_eq!(room.limit_resets_at_ms(), Some(reset_ms));
    assert!(room.has_included_room(15.0));
    assert_eq!(ROOM_PERCENT, 15.0);
    assert!(measured(Some(&room), NOW_MS));
    // An active session's newer statusLine reading wins, and the check's
    // extra usage still covers its full window.
    let line = observe_as("acc-line");
    assert_eq!(line.limit_reading(), Some((None, (NOW_S - 60) * 1000)));
    assert_eq!(line.used_up_until(NOW_MS), None);
}

#[test]
fn codex_reads_the_app_check_by_account_id_and_its_signed_out_result() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let profile = application_home.join("accounts/codex-work");
    let limit = |five: f64, weekly: f64, credits: Value| {
        json!([{"limitId": "codex_spark", "limitName": "GPT-5.3-Codex-Spark",
            "usedPercent": 100.0, "resetsAt": NOW_S + 60},
            {"limitId": "codex", "usedPercent": five, "resetsAt": NOW_S + 60,
            "usedPercentWeekly": weekly, "weeklyResetsAt": NOW_S + 600, "credits": credits}])
    };
    write(
        &application_home.join(CODEX_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-work", "capturedAt": NOW_S - 100, "attemptedAt": NOW_S - 100,
                "error": null, "rateLimits": limit(12.0, 40.0, Value::Null)},
            {"credentialId": "acc-work-alias", "capturedAt": NOW_S - 50, "attemptedAt": NOW_S - 50,
                "error": null, "rateLimitResetsAvailable": 2,
                "rateLimits": limit(100.0, 20.0, json!({"unlimited": false, "balance": "12.5"}))},
            {"credentialId": "acc-out", "capturedAt": NOW_S - 900, "attemptedAt": NOW_S - 10,
                "error": CODEX_NOT_SIGNED_IN, "rateLimits": limit(5.0, 5.0, Value::Null)},
            {"credentialId": "acc-expired", "capturedAt": NOW_S - 900, "attemptedAt": NOW_S - 10,
                "error": CODEX_LOGIN_EXPIRED, "rateLimits": limit(5.0, 5.0, Value::Null)},
            {"credentialId": "acc-down", "capturedAt": null, "attemptedAt": NOW_S - 10,
                "error": "codex_usage_unavailable", "rateLimits": []},
            {"credentialId": null, "capturedAt": NOW_S - 30, "attemptedAt": NOW_S - 30,
                "error": null, "rateLimits": limit(1.0, 11.0, Value::Null)},
        ]}),
    );
    write(
        &profile.join("auth.json"),
        &json!({"tokens": {"account_id": "chatgpt-work", "id_token": "secret"}}),
    );
    write(
        &home.join(".codex/auth.json"),
        &json!({"tokens": {"account_id": "chatgpt-default"}}),
    );
    let observe_at = |profile_directory, ids: &[&str]| {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        observe(
            "codex",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory,
                reference_ids: &ids,
            },
            NOW_MS,
        )
    };
    // The newest snapshot among the login's IDs wins; its credits keep a
    // full window usable, so its headroom is unknown rather than none.
    let captured = NOW_S - 50;
    assert_eq!(
        observe_at(Some(&profile), &["acc-work", "acc-work-alias"]),
        ProviderLoginObservationV1 {
            pay_by_use: false,
            usage: LoginUsageV1 {
                captured_at_ms: Some(captured * 1000),
                source: Some(UsageSourceV1::Check),
                five_hour: Some(window(100.0, Some(NOW_S + 60), captured)),
                weekly: Some(window(20.0, Some(NOW_S + 600), captured)),
                separate_limits: vec![SeparateLimitV1 {
                    name: Some("GPT-5.3-Codex-Spark".into()),
                    five_hour: Some(window(100.0, Some(NOW_S + 60), captured)),
                    weekly: None,
                }],
                credits: Some(UsageCreditsV1 {
                    unlimited: false,
                    balance: Some(12.5),
                }),
                usage_resets_available: Some(2),
                last_check: Some(UsageCheckV1 {
                    checked_at_ms: captured * 1000,
                    error: None,
                }),
                paid_usage: true,
                ..LoginUsageV1::default()
            },
            account: Some("chatgpt-work".into()),
            group_identity: None,
            // A token that is not a JWT names no plan.
            organization: Some(ProviderOrganizationV1 {
                id: "chatgpt-work".into(),
                name: None,
                plan: None,
                kind: None,
            }),
            signed_in: None,
            signed_out: None,
        }
    );
    let alias = observe_at(Some(&profile), &["acc-work", "acc-work-alias"]);
    assert_eq!(alias.limit_reading(), Some((None, captured * 1000)));
    // A full limit of Codex's own for some models sets the login aside for
    // no model: Codex names the limit, not the models it covers, and its
    // name's words are in every model of the family.
    for model in ["gpt-5.3-codex-spark", "gpt-5.5"] {
        assert!(!alias.exhausted_for_model(Some(model)));
        assert_eq!(alias.used_up_group(Some(model), NOW_MS), None);
    }
    let work = observe_at(Some(&profile), &["acc-work"]);
    assert_eq!(
        work.limit_reading(),
        Some((Some(40.0), (NOW_S - 100) * 1000))
    );
    assert_eq!(work.limit_resets_at_ms(), Some((NOW_S + 600) * 1000));
    let out = application_home.join("accounts/codex-out");
    let signed_out = observe_at(Some(out.as_path()), &["acc-out"]);
    assert_eq!(signed_out.signed_in, Some(false));
    // A missing file cannot confirm an older sign-out or expiration when
    // the login may now be in the keyring.
    let system = out.join("etc/codex");
    fs::create_dir_all(&system).unwrap();
    for store in ["keyring", "auto", "other"] {
        fs::write(
            system.join("config.toml"),
            format!("cli_auth_credentials_store = '{store}'"),
        )
        .unwrap();
        for id in ["acc-out", "acc-expired"] {
            let unknown = observe_at(Some(&out), &[id]);
            assert_eq!(unknown.signed_in, None, "{store} {id}");
            assert_eq!(unknown.usage.last_check, None);
            assert_eq!(unknown.usage.weekly, signed_out.usage.weekly);
        }
    }
    fs::remove_file(system.join("config.toml")).unwrap();
    // The check found no credential, so one stored now is a sign-in since,
    // however old a copy it is.
    write(&out.join("auth.json"), &json!({"tokens": {}}));
    written_at(&out.join("auth.json"), NOW_S - 3600);
    let signed_in_since = observe_at(Some(out.as_path()), &["acc-out"]);
    assert_eq!(signed_in_since.signed_in, None);
    assert_eq!(signed_in_since.usage, signed_out.usage);
    // Codex keeps a login whose token it can no longer refresh, and a failed
    // refresh leaves it as it was: a credential written before the check is
    // the login it found unusable (#2379), one written since a sign-in.
    let expired = application_home.join("accounts/codex-expired");
    let expired_at = || observe_at(Some(expired.as_path()), &["acc-expired"]).signed_in;
    write(&expired.join("auth.json"), &json!({"tokens": {}}));
    written_at(&expired.join("auth.json"), NOW_S - 3600);
    assert_eq!(expired_at(), Some(false));
    written_at(&expired.join("auth.json"), NOW_S - 5);
    assert_eq!(expired_at(), None);
    fs::remove_file(expired.join("auth.json")).unwrap();
    assert_eq!(expired_at(), Some(false));
    // Another failed check says nothing about the login, and a login
    // that never produced a reading still reports why.
    let down = observe_at(None, &["acc-down"]);
    assert_eq!(down.signed_in, None);
    assert_eq!(down.limit_reading(), None);
    assert_eq!(
        down.usage.last_check,
        Some(UsageCheckV1 {
            checked_at_ms: (NOW_S - 10) * 1000,
            error: Some("codex_usage_unavailable".into()),
        })
    );
    assert!(!down.usage.is_unknown());
    let default = observe_at(None, &[]);
    assert_eq!(
        default.limit_reading(),
        Some((Some(11.0), (NOW_S - 30) * 1000))
    );
    assert_eq!(default.limit_resets_at_ms(), Some((NOW_S + 600) * 1000));
    assert_eq!(default.account.as_deref(), Some("chatgpt-default"));
}

/// A reading reports no reset for a window that had not started, as Claude
/// does and a Codex window with no use may. Use after the reading starts it
/// and it resets one length later, so a reading that old says nothing of the
/// window's use now: it is left out, never served as current (#2379).
#[test]
fn a_window_read_before_it_started_is_unknown_one_length_after_the_reading() {
    const HOUR_S: i64 = 60 * 60;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let codex = |captured: i64| {
        json!({"credentialId": format!("acc-{captured}"), "capturedAt": NOW_S - captured,
            "attemptedAt": NOW_S - captured, "error": null, "rateLimits": [
            {"limitId": "codex", "usedPercent": 0.0, "resetsAt": null,
                "usedPercentWeekly": 0.0, "weeklyResetsAt": null}]})
    };
    let claude_window = |kind: &str, model: Value| json!({"id": "w", "kind": kind, "model": model, "usedPercent": 0.0, "resetsAt": null});
    let claude = |captured: i64| {
        json!({"credentialId": format!("acc-{captured}"), "capturedAt": NOW_S - captured,
            "attemptedAt": NOW_S - captured, "error": null, "windows": [
            claude_window("fiveHour", Value::Null),
            claude_window("weekly", Value::Null),
            claude_window("modelWeekly", json!("Opus")),
            {"id": "seven_day_lantern", "kind": "other", "usedPercent": 0.0, "resetsAt": null}]})
    };
    let ages = [HOUR_S, 6 * HOUR_S, 8 * 24 * HOUR_S];
    write(
        &application_home.join(CODEX_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": ages.map(codex)}),
    );
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": ages.map(claude)}),
    );
    let usage = |provider: &str, captured: i64| {
        let profile = application_home.join(format!("accounts/{provider}-{captured}"));
        observe(
            provider,
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory: Some(&profile),
                reference_ids: &[format!("acc-{captured}")],
            },
            NOW_MS,
        )
        .usage
    };
    for provider in ["codex", "claude"] {
        let recent = usage(provider, HOUR_S);
        assert_eq!(recent.five_hour, Some(window(0.0, None, NOW_S - HOUR_S)));
        assert_eq!(recent.weekly, Some(window(0.0, None, NOW_S - HOUR_S)));
        let past_five_hours = usage(provider, 6 * HOUR_S);
        assert_eq!(past_five_hours.five_hour, None, "{provider}");
        assert_eq!(
            past_five_hours.weekly,
            Some(window(0.0, None, NOW_S - 6 * HOUR_S))
        );
        let past_a_week = usage(provider, 8 * 24 * HOUR_S);
        assert_eq!((past_a_week.five_hour, past_a_week.weekly), (None, None));
        assert_eq!(past_a_week.limiting_window(), None);
    }
    // A model's own weekly window lasts a week too; a window Dure does not
    // know has no known length, so its reading stays.
    let claude = usage("claude", 8 * 24 * HOUR_S);
    assert!(claude.model_weekly.is_empty());
    assert_eq!(claude.other_windows.len(), 1);
    let recent = usage("claude", 6 * HOUR_S);
    assert_eq!(recent.model_weekly.len(), 1);
}

/// Clients read this shape, pinned in a table `dure recovery get` reads too:
/// each window with the capture time of the reading it came from, and
/// nothing about paid usage beyond credits.
#[test]
fn a_registered_login_is_served_as_its_windows_check_and_sign_in() {
    let captured = NOW_S - 60;
    let login = RegisteredLoginObservationV1 {
        first_setup_open: None,
        credential_generation: "credential-v2-work".into(),
        signed_in: Some(false),
        signed_out: None,
        login_expires_at_ms: None,
        confirmed: false,
        renewed_at_ms: Some(NOW_MS),
        usage: Some(LoginUsageV1 {
            // Even a populated comparison is private to the execution host.
            pace: serde_json::from_value(json!([["weekly", {
                "capturedAt": captured - 6 * 3600, "usedPercent": 20, "resetsAt": NOW_S + 3600
            }]]))
            .unwrap(),
            captured_at_ms: Some(captured * 1000),
            source: Some(UsageSourceV1::Check),
            five_hour: None,
            weekly: Some(window(40.0, None, captured)),
            model_weekly: vec![ModelUsageWindowV1 {
                model: "Fable".into(),
                window: window(100.0, Some(NOW_S + 60), captured),
            }],
            other_windows: vec![OtherUsageWindowV1 {
                name: "seven_day_lantern".into(),
                window: window(3.0, Some(NOW_S + 60), captured),
            }],
            group_windows: Vec::new(),
            quota_groups: Vec::new(),
            separate_limits: Vec::new(),
            reset_windows: vec![ResetUsageWindowV1 {
                kind: ResetWindowKindV1::ModelWeekly,
                name: Some("Opus".into()),
                reset_at_ms: (NOW_S - 30) * 1000,
                captured_at_ms: captured * 1000,
            }],
            credits: Some(UsageCreditsV1 {
                unlimited: true,
                balance: None,
            }),
            usage_resets_available: Some(1),
            last_check: Some(UsageCheckV1 {
                checked_at_ms: NOW_MS,
                error: Some("claude_usage_rate_limited".into()),
            }),
            signed_out: None,
            last_renewal: Some(LoginRenewalV1 {
                requested_at_ms: (NOW_S - 30) * 1000,
                outcome: "stillExpired".into(),
                exit_code: Some(0),
                error: None,
            }),
            paid_usage: true,
            reset_group_windows: Vec::new(),
            stale_unknown_groups: Vec::new(),
        }),
        organization: Some(ProviderOrganizationV1 {
            id: "org-work".into(),
            name: Some("Example Team".into()),
            plan: Some("claude_team".into()),
            kind: Some(ProviderOrganizationKindV1::Company),
        }),
        provider_identity: None,
    };
    let served: Value = serde_json::from_str(include_str!(
        "../../testdata/registered-login-observation-v1.json"
    ))
    .unwrap();
    assert_eq!(serde_json::to_value(&login).unwrap(), served);
}

/// Claude Code's own `auth status --json` answer as a boolean.
fn claude_auth_status(output: &[u8], observed_at_ms: i64) -> Option<bool> {
    claude_auth_status_detail(output, observed_at_ms).map(ClaudeAuthStatus::is_signed_in)
}

#[test]
fn claude_auth_status_treats_a_logged_out_or_expired_login_as_signed_out() {
    let at = |seconds: i64| {
        chrono::DateTime::from_timestamp(seconds, 0)
            .unwrap()
            .to_rfc3339()
    };
    let status = |value: Value| claude_auth_status(&serde_json::to_vec(&value).unwrap(), NOW_MS);
    assert_eq!(status(json!({"loggedIn": false})), Some(false));
    assert_eq!(
        claude_auth_status_detail(br#"{"loggedIn":false}"#, NOW_MS),
        Some(ClaudeAuthStatus::NotSignedIn)
    );
    assert_eq!(
        status(json!({"loggedIn": true, "loginExpiresAt": at(NOW_S - 1)})),
        Some(false)
    );
    assert_eq!(
        claude_auth_status_detail(
            &serde_json::to_vec(&json!({"loggedIn": true, "loginExpiresAt": at(NOW_S - 1)}))
                .unwrap(),
            NOW_MS
        ),
        Some(ClaudeAuthStatus::Expired {
            expired_at_ms: (NOW_S - 1) * 1000,
        })
    );
    assert_eq!(
        status(json!({"loggedIn": true, "loginExpiresAt": at(NOW_S + 3600)})),
        Some(true)
    );
    assert_eq!(
        claude_auth_status_detail(
            &serde_json::to_vec(&json!({"loggedIn": true, "loginExpiresAt": at(NOW_S + 3600)}))
                .unwrap(),
            NOW_MS
        ),
        Some(ClaudeAuthStatus::SignedIn {
            login_expires_at_ms: Some((NOW_S + 3600) * 1000),
        })
    );
    assert_eq!(
        claude_auth_status_detail(br#"{"loggedIn":true}"#, NOW_MS),
        Some(ClaudeAuthStatus::SignedIn {
            login_expires_at_ms: None,
        })
    );
    assert_eq!(status(json!({"loggedIn": true})), Some(true));
    assert_eq!(
        claude_auth_status_detail(
            br#"{"loggedIn":true,"loginExpiresAt":"not a date"}"#,
            NOW_MS
        ),
        Some(ClaudeAuthStatus::SignedIn {
            login_expires_at_ms: None,
        })
    );
    assert_eq!(
        status(json!({"loggedIn": true, "loginExpiresAt": "not a date"})),
        Some(true)
    );
    let expired = ClaudeAuthStatus::Expired {
        expired_at_ms: NOW_MS,
    };
    assert_eq!(expired.signed_out_detail().unwrap().since_ms, Some(NOW_MS));
    assert_eq!(expired.login_expires_at_ms(), None);
    assert_eq!(status(json!({"authMethod": "none"})), None);
    assert_eq!(claude_auth_status(b"Not logged in", NOW_MS), None);
}

#[test]
fn registered_login_clears_login_expires_at_when_signed_out_report_applies() {
    let profile = dure_app::ProviderCredentialProfileV1 {
        schema_version: 1,
        provider_id: dure_app::ProviderIdV1::new("claude").unwrap(),
        reference_id: "acc-work".into(),
        credential_generation: "credential-v2-work".into(),
    };
    let mut login = RegisteredLoginObservationV1 {
        first_setup_open: None,
        credential_generation: "credential-v2-work".into(),
        signed_in: Some(true),
        signed_out: None,
        login_expires_at_ms: Some((NOW_S + 86_400) * 1000),
        confirmed: true,
        renewed_at_ms: Some((NOW_S - 60) * 1000),
        usage: None,
        organization: None,
        provider_identity: None,
    };
    assert_eq!(
        serde_json::to_value(&login).unwrap()["loginExpiresAtMs"],
        json!((NOW_S + 86_400) * 1000)
    );
    login.apply_signed_out_report(&ProviderRecoverySignedOutV1 {
        profile,
        signed_out_at_ms: NOW_MS,
    });
    assert_eq!(login.signed_in, Some(false));
    assert_eq!(login.login_expires_at_ms, None);
    assert!(
        serde_json::to_value(&login)
            .unwrap()
            .get("loginExpiresAtMs")
            .is_none()
    );
}

/// Recovery matches a used-up model by the name its provider gives,
/// whatever its characters; only the names a client can show are served.
#[test]
fn a_used_up_model_is_matched_by_any_name_its_provider_gives() {
    let root = tempfile::tempdir().unwrap();
    let application_home = root.path().join(".dure");
    let window_of = |model: &str, used: f64| {
        json!({"id": "w", "kind": "modelWeekly", "model": model, "usedPercent": used,
            "resetsAt": NOW_S + 6000})
    };
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-work", "capturedAt": NOW_S - 60, "attemptedAt": NOW_S - 60,
                "error": null, "windows": [
                window_of("Opus 4.1 (1M)", 100.0),
                window_of("Sonnet 4.5+", 100.0),
                window_of("Fable", 90.0),
            ]},
        ]}),
    );
    let login = observe(
        "claude",
        &ProviderLoginLocationV1 {
            application_home: &application_home,
            platform_home: root.path(),
            profile_directory: Some(&application_home.join("accounts/claude-work")),
            reference_ids: &["acc-work".into()],
        },
        NOW_MS,
    );
    assert!(login.exhausted_for_model(Some("opus")));
    assert!(login.exhausted_for_model(Some("claude-opus-4-1")));
    assert!(login.exhausted_for_model(Some("sonnet[1m]")));
    assert!(!login.exhausted_for_model(Some("fable")));
    assert_eq!(
        login.launch_window(Some("fable")).unwrap().used_percent,
        90.0
    );
    assert_eq!(
        login.launch_window(Some("opus")).unwrap().used_percent,
        100.0
    );
    let mut limit = LaunchLimit {
        window: "weekly",
        identity: Some(("model", "Fable".into())),
        scope: Some("Fable".into()),
        resets_at_ms: NOW_MS + 1000,
    };
    let (matching, models): MoveWindow<'_> = (&limit, &[Some("fable".into()), Some("opus".into())]);
    assert_eq!(
        login
            .move_window(matching, &models[..1])
            .unwrap()
            .used_percent,
        90.
    );
    assert_eq!(
        login.move_window(matching, models).unwrap().used_percent,
        100.
    );
    let mut mixed = login.clone();
    let mut general = mixed.usage.model_weekly[0].window;
    general.used_percent = 99.;
    mixed.usage.weekly = Some(general);
    let older = NOW_MS - 40 * 60_000;
    for model in &mut mixed.usage.model_weekly {
        model.window.captured_at_ms = older;
    }
    limit.identity = None;
    let room = mixed.move_window(&limit, &[Some("fable".into())]).unwrap();
    assert_eq!((room.used_percent, room.captured_at_ms), (99., older));
    // Only agents whose models have no weekly limit of their own can spare
    // the used-up ones; an agent without a selected model may run any.
    for (models, spares_other_model) in [
        (vec![Some("haiku")], true),
        (vec![Some("fable")], false),
        (vec![Some("haiku"), Some("fable")], false),
        (vec![None], false),
    ] {
        assert_eq!(
            mixed.week(&models, NOW_MS),
            Some(dure_app::ProviderAccountWeekV1 {
                ends_at_ms: (NOW_S + 6000) * 1000,
                spares_other_model,
            })
        );
    }
    assert_eq!(login.week(&[Some("haiku")], NOW_MS), None);
    let mut ended = login.clone();
    ended.usage.reset_windows = vec![ResetUsageWindowV1 {
        kind: ResetWindowKindV1::Weekly,
        name: None,
        reset_at_ms: NOW_MS - 1000,
        captured_at_ms: NOW_MS - 60_000,
    }];
    assert_eq!(
        ended.week(&[None], NOW_MS).unwrap().ends_at_ms,
        NOW_MS + dure_app::ProviderAccountWeekV1::LENGTH_MS
    );
    limit.identity = Some(("model", "Unknown".into()));
    assert!(login.move_window(&limit, &[Some("fable".into())]).is_none());
    assert_eq!(login.launch_window(None), None);
    assert_eq!(
        json!(login.launch_limit(Some("opus"), NOW_MS)),
        json!({"window":"weekly","scope":"this model","resetsAtMs":(NOW_S + 6000) * 1000})
    );
    let served = serde_json::to_value(&login.usage).unwrap();
    assert_eq!(
        served["modelWeekly"],
        json!([{"model": "Fable", "usedPercent": 90.0, "resetsAtMs": (NOW_S + 6000) * 1000,
            "capturedAtMs": (NOW_S - 60) * 1000}])
    );
}

/// The window that limits a login is the fullest current 5-hour or weekly
/// window the check reports, however many it reports of each kind.
#[test]
fn the_limiting_window_is_the_fullest_the_check_reports() {
    let root = tempfile::tempdir().unwrap();
    let application_home = root.path().join(".dure");
    let window_of = |kind: &str, used: f64, reset: i64| json!({"id": "w", "kind": kind, "model": null, "usedPercent": used, "resetsAt": reset});
    write(
        &application_home.join(CLAUDE_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-work", "capturedAt": NOW_S - 60, "attemptedAt": NOW_S - 60,
                "error": null, "windows": [
                window_of("fiveHour", 99.0, NOW_S - 1),
                window_of("fiveHour", 30.0, NOW_S + 600),
                window_of("weekly", 20.0, NOW_S + 6000),
                window_of("weekly", 100.0, NOW_S + 3000),
            ]},
        ]}),
    );
    let login = observe(
        "claude",
        &ProviderLoginLocationV1 {
            application_home: &application_home,
            platform_home: root.path(),
            profile_directory: Some(&application_home.join("accounts/claude-work")),
            reference_ids: &["acc-work".into()],
        },
        NOW_MS,
    );
    assert_eq!(
        login.usage.five_hour,
        Some(window(30.0, Some(NOW_S + 600), NOW_S - 60))
    );
    assert_eq!(
        login.usage.weekly,
        Some(window(100.0, Some(NOW_S + 3000), NOW_S - 60))
    );
    assert_eq!(
        login.limit_reading(),
        Some((Some(100.0), (NOW_S - 60) * 1000))
    );
    assert_eq!(
        login.week_left(None, NOW_MS),
        Some((0, Some((NOW_S + 3000) * 1000)))
    );
    assert_eq!(login.used_up_until(NOW_MS), Some((NOW_S + 3000) * 1000));
}

/// The listing shows sign-in as `dure recovery get` has: from the stored
/// credential and the provider's answer, for every pair of them.
#[test]
fn the_listing_shows_sign_in_from_the_stored_login_and_the_provider() {
    let unknown = StoredLoginV1::default();
    assert_eq!(listed_sign_in(unknown.present, None), None);
    assert!(!unknown.covers_every_store);
    assert_eq!(unknown.written_at_ms, None);
    assert!(
        !ProviderLoginObservationV1::default()
            .allows_alternative(&AgentExecutionProfileV1::ProviderDefault)
    );
    for (stored, status, listed) in [
        // A confirmed-missing credential is signed out, whatever the answer.
        (Some(false), None, Some(false)),
        (Some(false), Some(false), Some(false)),
        (Some(false), Some(true), Some(false)),
        // A stored credential is signed in unless the provider says not.
        (Some(true), None, Some(true)),
        (Some(true), Some(false), Some(false)),
        (Some(true), Some(true), Some(true)),
        // An unreadable store can be why the provider finds no login.
        (None, None, None),
        (None, Some(false), None),
        (None, Some(true), Some(true)),
    ] {
        assert_eq!(
            listed_sign_in(stored, status),
            listed,
            "{stored:?} {status:?}"
        );
    }
}

/// `security find-generic-password` lists an item's attributes; an item it
/// does not find prints nothing here.
#[test]
fn the_keychain_says_when_a_login_was_written() {
    let attributes = br#"keychain: "/Users/person/Library/Keychains/login.keychain-db"
class: "genp"
attributes:
    "cdat"<timedate>=0x32303236313230383036343032345A00  "20261201000000Z\000"
    "mdat"<timedate>=0x32303236313230383036343032345A00  "20261208064024Z\000"
    "svce"<blob>="Claude Code-credentials"
"#;
    assert_eq!(
        keychain_item_written_at_ms(attributes),
        Some(1_796_712_024_000)
    );
    assert_eq!(keychain_item_written_at_ms(b""), None);
    assert_eq!(
        keychain_item_written_at_ms(br#"    "mdat"<timedate>=<NULL>"#),
        None
    );
}

/// The organization a login signs in to and whose its plan makes it, from
/// each provider's own record of the login: Claude's `oauthAccount`, and the
/// plan claim of the ID token Codex stored. A plan Dure does not know has no
/// kind, and a name unfit to show is left out.
#[test]
fn each_provider_reports_its_logins_organization_and_plan() {
    use base64::Engine as _;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let claude = |name: &str, account: Value| {
        let profile = application_home.join(format!("accounts/claude-{name}"));
        write(
            &profile.join(".claude.json"),
            &json!({ "oauthAccount": account }),
        );
        observe(
            "claude",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory: Some(&profile),
                reference_ids: &[],
            },
            NOW_MS,
        )
        .organization
    };
    let organization = |id: &str, name: Option<&str>, plan: Option<&str>, kind| {
        Some(ProviderOrganizationV1 {
            id: id.into(),
            name: name.map(str::to_owned),
            plan: plan.map(str::to_owned),
            kind,
        })
    };
    assert_eq!(
        claude(
            "max",
            json!({"accountUuid": "a", "organizationUuid": "org-max",
                "organizationName": "  Personal  ", "organizationType": "claude_max"})
        ),
        organization(
            "org-max",
            Some("Personal"),
            Some("claude_max"),
            Some(ProviderOrganizationKindV1::Personal)
        )
    );
    assert_eq!(
        claude(
            "team",
            json!({"organizationUuid": "org-team", "organizationName": "Line\nbreak",
                "organizationType": "claude_enterprise"})
        ),
        organization(
            "org-team",
            None,
            Some("claude_enterprise"),
            Some(ProviderOrganizationKindV1::Company)
        )
    );
    assert_eq!(
        claude(
            "console",
            json!({"organizationUuid": "org-api", "organizationType": "api_console"})
        ),
        organization("org-api", None, Some("api_console"), None)
    );
    assert_eq!(claude("no-org", json!({"accountUuid": "a"})), None);

    let codex = |name: &str, plan: Option<&str>| {
        let profile = application_home.join(format!("accounts/codex-{name}"));
        let claims = json!({"https://api.openai.com/auth": {"chatgpt_plan_type": plan}});
        let token = format!(
            "header.{}.signature",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        write(
            &profile.join("auth.json"),
            &json!({"tokens": {"account_id": format!("workspace-{name}"), "id_token": token}}),
        );
        observe(
            "codex",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory: Some(&profile),
                reference_ids: &[],
            },
            NOW_MS,
        )
        .organization
    };
    assert_eq!(
        codex("plus", Some("plus")),
        organization(
            "workspace-plus",
            None,
            Some("plus"),
            Some(ProviderOrganizationKindV1::Personal)
        )
    );
    assert_eq!(
        codex("promax", Some("promax")),
        organization(
            "workspace-promax",
            None,
            Some("promax"),
            Some(ProviderOrganizationKindV1::Personal)
        )
    );
    assert_eq!(
        codex("business", Some("business")),
        organization(
            "workspace-business",
            None,
            Some("business"),
            Some(ProviderOrganizationKindV1::Company)
        )
    );
    assert_eq!(
        codex("unknown", None),
        organization("workspace-unknown", None, None, None)
    );
}

#[test]
fn antigravity_serves_each_quota_of_a_dure_account_and_nothing_for_the_person_s_own_login() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let profile = application_home.join("accounts/antigravity-work");
    let bucket = |group: &str, window: &str, used: f64, resets_at: Option<i64>| {
        json!({"id": format!("{group}-{window}"), "name": "Quota", "group": group,
            "window": window, "usedPercent": used, "resetsAt": resets_at})
    };
    write(
        &application_home.join(ANTIGRAVITY_USAGE_CHECK),
        &json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-work", "capturedAt": NOW_S - 100, "attemptedAt": NOW_S - 100,
                "error": null, "buckets": [
                    bucket("Gemini Models", "5h", 30.0, Some(NOW_S + 60)),
                    bucket("Gemini Models", "weekly", 55.0, Some(NOW_S - 10)),
                    bucket("Claude and GPT models", "weekly", 0.0, None)]},
            {"credentialId": "acc-out", "capturedAt": NOW_S - 900, "attemptedAt": NOW_S - 10,
                "error": ANTIGRAVITY_NOT_SIGNED_IN, "buckets": []},
            // Never written by the app; served for nothing all the same.
            {"credentialId": null, "capturedAt": NOW_S - 100, "attemptedAt": NOW_S - 100,
                "error": null, "buckets": [bucket("Gemini Models", "5h", 99.0, None)]},
        ]}),
    );
    let observe_at = |profile_directory, ids: &[&str]| {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        observe(
            "antigravity",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory,
                reference_ids: &ids,
            },
            NOW_MS,
        )
    };
    let captured = NOW_S - 100;
    assert_eq!(
        observe_at(Some(&profile), &["acc-work"]),
        ProviderLoginObservationV1 {
            pay_by_use: false,
            usage: LoginUsageV1 {
                captured_at_ms: Some(captured * 1000),
                source: Some(UsageSourceV1::Check),
                group_windows: vec![
                    GroupUsageWindowV1 {
                        group: "Gemini Models".into(),
                        window: "5h".into(),
                        usage: window(30.0, Some(NOW_S + 60), captured),
                    },
                    GroupUsageWindowV1 {
                        group: "Claude and GPT models".into(),
                        window: "weekly".into(),
                        usage: window(0.0, None, captured),
                    },
                ],
                // The Gemini weekly window reset since; its group is still
                // one the reading names, and the expired bucket stays internal
                // in `reset_group_windows` (omitted from the serialized wire).
                quota_groups: vec!["Claude and GPT models".into(), "Gemini Models".into()],
                reset_group_windows: vec![GroupUsageWindowV1 {
                    group: "Gemini Models".into(),
                    window: "weekly".into(),
                    usage: window(55.0, Some(NOW_S - 10), captured),
                }],
                last_check: Some(UsageCheckV1 {
                    checked_at_ms: captured * 1000,
                    error: None,
                }),
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        }
    );
    // The Gemini weekly quota reset since the reading, so it is left out.
    let served = serde_json::to_value(&observe_at(Some(&profile), &["acc-work"]).usage).unwrap();
    assert!(served.get("resetGroupWindows").is_none());
    assert!(served.get("staleUnknownGroups").is_none());
    assert_eq!(
        served["groupWindows"][0],
        json!({"group": "Gemini Models", "window": "5h", "usedPercent": 30.0,
            "resetsAtMs": (NOW_S + 60) * 1000, "capturedAtMs": captured * 1000})
    );
    // Its group is still served: the app reads a model's group over them all.
    assert_eq!(
        served["quotaGroups"],
        json!(["Claude and GPT models", "Gemini Models"])
    );
    // A quota of one group of models never stands for the whole account.
    assert_eq!(
        observe_at(Some(&profile), &["acc-work"]).limit_reading(),
        Some((None, captured * 1000))
    );
    assert_eq!(
        observe_at(Some(&profile), &["acc-out"]).signed_in,
        Some(false)
    );
    // A login in the account's folder now is a sign-in since that check, only
    // once both of agy's unified login files are present (#2645).
    let login = profile.join(".gemini/antigravity-cli/antigravity-oauth-token-unified");
    fs::create_dir_all(login.parent().unwrap()).unwrap();
    fs::write(&login, b"fixture").unwrap();
    assert_eq!(
        observe_at(Some(&profile), &["acc-out"]).signed_in,
        Some(false)
    );
    fs::write(
        profile.join(".gemini/antigravity-cli/antigravity-oauth-token-unified-session"),
        b"",
    )
    .unwrap();
    assert_eq!(observe_at(Some(&profile), &["acc-out"]).signed_in, None);
    assert_eq!(observe_at(None, &[]), ProviderLoginObservationV1::default());
}

/// #2859: the app can keep a login under an ID of its own that this backend
/// never registered, as it does for one it added or one added by a name. The
/// login's folder is the same for both, so a reading that names it is read.
#[test]
fn a_reading_is_the_logins_by_its_registered_id_or_its_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    for (provider, file, reading) in [
        (
            "claude",
            CLAUDE_USAGE_CHECK,
            json!({"windows": [{"id": "w", "kind": "weekly", "model": null,
                "usedPercent": 40.0, "resetsAt": NOW_S + 600}]}),
        ),
        (
            "codex",
            CODEX_USAGE_CHECK,
            json!({"rateLimits": [{"limitId": "codex",
                "usedPercentWeekly": 40.0, "weeklyResetsAt": NOW_S + 600}]}),
        ),
        (
            "antigravity",
            ANTIGRAVITY_USAGE_CHECK,
            json!({"buckets": [{"id": "g", "name": "Quota", "group": "Gemini Models",
                "window": "weekly", "usedPercent": 40.0, "resetsAt": NOW_S + 600}]}),
        ),
    ] {
        let entry = |id: Value, folder: Value, captured_at: i64| {
            let mut entry = reading.clone();
            entry["credentialId"] = id;
            entry["profileDirectoryName"] = folder;
            entry["capturedAt"] = json!(captured_at);
            entry["attemptedAt"] = json!(captured_at);
            entry["error"] = Value::Null;
            entry
        };
        let folder = |name: &str| format!("{provider}-{name}");
        write(
            &application_home.join(file),
            &json!({"schemaVersion": 1, "snapshots": [
                entry(json!("acc-app"), json!(folder("named")), NOW_S - 100),
                // From an app that did not record the folder.
                entry(json!("acc-earlier"), Value::Null, NOW_S - 200),
                entry(json!("acc-both"), json!(folder("both")), NOW_S - 300),
            ]}),
        );
        let captured_at = |name: &str, id: &str| {
            let directory = application_home.join("accounts").join(folder(name));
            observe(
                provider,
                &ProviderLoginLocationV1 {
                    application_home: &application_home,
                    platform_home: home,
                    profile_directory: Some(&directory),
                    reference_ids: &[id.to_owned()],
                },
                NOW_MS,
            )
            .usage
            .captured_at_ms
            .map(|at| NOW_S - at / 1000)
        };
        // Registered under its folder's name alone.
        assert_eq!(
            captured_at("named", &folder("named")),
            Some(100),
            "{provider}"
        );
        assert_eq!(
            captured_at("earlier", "acc-earlier"),
            Some(200),
            "{provider}"
        );
        assert_eq!(captured_at("both", "acc-both"), Some(300), "{provider}");
        // Another login's reading is never borrowed.
        assert_eq!(captured_at("other", &folder("other")), None, "{provider}");
        assert_eq!(
            captured_at("earlier", &folder("earlier")),
            None,
            "{provider}"
        );
    }
}

/// #1925: a model's quota group is used up while one of its windows reads
/// full and every full one resets ahead; it runs again when the last resets.
#[test]
fn a_models_group_is_used_up_until_its_last_full_window_resets() {
    let captured = NOW_S - 100;
    let group =
        |group: &str, window: &str, used: f64, resets_at_s: Option<i64>| GroupUsageWindowV1 {
            group: group.into(),
            window: window.into(),
            usage: self::window(used, resets_at_s, captured),
        };
    let reading = |windows: Vec<GroupUsageWindowV1>| ProviderLoginObservationV1 {
        usage: LoginUsageV1 {
            captured_at_ms: Some(captured * 1000),
            group_windows: windows,
            ..LoginUsageV1::default()
        },
        ..ProviderLoginObservationV1::default()
    };
    let used_up = |group: &str, resets_at_s: i64| {
        Some(UsedUpGroupV1 {
            group: group.into(),
            resets_at_ms: resets_at_s * 1000,
            captured_at_ms: captured * 1000,
        })
    };
    let full = reading(vec![
        group("Gemini Models", "5h", 100.0, Some(NOW_S + 600)),
        group("Gemini Models", "weekly", 100.0, Some(NOW_S + 7_200)),
        group("Claude and GPT models", "5h", 40.0, Some(NOW_S + 600)),
    ]);
    assert_eq!(
        full.launch_window(Some("gemini-4-neon"))
            .unwrap()
            .used_percent,
        100.0
    );
    assert_eq!(
        full.launch_window(Some("claude-sonnet-5"))
            .unwrap()
            .used_percent,
        40.0
    );
    assert_eq!(full.launch_window(Some("llama-5")), None);
    // Both Gemini windows are full: the group runs again once both reset.
    assert_eq!(
        full.used_up_group(Some("gemini-4-neon"), NOW_MS),
        used_up("Gemini Models", NOW_S + 7_200)
    );
    assert_eq!(
        full.quota_group(Some("gemini-4-neon")),
        Some("Gemini Models")
    );
    // The other group has room; a model no group names has none.
    for model in [Some("claude-sonnet-5"), Some("llama-5"), Some("o3"), None] {
        assert_eq!(full.used_up_group(model, NOW_MS), None, "{model:?}");
    }
    assert_eq!(full.quota_group(Some("llama-5")), None);
    // One full window is enough; the other has room.
    let one_full = reading(vec![
        group("Gemini Models", "5h", 30.0, Some(NOW_S + 600)),
        group("Gemini Models", "weekly", 100.0, Some(NOW_S + 7_200)),
    ]);
    assert_eq!(
        one_full.used_up_group(Some("gemini-3.1-pro"), NOW_MS),
        used_up("Gemini Models", NOW_S + 7_200)
    );
    // A full window without a reset says nothing of when it runs again.
    let unknown_reset = reading(vec![
        group("Gemini Models", "5h", 100.0, None),
        group("Gemini Models", "weekly", 100.0, Some(NOW_S + 7_200)),
    ]);
    assert_eq!(
        unknown_reset.used_up_group(Some("gemini-4-neon"), NOW_MS),
        None
    );
    let mut reversed = unknown_reset.clone();
    reversed.usage.group_windows.reverse();
    for reading in [unknown_reset, reversed] {
        assert!(
            reading
                .launch_limit(Some("gemini-4-neon"), NOW_MS)
                .is_none()
        );
    }
    assert_eq!(
        json!(full.launch_limit(Some("gemini-4-neon"), NOW_MS)),
        json!({"window":"weekly","scope":"Gemini Models","resetsAtMs":(NOW_S + 7200) * 1000})
    );
    assert_eq!(
        full.launch_limit(Some("gemini-4-neon"), NOW_MS)
            .unwrap()
            .models()
            .as_deref(),
        Some("Gemini Models")
    );
    assert!(!full.group_has_room(Some("gemini-4-neon")));
    assert!(full.group_has_room(Some("claude-sonnet-5")));
    assert!(full.launch_limit(Some("claude-sonnet-5"), NOW_MS).is_none());
    // A reset already passed is no wait; the group has room since.
    let passed = reading(vec![group("Gemini Models", "5h", 100.0, Some(NOW_S + 600))]);
    assert_eq!(
        passed.used_up_group(Some("gemini-4-neon"), (NOW_S + 600) * 1000),
        None
    );
    // A reading that names no groups decides nothing for any model.
    let none = reading(Vec::new());
    assert_eq!(none.quota_group(Some("gemini-4-neon")), None);
    assert_eq!(none.used_up_group(Some("gemini-4-neon"), NOW_MS), None);
    // A group whose windows all reset since is still named, as the app names
    // it: a model two groups name has neither, current windows or not.
    let named = |names: &[&str], windows| ProviderLoginObservationV1 {
        usage: LoginUsageV1 {
            quota_groups: names.iter().map(|name| (*name).to_owned()).collect(),
            ..reading(windows).usage
        },
        ..ProviderLoginObservationV1::default()
    };
    let stale = named(
        &["Claude and GPT models", "Gemini Models"],
        vec![group(
            "Claude and GPT models",
            "weekly",
            20.0,
            Some(NOW_S + 600),
        )],
    );
    assert_eq!(
        stale.quota_group(Some("gemini-4-neon")),
        Some("Gemini Models")
    );
    assert_eq!(stale.used_up_group(Some("gemini-4-neon"), NOW_MS), None);
    let ambiguous = named(
        &["Gemini Flash", "Gemini Models"],
        vec![group("Gemini Models", "5h", 100.0, Some(NOW_S + 600))],
    );
    assert_eq!(ambiguous.used_up_group(Some("gemini-4-neon"), NOW_MS), None);
    // Without a capture time there is no reading to date it by.
    let undated = ProviderLoginObservationV1 {
        usage: LoginUsageV1 {
            captured_at_ms: None,
            ..full.usage.clone()
        },
        ..ProviderLoginObservationV1::default()
    };
    assert_eq!(undated.used_up_group(Some("gemini-4-neon"), NOW_MS), None);
}

#[test]
fn grok_reads_the_default_plan_and_clears_signed_out_after_a_newer_login_file() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");
    let observe_default = || {
        observe(
            "grok",
            &ProviderLoginLocationV1 {
                application_home: &application_home,
                platform_home: home,
                profile_directory: None,
                reference_ids: &[],
            },
            NOW_MS,
        )
    };
    write(
        &application_home.join(GROK_USAGE_CHECK),
        &json!({
            "schemaVersion": 1,
            "snapshots": [{
                "credentialId": null,
                "capturedAt": null,
                "attemptedAt": NOW_S - 10,
                "error": GROK_NOT_SIGNED_IN,
                "signedOut": {"since": NOW_S - 60, "lastSeen": "notSignedIn"},
            }],
        }),
    );
    let missing = observe_default();
    assert_eq!(missing.signed_in, Some(false));
    assert!(missing.signed_out.is_some());

    // A login file older than the failed check does not clear the sign-out.
    let auth = home.join(".grok/auth.json");
    write(&auth, &json!({"accessToken": "old"}));
    written_at(&auth, NOW_S - 60);
    let stale = observe_default();
    assert_eq!(stale.signed_in, Some(false));
    assert_eq!(stale.signed_out, missing.signed_out);

    // A login file written after the failed check clears cached sign-out state.
    written_at(&auth, NOW_S - 5);
    let signed_in_since = observe_default();
    assert_eq!(signed_in_since.signed_in, None);
    assert_eq!(signed_in_since.signed_out, None);
}

#[test]
fn a_usage_check_stamp_tracks_the_arrival_and_removal_of_a_reading() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(ANTIGRAVITY_USAGE_CHECK);
    let stamp = || UsageCheckStampV1::of(root.path(), "antigravity").unwrap();
    let absent = stamp();
    assert!(!absent.changed());
    write(&file, &json!({}));
    assert!(absent.changed());
    let present = stamp();
    assert!(!present.changed());
    fs::remove_file(file).unwrap();
    assert!(present.changed());
}

#[test]
fn group_identity_requires_both_account_and_organization_for_claude_and_codex() {
    use base64::Engine as _;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let application_home = home.join(".dure");

    let observe_claude = |name: &str, oauth: serde_json::Value| {
        let dir = application_home.join(format!("accounts/claude-{name}"));
        write(&dir.join(".claude.json"), &json!({ "oauthAccount": oauth }));
        observe(
            "claude",
            &ProviderLoginLocationV1 {
                platform_home: home,
                application_home: &application_home,
                profile_directory: Some(&dir),
                reference_ids: &[],
            },
            NOW_MS,
        )
    };
    let claude_company = observe_claude(
        "company",
        json!({ "accountUuid": "person-1", "organizationUuid": "org-company", "organizationType": "claude_enterprise" }),
    );
    let claude_company_copy = observe_claude(
        "company-copy",
        json!({ "accountUuid": "person-1", "organizationUuid": "org-company", "organizationType": "claude_enterprise" }),
    );
    let claude_personal = observe_claude(
        "personal",
        json!({ "accountUuid": "person-1", "organizationUuid": "org-personal", "organizationType": "claude_max" }),
    );
    let claude_missing_org = observe_claude("missing-org", json!({ "accountUuid": "person-1" }));
    let claude_missing_account = observe_claude(
        "missing-account",
        json!({ "organizationUuid": "org-company" }),
    );

    assert_eq!(claude_company.account.as_deref(), Some("person-1"));
    assert_eq!(claude_personal.account.as_deref(), Some("person-1"));
    assert!(claude_company.group_identity.is_some());
    assert_eq!(
        claude_company.group_identity,
        claude_company_copy.group_identity
    );
    assert_ne!(
        claude_company.group_identity,
        claude_personal.group_identity
    );
    assert_eq!(claude_missing_org.group_identity, None);
    assert_eq!(claude_missing_account.group_identity, None);

    let observe_codex = |name: &str, workspace: Option<&str>, user_id: Option<&str>| {
        let dir = application_home.join(format!("accounts/codex-{name}"));
        let mut auth_claims = serde_json::Map::new();
        auth_claims.insert("chatgpt_plan_type".into(), json!("team"));
        if let Some(user_id) = user_id {
            auth_claims.insert("chatgpt_user_id".into(), json!(user_id));
        }
        let token = format!(
            "header.{}.signature",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(json!({ "https://api.openai.com/auth": auth_claims }).to_string())
        );
        let mut tokens = serde_json::Map::new();
        if let Some(workspace) = workspace {
            tokens.insert("account_id".into(), json!(workspace));
        }
        tokens.insert("id_token".into(), json!(token));
        write(&dir.join("auth.json"), &json!({ "tokens": tokens }));
        observe(
            "codex",
            &ProviderLoginLocationV1 {
                platform_home: home,
                application_home: &application_home,
                profile_directory: Some(&dir),
                reference_ids: &[],
            },
            NOW_MS,
        )
    };
    let codex_user_1 = observe_codex("u1", Some("ws-shared"), Some("user-1"));
    let codex_user_1_copy = observe_codex("u1-copy", Some("ws-shared"), Some("user-1"));
    let codex_user_2 = observe_codex("u2", Some("ws-shared"), Some("user-2"));
    let codex_missing_user = observe_codex("no-user", Some("ws-shared"), None);
    let codex_missing_ws = observe_codex("no-ws", None, Some("user-1"));

    // `account` stays the workspace ID (`own` is unchanged).
    assert_eq!(codex_user_1.account.as_deref(), Some("ws-shared"));
    assert_eq!(codex_user_2.account.as_deref(), Some("ws-shared"));
    assert!(codex_user_1.group_identity.is_some());
    assert_eq!(
        codex_user_1.group_identity,
        codex_user_1_copy.group_identity
    );
    assert_ne!(codex_user_1.group_identity, codex_user_2.group_identity);
    assert_eq!(codex_missing_user.group_identity, None);
    assert_eq!(codex_missing_ws.group_identity, None);
}
