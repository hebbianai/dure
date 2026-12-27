use super::*;
#[cfg(unix)]
use crate::fixture_executable::write_fixture_executable;
use crate::usage_check::claude::{Unreachable, UsageHttpAnswer, UsageHttpBody};
use crate::usage_check::launch::LaunchCommand;

/// A renewal runs with the account's login selected as a managed launch
/// selects it, and with nothing that would sign Claude Code in another
/// way: no API key or token, no other config directory.
#[test]
fn a_renewal_runs_with_the_accounts_login_and_no_other_sign_in() {
    let shell = BTreeMap::from(
        [
            ("PATH", "/opt/claude/bin:/usr/bin"),
            ("HOME", "/shell/home"),
            ("LANG", "en_US.UTF-8"),
            ("ANTHROPIC_API_KEY", "fixture-key"),
            #[cfg(windows)]
            ("Anthropic_Api_Key", "fixture-key"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "fixture-token"),
            ("CLAUDE_CONFIG_DIR", "/elsewhere"),
            ("ANTHROPIC_CONFIG_DIR", "/elsewhere"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned())),
    );
    #[cfg(unix)]
    let home = Path::new("/home/qa");
    #[cfg(windows)]
    let home = Path::new(r"C:\Users\qa");
    let directory = home.join(".dure").join("accounts").join("claude-work");
    let profile = directory.to_str().unwrap();
    let registered = ProviderStateEnvironment::from_mutations(
        BTreeMap::from([
            ("CLAUDE_CONFIG_DIR".to_owned(), profile.to_owned()),
            ("ANTHROPIC_CONFIG_DIR".to_owned(), profile.to_owned()),
        ]),
        Default::default(),
    )
    .unwrap();
    let environment = renewal_environment(home, shell.clone(), &registered).unwrap();
    let value = |environment: &BTreeMap<String, String>, name: &str| environment.get(name).cloned();
    assert_eq!(
        value(&environment, "CLAUDE_CONFIG_DIR").as_deref(),
        Some(profile)
    );
    assert_eq!(value(&environment, "HOME").as_deref(), home.to_str());
    assert_eq!(
        value(&environment, "PATH").as_deref(),
        Some("/opt/claude/bin:/usr/bin")
    );
    assert_eq!(
        value(&environment, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC").as_deref(),
        Some("1")
    );
    assert_eq!(
        value(&environment, "DISABLE_AUTOUPDATER").as_deref(),
        Some("1")
    );
    for name in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"] {
        assert_eq!(value(&environment, name), None, "{name}");
    }
    #[cfg(windows)]
    assert_eq!(value(&environment, "Anthropic_Api_Key"), None);
    // The default login is Claude Code's own config directory.
    let default = crate::provider_default_state_environment("claude").unwrap();
    let environment = renewal_environment(home, shell, &default).unwrap();
    for name in [
        "CLAUDE_CONFIG_DIR",
        "ANTHROPIC_CONFIG_DIR",
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ] {
        assert_eq!(value(&environment, name), None, "{name}");
    }
}

