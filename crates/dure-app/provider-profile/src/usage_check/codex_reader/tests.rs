use super::*;
#[cfg(unix)]
use crate::fixture_executable::write_fixture_executable;
use crate::usage_check::collector::apply_check as apply_probe_result;

type CodexUsageSnapshot = crate::usage_check::AccountUsageSnapshot<CodexUsageReading>;

/// A profile with a login, read by a stand-in `codex` whose App Server
/// answers the initialize, then runs `answers`, a shell script that reads
/// each further request with `read_request`. Returns the probe's result
/// and every request the stand-in read.
#[cfg(unix)]
async fn probe_with_app_server(
    answers: &str,
) -> (
    Result<CodexUsageReading, &'static str>,
    Vec<serde_json::Value>,
) {
    use std::collections::BTreeMap;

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
    write_fixture_executable(&executable, script);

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

#[cfg(unix)]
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

/// npm installs Codex as a script, which Windows starts only through Node.
#[cfg(windows)]
#[tokio::test]
async fn npms_codex_is_asked_for_an_accounts_limits() {
    let directory = tempfile::tempdir().unwrap();
    let codex_home = directory.path().join("codex-home");
    std::fs::create_dir(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), b"{}\n").unwrap();
    let executable = directory
        .path()
        .join("npm/node_modules/@openai/codex/bin/codex.js");
    std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
    let answers = r#"
if (process.argv.slice(2).join(" ") !== "app-server -c features.plugins=false") process.exit(64);
require("readline").createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method } = JSON.parse(line);
  if (method === "initialize") console.log(JSON.stringify({ id, result: {} }));
  if (method === "account/rateLimits/read") console.log(JSON.stringify({ id, result: { rateLimits: { primary: { usedPercent: 21, resetsAt: 10 } } } }));
});
"#;
    std::fs::write(&executable, answers).unwrap();
    let command = LaunchCommand {
        executable,
        environment: std::env::vars().collect(),
    };
    let limits = probe_profile(
        &command,
        "1.2.3",
        directory.path(),
        directory.path(),
        &codex_home,
    )
    .await
    .unwrap();
    assert_eq!(limits.rate_limits[0].used_percent, Some(21.0));
}

/// App Server answers the limits read with an error, then reads one more
/// request and answers it with `account`.
#[cfg(unix)]
fn failed_read_then_account(account: &str) -> String {
    format!(
        r#"printf '%s\n' '{{"id":2,"error":{{"code":-32603,"message":"failed to fetch codex rate limits"}}}}'
read_request || exit 68
printf '%s\n' '{account}'"#
    )
}

/// After a failed limits read the probe asks for the account as a launch
/// does, without a refresh.
#[cfg(unix)]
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
#[cfg(unix)]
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
#[cfg(unix)]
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
    #[cfg(unix)]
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

#[cfg(unix)]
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
        pace: Default::default(),
        credential_id: Some("acc-a".into()),
        profile_directory_name: None,
        captured_at: Some(100),
        attempted_at: Some(100),
        error: None,
        signed_out: None,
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
    #[cfg(windows)]
    assert!(is_ambient_provider_auth_environment("OpenAI_Api_Key"));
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

