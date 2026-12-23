use super::*;
use crate::usage_check::collector::apply_check as apply_probe_result;

type CodexUsageSnapshot = crate::usage_check::AccountUsageSnapshot<CodexUsageReading>;

/// A profile with a login, read by a stand-in `codex` whose App Server
/// answers the initialize, then runs `answers`, a shell script that reads
/// each further request with `read_request`. Returns the probe's result
/// and every request the stand-in read.
async fn probe_with_app_server(
    answers: &str,
) -> (
    Result<CodexUsageReading, &'static str>,
    Vec<serde_json::Value>,
) {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let codex_home = directory.path().join("codex-home");
    std::fs::create_dir(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), b"{}\n").unwrap();
    let executable = directory.path().join("codex");
    let script = format!(
        r#"#!/bin/sh
[ "$#" -eq 3 ] && [ "$1" = "app-server" ] && [ "$2" = "-c" ] && [ "$3" = "features.plugins=false" ] || exit 64
read_request() {{ IFS= read -r request && printf '%s\n' "$request" >> "$0.requests"; }}
read_request || exit 65
printf '%s\n' '{{"id":1,"result":{{}}}}'
read_request || exit 66
read_request || exit 67
{answers}
"#
    );
    // Write through a short-lived child process so no sibling test thread's
    // fork can inherit a writable descriptor and fail execve with ETXTBSY.
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", r#"umask 077 && printf '%s' "$1" > "$2""#, "sh"])
        .arg(&script)
        .arg(&executable)
        .status()
        .unwrap();
    assert!(status.success(), "write codex probe fixture: {status}");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();

    let command = LaunchCommand {
        executable: executable.clone(),
        environment: BTreeMap::new(),
    };
    let result = probe_profile(
        &command,
        "1.2.3",
        directory.path(),
        directory.path(),
        &codex_home,
    )
    .await;
    let requests = std::fs::read_to_string(executable.with_extension("requests"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (result, requests)
}

#[tokio::test]
async fn profile_probe_uses_only_the_app_server_interface() {
    let (limits, requests) = probe_with_app_server(
        r#"printf '%s\n' '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":21,"resetsAt":10},"secondary":{"usedPercent":34,"resetsAt":20}},"rateLimitResetCredits":{"availableCount":3,"credits":null}}}'"#,
    )
    .await;
    let limits = limits.unwrap();
    assert_eq!(limits.rate_limits[0].used_percent, Some(21.0));
    assert_eq!(limits.rate_limits[0].used_percent_weekly, Some(34.0));
    assert_eq!(limits.rate_limit_resets_available, Some(3));
    let methods = requests
        .iter()
        .map(|request| request["method"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        methods,
        ["initialize", "initialized", "account/rateLimits/read"]
    );
    // App Server is told the host's own version.
    assert_eq!(requests[0]["params"]["clientInfo"]["version"], "1.2.3");
}

/// App Server answers the limits read with an error, then reads one more
/// request and answers it with `account`.
fn failed_read_then_account(account: &str) -> String {
    format!(
        r#"printf '%s\n' '{{"id":2,"error":{{"code":-32603,"message":"failed to fetch codex rate limits"}}}}'
read_request || exit 68
printf '%s\n' '{account}'"#
    )
}

/// After a failed limits read the probe asks for the account as a launch
/// does, without a refresh.
fn asked_for_the_account(requests: &[serde_json::Value]) -> bool {
    requests.last()
        == Some(&serde_json::json!({
            "method": "account/read",
            "id": 3,
            "params": { "refreshToken": false },
        }))
}

/// Codex keeps a login whose refresh token is spent in auth.json, and
/// App Server then answers that it has no account (Codex 0.178.0), as a
/// launch finds it (#2379).
#[tokio::test]
async fn a_login_app_server_cannot_use_is_an_expired_login() {
    let (result, requests) = probe_with_app_server(&failed_read_then_account(
        r#"{"id":3,"result":{"account":null,"userId":null,"requiresOpenaiAuth":true,"workspaceRouting":null}}"#,
    ))
    .await;
    assert_eq!(result.unwrap_err(), LOGIN_EXPIRED);
    assert!(asked_for_the_account(&requests), "{requests:?}");
}

/// A refresh that failed for a passing reason leaves the account read an
/// error, and a signed-in account read says the limits read failed for
/// another reason: neither is a sign-out.
#[tokio::test]
async fn a_failed_read_of_a_usable_or_unknown_login_stays_unavailable() {
    for account in [
        r#"{"id":3,"error":{"code":-32603,"message":"workspace routing discovery unauthorized (401)"}}"#,
        r#"{"id":3,"result":{"account":{"type":"chatgpt","planType":"pro"},"requiresOpenaiAuth":true}}"#,
    ] {
        let (result, requests) = probe_with_app_server(&failed_read_then_account(account)).await;
        assert_eq!(result.unwrap_err(), UNAVAILABLE, "{account}");
        assert!(asked_for_the_account(&requests), "{requests:?}");
    }
    // An App Server that exits before it answers the account read.
    let (result, _) = probe_with_app_server(
        r#"printf '%s\n' '{"id":2,"error":{"code":-32603,"message":"failed"}}'"#,
    )
    .await;
    assert_eq!(result.unwrap_err(), UNAVAILABLE);
}

#[test]
fn sweeps_only_abandoned_marketplace_upgrade_copies() {
    let directory = tempfile::tempdir().unwrap();
    let codex_home = directory.path().join("codex-home");
    let staging = codex_home.join(".tmp/marketplaces/.staging");
    std::fs::create_dir_all(staging.join("marketplace-upgrade-a/.git")).unwrap();
    std::fs::write(staging.join("marketplace-upgrade-a/.git/HEAD"), b"ref\n").unwrap();
    std::fs::create_dir(staging.join("unrelated")).unwrap();
    std::fs::write(staging.join("marketplace-upgrade-file"), b"").unwrap();
    let outside = directory.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep"), b"").unwrap();
    std::os::unix::fs::symlink(&outside, staging.join("marketplace-upgrade-link")).unwrap();

    // A copy that may still be in use stays.
    assert_eq!(
        sweep_abandoned_marketplace_staging(&codex_home, SystemTime::now()),
        0
    );
    assert!(staging.join("marketplace-upgrade-a").exists());

    let later = SystemTime::now() + 2 * MARKETPLACE_STAGING_ABANDONED_AFTER;
    assert_eq!(sweep_abandoned_marketplace_staging(&codex_home, later), 1);
    assert!(!staging.join("marketplace-upgrade-a").exists());
    assert!(staging.join("unrelated").exists());
    assert!(staging.join("marketplace-upgrade-file").exists());
    assert!(outside.join("keep").exists());
}

#[test]
fn staging_sweep_does_not_follow_a_linked_staging_directory() {
    let directory = tempfile::tempdir().unwrap();
    let codex_home = directory.path().join("codex-home");
    std::fs::create_dir_all(codex_home.join(".tmp/marketplaces")).unwrap();
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(outside.join("marketplace-upgrade-a")).unwrap();
    std::os::unix::fs::symlink(&outside, codex_home.join(".tmp/marketplaces/.staging")).unwrap();
    let later = SystemTime::now() + 2 * MARKETPLACE_STAGING_ABANDONED_AFTER;
    assert_eq!(sweep_abandoned_marketplace_staging(&codex_home, later), 0);
    assert!(outside.join("marketplace-upgrade-a").exists());
}

#[test]
fn preserves_reset_credit_count_separately_from_zero_workspace_balance() {
    let response = serde_json::json!({ "result": {
        "rateLimits": {
            "credits": { "hasCredits": false, "unlimited": false, "balance": "0" }
        },
        "rateLimitResetCredits": { "availableCount": 3, "credits": [] }
    }});
    let mut snapshot = CodexUsageSnapshot::default();
    apply_probe_result(&mut snapshot, 100, parse_rate_limits(&response));
    let json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(json["rateLimitResetsAvailable"], 3);
    assert_eq!(json["rateLimits"][0]["credits"]["balance"], "0");
}

#[test]
fn reset_credit_observations_roundtrip_retain_on_failure_and_clear_on_success() {
    let mut snapshot = CodexUsageSnapshot::default();
    for count in [3, 0] {
        let response = serde_json::json!({ "result": {
            "rateLimitResetCredits": { "availableCount": count, "credits": null }
        }});
        apply_probe_result(&mut snapshot, 100, parse_rate_limits(&response));
        let encoded = serde_json::to_string(&snapshot).unwrap();
        let decoded: CodexUsageSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.reading.rate_limit_resets_available, Some(count));
        assert_eq!(decoded.captured_at, Some(100));
        apply_probe_result(&mut snapshot, 200, Err("codex_usage_unavailable"));
        assert_eq!(snapshot.reading.rate_limit_resets_available, Some(count));
        assert_eq!(snapshot.captured_at, Some(100));
        assert!(snapshot.error.is_some());
    }
    for reset_credits in [
        serde_json::Value::Null,
        serde_json::json!({ "credits": [{ "status": "available" }] }),
        serde_json::json!({ "availableCount": -1 }),
        serde_json::json!({ "availableCount": 1.5 }),
        serde_json::json!({ "availableCount": "3" }),
    ] {
        let response = serde_json::json!({ "result": {
            "rateLimits": { "primary": { "usedPercent": 20 } },
            "rateLimitResetCredits": reset_credits
        }});
        apply_probe_result(&mut snapshot, 300, parse_rate_limits(&response));
        assert_eq!(snapshot.reading.rate_limit_resets_available, None);
        assert_eq!(snapshot.captured_at, Some(300));
        assert!(snapshot.error.is_none());
        assert_eq!(snapshot.reading.rate_limits[0].used_percent, Some(20.0));
    }
}

#[test]
fn preserves_credits_in_the_serialized_account_snapshot() {
    let response = serde_json::json!({
        "result": { "rateLimits": {
            "primary": { "usedPercent": 21 },
            "credits": { "hasCredits": true, "unlimited": false, "balance": "1250.5" }
        }}
    });
    let mut snapshot = CodexUsageSnapshot::default();
    apply_probe_result(&mut snapshot, 100, parse_rate_limits(&response));
    let json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(json["rateLimits"][0]["credits"]["balance"], "1250.5");
    apply_probe_result(&mut snapshot, 200, Err("codex_usage_unavailable"));
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap()["rateLimits"],
        json["rateLimits"]
    );
    assert_eq!(snapshot.captured_at, Some(100));
}

