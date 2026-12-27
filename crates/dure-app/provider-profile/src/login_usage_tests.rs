use super::*;

const NOW_MS: i64 = 2_000_000_000_000;

#[test]
fn equally_full_windows_reset_when_the_later_one_does() {
    let window = |used_percent, resets_at_ms| {
        Some(UsageWindowV1 {
            used_percent,
            resets_at_ms,
            captured_at_ms: NOW_MS,
        })
    };
    assert_eq!(
        fuller([
            window(100.0, Some(NOW_MS + 600)),
            window(100.0, Some(NOW_MS + 60))
        ]),
        window(100.0, Some(NOW_MS + 600))
    );
    assert_eq!(
        fuller([
            window(99.0, Some(NOW_MS + 600)),
            window(100.0, Some(NOW_MS + 60))
        ]),
        window(100.0, Some(NOW_MS + 60))
    );
    // A window that reports no reset never hides one that does.
    assert_eq!(
        fuller([window(100.0, None), window(100.0, Some(NOW_MS + 60))]),
        window(100.0, Some(NOW_MS + 60))
    );
    assert_eq!(fuller([None, None]), None);
}

/// The newer of the check's reading and the statusLine reading gives the
/// 5-hour and weekly windows over every model; a tie goes to the check, and
/// a check that never succeeded leaves them to the statusLine. The check's
/// own windows of one model stay either way.
#[test]
fn the_newer_reading_gives_the_windows_over_every_model_and_a_tie_goes_to_the_check() {
    const NOW_S: i64 = NOW_MS / 1000;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let profile = home.join("accounts/claude-work");
    let write = |path: std::path::PathBuf, value: Value| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    };
    let check = |captured_at: Option<i64>| {
        write(
            home.join(CLAUDE_USAGE_CHECK),
            serde_json::json!({"schemaVersion": 1, "snapshots": [
                {"credentialId": "acc-work", "capturedAt": captured_at,
                    "attemptedAt": NOW_S - 100, "error": null, "windows": [
                    {"id": "five_hour", "kind": "fiveHour", "model": null,
                        "usedPercent": 12.0, "resetsAt": NOW_S + 3600},
                    {"id": "seven_day_fable", "kind": "modelWeekly", "model": "Fable",
                        "usedPercent": 80.0, "resetsAt": NOW_S + 6000},
                ]},
            ]}),
        );
    };
    write(
        home.join(CLAUDE_STATUS_LINE_READINGS)
            .join("claude-work.json"),
        serde_json::json!({"captured_at": NOW_S - 300, "rate_limits": {
            "five_hour": {"used_percentage": 70.0, "resets_at": NOW_S + 3600}}}),
    );
    let reference_ids = ["acc-work".to_owned()];
    let read = || {
        read_login_usage(
            "claude",
            &LoginUsageLocation {
                application_home: home,
                profile_directory: Some(&profile),
                reference_ids: &reference_ids,
            },
            NOW_MS,
        )
        .usage
    };
    let five_hour = |usage: &LoginUsageV1| usage.five_hour.map(|window| window.used_percent);

    check(Some(NOW_S - 100));
    let newer_check = read();
    assert_eq!(newer_check.captured_at_ms, Some((NOW_S - 100) * 1000));
    assert_eq!(newer_check.source, Some(UsageSourceV1::Check));
    assert_eq!(five_hour(&newer_check), Some(12.0));

    check(Some(NOW_S - 300));
    let tie = read();
    assert_eq!(tie.captured_at_ms, Some((NOW_S - 300) * 1000));
    assert_eq!(tie.source, Some(UsageSourceV1::Check));
    assert_eq!(five_hour(&tie), Some(12.0));

    check(Some(NOW_S - 400));
    let newer_line = read();
    assert_eq!(newer_line.captured_at_ms, Some((NOW_S - 300) * 1000));
    assert_eq!(newer_line.source, Some(UsageSourceV1::StatusLine));
    assert_eq!(five_hour(&newer_line), Some(70.0));
    assert_eq!(newer_line.model_weekly.len(), 1);

    check(None);
    let never_checked = read();
    assert_eq!(never_checked.captured_at_ms, Some((NOW_S - 300) * 1000));
    assert_eq!(never_checked.source, Some(UsageSourceV1::StatusLine));
    assert_eq!(five_hour(&never_checked), Some(70.0));
    assert_eq!(
        never_checked.last_check.map(|check| check.checked_at_ms),
        Some((NOW_S - 100) * 1000)
    );
}

