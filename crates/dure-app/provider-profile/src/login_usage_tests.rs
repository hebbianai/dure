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
    assert_eq!(five_hour(&newer_check), Some(12.0));

    check(Some(NOW_S - 300));
    let tie = read();
    assert_eq!(tie.captured_at_ms, Some((NOW_S - 300) * 1000));
    assert_eq!(five_hour(&tie), Some(12.0));

    check(Some(NOW_S - 400));
    let newer_line = read();
    assert_eq!(newer_line.captured_at_ms, Some((NOW_S - 300) * 1000));
    assert_eq!(five_hour(&newer_line), Some(70.0));
    assert_eq!(newer_line.model_weekly.len(), 1);

    check(None);
    let never_checked = read();
    assert_eq!(never_checked.captured_at_ms, Some((NOW_S - 300) * 1000));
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
