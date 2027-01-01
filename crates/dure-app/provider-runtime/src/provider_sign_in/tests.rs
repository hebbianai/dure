use std::collections::{BTreeMap, BTreeSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dure_app_sqlite::SqliteDomainStore;
use serde_json::json;

use super::*;
#[cfg(unix)]
use crate::fixture_executable::write_fixture_executable;
use crate::provider_credential_profile::{
    ProviderCredentialProfileRegistry, RegisterProviderCredentialProfileBodyV1,
};

#[cfg(unix)]
mod replacement;
#[cfg(unix)]
use replacement::*;

const NOW_MS: i64 = 2_000_000_000_000;
const SIGN_IN_ID: &str = "0123456789abcdef0123456789abcdef";

/// Prints what `codex login --device-auth` printed, records its environment,
/// its PID and a child's, and waits as Codex waits for the person.
#[cfg(unix)]
fn codex_fixture(root: &Path) -> PathBuf {
    let record = root.display();
    let script = format!(
        r#"#!/bin/sh
rm -f "${{CODEX_HOME:?}}/auth.json"
printf '%s\n' "$CODEX_HOME" > '{record}/home'
echo $$ > '{record}/pid'
sleep 600 &
echo $! > '{record}/child'
printf '\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n1. Open this link in your browser and sign in to your account\n   \033[94mhttps://auth.openai.com/codex/device\033[0m\n\n2. Enter this one-time code \033[90m(expires in 15 minutes)\033[0m\n   \033[94mZML1-2ZVMR\033[0m\n\n'
wait
"#
    );
    let path = root.join("codex");
    write_fixture_executable(&path, script);
    path
}

/// Prints what `claude auth login` printed without a browser and answers a
/// pasted code as Claude Code does.
#[cfg(unix)]
fn claude_fixture(root: &Path) -> PathBuf {
    let record = root.display();
    let script = format!(
        r#"#!/bin/sh
echo $$ > '{record}/pid'
printf 'Opening browser to sign in\342\200\246\nIf the browser didn'"'"'t open, visit:\nhttps://claude.ai/oauth/authorize?z-test\nPaste code here if prompted > '
while IFS= read -r code; do
  case "$code" in
    good#code) printf 'Login successful.\n'; exit 0 ;;
    *'#'*) printf "Couldn't log in: That code wasn't accepted. Sign in again to get a new code.\n" >&2; exit 1 ;;
    *) printf "That doesn't look like the full code. Copy all of it, including the # in the middle.\n" ;;
  esac
done
exit 3
"#
    );
    let path = root.join("claude");
    write_fixture_executable(&path, script);
    path
}

/// Prints what `agy login --no-browser` printed, records its arguments and
/// whether its login stays in files, and on the right code writes its login
/// where `--gemini_dir` says, readable by others as a careless provider
/// might.
#[cfg(unix)]
fn antigravity_fixture(root: &Path) -> PathBuf {
    let record = root.display();
    let script = format!(
        r#"#!/bin/sh
printf '%s\n' "$@" > '{record}/arguments'
printf '%s\n' "${{AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-unset}}" > '{record}/file-storage'
printf 'Open this URL in a browser to sign in with Google:\n\n  https://accounts.google.com/o/oauth2/auth?client_id=test&redirect_uri=https%%3A%%2F%%2Fantigravity.google%%2Foauth-callback\n\nPaste the authorization code (or full callback URL) and press Enter:\n'
IFS= read -r code
[ "$code" = good-code ] || {{ echo 'Error: exchange failed' >&2; exit 1; }}
mkdir -p "$2/antigravity-cli"
chmod 755 "$2" "$2/antigravity-cli"
printf token > "$2/antigravity-cli/antigravity-oauth-token-unified"
chmod 644 "$2/antigravity-cli/antigravity-oauth-token-unified"
echo 'Signed in.'
"#
    );
    let path = root.join("agy");
    write_fixture_executable(&path, script);
    path
}

