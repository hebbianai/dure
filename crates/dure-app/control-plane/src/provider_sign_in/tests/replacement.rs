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
        "printf partial > auth.json\ncat auth.json >&2\nexit 1",
    )
    .await;
    let failure = result.failure.unwrap();
    assert_eq!(failure.code, "provider_sign_in_refused");
    assert!(failure.message.is_none());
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
async fn a_failed_rename_keeps_the_login_and_reports_no_path() {
    // A root process bypasses the lack of write permission on the source directory.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    seed(home.path());
    let result = finish(home.path(), "printf replacement > auth.json\nchmod 500 .").await;
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result.stage, SignInStageV1::Failed);
    let failure = result.failure.unwrap();
    assert_eq!(failure.code, "provider_sign_in_refused");
    assert!(failure.message.is_none_or(|line| !line.contains('/')));
    kept(home.path());
}

#[tokio::test]
async fn a_link_or_a_non_file_store_refuses_before_the_provider_starts() {
    for config in [
        None,
        Some("cli_auth_credentials_store = 'keyring'"),
        Some("\"cli_auth_credentials_store\" = 'auto'"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        if let Some(config) = config {
            seed(home);
            fs::write(home.join("config.toml"), config).unwrap();
        } else {
            fs::write(home.join("outside"), OLD).unwrap();
            symlink("outside", home.join("auth.json")).unwrap();
        }
        let result = finish(home, "exit 0").await;
        assert!(result.sign_in_id.is_none());
        assert_eq!(result.failure.unwrap().code, "provider_sign_in_unavailable");
        assert_eq!(home.join("auth.json").is_symlink(), config.is_none());
        kept(home);
    }
}

#[tokio::test]
async fn startup_keeps_two_running_sign_ins_and_their_logins() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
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
async fn startup_removes_only_abandoned_stages() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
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
    let _restarted = registry(&home).await;
    assert!(!stale.exists());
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
async fn antigravity_cannot_mix_one_new_file_with_the_old_pair() {
    let home = tempfile::tempdir().unwrap();
    let account = home.path();
    let directory = account.join(".gemini/antigravity-cli");
    fs::create_dir_all(&directory).unwrap();
    let token = directory.join("antigravity-oauth-token-unified");
    let session = directory.join("antigravity-oauth-token-unified-session");
    for file in [&token, &session] {
        fs::write(file, OLD).unwrap();
    }
    let executable = account.join("agy");
    write_fixture_executable(
        &executable,
        r#"#!/bin/sh
set -eu
mkdir -p "$2/antigravity-cli"
printf partial > "$2/antigravity-cli/antigravity-oauth-token-unified"
"#,
    );
    let sign_ins = ProviderSignIns::default();
    let started = start(
        &sign_ins,
        "antigravity",
        "antigravity-work",
        executable,
        account,
    )
    .await;
    let result = read_until(&sign_ins, &started, |state| state.stage.finished()).await;
    assert_eq!(result.stage, SignInStageV1::Failed);
    for file in [&token, &session] {
        assert!(fs::read(file).unwrap() == OLD);
    }
    no_stage(account);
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

#[tokio::test]
async fn a_home_setting_cannot_hide_the_account_keyring_during_preparation() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    let account = home.join(".dure/accounts/codex-work");
    for folder in [
        home.join(".codex"),
        home.join(".dure/accounts"),
        account.clone(),
    ] {
        dure_private_files::create_private_directory(&folder).unwrap();
    }
    let keyring = "cli_auth_credentials_store = 'keyring'";
    fs::write(
        home.join(".codex/config.toml"),
        "cli_auth_credentials_store = 'file'",
    )
    .unwrap();
    fs::write(account.join("config.toml"), keyring).unwrap();
    seed(&account);
    let refused = profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-work"))
        .unwrap_err();
    assert!(
        refused
            .detail
            .is_some_and(|reason| reason.contains("keyring"))
    );
    assert!(fs::read(account.join("config.toml")).unwrap() == keyring.as_bytes());
    kept(&account);
}