/// The renewal is `claude plugin list` in the account's directory, with
/// exactly the environment given, ended at its deadline.
#[cfg(unix)]
#[tokio::test]
async fn a_renewal_lists_plugins_in_the_accounts_directory_within_its_deadline() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("claude-work");
    std::fs::create_dir(&directory).unwrap();
    let script = |name: &str, body: &str| {
        let path = root.path().join(name);
        write_fixture_executable(&path, format!("#!/bin/sh\n{body}\n"));
        path
    };
    let claude = script(
        "claude",
        r#"printf '%s|%s|%s|%s' "$*" "$(pwd -P)" "$CLAUDE_CONFIG_DIR" "${ANTHROPIC_API_KEY-unset}" > ran"#,
    );
    let environment = BTreeMap::from([(
        "CLAUDE_CONFIG_DIR".to_owned(),
        directory.to_string_lossy().into_owned(),
    )]);
    assert_eq!(
        run_renewal(&claude, environment, &directory, Duration::from_secs(10)).await,
        Ok(RenewalRun {
            exit_code: Some(0),
            error: None
        })
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("ran")).unwrap(),
        format!(
            "plugin list|{}|{}|unset",
            directory.canonicalize().unwrap().to_string_lossy(),
            directory.to_string_lossy()
        )
    );

    let stuck = script("stuck", "sleep 30");
    let path = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
    let started = std::time::Instant::now();
    assert_eq!(
        run_renewal(&stuck, path, &directory, Duration::from_millis(200)).await,
        Err("claude_usage_renewal_timeout")
    );
    assert_eq!(
        run_renewal(
            &root.path().join("missing"),
            BTreeMap::new(),
            &directory,
            Duration::from_secs(10)
        )
        .await,
        Err("claude_usage_renewal_claude_unavailable")
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// Claude Code runs as its native program or as the package's script.
#[test]
fn claude_code_is_known_by_its_program() {
    use std::ffi::{OsStr, OsString};
    let cmd = |arguments: &[&str]| arguments.iter().map(OsString::from).collect::<Vec<_>>();
    assert!(is_claude_program(OsStr::new("claude"), None, &[]));
    #[cfg(windows)]
    assert!(is_claude_program(OsStr::new("Claude.EXE"), None, &[]));
    assert!(is_claude_program(
        OsStr::new("2.1.346"),
        Some(Path::new("/opt/claude-code/2.1.346/claude")),
        &[]
    ));
    assert!(is_claude_program(
        OsStr::new("node"),
        Some(Path::new("/usr/bin/node")),
        &cmd(&[
            "node",
            "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"
        ])
    ));
    // The native installer keeps each version under claude/versions.
    let version = Path::new("/Users/qa/.local/share/claude/versions/2.1.346");
    assert!(is_claude_program(OsStr::new("2.1.346"), Some(version), &[]));
    assert!(is_claude_program(
        OsStr::new("2.1.346"),
        None,
        &cmd(&["/Users/qa/.local/share/claude/versions/2.1.346", "plugin"])
    ));
    assert!(!is_claude_program(
        OsStr::new("2.1.346"),
        Some(Path::new(
            "/Users/qa/.local/share/hebbian-ide-cli/versions/2.1.346"
        )),
        &[]
    ));
    assert!(!is_claude_program(
        OsStr::new("zsh"),
        Some(Path::new("/bin/zsh")),
        &cmd(&["zsh", "-c", "claude"])
    ));
}

/// A Claude Code process uses the login its state root names, or the
/// default login without one; one whose environment cannot be read
/// might use any.
#[test]
fn a_claude_code_process_uses_the_login_its_config_directory_names() {
    use std::ffi::OsString;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let work = home.join(".dure/accounts/claude-work");
    let other = home.join(".dure/accounts/claude-other");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let environment = |root: Option<&Path>| {
        let mut environment = vec![OsString::from("PATH=/usr/bin")];
        if let Some(root) = root {
            environment.push(format!("CLAUDE_CONFIG_DIR={}", root.display()).into());
        }
        environment
    };
    assert!(selects_login(&environment(Some(&work)), Some(&work), home));
    assert!(!selects_login(
        &environment(Some(&other)),
        Some(&work),
        home
    ));
    assert!(!selects_login(&environment(None), Some(&work), home));
    assert!(selects_login(&environment(None), None, home));
    assert!(selects_login(
        &environment(Some(&home.join(".claude"))),
        None,
        home
    ));
    assert!(!selects_login(&environment(Some(&work)), None, home));
    // A path spelled another way names the same directory.
    assert!(selects_login(
        &environment(Some(&work.join("../claude-work"))),
        Some(&work),
        home
    ));
    assert!(selects_login(&[], Some(&work), home));
    // Claude Code reads CLAUDE_CONFIG_DIR, wherever it sits; another
    // state root alone leaves it on its default login.
    let both = vec![
        OsString::from(format!("ANTHROPIC_CONFIG_DIR={}", other.display())),
        OsString::from(format!("CLAUDE_CONFIG_DIR={}", work.display())),
    ];
    assert!(selects_login(&both, Some(&work), home));
    let anthropic_only = vec![OsString::from(format!(
        "ANTHROPIC_CONFIG_DIR={}",
        other.display()
    ))];
    assert!(selects_login(&anthropic_only, None, home));
    assert!(selects_login(&anthropic_only, Some(&other), home));
    assert!(!selects_login(&anthropic_only, Some(&work), home));
}

/// A host whose answers the test sets: a usage answer of one weekly
/// window, the stored login in `login` in the account's directory, the
/// programs `PROGRAMS` lists, and `claude` unless `SHELL` names a failure.
struct FakeHost;

struct OneWeeklyWindow;

impl UsageHttp for OneWeeklyWindow {
    async fn get<'a>(
        &'a self,
        _url: &'a str,
        _bearer: &'a str,
        _headers: &'a [(&'a str, &'a str)],
        _max_bytes: usize,
    ) -> Result<UsageHttpAnswer, Unreachable> {
        Ok(UsageHttpAnswer {
            status: 200,
            body: UsageHttpBody::Read(
                br#"{"seven_day":{"utilization":5,"resets_at":null}}"#.to_vec(),
            ),
        })
    }
}

