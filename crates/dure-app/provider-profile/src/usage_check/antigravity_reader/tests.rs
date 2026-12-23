use super::*;

/// The shape of `agy usage --json` (agy 1.5.30), with made-up values:
/// the fixture keeps field names and types only.
fn answer() -> Value {
    serde_json::json!({
        "conversation_id": "conversation",
        "status": "SUCCESS",
        "response": "text",
        "duration_seconds": 1.5,
        "num_turns": 0,
        "usage": {"input_tokens": 0, "output_tokens": 0, "thinking_tokens": 0,
                  "cache_read_tokens": 0, "total_tokens": 0},
        "command": {"name": "usage", "data": {
            "description": "text",
            "groups": [
                {"name": "Gemini Models", "description": "text", "buckets": [
                    {"id": "gemini-weekly", "name": "Weekly", "description": "text",
                     "window": "weekly", "remaining_fraction": 0.75,
                     "reset_time": "2026-12-20T00:00:00Z"},
                    {"id": "gemini-5h", "name": "5 hours", "window": "5h",
                     "remaining_fraction": 1, "reset_time": "2026-12-15T10:00:00Z"}]},
                {"name": "Claude and GPT models", "description": "text", "buckets": [
                    {"id": "3p-weekly", "name": "Weekly", "window": "weekly",
                     "remaining_fraction": 0},
                    {"id": "3p-5h", "name": "5 hours", "window": "5h",
                     "remaining_fraction": 0.5}]}]}}
    })
}

fn parse(value: &Value) -> Result<AntigravityUsageReading, &'static str> {
    parse_usage(&serde_json::to_vec(value).unwrap())
}