/// The default login reads the statusLine reading the collector keeps as
/// `default` and the check's entry without an account ID; a registered
/// login whose folder is not known, a provider the reader does not know,
/// and the person's own Antigravity login read nothing.
#[test]
fn the_default_login_reads_its_own_entries_and_an_unknown_provider_nothing() {
    const NOW_S: i64 = NOW_MS / 1000;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let readings = home.join(CLAUDE_STATUS_LINE_READINGS);
    fs::create_dir_all(&readings).unwrap();
    fs::write(
        readings.join("default.json"),
        serde_json::to_vec(
            &serde_json::json!({"captured_at": NOW_S - 60, "rate_limits": {
            "five_hour": {"used_percentage": 7.0, "resets_at": NOW_S + 3600}}}),
        )
        .unwrap(),
    )
    .unwrap();
    let location = LoginUsageLocation {
        application_home: home,
        profile_directory: None,
        reference_ids: &[],
    };
    let usage = read_login_usage("claude", &location, NOW_MS).usage;
    assert_eq!(usage.five_hour.map(|window| window.used_percent), Some(7.0));
    let unfound = ["acc-moved".to_owned()];
    assert_eq!(
        read_login_usage(
            "claude",
            &LoginUsageLocation {
                reference_ids: &unfound,
                ..location
            },
            NOW_MS,
        ),
        LoginUsageReading::default()
    );
    assert_eq!(
        read_login_usage("antigravity", &location, NOW_MS),
        LoginUsageReading::default()
    );
    assert_eq!(
        read_login_usage("gemini", &location, NOW_MS),
        LoginUsageReading::default()
    );
}

#[test]
fn signed_out_detail_preserves_earliest_timestamp_and_clears_on_newer_status_line() {
    const NOW_S: i64 = NOW_MS / 1000;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let profile = home.join("accounts/claude-work");
    fs::write(
        home.join(CLAUDE_USAGE_CHECK),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "snapshots": [{
                "credentialId": "acc-work",
                "capturedAt": NOW_S - 3600,
                "attemptedAt": NOW_S - 100,
                "error": "claude_usage_not_signed_in",
                "signedOut": { "since": NOW_S - 900, "lastSeen": "login_refused" },
                "windows": []
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let reference_ids = ["acc-work".to_owned()];
    let location = LoginUsageLocation {
        application_home: home,
        profile_directory: Some(&profile),
        reference_ids: &reference_ids,
    };
    let read = read_login_usage("claude", &location, NOW_MS);
    assert_eq!(
        read.usage.signed_out,
        Some(LoginSignedOutV1 {
            since_ms: Some((NOW_S - 900) * 1000),
            last_seen: Some(SignedOutObservation::LoginRefused),
        })
    );

    // A newer statusLine reading supersedes the earlier signed-out check.
    let status_dir = home.join(CLAUDE_STATUS_LINE_READINGS);
    fs::create_dir_all(&status_dir).unwrap();
    fs::write(
        status_dir.join("claude-work.json"),
        serde_json::to_vec(&serde_json::json!({
            "captured_at": NOW_S - 50,
            "rate_limits": { "five_hour": { "used_percentage": 5.0, "resets_at": NOW_S + 3600 } }
        }))
        .unwrap(),
    )
    .unwrap();
    let recovered = read_login_usage("claude", &location, NOW_MS);
    assert_eq!(recovered.usage.signed_out, None);
}

/// An Antigravity login whose folder is not known is read by its IDs: its
/// check records the failed attempt there, and the app says the check
/// failed rather than that nothing was observed.
#[test]
fn antigravity_reads_a_login_whose_folder_is_unknown_by_its_ids() {
    const NOW_S: i64 = NOW_MS / 1000;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    fs::write(
        home.join(ANTIGRAVITY_USAGE_CHECK),
        serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": "acc-g", "capturedAt": NOW_S - 600, "attemptedAt": NOW_S - 60,
                "error": "antigravity_usage_credential_unavailable", "buckets": []},
        ]}))
        .unwrap(),
    )
    .unwrap();
    let ids = ["acc-g".to_owned()];
    let usage = read_login_usage(
        "antigravity",
        &LoginUsageLocation {
            application_home: home,
            profile_directory: None,
            reference_ids: &ids,
        },
        NOW_MS,
    )
    .usage;
    assert_eq!(usage.captured_at_ms, Some((NOW_S - 600) * 1000));
    assert_eq!(usage.source, Some(UsageSourceV1::Check));
    assert_eq!(
        usage.last_check,
        Some(UsageCheckV1 {
            checked_at_ms: (NOW_S - 60) * 1000,
            error: Some("antigravity_usage_credential_unavailable".into()),
        })
    );
    assert!(!usage.is_unknown());
}

