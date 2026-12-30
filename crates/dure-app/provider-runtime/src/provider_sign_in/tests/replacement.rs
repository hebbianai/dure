use super::*;
use std::os::unix::fs::symlink;

// Never include either side of a login comparison in an assertion failure.
pub(super) const OLD: &[u8] = b"fixture-before\n";

pub(super) fn seed(home: &Path) {
    fs::write(home.join("auth.json"), OLD).unwrap();
}

pub(super) fn unchanged(home: &Path) -> bool {
    fs::read(home.join("auth.json")).is_ok_and(|bytes| bytes == OLD)
}

pub(super) fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

pub(super) fn no_stage(home: &Path) {
    assert!(!fs::read_dir(home).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".dure-sign-in-")
    }));
}

pub(super) fn kept(home: &Path) {
    assert!(unchanged(home));
    no_stage(home);
}

fn finishing(home: &Path, outcome: &str) -> PathBuf {
    let path = home.join("codex");
    write_fixture_executable(
        &path,
        format!(
            r#"#!/bin/sh
set -eu
cd "$CODEX_HOME"
rm -f auth.json
echo 'https://auth.openai.com/codex/device ABCD-EFGH'
{outcome}
"#
        ),
    );
    path
}

async fn finish(home: &Path, outcome: &str) -> ProviderSignInV1 {
    let sign_ins = ProviderSignIns::default();
    let started = start(
        &sign_ins,
        "codex",
        "codex-work",
        finishing(home, outcome),
        home,
    )
    .await;
    if started.stage.finished() {
        return started;
    }
    read_until(&sign_ins, &started, |state| state.stage.finished()).await
}

#[tokio::test]
async fn refusal_keeps_the_login_even_if_the_provider_wrote_something() {
    let home = tempfile::tempdir().unwrap();
    seed(home.path());
    let result = finish(
        home.path(),
        "printf partial > auth.json\necho 'device login is disabled for this account'\nexit 1",
    )
    .await;
    let failure = result.failure.unwrap();
    assert_eq!(failure.code, "provider_sign_in_refused");
    assert_eq!(
        failure.message.as_deref(),
        Some("device login is disabled for this account")
    );
    kept(home.path());
}

#[tokio::test]
async fn success_requires_a_new_nonempty_regular_login() {
    for script in ["exit 0", "touch auth.json", "ln -s ../auth.json auth.json"] {
        let home = tempfile::tempdir().unwrap();
        seed(home.path());
        let result = finish(home.path(), script).await;
        assert_eq!(result.stage, SignInStageV1::Failed);
        assert_eq!(result.failure.unwrap().code, "provider_sign_in_refused");
        kept(home.path());
    }
}

#[tokio::test]
async fn first_login_and_replacement_publish_only_the_private_login() {
    for existing in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        if existing {
            seed(home);
        }
        let config = "cli_auth_credentials_store = 'file'\n";
        fs::write(home.join("config.toml"), config).unwrap();
        fs::write(home.join("keep"), b"keep").unwrap();
        let result = finish(
            home,
            r#"
test -f config.toml
grep -q cli_auth_credentials_store config.toml
test "$CODEX_SQLITE_HOME" = "$CODEX_HOME"
test "$(stat -c %a config.toml 2>/dev/null || stat -f %Lp config.toml)" = 600
printf changed > config.toml
printf changed > keep
printf replacement > auth.json
chmod 644 auth.json"#,
        )
        .await;
        assert_eq!(result.stage, SignInStageV1::SignedIn);
        assert!(fs::read(home.join("auth.json")).unwrap() == b"replacement");
        assert_eq!(mode(&home.join("auth.json")), 0o600);
        assert!(fs::read(home.join("config.toml")).unwrap() == config.as_bytes());
        assert_eq!(fs::read(home.join("keep")).unwrap(), b"keep");
        no_stage(home);
    }
}

#[tokio::test]
async fn a_failed_rename_preserves_the_destination_and_reports_no_path() {
    let home = tempfile::tempdir().unwrap();
    // A directory appears at the destination during sign-in. Even root
    // cannot rename a regular file over it.
    let conflict = home.path().join("conflict");
    fs::create_dir(&conflict).unwrap();
    seed(&conflict);
    let result = finish(
        home.path(),
        "printf replacement > auth.json\nmv ../conflict ../auth.json",
    )
    .await;
    assert_eq!(result.stage, SignInStageV1::Failed);
    let failure = result.failure.unwrap();
    assert_eq!(failure.code, "provider_sign_in_refused");
    assert!(failure.message.is_none_or(|line| !line.contains('/')));
    assert!(unchanged(&home.path().join("auth.json")));
    no_stage(home.path());
}