/// A real `codex`, named by `DURE_QA_CODEX_BIN`, read by the usage check in
/// two registered accounts Dure never started in. App Server installs its
/// system skills into CODEX_HOME when it starts. Started in the folder as the
/// reader used to start it, it leaves the folder its own `skills`, of exactly
/// the shape that is set aside, and the next read sets it aside; read as the
/// reader reads now, the folder keeps its link and starts (#3866). Run it as
/// the test above, with network.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs a real codex: set DURE_QA_CODEX_BIN"]
async fn a_real_codex_read_leaves_an_unstarted_account_able_to_start() {
    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;
    let executable = std::env::var_os("DURE_QA_CODEX_BIN")
        .map(PathBuf::from)
        .expect("DURE_QA_CODEX_BIN names a real codex");
    let command = LaunchCommand {
        executable,
        environment: BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]),
    };
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let folder = unstarted_account(&home);
    let before = home.join(".dure/accounts/codex-bea");
    std::fs::create_dir_all(&before).unwrap();
    std::fs::write(before.join("auth.json"), b"{}\n").unwrap();

    let _ = probe_profile(&command, "1.2.3", &home, directory.path(), &before).await;
    let own = std::fs::symlink_metadata(before.join("skills")).unwrap();
    assert!(own.is_dir() && !own.file_type().is_symlink());
    assert!(
        crate::regenerated_copy::CODEX_SYSTEM_SKILLS
            .found_at(&before.join("skills"))
            .is_some(),
        "Codex left another shape: {:?}",
        std::fs::read_dir(before.join("skills"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>()
    );
    let _ = read_profile(&command, "1.2.3", &home, directory.path(), true, &before).await;
    crate::check_provider_profile_links("codex", &home, &before).unwrap();
    assert!(
        std::fs::symlink_metadata(before.join("skills"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let reading = read_profile(&command, "1.2.3", &home, directory.path(), true, &folder).await;
    eprintln!("read with its links: {reading:?}");
    crate::check_provider_profile_links("codex", &home, &folder).unwrap();
    // Every running Codex sees the shared skills: a read that rewrote them
    // would tell each one its skills changed, every poll.
    let marker = home.join(".codex/skills/.system/.codex-system-skills.marker");
    let written = std::fs::metadata(&marker).unwrap();
    let _ = read_profile(&command, "1.2.3", &home, directory.path(), true, &folder).await;
    let again = std::fs::metadata(&marker).unwrap();
    assert_eq!(
        (written.ino(), written.mtime(), written.mtime_nsec()),
        (again.ino(), again.mtime(), again.mtime_nsec())
    );
}

/// A stand-in `codex` whose App Server first installs system skills into its
/// CODEX_HOME, as Codex 0.180.0 does when it starts, then answers a read.
#[cfg(unix)]
fn system_skills_codex(directory: &Path) -> LaunchCommand {
    let executable = directory.join("codex");
    let script = r#"#!/bin/sh
: > "$0.started"
mkdir -p "$CODEX_HOME/skills/.system" && : > "$CODEX_HOME/skills/.system/.codex-system-skills.marker" || exit 63
IFS= read -r request || exit 65
printf '%s\n' '{"id":1,"result":{}}'
IFS= read -r request || exit 66
IFS= read -r request || exit 67
printf '%s\n' '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":21,"resetsAt":10},"secondary":{"usedPercent":34,"resetsAt":20}},"rateLimitResetCredits":{"availableCount":3,"credits":null}}}'
"#;
    write_fixture_executable(&executable, script);
    LaunchCommand {
        executable,
        environment: std::collections::BTreeMap::new(),
    }
}

/// A registered account Dure never started in, with only its login.
fn unstarted_account(home: &Path) -> PathBuf {
    let folder = home.join(".dure/accounts/codex-ada");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("auth.json"), b"{}\n").unwrap();
    folder
}

#[cfg(windows)]
#[tokio::test]
async fn the_default_login_and_an_account_reach_the_probe_on_windows() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let default = home.join(".codex");
    std::fs::create_dir(&default).unwrap();
    std::fs::write(default.join("auth.json"), b"{}").unwrap();
    let missing = LaunchCommand {
        executable: home.join("missing.exe"),
        environment: Default::default(),
    };
    assert_eq!(
        read_profile(&missing, "1.2.3", home, &default, false, &default)
            .await
            .unwrap_err(),
        "codex_usage_probe_spawn_failed"
    );
    assert!(!home.join(".dure").exists());
    let account = unstarted_account(home);
    assert_eq!(
        read_profile(&missing, "1.2.3", home, &default, true, &account)
            .await
            .unwrap_err(),
        "codex_usage_probe_spawn_failed"
    );
    // The account got its links to the shared state first, and kept its login.
    assert_eq!(
        dunce::canonicalize(account.join("skills")).unwrap(),
        dunce::canonicalize(default.join("skills")).unwrap()
    );
    let sign_in = account.join("auth.json");
    assert_eq!(std::fs::read(&sign_in).unwrap(), b"{}\n");
    // Codex is started on a sign-in as a launch would leave it, or not at all.
    let closed = || {
        dure_private_files::Entry::at(&sign_in)
            .unwrap()
            .owner_only()
    };
    let dure = home.join(".dure");
    let copy = account.join(".tmp/marketplaces/.staging/marketplace-upgrade-a");
    for (open, rights, answer, kept_closed) in [
        (&sign_in, "R", "codex_usage_probe_spawn_failed", true),
        (&sign_in, "M", UNAVAILABLE, false),
        (&dure, "M", UNAVAILABLE, true),
    ] {
        abandon(&copy);
        crate::windows_tests::others(open, Some(rights));
        assert_eq!(
            read_profile(&missing, "1.2.3", home, &default, true, &account)
                .await
                .unwrap_err(),
            answer
        );
        assert_eq!(closed(), kept_closed, "{rights}");
        // Nothing is removed in a folder that others may have changed.
        assert_eq!(copy.exists(), rights == "M", "{rights}");
        crate::windows_tests::others(open, None);
    }
}

/// A copy of a marketplace that was left behind two hours ago.
fn abandon(copy: &Path) {
    std::fs::create_dir_all(copy).unwrap();
    #[cfg(unix)]
    let folder = std::fs::File::open(copy).unwrap();
    #[cfg(windows)]
    let folder = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let mut open = std::fs::OpenOptions::new();
        open.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        open.open(copy).unwrap()
    };
    let left = SystemTime::now() - 2 * MARKETPLACE_STAGING_ABANDONED_AFTER;
    folder.set_modified(left).unwrap();
}

/// The copies fill the disk of an account Codex isn't started on, too.
#[tokio::test]
async fn abandoned_copies_go_from_an_account_whose_links_cannot_be_made() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path();
    let default = home.join(".codex");
    std::fs::create_dir(&default).unwrap();
    let account = unstarted_account(home);
    std::fs::create_dir(account.join("skills")).unwrap();
    std::fs::write(account.join("skills/own"), b"").unwrap();
    let copy = account.join(".tmp/marketplaces/.staging/marketplace-upgrade-a");
    abandon(&copy);
    let missing = LaunchCommand {
        executable: home.join("missing"),
        environment: Default::default(),
    };
    let read = read_profile(&missing, "1.2.3", home, &default, true, &account).await;
    assert_eq!(read.unwrap_err(), UNAVAILABLE);
    assert!(!copy.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_read_leaves_an_unstarted_account_able_to_start() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let folder = unstarted_account(&home);
    let command = system_skills_codex(directory.path());

    let reading = read_profile(&command, "1.2.3", &home, directory.path(), true, &folder).await;

    assert_eq!(reading.unwrap().rate_limits[0].used_percent, Some(21.0));
    // App Server's skills went through the folder's link into Codex's own
    // home, so the launch's check of the folder still passes (#3866).
    assert!(
        std::fs::symlink_metadata(folder.join("skills"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        home.join(".codex/skills/.system/.codex-system-skills.marker")
            .is_file()
    );
    crate::check_provider_profile_links("codex", &home, &folder).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_whose_links_cannot_be_made_is_not_started_in() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let folder = unstarted_account(&home);
    std::fs::create_dir_all(folder.join("sessions/2026")).unwrap();
    let command = system_skills_codex(directory.path());

    let reading = read_profile(&command, "1.2.3", &home, directory.path(), true, &folder).await;

    assert_eq!(reading.unwrap_err(), UNAVAILABLE);
    assert!(!command.executable.with_extension("started").exists());
    assert!(!folder.join("skills").exists());
}

#[tokio::test]
async fn a_folder_with_no_login_is_signed_out_and_gets_no_links() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let folder = unstarted_account(&home);
    std::fs::remove_file(folder.join("auth.json")).unwrap();
    std::fs::create_dir_all(folder.join("sessions/2026")).unwrap();
    #[cfg(windows)]
    let command = LaunchCommand {
        executable: directory.path().join("never-started.exe"),
        environment: Default::default(),
    };
    #[cfg(unix)]
    let command = system_skills_codex(directory.path());

    let reading = read_profile(&command, "1.2.3", &home, directory.path(), true, &folder).await;

    assert_eq!(reading.unwrap_err(), NOT_SIGNED_IN);
    assert!(!command.executable.with_extension("started").exists());
    assert!(!home.join(".dure/accounts/.overlay-locks").exists());
    assert!(!home.join(".codex").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_missing_file_for_a_keyring_login_never_reports_signed_out_or_starts_codex() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let folder = home.join(".codex");
    let system = folder.join("etc/codex");
    std::fs::create_dir_all(&system).unwrap();
    let command = system_skills_codex(directory.path());
    for store in ["keyring", "auto", "other"] {
        std::fs::write(
            system.join("config.toml"),
            format!("cli_auth_credentials_store = '{store}'"),
        )
        .unwrap();
        let result = read_profile(&command, "1.2.3", &home, directory.path(), false, &folder).await;
        assert_eq!(result.unwrap_err(), UNAVAILABLE);
        let result = probe_profile(&command, "1.2.3", &home, directory.path(), &folder).await;
        assert_eq!(result.unwrap_err(), UNAVAILABLE);
        assert!(!command.executable.with_extension("started").exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn only_a_folder_in_an_account_root_gets_links() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    for folder in [
        home.join("elsewhere/codex-ada"),
        home.join(".dure/accounts/claude-ada"),
    ] {
        std::fs::create_dir_all(&folder).unwrap();
        let refused =
            crate::overlay_topology::link_provider_profile_shared_state("codex", &home, &folder)
                .unwrap_err();
        assert!(
            refused.starts_with("credential_directory_untrusted:"),
            "{refused}"
        );
        assert!(!folder.join("skills").exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_default_login_is_read_in_codex_home_with_no_links() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let codex_home = home.join(".codex");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), b"{}\n").unwrap();
    let command = system_skills_codex(directory.path());

    let reading = read_profile(
        &command,
        "1.2.3",
        &home,
        directory.path(),
        false,
        &codex_home,
    )
    .await;

    assert_eq!(reading.unwrap().rate_limits[0].used_percent, Some(21.0));
    assert!(codex_home.join("skills/.system").is_dir());
    assert!(!home.join(".overlay-locks").exists());
}