#[test]
fn credit_only_snapshots_survive_cache_roundtrip_and_clear_on_a_new_observation() {
    let response = serde_json::json!({ "result": { "rateLimits": {
        "credits": { "hasCredits": false, "unlimited": false, "balance": "0" }
    }}});
    let mut snapshot = CodexUsageSnapshot::default();
    apply_probe_result(&mut snapshot, 100, parse_rate_limits(&response));
    assert_eq!(snapshot.captured_at, Some(100));
    let encoded = serde_json::to_string(&snapshot).unwrap();
    let decoded: CodexUsageSnapshot = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, snapshot);
    assert_eq!(
        serde_json::to_value(&decoded).unwrap()["rateLimits"][0]["credits"]["balance"],
        "0"
    );

    let no_credits = serde_json::json!({ "result": { "rateLimits": {
        "primary": { "usedPercent": 0 }
    }}});
    apply_probe_result(&mut snapshot, 200, parse_rate_limits(&no_credits));
    assert!(serde_json::to_value(&snapshot).unwrap()["rateLimits"][0]["credits"].is_null());
    let old_cache: CodexUsageSnapshot = serde_json::from_value(serde_json::json!({
        "credentialId": null, "capturedAt": 1, "attemptedAt": 1, "error": null,
        "rateLimits": [{ "limitId": "codex", "usedPercent": 0 }]
    }))
    .unwrap();
    assert_eq!(old_cache.reading.rate_limits[0].used_percent, Some(0.0));
    assert_eq!(old_cache.reading.rate_limit_resets_available, None);
}

