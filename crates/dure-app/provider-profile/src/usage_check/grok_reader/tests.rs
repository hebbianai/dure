use super::*;
use std::collections::BTreeMap;

/// The shape of `grok usage --json` (2.0.25), with made-up values.
fn answer() -> Value {
    serde_json::json!({
        "status": "ok",
        "plan": "Premium",
        "period": "weekly",
        "usedPercent": 27.5,
        "resetsAt": "2026-12-20T00:00:00Z",
        "payAsYouGo": {"mode": "disabled", "usedCents": 0},
        "partialFailure": null
    })
}

fn with(key: &str, value: Value) -> Value {
    let mut answer = answer();
    answer[key] = value;
    answer
}

fn parse(value: &Value) -> Result<GrokUsageReading, &'static str> {
    parse_usage(&serde_json::to_vec(value).unwrap())
}

#[test]
fn a_report_is_kept_with_its_plan_period_use_and_reset() {
    assert_eq!(
        parse(&answer()),
        Ok(GrokUsageReading {
            email: None,
            plan: Some("Premium".into()),
            period: Some("weekly".into()),
            used_percent: Some(27.5),
            resets_at: Some(1_797_724_800),
            unlimited_past_plan: false,
        })
    );
    // The same moment, written in another time zone.
    let zoned = parse(&with("resetsAt", "2026-12-20T09:00:00+09:00".into())).unwrap();
    assert_eq!(zoned.resets_at, Some(1_797_724_800));
    let zero = parse(&with("usedPercent", 0.into())).unwrap();
    assert_eq!(zero.used_percent, Some(0.0));
    let unlimited = parse(&with(
        "payAsYouGo",
        serde_json::json!({"mode": "unlimited", "usedCents": 0}),
    ));
    assert!(unlimited.unwrap().unlimited_past_plan);
    let mut bare = answer();
    for key in ["plan", "period", "resetsAt", "payAsYouGo", "partialFailure"] {
        bare.as_object_mut().unwrap().remove(key);
    }
    assert_eq!(
        parse(&bare),
        Ok(GrokUsageReading {
            used_percent: Some(27.5),
            ..GrokUsageReading::default()
        })
    );
}

#[test]
fn a_failed_partial_or_malformed_report_is_no_reading() {
    for (case, report, code) in [
        ("failed", with("status", "error".into()), UNAVAILABLE),
        ("no status", with("status", Value::Null), UNRECOGNIZED),
        (
            "partial",
            with("partialFailure", serde_json::json!({"part": "plan"})),
            "grok_usage_partial",
        ),
        ("no use", with("usedPercent", Value::Null), UNRECOGNIZED),
        ("text use", with("usedPercent", "27".into()), UNRECOGNIZED),
        ("negative", with("usedPercent", (-1).into()), UNRECOGNIZED),
        (
            "no time zone",
            with("resetsAt", "2026-12-20T00:00:00".into()),
            UNRECOGNIZED,
        ),
    ] {
        assert_eq!(parse(&report), Err(code), "{case}");
    }
    assert_eq!(
        parse_usage(b"Usage limits are managed by your team.\n"),
        Err(UNRECOGNIZED)
    );
}

#[test]
fn only_the_program_that_reports_a_plan_is_supported() {
    for printed in [
        "grok 2.0.25 (d45bc0d81417, public 1.0.116) [unified]\n",
        "grok 3.1.0",
    ] {
        assert!(supported_version(printed), "{printed}");
    }
    for printed in [
        "grok 1.0.116 (d45bc0d81417)",
        "2026.12.23-045d656",
        "grok",
        "",
    ] {
        assert!(!supported_version(printed), "{printed}");
    }
}

#[test]
fn the_program_runs_in_the_home_on_no_other_login() {
    let program = LaunchCommand {
        executable: PathBuf::from("/nonexistent/grok"),
        environment: [
            ("PATH", "/fixture/bin"),
            ("GROK_HOME", "/elsewhere"),
            ("GROK_AUTH", "ambient"),
            ("XAI_API_KEY", "ambient"),
            ("CURSOR_AUTH_TOKEN", "ambient"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect(),
    };
    let command = plan_command(&program, Path::new("/home/a"), &["usage", "--json"]);
    assert!(command.clears_environment());
    assert_eq!(command.current_directory(), Some(Path::new("/home/a")));
    let environment = command
        .environment()
        .iter()
        .map(|(key, value)| (key.to_str().unwrap(), value.to_str().unwrap()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        environment,
        BTreeMap::from([
            ("GROK_DISABLE_AUTOUPDATER", "1"),
            ("HOME", "/home/a"),
            ("PATH", "/fixture/bin"),
        ])
    );
}

#[test]
fn a_login_variable_is_known_in_any_case_where_names_have_none() {
    for name in ["GROK_HOME", "XAI_API_KEY", "CURSOR_AUTH_TOKEN"] {
        assert!(names_login_environment(name, false));
        assert!(names_login_environment(name, true));
    }
    for name in ["Grok_Home", "xai_api_key", "Cursor_Auth_Token"] {
        assert!(!names_login_environment(name, false));
        assert!(names_login_environment(name, true));
    }
    for name in ["PATH", "GROK", "MY_GROK_HOME", "한글"] {
        assert!(!names_login_environment(name, true));
    }
}

/// Finds each program in the home's `bin`, as a launch would on its PATH.
#[cfg(unix)]
struct HomeBin;

#[cfg(unix)]
impl Launches for HomeBin {
    async fn launch_command(
        program: &'static str,
        home: &Path,
    ) -> Result<LaunchCommand, LaunchError> {
        let executable = home.join("bin").join(program);
        if !executable.is_file() {
            return Err(LaunchError::Unavailable);
        }
        Ok(LaunchCommand {
            executable,
            environment: BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]),
        })
    }
}

/// A program that prints `version`, notes every other call in the home's
/// `calls` and answers `usage --json` with `usage`, a shell command.
#[cfg(unix)]
fn install(home: &Path, name: &str, version: &str, usage: &str) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    crate::fixture_executable::write_fixture_executable(
        bin.join(name),
        format!(
            r#"#!/bin/sh
if [ "$1" = --version ]; then echo '{version}'; exit 0; fi
echo "{name} $*" >> "$HOME/calls"
case "$*" in
  "usage --json") {usage} ;;
  "about --json") echo '{{"userEmail":"person@example.com","subscriptionTier":"Premium"}}' ;;
  *) exit 2 ;;