#[tokio::test]
async fn a_login_link_refuses_before_the_provider_starts() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::write(home.join("outside"), OLD).unwrap();
    symlink("outside", home.join("auth.json")).unwrap();
    let result = finish(home, "exit 0").await;
    assert!(result.sign_in_id.is_none());
    assert_eq!(result.failure.unwrap().code, "provider_sign_in_unavailable");
    assert!(home.join("auth.json").is_symlink());
    kept(home);
}

#[tokio::test]
async fn sign_in_tightens_an_existing_account_before_use() {
    let root = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(root.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    let name = name(&codex, "codex-work");
    profiles.prepare_sign_in_directory(&codex, &name).unwrap();
    let account = home.join(".dure/accounts/codex-work");
    seed(&account);
    fs::set_permissions(&account, fs::Permissions::from_mode(0o755)).unwrap();
    profiles.prepare_sign_in_directory(&codex, &name).unwrap();
    assert_eq!(mode(&account), 0o700);
    kept(&account);
}

#[tokio::test]
async fn damaged_system_settings_keep_file_protection() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let etc = home.join("etc/codex");
    fs::create_dir_all(&etc).unwrap();
    fs::write(
        etc.join("config.toml"),
        "cli_auth_credentials_store = 'auto'\n[",
    )
    .unwrap();
    fs::create_dir(etc.join("managed_config.toml")).unwrap();
    seed(home);
    assert_eq!(finish(home, "exit 0").await.stage, SignInStageV1::Failed);
    kept(home);
}

#[tokio::test]
async fn required_store_overrides_config_before_sign_in() {
    let mut results = Vec::new();
    let mut expected = Vec::new();
    for (required, system, account, managed, file) in [
        ("file", "keyring", None, None, true),
        ("keyring", "file", Some("file"), None, false),
        ("auto", "file", None, Some("file"), false),
        ("file", "auto", None, Some("keyring"), true),
        ("broken", "keyring", None, None, false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let etc = home.join("etc/codex");
        fs::create_dir_all(&etc).unwrap();
        let config = |store| format!("cli_auth_credentials_store = '{store}'");
        fs::write(etc.join("config.toml"), config(system)).unwrap();
        if let Some(store) = account {
            fs::write(home.join("config.toml"), config(store)).unwrap();
        }
        if let Some(store) = managed {
            fs::write(etc.join("managed_config.toml"), config(store)).unwrap();
        }
        let requirement = if required == "broken" {
            config("file") + "\n["
        } else {
            config(required)
        };
        fs::write(etc.join("requirements.toml"), requirement).unwrap();
        if file {
            seed(home);
        }
        let result = finish(home, "exit 0").await;
        no_stage(home);
        results.push((required, result.stage, unchanged(home)));
        expected.push((
            required,
            if file {
                SignInStageV1::Failed
            } else {
                SignInStageV1::SignedIn
            },
            file,
        ));
    }
    assert_eq!(results, expected);
}

#[tokio::test]
async fn only_file_storage_requires_a_login_file() {
    for (system, account, managed, expected) in [
        ("keyring", None, None, SignInStageV1::SignedIn),
        ("auto", None, None, SignInStageV1::SignedIn),
        ("file", None, None, SignInStageV1::Failed),
        ("keyring", Some("file"), None, SignInStageV1::Failed),
        ("file", Some("auto"), None, SignInStageV1::SignedIn),
        (
            "file",
            Some("file"),
            Some("keyring"),
            SignInStageV1::SignedIn,
        ),
        ("keyring", Some("auto"), Some("file"), SignInStageV1::Failed),
    ] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let etc = home.join("etc/codex");
        fs::create_dir_all(&etc).unwrap();
        let config = |store| format!("cli_auth_credentials_store = '{store}'");
        fs::write(etc.join("config.toml"), config(system)).unwrap();
        if let Some(store) = account {
            fs::write(home.join("config.toml"), config(store)).unwrap();
        }
        if let Some(store) = managed {
            fs::write(etc.join("managed_config.toml"), config(store)).unwrap();
        }
        let result = finish(home, "exit 0").await;
        assert_eq!(result.stage, expected, "{system} {account:?} {managed:?}");
        no_stage(home);
    }
}