#[test]
fn codex_serves_each_limit_beside_its_general_one_by_its_identifier() {
    const NOW_S: i64 = NOW_MS / 1000;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let captured = NOW_S - 60;
    fs::write(
        home.join(CODEX_USAGE_CHECK),
        serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "snapshots": [
            {"credentialId": null, "capturedAt": captured, "attemptedAt": captured,
                "error": null, "rateLimits": [
                {"limitId": "codex", "usedPercent": 10.0, "resetsAt": NOW_S + 60},
                // Credits a model's own limit reports are not the account's.
                {"limitId": "codex_spark", "limitName": "GPT-5.3-Codex-Spark",
                    "credits": {"unlimited": false, "balance": "999"},
                    "usedPercent": 100.0, "resetsAt": NOW_S + 60,
                    "usedPercentWeekly": 30.0, "weeklyResetsAt": NOW_S + 600},
                // A name not fit to show leaves the limit unnamed, and a
                // window that reset since is left out.
                {"limitId": "codex_other", "limitName": "<b>Other</b>",
                    "usedPercent": 50.0, "resetsAt": NOW_S - 1,
                    "usedPercentWeekly": 5.0, "weeklyResetsAt": NOW_S + 600},
                // Every window reset since.
                {"limitId": "codex_reset", "usedPercent": 50.0, "resetsAt": NOW_S - 1},
                // An identifier, never shown, keeps no limit out.
                {"limitId": "Codex-Model", "usedPercent": 50.0, "resetsAt": NOW_S + 60},
            ]},
        ]}))
        .unwrap(),
    )
    .unwrap();
    let location = LoginUsageLocation {
        application_home: home,
        profile_directory: None,
        reference_ids: &[],
    };
    let usage = read_login_usage("codex", &location, NOW_MS).usage;
    let window = |used_percent, resets_at_s: i64| {
        Some(UsageWindowV1 {
            used_percent,
            resets_at_ms: Some(resets_at_s * 1000),
            captured_at_ms: captured * 1000,
        })
    };
    assert_eq!(usage.five_hour, window(10.0, NOW_S + 60));
    assert_eq!(usage.source, Some(UsageSourceV1::Check));
    assert_eq!(serde_json::to_value(&usage).unwrap()["source"], "check");
    assert_eq!(
        usage.separate_limits,
        [
            SeparateLimitV1 {
                name: Some("GPT-5.3-Codex-Spark".into()),
                five_hour: window(100.0, NOW_S + 60),
                weekly: window(30.0, NOW_S + 600),
            },
            SeparateLimitV1 {
                name: None,
                five_hour: None,
                weekly: window(5.0, NOW_S + 600),
            },
            SeparateLimitV1 {
                name: None,
                five_hour: window(50.0, NOW_S + 60),
                weekly: None,
            },
        ]
    );
    // The general limit alone limits the whole login.
    assert_eq!(usage.limiting_window(), window(10.0, NOW_S + 60));
    assert_eq!(usage.credits, None);
    assert_eq!(
        serde_json::to_value(&usage).unwrap()["separateLimits"][1],
        serde_json::json!({"name": null, "fiveHour": null,
            "weekly": {"usedPercent": 5.0, "resetsAtMs": (NOW_S + 600) * 1000,
                "capturedAtMs": captured * 1000}})
    );
    // A login nothing read, and other providers' logins, which have no
    // separate limits, are served as before.
    let none = serde_json::to_value(LoginUsageV1::default()).unwrap();
    assert!(none.get("separateLimits").is_none());
    assert!(none.get("source").is_none());
}

#[test]
fn a_codex_balance_is_read_only_as_a_number_of_zero_or_more() {
    let read = |balance: Value| {
        codex_credits(&serde_json::json!({"unlimited": false, "balance": balance})).balance
    };
    for (balance, expected) in [
        ("0", 0.0),
        ("1250.5", 1250.5),
        ("0.001", 0.001),
        (" 12 ", 12.0),
    ] {
        assert_eq!(read(balance.into()), Some(expected), "{balance:?}");
    }
    for balance in ["", " ", "NaN", "Infinity", "-1", "not a number"] {
        assert_eq!(read(balance.into()), None, "{balance:?}");
    }
    assert_eq!(read(Value::Null), None);
    assert!(codex_credits(&serde_json::json!({"unlimited": true, "balance": null})).unlimited);
}