#[test]
fn each_quota_is_kept_with_its_group_window_use_and_reset() {
    let reading = parse(&answer()).unwrap();
    let summary = reading
        .buckets
        .iter()
        .map(|bucket| {
            (
                bucket.id.as_str(),
                bucket.group.as_str(),
                bucket.window.as_str(),
                bucket.used_percent,
                bucket.resets_at,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        [
            (
                "gemini-weekly",
                "Gemini Models",
                "weekly",
                25.0,
                Some(1_797_724_800)
            ),
            ("gemini-5h", "Gemini Models", "5h", 0.0, Some(1_797_328_800)),
            ("3p-weekly", "Claude and GPT models", "weekly", 100.0, None),
            ("3p-5h", "Claude and GPT models", "5h", 50.0, None),
        ]
    );
}

#[test]
fn any_other_shape_is_refused_without_a_guess() {
    let mut cases: Vec<(&str, Value)> = Vec::new();
    let mut failed = answer();
    failed["status"] = "ERROR".into();
    cases.push(("status", failed));
    let mut other = answer();
    other["command"]["name"] = "models".into();
    cases.push(("command", other));
    let mut no_groups = answer();
    no_groups["command"]["data"] = serde_json::json!({"description": "text"});
    cases.push(("groups", no_groups));
    let mut empty = answer();
    empty["command"]["data"]["groups"] = serde_json::json!([]);
    cases.push(("empty", empty));
    for fraction in [
        serde_json::json!(1.5),
        serde_json::json!(-0.1),
        serde_json::json!("0.5"),
    ] {
        let mut wrong = answer();
        wrong["command"]["data"]["groups"][0]["buckets"][0]["remaining_fraction"] = fraction;
        cases.push(("fraction", wrong));
    }
    let mut reset = answer();
    reset["command"]["data"]["groups"][0]["buckets"][0]["reset_time"] = "tomorrow".into();
    cases.push(("reset", reset));
    let mut unnamed = answer();
    unnamed["command"]["data"]["groups"][1]["buckets"][0]
        .as_object_mut()
        .unwrap()
        .remove("id");
    cases.push(("id", unnamed));
    for (case, value) in cases {
        assert!(parse(&value).is_err(), "{case} was accepted");
    }
    assert!(parse_usage(b"Usage: agy usage [flags]").is_err());
}

#[test]
fn a_reading_never_holds_more_quotas_than_dure_keeps() {
    let mut many = answer();
    let bucket = many["command"]["data"]["groups"][0]["buckets"][0].clone();
    many["command"]["data"]["groups"][0]["buckets"] = Value::Array(vec![bucket; MAX_BUCKETS + 1]);
    assert!(parse(&many).is_err());
}

fn agy() -> LaunchCommand {
    LaunchCommand {
        // Never started: each test below stops before agy would run.
        executable: PathBuf::from("/nonexistent/agy"),
        environment: [
            ("PATH", "/fixture/bin"),
            ("GEMINI_API_KEY", "ambient"),
            ("GOOGLE_APPLICATION_CREDENTIALS", "/ambient.json"),
            ("AGY_ADC_AUTH", "1"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect(),
    }
}

#[test]
fn agy_reads_the_account_s_folder_and_none_of_the_other_logins() {
    let account = Path::new("/home/a/.dure/accounts/antigravity-work");
    let command = account_usage_command(
        &agy(),
        Path::new("/home/a"),
        account,
        &account.join(USAGE_WORKSPACE),
    );
    let arguments = command
        .arguments()
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        arguments,
        [
            "--gemini_dir",
            "/home/a/.dure/accounts/antigravity-work/.gemini",
            "usage",
            "--json"
        ]
    );
    assert_eq!(
        command.current_directory(),
        Some(Path::new(
            "/home/a/.dure/accounts/antigravity-work/.dure-usage"
        ))
    );
    assert!(command.clears_environment());
    let environment = command
        .environment()
        .iter()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        environment.get("PATH").map(String::as_str),
        Some("/fixture/bin")
    );
    assert_eq!(environment.get("HOME").map(String::as_str), Some("/home/a"));
    assert_eq!(
        environment
            .get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
            .map(String::as_str),
        Some("1")
    );
    for variable in [
        "GEMINI_API_KEY",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "AGY_ADC_AUTH",
    ] {
        assert!(
            !environment.contains_key(variable),
            "{variable} reached agy"
        );
    }
}

/// agy never starts on an account whose login another user could read,
/// nor on one without a login: each check stops before the run, which
/// would have failed to start the missing program.
#[test]
fn agy_never_runs_on_an_exposed_login_or_on_none() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let account = home.path().join("antigravity-work");
    let login = account.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&login).unwrap();
    for directory in [&account, &account.join(".gemini"), &login] {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(
        read_account(&agy(), home.path(), &account),
        Err("antigravity_usage_not_signed_in".into())
    );
    let token = login.join("antigravity-oauth-token-unified");
    let session = login.join("antigravity-oauth-token-unified-session");
    std::fs::write(&token, b"fixture").unwrap();
    std::fs::write(&session, b"").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        read_account(&agy(), home.path(), &account),
        Err("antigravity_usage_login_exposed".into())
    );
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        read_account(&agy(), home.path(), &account),
        Err("antigravity_usage_spawn_failed".into())
    );
    let workspace = std::fs::metadata(account.join(USAGE_WORKSPACE)).unwrap();
    assert_eq!(workspace.permissions().mode() & 0o777, 0o700);
}