async fn check_store(store: Option<&str>, existing: bool) {
    let direct = !matches!(store, None | Some("file"));
    let root = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(root.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    let name = name(&codex, "codex-work");
    let account = home.join(".dure/accounts/codex-work");
    let settings = if existing {
        profiles.prepare_sign_in_directory(&codex, &name).unwrap();
        seed(&account);
        account.clone()
    } else {
        let canonical = home.join(".codex");
        dure_private_files::create_private_directory(&canonical).unwrap();
        canonical
    };
    if let Some(store) = store {
        fs::write(
            settings.join("config.toml"),
            format!("\"cli_auth_credentials_store\" = '{store}'"),
        )
        .unwrap();
    }
    let environment = profiles.prepare_sign_in_directory(&codex, &name).unwrap();
    let executable = home.join("codex");
    write_fixture_executable(
        &executable,
        format!(
            r#"#!/bin/sh
set -eu
printf '%s\n' "$CODEX_HOME" > '{0}/home'
printf '%s\n' "$@" > '{0}/args'
if [ "$CODEX_HOME" = '{1}' ]; then
  for stage in "$CODEX_HOME"/.dure-sign-in-*; do test ! -e "$stage"; done
else
  test ! -e "$CODEX_HOME/auth.json"
  printf replacement > "$CODEX_HOME/auth.json"
fi
"#,
            home.display(),
            account.display()
        ),
    );
    let sign_ins = profiles.sign_ins();
    let started = sign_ins
        .start(&target("codex", "codex-work"), NOW_MS, || {
            Ok(SignInLaunch {
                program: sign_in_program("codex").unwrap(),
                executable,
                environment,
                account: None,
            })
        })
        .await
        .unwrap();
    assert!(
        started.sign_in_id.is_some(),
        "{store:?}, existing={existing}"
    );
    let result = read_until(sign_ins, &started, |state| state.stage.finished()).await;
    assert_eq!(result.stage, SignInStageV1::SignedIn);
    let actual = PathBuf::from(recorded(&home, "home"));
    if direct {
        assert_eq!(actual, account);
        assert_eq!(account.join("auth.json").exists(), existing);
        if existing {
            assert!(unchanged(&account));
        }
    } else {
        assert_eq!(actual.parent(), Some(account.as_path()));
        assert!(fs::read(account.join("auth.json")).unwrap() == b"replacement");
    }
    assert_eq!(recorded(&home, "args"), "login\n--device-auth");
    no_stage(&account);
}

/// Only a login kept in the account's file is replaced from a private home.
/// auto reads the keyring first, and Codex may add stores Dure doesn't know.
const STORES: [Option<&str>; 6] = [
    None,
    Some("file"),
    Some("auto"),
    Some("keyring"),
    Some("ephemeral"),
    Some("a-later-store"),
];

#[tokio::test]
async fn new_accounts_use_the_store_inherited_from_home() {
    for store in STORES {
        check_store(store, false).await;
    }
}

#[tokio::test]
async fn existing_accounts_use_their_store() {
    for store in STORES {
        check_store(store, true).await;
    }
}

#[tokio::test]
async fn a_private_home_links_dotenv_and_relative_settings_files_only() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    seed(home);
    fs::write(home.join(".env"), b"HTTPS_PROXY=http://localhost:1").unwrap();
    fs::create_dir(home.join("rules")).unwrap();
    fs::write(home.join("rules/policy.md"), b"instructions").unwrap();
    symlink("../auth.json", home.join("rules/alias")).unwrap();
    fs::write(
        home.join("config.toml"),
        r#"
model_instructions_file = "rules/policy.md"
[agents.reader]
config_file = "rules/alias"
"#,
    )
    .unwrap();
    let result = finish(
        home,
        r#"
test -L .env && cmp -s .env ../.env || exit 21
test -L rules/policy.md && cmp -s rules/policy.md ../rules/policy.md || exit 22
test ! -e rules/alias
printf replacement > auth.json"#,
    )
    .await;
    assert_eq!(result.stage, SignInStageV1::SignedIn);
    no_stage(home);
}

#[tokio::test]
async fn a_provider_widening_the_stage_does_not_prevent_teardown() {
    let home = tempfile::tempdir().unwrap();
    seed(home.path());
    let result = finish(
        home.path(),
        "printf partial > auth.json\nchmod 755 .\nexit 1",
    )
    .await;
    assert_eq!(result.stage, SignInStageV1::Failed);
    kept(home.path());
}

#[tokio::test]
async fn a_refresh_before_publication_survives_refusal_and_one_after_success_wins() {
    for exit in [0, 1] {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        seed(home);
        let result = finish(home, &format!("printf refreshed > ../next\nmv ../next ../auth.json\nprintf replacement > auth.json\nexit {exit}")).await;
        let login = home.join("auth.json");
        if exit == 0 {
            assert_eq!(result.stage, SignInStageV1::SignedIn);
            assert!(fs::read(&login).unwrap() == b"replacement");
            fs::write(home.join("next"), b"later").unwrap();
            fs::rename(home.join("next"), &login).unwrap();
            assert!(fs::read(&login).unwrap() == b"later");
        } else {
            assert_eq!(result.stage, SignInStageV1::Failed);
            assert!(fs::read(login).unwrap() == b"refreshed");
        }
        no_stage(home);
    }
}