fn provider(id: &str) -> ProviderIdV1 {
    ProviderIdV1::new(id).unwrap()
}

fn name(provider_id: &ProviderIdV1, name: &str) -> ProviderCredentialProfileDirectoryNameV1 {
    ProviderCredentialProfileDirectoryNameV1::new(provider_id, name).unwrap()
}

fn target(provider_id: &str, directory: &str) -> SignInTarget {
    let provider_id = provider(provider_id);
    SignInTarget {
        name: name(&provider_id, directory),
        provider_id,
        registered_as: None,
        joins_running: true,
    }
}

fn launch(provider_id: &str, executable: PathBuf, home: &Path) -> SignInLaunch {
    // Production prepares every account as an owner-only directory.
    #[cfg(unix)]
    fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
    let state_root = match provider_id {
        "antigravity" => "DURE_ANTIGRAVITY_CONFIG_DIR",
        "claude" => "CLAUDE_CONFIG_DIR",
        _ => "CODEX_HOME",
    };
    let environment = ProviderStateEnvironment::from_mutations(
        BTreeMap::from([(state_root.into(), home.display().to_string())]),
        BTreeSet::new(),
    )
    .unwrap();
    SignInLaunch {
        program: sign_in_program(provider_id).unwrap(),
        executable,
        account: SignInAccount::of(&provider(provider_id), &environment).unwrap(),
        environment,
    }
}

async fn start(
    sign_ins: &ProviderSignIns,
    provider_id: &str,
    directory: &str,
    executable: PathBuf,
    home: &Path,
) -> ProviderSignInV1 {
    sign_ins
        .start(&target(provider_id, directory), NOW_MS, || {
            Ok(launch(provider_id, executable, home))
        })
        .await
        .unwrap()
}

/// What names `sign_in` in a read, answer or cancel.
fn id(sign_in: &ProviderSignInV1) -> (&str, &str) {
    (&sign_in.provider_id, sign_in.sign_in_id.as_deref().unwrap())
}

/// Reads until `done` holds, waiting for each change.
async fn read_until(
    sign_ins: &ProviderSignIns,
    started: &ProviderSignInV1,
    done: impl Fn(&ProviderSignInV1) -> bool,
) -> ProviderSignInV1 {
    let (provider_id, sign_in_id) = id(started);
    let mut current = sign_ins
        .read(provider_id, sign_in_id, None, Duration::ZERO)
        .await
        .unwrap();
    for _ in 0..50 {
        if done(&current) {
            return current;
        }
        current = sign_ins
            .read(
                provider_id,
                sign_in_id,
                Some(current.revision),
                MAX_READ_WAIT,
            )
            .await
            .unwrap();
    }
    panic!("the sign-in never got there: {current:?}");
}