#[test]
fn credits_stay_with_their_bucket_and_malformed_credits_do_not_erase_limits() {
    let response = serde_json::json!({ "result": { "rateLimitsByLimitId": {
        "codex": { "primary": { "usedPercent": 10 }, "credits": { "balance": "5" } },
        "model-only": { "credits": { "hasCredits": true, "unlimited": true, "balance": null } }
    }}});
    let limits = parse_rate_limits(&response).unwrap().rate_limits;
    let json = serde_json::to_value(limits).unwrap();
    assert_eq!(json[0]["limitId"], "codex");
    assert_eq!(json[0]["usedPercent"], 10.0);
    assert!(json[0]["credits"].is_null());
    assert_eq!(json[1]["limitId"], "model-only");
    assert_eq!(json[1]["credits"]["unlimited"], true);
}

#[test]
fn parses_multi_bucket_windows_by_duration() {
    let response = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 25.0, "windowDurationMins": 300, "resetsAt": 10 },
                    "secondary": { "usedPercent": 40.0, "windowDurationMins": 10080, "resetsAt": 20 }
                },
                "codex_other": {
                    "limitId": "codex_other",
                    "limitName": "Other",
                    "primary": { "usedPercent": 12.0, "windowDurationMins": 60, "resetsAt": 30 }
                }
            }
        }
    });
    let limits = parse_rate_limits(&response).unwrap().rate_limits;
    assert_eq!(limits.len(), 2);
    assert_eq!(limits[0].used_percent, Some(25.0));
    assert_eq!(limits[0].used_percent_weekly, Some(40.0));
    assert_eq!(limits[1].limit_name.as_deref(), Some("Other"));
}