#[tokio::test]
async fn startup_keeps_two_running_sign_ins_and_their_logins() {
    let home = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(home.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    let sign_ins = profiles.sign_ins();
    let mut running = Vec::new();
    for directory in ["codex-work", "codex-other"] {
        profiles
            .prepare_sign_in_directory(&codex, &name(&codex, directory))
            .unwrap();
        let folder = home.join(".dure/accounts").join(directory);
        seed(&folder);
        let started = start(
            sign_ins,
            "codex",
            directory,
            codex_fixture(&folder),
            &folder,
        )
        .await;
        read_until(sign_ins, &started, |state| state.code.is_some()).await;
        running.push((folder, started));
    }
    let names = profiles.names_in_use(&codex).await.unwrap();
    assert!(names.iter().all(|name| !name.contains(".dure-sign-in-")));
    let _other = registry(&home).await;
    for (folder, started) in &running {
        let stage = PathBuf::from(recorded(folder, "home"));
        assert_eq!(stage.parent(), Some(folder.as_path()));
        assert!(stage.is_dir());
        assert!(unchanged(folder));
        assert!(
            sign_ins
                .running_in("codex", &started.profile_directory_name)
                .await
        );
    }
    sign_ins.shutdown().await;
    for (folder, _) in running {
        kept(&folder);
    }
}

#[tokio::test]
async fn a_second_backend_says_that_a_sign_in_already_runs() {
    let home = tempfile::tempdir().unwrap();
    seed(home.path());
    let first = ProviderSignIns::default();
    let program = finishing(home.path(), "sleep 30");
    let running = start(&first, "codex", "codex-work", program, home.path()).await;
    let other = tempfile::tempdir().unwrap();
    let second = ProviderSignIns::default();
    let program = finishing(other.path(), "printf replacement > auth.json");
    let refused = start(&second, "codex", "codex-work", program, home.path()).await;
    let failure = refused.failure.unwrap();
    assert_eq!(failure.code, "provider_sign_in_unavailable");
    assert_eq!(
        failure.message.as_deref(),
        Some("A sign-in for this account is already running.")
    );
    assert!(!running.stage.finished());
    assert!(unchanged(home.path()));
}

#[tokio::test]
async fn startup_removes_only_abandoned_stages() {
    let home = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(home.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-work"))
        .unwrap();
    let folder = &home.join(".dure/accounts/codex-work");
    seed(folder);
    let stale = folder.join(format!(".dure-sign-in-{SIGN_IN_ID}"));
    dure_private_files::create_private_directory(&stale).unwrap();
    fs::write(stale.join("auth.json"), b"partial").unwrap();
    let similar = folder.join(format!(".dure-sign-in-{SIGN_IN_ID}-keep"));
    dure_private_files::create_private_directory(&similar).unwrap();
    let linked = folder.join(format!(".dure-sign-in-{}", new_sign_in_id().unwrap()));
    symlink(&similar, &linked).unwrap();
    symlink(&similar, stale.join("nested")).unwrap();
    let mut leftovers = Vec::new();
    for mode in [0o755, 0o500] {
        let dir = folder.join(format!(".dure-sign-in-{}", new_sign_in_id().unwrap()));
        dure_private_files::create_private_directory(&dir).unwrap();
        seed(&dir);
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        leftovers.push(dir);
    }
    let _restarted = registry(&home).await;
    assert!(!stale.exists());
    assert!(leftovers.iter().all(|dir| !dir.exists()));
    assert!(linked.is_symlink() && similar.is_dir());
    assert!(unchanged(folder));
}

#[tokio::test]
async fn canceling_claude_keeps_its_login() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let login = home.join(".credentials.json");
    fs::write(&login, OLD).unwrap();
    let sign_ins = ProviderSignIns::default();
    let started = start(
        &sign_ins,
        "claude",
        "claude-work",
        claude_fixture(home),
        home,
    )
    .await;
    read_until(&sign_ins, &started, |state| state.asks_for_code).await;
    let (provider, id) = id(&started);
    let canceled = sign_ins.cancel(provider, id).await.unwrap();
    assert_eq!(canceled.failure.unwrap().code, "provider_sign_in_canceled");
    assert!(fs::read(login).unwrap() == OLD);
}

#[tokio::test]
async fn a_link_installed_while_waiting_is_never_replaced() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::write(home.join("outside"), OLD).unwrap();
    let result = finish(
        home,
        &format!(
            "ln -s outside '{}/auth.json'\nprintf replacement > auth.json",
            home.display()
        ),
    )
    .await;
    assert_eq!(result.stage, SignInStageV1::Failed);
    assert!(home.join("auth.json").is_symlink());
    kept(home);
}