#[cfg(unix)]
fn recorded(root: &Path, file: &str) -> String {
    for _ in 0..100 {
        if let Ok(pid) = fs::read_to_string(root.join(file)) {
            if !pid.trim().is_empty() {
                return pid.trim().to_owned();
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{file} was never recorded");
}

/// Whether `pid` runs now: not gone, nor left as a zombie no one reaped yet.
#[cfg(unix)]
fn alive(pid: &str) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&output.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[cfg(unix)]
fn gone(pid: &str) -> bool {
    for _ in 0..250 {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// npm installs Codex as a script, which Windows starts only through Node.
#[cfg(windows)]
#[tokio::test]
async fn npms_codex_signs_an_account_in() {
    let root = tempfile::tempdir().unwrap();
    let executable = root
        .path()
        .join("npm/node_modules/@openai/codex/bin/codex.js");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    let approved = root.path().join("approved");
    let script = r#"
const fs = require("fs"), path = require("path");
console.log("1. Open this link in your browser and sign in to your account\n   https://auth.openai.com/codex/device\n\n2. Enter this one-time code (expires in 15 minutes)\n   ZML1-2ZVMR\n");
setInterval(() => {
  if (!fs.existsSync(APPROVED)) return;
  fs.writeFileSync(path.join(process.env.CODEX_HOME, "auth.json"), "{}\n");
  process.exit(0);
}, 20);
"#
    .replace("APPROVED", &json!(approved).to_string());
    fs::write(&executable, script).unwrap();
    let login = root.path().join("codex-work");
    dure_private_files::create_private_directory(&login).unwrap();

    let sign_ins = ProviderSignIns::default();
    let started = start(&sign_ins, "codex", "codex-work", executable, &login).await;
    let waiting = read_until(&sign_ins, &started, |state| {
        state.stage == SignInStageV1::Failed || state.code.is_some()
    })
    .await;
    assert_eq!(waiting.failure, None);
    assert_eq!(waiting.code.as_deref(), Some("ZML1-2ZVMR"));
    fs::write(&approved, "").unwrap();
    let ended = read_until(&sign_ins, &started, |state| {
        !matches!(
            state.stage,
            SignInStageV1::Starting | SignInStageV1::WaitingForPerson
        )
    })
    .await;
    assert_eq!(ended.failure, None);
    assert!(login.join("auth.json").is_file());
}

#[cfg(unix)]
#[tokio::test]
async fn codex_shows_its_page_and_code_with_the_login_s_environment_until_canceled() {
    let root = tempfile::tempdir().unwrap();
    let sign_ins = ProviderSignIns::default();
    let executable = codex_fixture(root.path());
    let login = root.path().join("codex-work");
    dure_private_files::create_private_directory(&login).unwrap();
    seed(&login);

    let started = start(&sign_ins, "codex", "codex-work", executable, &login).await;
    assert_eq!(
        started.expires_at_ms,
        NOW_MS + SIGN_IN_LIFETIME.as_millis() as i64
    );
    let waiting = read_until(&sign_ins, &started, |state| {
        state.stage == SignInStageV1::WaitingForPerson && state.code.is_some()
    })
    .await;
    let sign_in_id = started.sign_in_id.clone().unwrap();
    assert!(valid_sign_in_id(&sign_in_id), "{sign_in_id}");
    assert_eq!(
        serde_json::to_value(&waiting).unwrap(),
        json!({
            "signInId": sign_in_id,
            "providerId": "codex",
            "profileDirectoryName": "codex-work",
            "revision": waiting.revision,
            "stage": "waiting_for_person",
            "url": "https://auth.openai.com/codex/device",
            "code": "ZML1-2ZVMR",
            "asksForCode": false,
            "expiresAtMs": NOW_MS + SIGN_IN_LIFETIME.as_millis() as i64,
        })
    );
    let stage = PathBuf::from(recorded(root.path(), "home"));
    assert_eq!(stage, login.join(format!(".dure-sign-in-{sign_in_id}")));
    assert_eq!(mode(&stage), 0o700);
    assert!(unchanged(&login));
    let (provider_pid, child_pid) = (recorded(root.path(), "pid"), recorded(root.path(), "child"));
    assert!(alive(&provider_pid) && alive(&child_pid));

    // Starting again joins the sign-in that runs there.
    let joined = sign_ins
        .start(&target("codex", "codex-work"), NOW_MS + 1, || {
            panic!("a second sign-in started in the same folder")
        })
        .await
        .unwrap();
    assert_eq!(joined, waiting);
    // A start in a folder the backend named never joins another's sign-in.
    let unnamed = SignInTarget {
        joins_running: false,
        ..target("codex", "codex-work")
    };
    assert!(matches!(
        sign_ins
            .start(&unnamed, NOW_MS + 1, || panic!("a second sign-in started"))
            .await,
        Err(Refusal::NameTaken)
    ));
    // Codex reads no code back.
    assert!(matches!(
        sign_ins.answer("codex", &sign_in_id, "X#Y".into()).await,
        Err(Refusal::NotWaiting)
    ));
    // Requests name the sign-in by its ID and its provider.
    let other = new_sign_in_id().unwrap();
    assert!(
        sign_ins
            .read("codex", &other, None, Duration::ZERO)
            .await
            .is_none()
    );
    assert!(
        sign_ins
            .read("claude", &sign_in_id, None, Duration::ZERO)
            .await
            .is_none()
    );
    assert!(matches!(
        sign_ins.cancel("codex", &other).await,
        Err(Refusal::NotFound)
    ));

    let canceled = sign_ins.cancel("codex", &sign_in_id).await.unwrap();
    assert_eq!(canceled.stage, SignInStageV1::Failed);
    assert_eq!(
        canceled.failure,
        Some(SignInFailureV1::new("provider_sign_in_canceled", None))
    );
    assert_eq!((canceled.url, canceled.code), (None, None));
    kept(&login);
    assert!(gone(&provider_pid), "the provider outlived its sign-in");
    assert!(
        gone(&child_pid),
        "what the provider started outlived its sign-in"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_signs_in_on_the_account_s_folder_and_leaves_its_login_owner_only() {
    let root = tempfile::tempdir().unwrap();
    let account = root.path().join("antigravity-work");
    fs::create_dir(&account).unwrap();
    fs::set_permissions(&account, fs::Permissions::from_mode(0o700)).unwrap();
    let sign_ins = ProviderSignIns::default();
    let executable = antigravity_fixture(root.path());

    let started = start(
        &sign_ins,
        "antigravity",
        "antigravity-work",
        executable,
        &account,
    )
    .await;
    let (provider_id, sign_in_id) = id(&started);
    let waiting = read_until(&sign_ins, &started, |state| state.asks_for_code).await;
    assert!(
        waiting
            .url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://accounts.google.com/o/oauth2/auth?"))
    );
    assert_eq!(
        fs::read_to_string(root.path().join("arguments")).unwrap(),
        format!(
            "--gemini_dir\n{}/.gemini\nlogin\n--no-browser\n",
            account.display()
        )
    );
    assert_eq!(
        fs::read_to_string(root.path().join("file-storage")).unwrap(),
        "1\n"
    );

    sign_ins
        .answer(provider_id, sign_in_id, "good-code".into())
        .await
        .unwrap();
    let signed_in = read_until(&sign_ins, &started, |state| state.stage.finished()).await;
    assert_eq!(signed_in.stage, SignInStageV1::SignedIn);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let login = account.join(".gemini/antigravity-cli");
    assert_eq!(mode(&account.join(".gemini")), 0o700);
    assert_eq!(mode(&login), 0o700);
    assert_eq!(mode(&login.join("antigravity-oauth-token-unified")), 0o600);
}

#[tokio::test]
async fn an_antigravity_sign_in_never_runs_without_an_account_folder() {
    let environment = ProviderStateEnvironment::from_mutations(
        BTreeMap::new(),
        BTreeSet::from(["DURE_ANTIGRAVITY_CONFIG_DIR".to_string()]),
    )
    .unwrap();
    assert_eq!(
        SignInAccount::of(&provider("antigravity"), &environment)
            .err()
            .map(|failure| failure.code),
        Some("provider_sign_in_unavailable".to_string())
    );
    assert!(
        SignInAccount::of(&provider("codex"), &environment)
            .unwrap()
            .is_none()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn claude_takes_the_code_its_page_shows_and_says_what_it_did_not_take() {
    let root = tempfile::tempdir().unwrap();
    let sign_ins = ProviderSignIns::default();
    let executable = claude_fixture(root.path());

    let started = start(&sign_ins, "claude", "claude-work", executable, root.path()).await;
    let (provider_id, sign_in_id) = id(&started);
    let waiting = read_until(&sign_ins, &started, |state| state.asks_for_code).await;
    assert_eq!(waiting.stage, SignInStageV1::WaitingForPerson);
    assert_eq!(
        waiting.url.as_deref(),
        Some("https://claude.ai/oauth/authorize?z-test")
    );
    assert_eq!((waiting.code, waiting.notice), (None, None));

    sign_ins
        .answer(provider_id, sign_in_id, "short".into())
        .await
        .unwrap();
    let noticed = read_until(&sign_ins, &started, |state| state.notice.is_some()).await;
    assert_eq!(
        noticed.notice.as_deref(),
        Some(
            "That doesn't look like the full code. Copy all of it, including the # in the middle."
        )
    );
    assert_eq!(noticed.stage, SignInStageV1::WaitingForPerson);

    sign_ins
        .answer(provider_id, sign_in_id, "good#code".into())
        .await
        .unwrap();
    let signed_in = read_until(&sign_ins, &started, |state| state.stage.finished()).await;
    assert_eq!(signed_in.stage, SignInStageV1::SignedIn);
    assert_eq!(signed_in.failure, None);
    assert!(gone(&recorded(root.path(), "pid")));
    // A finished sign-in takes no more answers, and stays readable.
    assert!(matches!(
        sign_ins
            .answer(provider_id, sign_in_id, "good#code".into())
            .await,
        Err(Refusal::NotWaiting)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_code_ends_the_sign_in_with_the_provider_s_reason() {
    let root = tempfile::tempdir().unwrap();
    let sign_ins = ProviderSignIns::default();
    let started = start(
        &sign_ins,
        "claude",
        "claude-work",
        claude_fixture(root.path()),
        root.path(),
    )
    .await;
    read_until(&sign_ins, &started, |state| state.asks_for_code).await;

    let (provider_id, sign_in_id) = id(&started);
    sign_ins
        .answer(provider_id, sign_in_id, "wrong#code".into())
        .await
        .unwrap();
    let refused = read_until(&sign_ins, &started, |state| state.stage.finished()).await;
    assert_eq!(
        refused.failure,
        Some(SignInFailureV1::new(
            "provider_sign_in_refused",
            Some(
                "Couldn't log in: That code wasn't accepted. Sign in again to get a new code."
                    .into()
            )
        ))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_sign_in_expires_and_stops_its_provider() {
    let root = tempfile::tempdir().unwrap();
    let sign_ins = ProviderSignIns {
        lifetime: Duration::from_millis(400),
        ..ProviderSignIns::default()
    };
    seed(root.path());
    let started = start(
        &sign_ins,
        "codex",
        "codex-work",
        codex_fixture(root.path()),
        root.path(),
    )
    .await;
    let provider_pid = recorded(root.path(), "pid");

    let expired = read_until(&sign_ins, &started, |state| state.stage.finished()).await;
    assert_eq!(
        expired.failure,
        Some(SignInFailureV1::new("provider_sign_in_expired", None))
    );
    kept(root.path());
    assert!(gone(&provider_pid));
}

#[cfg(unix)]
#[tokio::test]
async fn a_sign_in_no_client_reads_any_more_is_canceled_with_its_provider() {
    let root = tempfile::tempdir().unwrap();
    let sign_ins = ProviderSignIns {
        caller_lease: Duration::from_millis(600),
        ..ProviderSignIns::default()
    };
    seed(root.path());
    let started = start(
        &sign_ins,
        "codex",
        "codex-work",
        codex_fixture(root.path()),
        root.path(),
    )
    .await;
    let (provider_id, sign_in_id) = id(&started);
    let provider_pid = recorded(root.path(), "pid");
    // While a client reads it, it keeps waiting for the person.
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let read = sign_ins
            .read(provider_id, sign_in_id, None, Duration::ZERO)
            .await
            .unwrap();
        assert!(!read.stage.finished(), "{read:?}");
    }
    assert!(alive(&provider_pid));
    // The client is gone: no one would register what it signs in.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let abandoned = sign_ins
        .read(provider_id, sign_in_id, None, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(
        abandoned.failure,
        Some(SignInFailureV1::new("provider_sign_in_abandoned", None))
    );
    kept(root.path());
    assert!(gone(&provider_pid));
}

#[tokio::test]
async fn a_launch_that_cannot_start_is_a_failed_sign_in_and_nothing_runs() {
    let sign_ins = ProviderSignIns::default();
    let failed = sign_ins
        .start(&target("claude", "claude-work"), NOW_MS, || {
            Err(SignInFailureV1::new(
                "provider_credential_profile_unavailable",
                Some("credential_overlay_wrong_type: shared entry is not a link".into()),
            ))
        })
        .await
        .unwrap();
    assert_eq!(failed.stage, SignInStageV1::Failed);
    // Nothing ran, so there is no sign-in to name.
    assert_eq!(failed.sign_in_id, None);
    assert_eq!(
        failed.failure.unwrap(),
        SignInFailureV1::new(
            "provider_credential_profile_unavailable",
            Some("credential_overlay_wrong_type: shared entry is not a link".into())
        )
    );
    assert!(sign_ins.inner.lock().await.sessions.is_empty());
}

#[test]
fn a_failure_says_only_what_a_client_may_show() {
    for message in [
        "could not open /home/person/.codex",
        "reordered \u{202E}txet",
        "two\u{2028}lines",
    ] {
        assert_eq!(
            SignInFailureV1::new("provider_sign_in_refused", Some(message.into())).message,
            None,
            "{message:?}"
        );
    }
}

#[test]
fn the_backend_advertises_its_sign_in() {
    assert!(
        crate::control_plane_build_identity::capabilities()
            .iter()
            .any(|capability| capability == "provider_credential_profile.sign_in.v1")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn running_sign_ins_are_bounded_and_shutdown_stops_them_all() {
    let root = tempfile::tempdir().unwrap();
    let sign_ins = ProviderSignIns::default();
    let mut pids = Vec::new();
    for index in 0..MAX_RUNNING_SIGN_INS {
        let record = root.path().join(index.to_string());
        fs::create_dir(&record).unwrap();
        seed(&record);
        let directory = format!("codex-{index}");
        start(
            &sign_ins,
            "codex",
            &directory,
            codex_fixture(&record),
            &record,
        )
        .await;
        pids.push(recorded(&record, "pid"));
    }
    assert!(matches!(
        sign_ins
            .start(&target("codex", "codex-more"), NOW_MS, || {
                panic!("a sign-in started past the bound")
            })
            .await,
        Err(Refusal::Busy)
    ));

    sign_ins.shutdown().await;
    for (index, pid) in pids.into_iter().enumerate() {
        kept(&root.path().join(index.to_string()));
        assert!(gone(&pid), "a provider outlived the backend's shutdown");
    }
}

async fn registry(home: &Path) -> ProviderCredentialProfileRegistry<SqliteDomainStore> {
    let dure_home = home.join(".dure");
    dure_private_files::create_private_folders(&dure_home).unwrap();
    let store = Arc::new(
        SqliteDomainStore::open(&dure_home.join("application-state.sqlite3"))
            .await
            .unwrap(),
    );
    ProviderCredentialProfileRegistry::with_platform_home(dure_home, Some(home.into()), store)
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_sign_in_folder_is_made_as_the_app_makes_it_and_prepared_as_a_launch() {
    let root = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(root.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");

    let environment = profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-work"))
        .unwrap();
    let folder = home.join(".dure/accounts/codex-work");
    for directory in [home.join(".dure/accounts"), folder.clone()] {
        crate::fixture_files::assert_private_directory(&directory);
    }
    assert_eq!(
        environment.values().get("CODEX_HOME").map(String::as_str),
        Some(folder.to_str().unwrap())
    );
    // Preparing it again keeps the folder.
    profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-work"))
        .unwrap();

    // A provider can leave an empty directory in place of a shared link.
    let claude = provider("claude");
    profiles
        .prepare_sign_in_directory(&claude, &name(&claude, "claude-work"))
        .unwrap();
    let shared = home.join(".dure/accounts/claude-work/agents");
    assert!(
        fs::symlink_metadata(&shared)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fs::remove_file(&shared).unwrap();
    fs::create_dir(&shared).unwrap();
    profiles
        .prepare_sign_in_directory(&claude, &name(&claude, "claude-work"))
        .unwrap();
    assert_eq!(fs::read_link(&shared).unwrap(), home.join(".claude/agents"));

    // Private data at the same location still blocks preparation.
    fs::remove_file(&shared).unwrap();
    fs::create_dir(&shared).unwrap();
    fs::write(shared.join("own"), b"keep").unwrap();
    let refused = profiles
        .prepare_sign_in_directory(&claude, &name(&claude, "claude-work"))
        .unwrap_err();
    assert_eq!(
        refused.error,
        crate::provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable
    );
    let check = refused.detail.unwrap();
    assert!(check.starts_with("credential_"), "{check}");
    assert!(!check.contains('/'), "{check}");
    assert_eq!(fs::read(shared.join("own")).unwrap(), b"keep");
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_sign_in_without_a_name_takes_the_first_free_numbered_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(root.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    let next = async || {
        numbered_name(&codex, &profiles.names_in_use(&codex).await.unwrap())
            .unwrap()
            .as_str()
            .to_owned()
    };

    assert_eq!(next().await, "codex-1");
    // A folder already there, signed in or not, is not taken.
    profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-1"))
        .unwrap();
    assert_eq!(next().await, "codex-2");
    // Nor is a name another login registered as its account ID.
    profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-elsewhere"))
        .unwrap();
    profiles
        .register(RegisterProviderCredentialProfileBodyV1 {
            schema_version: 1,
            provider_id: "codex".into(),
            reference_id: "codex-2".into(),
            profile_directory_name: "codex-elsewhere".into(),
        })
        .await
        .unwrap();
    assert_eq!(next().await, "codex-3");
    // Signing a registered folder in again keeps its account ID.
    assert_eq!(
        profiles
            .registered_account(&codex, &name(&codex, "codex-elsewhere"))
            .await
            .unwrap()
            .as_deref(),
        Some("codex-2")
    );
    assert_eq!(
        profiles
            .registered_account(&codex, &name(&codex, "codex-1"))
            .await
            .unwrap(),
        None
    );
    // A folder that differs only in case is the same folder on a Mac.
    fs::create_dir(home.join(".dure/accounts/codex-3")).unwrap();
    fs::create_dir(home.join(".dure/accounts/CODEX-4")).unwrap();
    assert_eq!(next().await, "codex-5");
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn a_name_that_a_folder_or_account_there_takes_ignoring_case_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(root.path()).unwrap();
    let profiles = registry(&home).await;
    let codex = provider("codex");
    profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-Work"))
        .unwrap();
    profiles
        .prepare_sign_in_directory(&codex, &name(&codex, "codex-elsewhere"))
        .unwrap();
    profiles
        .register(RegisterProviderCredentialProfileBodyV1 {
            schema_version: 1,
            provider_id: "codex".into(),
            reference_id: "codex-Team".into(),
            profile_directory_name: "codex-elsewhere".into(),
        })
        .await
        .unwrap();
    let start = async |directory: &str| {
        dispatch(
            &profiles,
            START_OPERATION,
            &json!({"schemaVersion": 1, "providerId": "codex", "profileDirectoryName": directory}),
            NOW_MS,
        )
        .await
    };

    // An account ID is one too: the login could never be registered under it.
    profiles
        .register(RegisterProviderCredentialProfileBodyV1 {
            schema_version: 1,
            provider_id: "codex".into(),
            reference_id: "codex-shared".into(),
            profile_directory_name: "codex-elsewhere".into(),
        })
        .await
        .unwrap();
    let case = |alike: &str| {
        format!(
            "{alike} is in use there, and a disk that ignores case counts it as the same folder."
        )
    };
    for (directory, reason) in [
        ("codex-work", case("codex-Work")),
        ("codex-team", case("codex-Team")),
        (
            "codex-shared",
            "codex-shared is already the account ID of another folder.".into(),
        ),
    ] {
        let refused = start(directory).await.unwrap();
        assert_eq!(
            refused["signIn"],
            json!({
                "providerId": "codex",
                "profileDirectoryName": directory,
                "revision": 1,
                "stage": "failed",
                "asksForCode": false,
                "expiresAtMs": 0,
                "failure": {
                    "code": "provider_sign_in_name_conflict",
                    "message": reason,
                },
            }),
            "{directory}"
        );
    }
    // Nothing was made or run for them.
    assert!(!home.join(".dure/accounts/codex-team").exists());
    assert!(!home.join(".dure/accounts/codex-shared").exists());
    // Signing a registered folder in again is no conflict.
    assert!(
        !profiles
            .names_another_folder(&codex, &name(&codex, "codex-elsewhere"))
            .await
            .unwrap()
    );
    assert!(profiles.sign_ins().inner.lock().await.sessions.is_empty());
    // A name with a capital is refused before anything else.
    assert_eq!(
        start("codex-Work").await.unwrap_err().code,
        "provider_sign_in_request_invalid"
    );
}

#[tokio::test]
async fn requests_name_a_provider_this_backend_signs_in_and_an_ascii_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(root.path()).unwrap();
    let profiles = registry(&home).await;
    let refused = async |operation: &str, body: serde_json::Value| {
        dispatch(&profiles, operation, &body, NOW_MS)
            .await
            .unwrap_err()
            .code
    };

    for (operation, body, code) in [
        (
            START_OPERATION,
            json!({"schemaVersion": 1, "providerId": "kimi"}),
            "provider_sign_in_unsupported",
        ),
        (
            START_OPERATION,
            json!({"schemaVersion": 2, "providerId": "codex"}),
            "provider_sign_in_request_invalid",
        ),
        (
            START_OPERATION,
            json!({"schemaVersion": 1, "providerId": "codex", "profileDirectoryName": "claude-x"}),
            "provider_sign_in_request_invalid",
        ),
        (
            START_OPERATION,
            json!({"schemaVersion": 1, "providerId": "codex", "profileDirectoryName": "codex-\u{e9}"}),
            "provider_sign_in_request_invalid",
        ),
        (
            START_OPERATION,
            json!({"schemaVersion": 1, "providerId": "codex", "extra": true}),
            "provider_sign_in_request_invalid",
        ),
        (
            READ_OPERATION,
            json!({"schemaVersion": 1, "providerId": "codex", "signInId": SIGN_IN_ID}),
            "provider_sign_in_not_found",
        ),
        (
            READ_OPERATION,
            json!({"schemaVersion": 1, "providerId": "codex", "signInId": "codex-x"}),
            "provider_sign_in_request_invalid",
        ),
        (
            READ_OPERATION,
            json!({"schemaVersion": 1, "providerId": "codex", "profileDirectoryName": "codex-x"}),
            "provider_sign_in_request_invalid",
        ),
        (
            ANSWER_OPERATION,
            json!({"schemaVersion": 1, "providerId": "claude", "signInId": SIGN_IN_ID, "answer": "a b"}),
            "provider_sign_in_request_invalid",
        ),
        (
            ANSWER_OPERATION,
            json!({"schemaVersion": 1, "providerId": "claude", "signInId": SIGN_IN_ID, "answer": "a#b"}),
            "provider_sign_in_not_found",
        ),
        (
            CANCEL_OPERATION,
            json!({"schemaVersion": 1, "providerId": "claude", "signInId": SIGN_IN_ID}),
            "provider_sign_in_not_found",
        ),
        (
            CANCEL_OPERATION,
            json!({"schemaVersion": 1, "providerId": "claude", "signInId": SIGN_IN_ID.to_uppercase()}),
            "provider_sign_in_request_invalid",
        ),
    ] {
        assert_eq!(
            refused(operation, body.clone()).await,
            code,
            "{operation} {body}"
        );
    }
}