esac
"#
        ),
    );
}

#[cfg(unix)]
fn signed_in_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join(".grok")).unwrap();
    std::fs::write(home.path().join(".grok/auth.json"), b"{}").unwrap();
    home
}

#[cfg(unix)]
async fn check(home: &Path) -> Result<GrokUsageReading, &'static str> {
    let programs = GrokUsage::<HomeBin>::prepare(home).await?;
    let account = UsageAccount {
        credential_id: None,
        directory: Some(home.join(".grok")),
    };
    GrokUsage::<HomeBin>::read(&programs, home, &account, &home.join(".grok")).await
}

#[cfg(unix)]
fn calls(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[cfg(unix)]
const UNIFIED: &str = "grok 2.0.25 (d45bc0d81417, public 1.0.116) [unified]";

#[cfg(unix)]
fn prints(answer: &Value) -> String {
    format!("echo '{answer}'")
}

/// Two names of one program are one login, read once.
#[cfg(unix)]
#[tokio::test]
async fn two_names_of_the_program_are_read_once() {
    let home = signed_in_home();
    install(home.path(), "grok", UNIFIED, &prints(&answer()));
    install(home.path(), "cursor-agent", UNIFIED, &prints(&answer()));
    let reading = check(home.path()).await.unwrap();
    assert_eq!(reading.used_percent, Some(27.5));
    assert_eq!(reading.email.as_deref(), Some("person@example.com"));
    assert_eq!(
        calls(home.path()),
        ["grok usage --json", "grok about --json"]
    );
}

/// An older program under either name can hold another login and can take
/// `usage` as a prompt: it is asked nothing but its version.
#[cfg(unix)]
#[tokio::test]
async fn an_older_program_is_never_asked_for_usage() {
    let home = signed_in_home();
    install(home.path(), "grok", "grok 1.0.116 (d45bc0d81417)", "exit 0");
    install(home.path(), "cursor-agent", "2026.12.23-045d656", "exit 0");
    assert_eq!(check(home.path()).await, Err(GROK_UNAVAILABLE_HERE));
    assert!(calls(home.path()).is_empty());

    install(home.path(), "cursor-agent", UNIFIED, &prints(&answer()));
    assert!(check(home.path()).await.is_ok());
    assert_eq!(
        calls(home.path()),
        ["cursor-agent usage --json", "cursor-agent about --json"]
    );
}

/// A program that could not say its version is not taken for an older one,
/// which would drop the last reading.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_could_not_be_asked_is_not_called_missing() {
    let home = signed_in_home();
    install(home.path(), "cursor-agent", "2026.12.23-045d656", "exit 0");
    crate::fixture_executable::write_fixture_executable(
        home.path().join("bin/grok"),
        "#!/bin/sh\nexit 1\n",
    );
    assert_eq!(check(home.path()).await, Err(UNAVAILABLE));
    // The other name still answers.
    install(home.path(), "cursor-agent", UNIFIED, &prints(&answer()));
    assert!(check(home.path()).await.is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn an_expired_login_a_missing_one_and_a_missing_program_are_told_apart() {
    let home = signed_in_home();
    assert_eq!(check(home.path()).await, Err(GROK_UNAVAILABLE_HERE));
    install(
        home.path(),
        "grok",
        UNIFIED,
        "echo 'Error: Not signed in.' >&2; exit 1",
    );
    assert_eq!(check(home.path()).await, Err(GROK_NOT_SIGNED_IN));
    install(
        home.path(),
        "grok",
        UNIFIED,
        "echo 'Error: later' >&2; exit 1",
    );
    assert_eq!(check(home.path()).await, Err(UNAVAILABLE));
    std::fs::remove_file(home.path().join("calls")).unwrap();
    std::fs::remove_file(home.path().join(".grok/auth.json")).unwrap();
    assert_eq!(check(home.path()).await, Err(GROK_NOT_SIGNED_IN));
    assert!(calls(home.path()).is_empty());
}