/// Grok Build's cache with one entry for the person's own login: a reading a
/// minute old, changed by `entry`.
fn grok_home(entry: Value) -> tempfile::TempDir {
    const NOW_S: i64 = NOW_MS / 1000;
    let root = tempfile::tempdir().unwrap();
    let mut snapshot = serde_json::json!({
        "credentialId": null, "capturedAt": NOW_S - 60, "attemptedAt": NOW_S - 60,
        "error": null, "email": "person@example.com", "plan": "Premium",
        "period": "weekly", "usedPercent": 27.5, "resetsAt": NOW_S + 600,
        "unlimitedPastPlan": false,
    });
    for (key, value) in entry.as_object().unwrap() {
        snapshot[key] = value.clone();
    }
    fs::write(
        root.path().join(GROK_USAGE_CHECK),
        serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "snapshots": [snapshot]}))
            .unwrap(),
    )
    .unwrap();
    root
}

fn grok_usage(home: &Path, reference_ids: &[String]) -> LoginUsageReading {
    read_login_usage(
        "grok",
        &LoginUsageLocation {
            application_home: home,
            profile_directory: None,
            reference_ids,
        },
        NOW_MS,
    )
}

#[test]
fn grok_serves_its_plan_as_the_window_the_plan_starts_over_in() {
    let window = |used_percent, resets_at_ms| UsageWindowV1 {
        used_percent,
        resets_at_ms,
        captured_at_ms: NOW_MS - 60_000,
    };
    let weekly = grok_home(serde_json::json!({}));
    let usage = grok_usage(weekly.path(), &[]).usage;
    assert_eq!(usage.weekly, Some(window(27.5, Some(NOW_MS + 600_000))));
    assert!(usage.other_windows.is_empty() && usage.credits.is_none());
    // A login of another ID is not the one this file describes.
    assert!(
        grok_usage(weekly.path(), &["acc-x".to_owned()])
            .usage
            .is_unknown()
    );

    for (period, name) in [
        (Value::from("monthly"), "monthly"),
        (Value::from("Every 30 days"), "plan"),
        (Value::Null, "plan"),
    ] {
        let home = grok_home(serde_json::json!({
            "period": period, "usedPercent": 0.0, "resetsAt": null, "unlimitedPastPlan": true,
        }));
        let usage = grok_usage(home.path(), &[]).usage;
        assert_eq!(usage.weekly, None);
        // A real zero is served as one.
        assert_eq!(
            usage.other_windows,
            [OtherUsageWindowV1 {
                name: name.into(),
                window: window(0.0, None),
            }]
        );
        assert!(usage.credits.is_some_and(|credits| credits.unlimited));
        assert!(usage.paid_usage);
    }
}

#[test]
fn grok_keeps_a_reading_through_a_failed_check_but_not_without_an_account() {
    let failed = |error: &str| {
        grok_home(serde_json::json!({"attemptedAt": NOW_MS / 1000 - 1, "error": error}))
    };
    let later = failed("grok_usage_timeout");
    let reading = grok_usage(later.path(), &[]);
    assert!(reading.usage.weekly.is_some() && !reading.signed_out);
    assert_eq!(
        read_grok_account(later.path(), NOW_MS),
        Some(GrokAccountV1 {
            email: Some("person@example.com".into()),
            plan: Some("Premium".into()),
        })
    );
    for (error, signed_out) in [(GROK_NOT_SIGNED_IN, true), (GROK_UNAVAILABLE_HERE, false)] {
        let home = failed(error);
        let reading = grok_usage(home.path(), &[]);
        assert_eq!(reading.usage.captured_at_ms, None, "{error}");
        assert_eq!(reading.usage.weekly, None, "{error}");
        assert_eq!(reading.signed_out, signed_out, "{error}");
        assert_eq!(read_grok_account(home.path(), NOW_MS), None, "{error}");
    }
    // Without a reset, a reading is dropped once its period can have ended.
    const DAY_S: i64 = 24 * 60 * 60;
    for (period, days, served) in [
        (Value::from("monthly"), 27, true),
        (Value::from("monthly"), 29, false),
        (Value::Null, 0, true),
        (Value::Null, 2, false),
    ] {
        let home = grok_home(serde_json::json!({
            "period": period, "resetsAt": null,
            "capturedAt": NOW_MS / 1000 - days * DAY_S, "error": "grok_usage_timeout",
        }));
        assert_eq!(
            grok_usage(home.path(), &[]).usage.other_windows.len(),
            usize::from(served),
            "{period} {days}"
        );
    }
    // A check that never read the login has no share to serve.
    let never = grok_home(serde_json::json!({
        "capturedAt": null, "usedPercent": null, "error": "grok_usage_timeout",
    }));
    assert_eq!(grok_usage(never.path(), &[]).usage.captured_at_ms, None);
}