std::thread_local! {
    static PROGRAMS: std::cell::RefCell<Option<Vec<RunningProgram>>> =
        const { std::cell::RefCell::new(None) };
    static SHELL: std::cell::Cell<Option<LaunchError>> = const { std::cell::Cell::new(None) };
    static NO_CLIENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STORE: std::cell::Cell<Option<LoginStoreError>> = const { std::cell::Cell::new(None) };
}

impl ClaudeUsageHost for FakeHost {
    type Http = OneWeeklyWindow;

    fn client() -> Option<OneWeeklyWindow> {
        (!NO_CLIENT.with(std::cell::Cell::get)).then_some(OneWeeklyWindow)
    }

    async fn login_stamp(_directory: &Path, _scoped: bool) -> Vec<StoredLoginStamp> {
        vec![StoredLoginStamp::Unknown]
    }

    async fn stored_login(
        directory: &Path,
        _scoped: bool,
    ) -> Result<Option<Vec<u8>>, LoginStoreError> {
        match STORE.with(std::cell::Cell::get) {
            Some(error) => Err(error),
            None => Ok(std::fs::read(directory.join("login")).ok()),
        }
    }

    async fn running_programs() -> Option<Vec<RunningProgram>> {
        PROGRAMS.with(|programs| programs.borrow().clone())
    }

    type Launch = FakeLaunch;
}

/// `claude` as the fake host's launches find it.
struct FakeLaunch;

impl Launches for FakeLaunch {
    async fn launch_command(
        program: &'static str,
        _home: &Path,
    ) -> Result<LaunchCommand, LaunchError> {
        assert_eq!(program, "claude");
        match SHELL.with(std::cell::Cell::get) {
            Some(error) => Err(error),
            None => Ok(LaunchCommand {
                executable: PathBuf::from("/opt/claude/bin/claude"),
                environment: BTreeMap::from([("PATH".to_owned(), "/opt/claude/bin".to_owned())]),
            }),
        }
    }
}

/// The reader asks its host for the login, the programs and `claude`, and
/// names what the host could not give in its own codes.
#[tokio::test(flavor = "current_thread")]
async fn the_reader_reads_through_its_host_and_names_what_it_lacks() {
    type Reader = ClaudeUsage<FakeHost>;
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let directory = home.join(".dure/accounts/claude-work");
    std::fs::create_dir_all(&directory).unwrap();
    let account = UsageAccount {
        credential_id: Some("acc-work".into()),
        directory: Some(directory.clone()),
    };
    let client = Reader::prepare(home).await.unwrap();

    // No stored login: the shared check names it, and asks nothing.
    assert_eq!(
        Reader::read(&client, home, &account, &directory).await,
        Err("claude_usage_not_signed_in")
    );
    std::fs::write(
        directory.join("login"),
        br#"{"claudeAiOauth":{"accessToken":"fixture-token"}}"#,
    )
    .unwrap();
    let reading = Reader::read(&client, home, &account, &directory)
        .await
        .unwrap();
    assert_eq!(reading.windows[0].used_percent, 5.0);
    // A store the host cannot read, or cannot even name, fails in the
    // reader's own codes.
    for (error, code) in [
        (
            LoginStoreError::Unreadable,
            "claude_usage_credential_unreadable",
        ),
        (
            LoginStoreError::Unnamed,
            "claude_usage_credential_unavailable",
        ),
    ] {
        STORE.with(|store| store.set(Some(error)));
        assert_eq!(
            Reader::read(&client, home, &account, &directory).await,
            Err(code)
        );
    }
    STORE.with(|store| store.set(None));
    // A host that cannot build its client checks nothing.
    NO_CLIENT.with(|missing| missing.set(true));
    assert_eq!(
        Reader::prepare(home).await.err(),
        Some("claude_usage_client_unavailable")
    );
    NO_CLIENT.with(|missing| missing.set(false));

    // Programs the host cannot see might use the login; a Claude Code on
    // another login does not.
    assert!(Reader::login_in_use(home, &account, &directory).await);
    let elsewhere = RunningProgram {
        pid: std::process::id() + 1,
        name: "claude".into(),
        environment: vec![format!("CLAUDE_CONFIG_DIR={}", home.join("other").display()).into()],
        ..RunningProgram::default()
    };
    PROGRAMS.with(|programs| *programs.borrow_mut() = Some(vec![elsewhere.clone()]));
    assert!(!Reader::login_in_use(home, &account, &directory).await);
    let on_it = RunningProgram {
        environment: vec![format!("CLAUDE_CONFIG_DIR={}", directory.display()).into()],
        ..elsewhere
    };
    PROGRAMS.with(|programs| *programs.borrow_mut() = Some(vec![on_it.clone()]));
    assert!(Reader::login_in_use(home, &account, &directory).await);
    // This process is never another Claude Code on the login.
    let own = RunningProgram {
        pid: std::process::id(),
        ..on_it
    };
    PROGRAMS.with(|programs| *programs.borrow_mut() = Some(vec![own]));
    assert!(!Reader::login_in_use(home, &account, &directory).await);

    // A renewal runs the `claude` the host found, on the account's login.
    let renewal = Reader::prepare_renewal(home, &account, &directory).await;
    #[cfg(unix)]
    let renewal = renewal.unwrap();
    #[cfg(windows)]
    let renewal = {
        assert_eq!(renewal.err(), Some("claude_usage_renewal_profile_invalid"));
        let own = UsageAccount {
            credential_id: None,
            directory: Some(home.join(".claude")),
        };
        Reader::prepare_renewal(home, &own, &home.join(".claude"))
            .await
            .unwrap()
    };
    assert_eq!(renewal.executable, Path::new("/opt/claude/bin/claude"));
    #[cfg(windows)]
    assert!(!renewal.environment.contains_key("CLAUDE_CONFIG_DIR"));
    #[cfg(unix)]
    assert_eq!(
        renewal
            .environment
            .get("CLAUDE_CONFIG_DIR")
            .map(String::as_str),
        directory.to_str()
    );
    for (error, code) in [
        (
            LaunchError::Unavailable,
            "claude_usage_renewal_claude_unavailable",
        ),
        (
            LaunchError::Failed,
            "claude_usage_renewal_environment_failed",
        ),
    ] {
        SHELL.with(|shell| shell.set(Some(error)));
        assert_eq!(
            Reader::prepare_renewal(home, &account, &directory)
                .await
                .err(),
            Some(code)
        );
    }
}