std::thread_local! {
    static NOTED: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A host that keeps what the reader tells it of an unknown answer.
struct NotingHost;

impl AntigravityUsageHost for NotingHost {
    type Launch = NoLaunch;

    fn unrecognized_answer(what: &'static str) {
        NOTED.with(|noted| noted.borrow_mut().push(what));
    }
}

/// Never asked: the test gives the reader its `agy` itself.
struct NoLaunch;

impl Launches for NoLaunch {
    async fn launch_command(
        _program: &'static str,
        _home: &Path,
    ) -> Result<LaunchCommand, LaunchError> {
        Err(LaunchError::Unavailable)
    }
}

/// An answer in a shape the reader does not know reads as
/// `antigravity_usage_unrecognized`, and the host is told what did not
/// match, never what agy printed.
#[tokio::test]
async fn an_unknown_answer_is_noted_by_the_host_by_what_did_not_match() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let account = home.path().join("antigravity-work");
    let login = account.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&login).unwrap();
    for directory in [&account, &account.join(".gemini"), &login] {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for file in [
        "antigravity-oauth-token-unified",
        "antigravity-oauth-token-unified-session",
    ] {
        std::fs::write(login.join(file), b"fixture").unwrap();
        std::fs::set_permissions(login.join(file), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let executable = home.path().join("agy");
    // Written by a short-lived child, so no sibling test thread's fork can
    // inherit a writable descriptor and fail execve with ETXTBSY.
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", r#"umask 077 && printf '%s' "$1" > "$2""#, "sh"])
        .arg("#!/bin/sh\nprintf '%s\\n' 'Usage: agy usage [flags]'\n")
        .arg(&executable)
        .status()
        .unwrap();
    assert!(status.success(), "write agy fixture: {status}");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let agy = LaunchCommand {
        executable,
        environment: std::collections::BTreeMap::new(),
    };
    let entry = UsageAccount {
        credential_id: Some("antigravity-work".into()),
        directory: Some(account.clone()),
    };
    assert_eq!(
        AntigravityUsage::<NotingHost>::read(&agy, home.path(), &entry, &account).await,
        Err(UNRECOGNIZED)
    );
    assert_eq!(
        NOTED.with(|noted| noted.borrow().clone()),
        ["not one JSON document"]
    );
}

/// A real `agy`, named by `DURE_QA_AGY_BIN`, read as the reader reads an
/// account whose two token files hold nothing agy can use. agy (1.6.3 on
/// Linux) keeps to the account's folder: it writes nothing else in the
/// home, whose own `.gemini` is the person's login, and leaves the token
/// files as they were. Its `usage --json` then exits 1 (with nothing
/// printed, run by hand), which the reader names as unavailable. Run it on
/// a platform before its build says it checks Antigravity (#3202), with
/// network: `DURE_QA_AGY_BIN=… cargo test -p dure-provider-profile --lib --
/// --ignored --nocapture real_agy`.
#[test]
#[ignore = "needs a real agy: set DURE_QA_AGY_BIN"]
fn a_real_agy_reads_an_unusable_login_in_the_account_s_folder_alone() {
    use std::os::unix::fs::PermissionsExt;
    let private = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let executable = std::env::var_os("DURE_QA_AGY_BIN")
        .map(PathBuf::from)
        .expect("DURE_QA_AGY_BIN names a real agy");
    let home = tempfile::tempdir().unwrap();
    private(home.path(), 0o700);
    let account = home.path().join("accounts/antigravity-work");
    let login = account.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&login).unwrap();
    for directory in [
        &home.path().join("accounts"),
        &account,
        &account.join(".gemini"),
        &login,
    ] {
        private(directory, 0o700);
    }
    let token_files = [
        "antigravity-oauth-token-unified",
        "antigravity-oauth-token-unified-session",
    ];
    for file in token_files {
        std::fs::write(login.join(file), b"{}").unwrap();
        private(&login.join(file), 0o600);
    }
    let command = LaunchCommand {
        executable,
        environment: [("PATH".to_owned(), "/usr/bin:/bin".to_owned())]
            .into_iter()
            .collect(),
    };
    let started = std::time::Instant::now();
    let read = read_account(&command, home.path(), &account);
    eprintln!("a real agy answered {read:?} in {:?}", started.elapsed());
    assert_eq!(
        read,
        Err(ReadFailure::Refused("antigravity_usage_unavailable"))
    );
    let mut written: Vec<_> = std::fs::read_dir(home.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    written.sort();
    assert_eq!(written, ["accounts"], "agy wrote outside the account");
    for file in token_files {
        assert_eq!(std::fs::read(login.join(file)).unwrap(), b"{}", "{file}");
    }
}