#[test]
fn parses_official_single_bucket_wrapper_and_secondary_position_fallback() {
    let response = serde_json::json!({
        "result": {
            "rateLimits": {
                "primary": { "usedPercent": 15.0, "resetsAt": 10 },
                "secondary": { "usedPercent": 35.0, "resetsAt": 20 }
            }
        }
    });
    let limits = parse_rate_limits(&response).unwrap().rate_limits;
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0].used_percent, Some(15.0));
    assert_eq!(limits[0].used_percent_weekly, Some(35.0));
}

#[test]
fn failure_keeps_the_last_success_snapshot_fields() {
    let mut snapshot = CodexUsageSnapshot {
        credential_id: Some("acc-a".into()),
        profile_directory_name: None,
        captured_at: Some(100),
        attempted_at: Some(100),
        error: None,
        renewal: None,
        reading: CodexUsageReading {
            rate_limit_resets_available: None,
            rate_limits: vec![CodexRateLimitUsage {
                limit_id: "codex".into(),
                used_percent: Some(30.0),
                ..CodexRateLimitUsage::default()
            }],
        },
    };
    apply_probe_result(&mut snapshot, 200, Err("codex_usage_unavailable"));
    assert_eq!(snapshot.captured_at, Some(100));
    assert_eq!(snapshot.attempted_at, Some(200));
    assert_eq!(snapshot.reading.rate_limits[0].used_percent, Some(30.0));
}

#[test]
fn profile_probe_filters_ambient_provider_credentials() {
    for key in [
        "OPENAI_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "CODEX_API_KEY",
        "CODEX_HOME",
        "CODEX_SQLITE_HOME",
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ] {
        assert!(is_ambient_provider_auth_environment(key));
    }
    assert!(!is_ambient_provider_auth_environment("HOME"));
    assert!(!is_ambient_provider_auth_environment("PATH"));
}

/// A real `codex`, named by `DURE_QA_CODEX_BIN`, started as the reader
/// starts it, on a profile whose `auth.json` holds no login: App Server
/// answers `initialize`, then refuses the limits read (its usage request
/// gets 401) and the account read ("plan type is required for chatgpt
/// authentication", Codex 0.180.0 on Linux). A file Codex can't use is not
/// a signed-out account, so the reader says the usage is unavailable. Run it
/// on a platform before its build says it checks Codex (#3202), with
/// network: `DURE_QA_CODEX_BIN=… cargo test -p dure-provider-profile --lib
/// -- --ignored --nocapture real_codex`.
#[tokio::test]
#[ignore = "needs a real codex: set DURE_QA_CODEX_BIN"]
async fn a_real_codex_app_server_answers_a_profile_with_no_login() {
    use std::collections::BTreeMap;
    let executable = std::env::var_os("DURE_QA_CODEX_BIN")
        .map(PathBuf::from)
        .expect("DURE_QA_CODEX_BIN names a real codex");
    let directory = tempfile::tempdir().unwrap();
    let codex_home = directory.path().join("codex-home");
    std::fs::create_dir(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), b"{}\n").unwrap();
    let command = LaunchCommand {
        executable,
        environment: BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]),
    };
    let started = std::time::Instant::now();
    let result = probe_profile(
        &command,
        "1.2.3",
        directory.path(),
        directory.path(),
        &codex_home,
    )
    .await;
    eprintln!(
        "a real codex answered {result:?} in {:?}",
        started.elapsed()
    );
    assert_eq!(result.unwrap_err(), UNAVAILABLE);
}