const WAITS: &str = "ZZ_CLAUDE_READER_CHILD_WAITS";

/// Not a test of its own: the program the next test starts as `claude`. It
/// is this test's own one because macOS ends a copy of a system program
/// such as `sleep`.
#[test]
fn a_child_waits_for_its_input() {
    if std::env::var_os(WAITS).is_some() {
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

/// A running Claude Code is found by its program and the config directory
/// in its environment, as this host's processes show them.
#[cfg(unix)]
#[test]
fn a_running_claude_code_on_the_login_is_found() {
    use std::io::BufRead as _;
    use std::process::{Command, Stdio};
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let work = home.join(".dure/accounts/claude-work");
    let other = home.join(".dure/accounts/claude-other");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let claude = home.join("claude");
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &claude).unwrap();
    let mut child = Command::new(&claude)
        .args([
            "--exact",
            "usage_check::claude_reader::tests::a_child_waits_for_its_input",
        ])
        .env_clear()
        .env(WAITS, "1")
        .env("CLAUDE_CONFIG_DIR", &work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Its first line: the test harness has started.
    std::io::BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut String::new())
        .unwrap();
    let uses = |login: &Path| {
        claude_uses_login(
            hebbian_process_sampler::running_programs().ok().as_deref(),
            Some(login),
            home,
        )
    };
    let (found, other_clear) = (uses(&work), !uses(&other));
    let _ = child.kill();
    let _ = child.wait();
    assert!(found);
    assert!(other_clear);
}

/// The login shell's environment and a running program's hold the person's
/// secrets: neither shows a value, in a log, a panic or a failed test.
#[test]
fn what_the_host_gives_shows_environments_by_name_alone() {
    let command = LaunchCommand {
        executable: PathBuf::from("/opt/claude/bin/claude"),
        environment: BTreeMap::from([(
            "ANTHROPIC_API_KEY".to_owned(),
            "sk-ant-fixture-secret".to_owned(),
        )]),
    };
    let programs = Some(vec![RunningProgram {
        environment: vec!["CLAUDE_CODE_OAUTH_TOKEN=fixture-oauth-token".into()],
        ..RunningProgram::default()
    }]);
    let shown = format!("{command:?} {command:#?} {programs:?} {programs:#?}");
    assert!(shown.contains("ANTHROPIC_API_KEY"), "{shown}");
    assert!(shown.contains("CLAUDE_CODE_OAUTH_TOKEN"), "{shown}");
    assert!(!shown.contains("sk-ant-fixture-secret"), "{shown}");
    assert!(!shown.contains("fixture-oauth-token"), "{shown}");
}
