//! Read-only provider login status and display identity (email and plan),
//! the login Claude Code stored for a config directory, and stamps of where a
//! login is stored, which tell when it changed.
//!
//! Only authentication state and display-safe identity fields cross IPC;
//! stored logins and outbound credential transfers keep tokens inside the
//! native adapter. Missing credentials are distinct from unreadable or
//! unknown formats so the UI offers login only when unauthenticated state is
//! confirmed.

use base64::Engine as _;
#[cfg(target_os = "macos")]
pub(crate) use dure_provider_profile::claude_login::claude_keychain_service;
use dure_provider_profile::claude_login::{self, CLAUDE_CREDENTIAL_FILE};
use dure_provider_profile::login_usage::read_grok_account;
use dure_provider_profile::usage_check::collector::now_millis;
use dure_provider_profile::usage_check::launch::{LaunchError, Launches};
pub(crate) use dure_provider_profile::usage_check::{
    claude_login_present, credential_file_stamp, read_credential_file, StoredLoginStamp,
    StoredLoginUnreadable,
};
use serde::Serialize;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginStatus {
    Authenticated,
    Unauthenticated,
    Unknown,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct LoginIdentity {
    pub status: LoginStatus,
    pub email: Option<String>,
    pub plan: Option<String>,
}

fn identity(status: LoginStatus) -> LoginIdentity {
    LoginIdentity {
        status,
        email: None,
        plan: None,
    }
}

/// CLAUDE_CONFIG_DIR 루트의 `.claude.json`에서 `oauthAccount.emailAddress`만
/// 읽는다. 계정 overlay는 `{dir}/.claude.json`, 시스템 기본은 `~/.claude.json`
/// — Claude Code는 CLAUDE_CONFIG_DIR 미설정 시 홈 루트에 쓴다.
fn claude_identity_at(config_root: &Path, status: LoginStatus) -> LoginIdentity {
    let value = std::fs::read_to_string(config_root.join(".claude.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    LoginIdentity {
        status,
        email: value
            .as_ref()
            .and_then(|value| value.pointer("/oauthAccount/emailAddress"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        plan: None,
    }
}

/// The credential Claude Code stored for one config directory: on macOS its
/// Keychain item (`scoped_config_root` names it for an account profile, `None`
/// is the default login; `keychain` replaces the search list in tests), else
/// the directory's credential file, which Claude Code also falls back to.
/// `Ok(None)` when neither exists. The secret stays in the returned bytes.
pub(crate) fn read_claude_stored_login(
    directory: &Path,
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
) -> Result<Option<Vec<u8>>, StoredLoginUnreadable> {
    #[cfg(target_os = "macos")]
    {
        let item = read_claude_keychain_login(scoped_config_root, keychain)
            .map_err(|_| StoredLoginUnreadable)?;
        if item.is_some() {
            return Ok(item);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (scoped_config_root, keychain);
    read_credential_file(&directory.join(CLAUDE_CREDENTIAL_FILE))
}

/// Read only the selected profile's native store for an outbound SSH transfer.
/// The caller validates the profile directory; never substitute the default store.
#[cfg(target_os = "macos")]
pub(crate) fn read_claude_keychain_credential(
    config_root: &str,
) -> Result<Option<Vec<u8>>, String> {
    read_claude_keychain_credential_from(config_root, None)
}

#[cfg(target_os = "macos")]
pub(crate) fn read_claude_keychain_credential_from(
    config_root: &str,
    keychain: Option<&Path>,
) -> Result<Option<Vec<u8>>, String> {
    read_claude_keychain_login(Some(config_root), keychain)
}

/// The stored Claude login Claude Code keeps in the Keychain for one config
/// directory (`None` is its default login without CLAUDE_CONFIG_DIR).
/// `Ok(None)` when the item does not exist. The secret stays in the returned
/// bytes; no error carries it.
#[cfg(target_os = "macos")]
fn read_claude_keychain_login(
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
) -> Result<Option<Vec<u8>>, String> {
    use dure_provider_profile::usage_check::MAX_CREDENTIAL_BYTES;
    let output =
        find_claude_keychain_item(scoped_config_root, keychain, &["-w"], MAX_CREDENTIAL_BYTES)
            .map_err(|_| {
                "credential_transfer_unavailable: cannot read Claude Keychain".to_string()
            })?;
    if output.status.code() == Some(44) {
        return Ok(None);
    }
    if output.exceeded_limit {
        return Err(format!(
            "credential_transfer_too_large: Claude Keychain credential exceeds {} MiB",
            MAX_CREDENTIAL_BYTES / (1024 * 1024)
        ));
    }
    if !output.status.success() {
        return Err("credential_transfer_unavailable: Claude Keychain access failed".to_string());
    }
    let valid = serde_json::from_slice::<serde_json::Value>(&output.stdout)
        .ok()
        .is_some_and(|value| value.as_object().is_some_and(|object| !object.is_empty()));
    if !valid {
        return Err(
            "credential_transfer_unavailable: invalid Claude Keychain credential".to_string(),
        );
    }
    Ok(Some(output.stdout))
}

/// Run `security find-generic-password` on the item Claude Code keeps a login
/// in for one config directory, in `keychain` when given. Without `-w` among
/// `options` it prints only the item's attributes.
#[cfg(target_os = "macos")]
fn find_claude_keychain_item(
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
    options: &[&str],
    max_bytes: usize,
) -> Result<hebbian_bounded_process::CommandOutput, hebbian_bounded_process::CommandFailure> {
    let service = claude_keychain_service(scoped_config_root);
    let mut command = hebbian_bounded_process::CommandSpec::new("/usr/bin/security");
    command.args(["find-generic-password", "-s", &service]);
    command.args(options);
    if let Some(keychain) = keychain {
        command.arg(keychain);
    }
    hebbian_bounded_process::run(&command, std::time::Duration::from_secs(10), max_bytes)
}

/// The stamp of the Keychain item Claude Code keeps a login in for one config
/// directory (`None` is its default login). `security find-generic-password`
/// without `-w` lists only the item's attributes, so this never reads the
/// secret or asks the person for access.
#[cfg(target_os = "macos")]
pub(crate) fn claude_keychain_item_stamp(
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
) -> StoredLoginStamp {
    use dure_provider_profile::claude_login::{keychain_item, StoredCredential};
    const MAX_ATTRIBUTE_BYTES: usize = 64 * 1024;
    let Ok(output) =
        find_claude_keychain_item(scoped_config_root, keychain, &[], MAX_ATTRIBUTE_BYTES)
    else {
        return StoredLoginStamp::Unknown;
    };
    match keychain_item(output.status.code()) {
        StoredCredential::Present if !output.exceeded_limit => {
            StoredLoginStamp::KeychainItem(output.stdout)
        }
        StoredCredential::Absent => StoredLoginStamp::Absent,
        _ => StoredLoginStamp::Unknown,
    }
}

/// Whether Claude Code holds a login for this config directory, as its usage
/// check reads it. An access token past its expiry still counts: Claude Code
/// renews it on next use.
fn stored_claude_login_status(
    directory: &Path,
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
) -> LoginStatus {
    let Ok(stored) = read_claude_stored_login(directory, scoped_config_root, keychain) else {
        return LoginStatus::Unknown;
    };
    match stored.as_deref().map(claude_login_present) {
        None | Some(Ok(false)) => LoginStatus::Unauthenticated,
        Some(Ok(true)) => LoginStatus::Authenticated,
        Some(Err(StoredLoginUnreadable)) => LoginStatus::Unknown,
    }
}

/// The store cannot see a login from the environment or a settings helper,
/// and can be empty briefly while Claude Code replaces its credential.
async fn claude_login_status<L: Launches>(
    home: &str,
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
) -> LoginStatus {
    let directory = scoped_config_root
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(home).join(".claude"));
    let stored = stored_claude_login_status(&directory, scoped_config_root, keychain);
    if stored != LoginStatus::Unauthenticated {
        return stored;
    }
    match claude_login::auth_status::<L>(home, scoped_config_root, now_millis()).await {
        Ok(status) if status.is_signed_in() => LoginStatus::Authenticated,
        Ok(_) | Err(LaunchError::Unavailable) => LoginStatus::Unauthenticated,
        Err(LaunchError::Failed) => LoginStatus::Unknown,
    }
}

/// A present login supplies display metadata only. Its absence says
/// nothing when Codex can keep the login outside this directory.
fn codex_identity_at(codex_home: &Path, system: &Path) -> LoginIdentity {
    let value: serde_json::Value = match std::fs::read_to_string(codex_home.join("auth.json")) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => return identity(LoginStatus::Unknown),
        },
        Err(error)
            if error.kind() == ErrorKind::NotFound
                && dure_provider_profile::sign_in::codex_uses_file_store(codex_home, system) =>
        {
            return identity(LoginStatus::Unauthenticated);
        }
        Err(_) => return identity(LoginStatus::Unknown),
    };
    let authenticated = value
        .pointer("/tokens/access_token")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.is_empty())
        || value
            .pointer("/tokens/id_token")
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.is_empty())
        || value
            .get("OPENAI_API_KEY")
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.is_empty());
    if !authenticated {
        return identity(LoginStatus::Unknown);
    }
    let payload = value
        .pointer("/tokens/id_token")
        .and_then(|v| v.as_str())
        .and_then(decode_jwt_payload);
    LoginIdentity {
        status: LoginStatus::Authenticated,
        email: payload
            .as_ref()
            .and_then(|payload| payload.get("email"))
            .and_then(|v| v.as_str())
            // 구형 토큰은 최상위 email 없이 profile claim에만 넣는다
            .or_else(|| {
                payload
                    .as_ref()?
                    .pointer("/https:~1~1api.openai.com~1profile/email")
                    .and_then(|v| v.as_str())
            })
            .map(str::to_owned),
        plan: payload
            .as_ref()
            .and_then(|payload| {
                payload.pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
            })
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    }
}

fn decode_jwt_payload(token: &str) -> Option<serde_json::Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// An empty directory selects the system login. Run off the IPC dispatch
/// thread because reading the store and asking a provider can take time.
#[tauri::command]
pub async fn account_login_identity(
    provider: String,
    dir: Option<String>,
) -> Result<LoginIdentity, String> {
    let home = crate::app_home::person_home_text()?;
    let dir = dir.as_deref().filter(|value| !value.is_empty());
    let root = dir.map(PathBuf::from);
    Ok(match provider.as_str() {
        "claude" => {
            let identity_root = root.as_deref().unwrap_or_else(|| Path::new(&home));
            let status =
                claude_login_status::<crate::usage_launch::DesktopLaunch>(&home, dir, None).await;
            claude_identity_at(identity_root, status)
        }
        "codex" => {
            let account = dure_app::effective_codex_config_root_v1(
                dir,
                false,
                std::env::var_os("CODEX_HOME").map(Into::into),
                Some(home.into()),
            )?;
            codex_identity_at(
                &account,
                &dure_provider_profile::sign_in::codex_system_directory(),
            )
        }
        // The login the usage check last read, so that the name shown is that
        // of the account whose use is.
        "grok" if root.is_none() => crate::app_home::app_root_resolution()
            .ok()
            .and_then(|(home, _)| read_grok_account(&home, now_millis()))
            .map(|account| LoginIdentity {
                status: LoginStatus::Authenticated,
                email: account.email,
                plan: account.plan,
            })
            .unwrap_or_else(|| identity(LoginStatus::Unknown)),
        // An account whose login stays in its folder says only whether its
        // login files are there; nothing is read. The person's own login is
        // in the keychain and stays unknown.
        provider => match (dure_app::provider_account_invocation_v1(provider), root) {
            (Some(invocation), Some(account)) => match invocation.holds_login(&account) {
                Ok(true) => identity(LoginStatus::Authenticated),
                Ok(false) => identity(LoginStatus::Unauthenticated),
                Err(_) => identity(LoginStatus::Unknown),
            },
            // kimi 등은 아직 credential 파일 규약이 없다 — 빈 정체성
            _ => identity(LoginStatus::Unknown),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_antigravity_account_is_signed_in_while_its_login_files_are_there() {
        let account = tempfile::tempdir().unwrap();
        let dir = account.path().to_str().unwrap().to_string();
        let status = || async {
            account_login_identity("antigravity".into(), Some(dir.clone()))
                .await
                .unwrap()
                .status
        };
        assert_eq!(status().await, LoginStatus::Unauthenticated);
        let login = account.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&login).unwrap();
        std::fs::write(login.join("antigravity-oauth-token-unified"), b"token").unwrap();
        assert_eq!(status().await, LoginStatus::Unauthenticated);
        std::fs::write(login.join("antigravity-oauth-token-unified-session"), b"").unwrap();
        assert_eq!(status().await, LoginStatus::Authenticated);
        // The person's own login is in the keychain and stays unknown.
        assert_eq!(
            account_login_identity("antigravity".into(), None)
                .await
                .unwrap()
                .status,
            LoginStatus::Unknown
        );
    }

    fn encode_payload(json: &serde_json::Value) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json.to_string())
    }

    #[test]
    fn claude_reads_oauth_account_email_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"me@example.com","accountUuid":"u-1"},"apiKey":"sk-secret"}"#,
        )
        .unwrap();
        let identity = claude_identity_at(dir.path(), LoginStatus::Authenticated);
        assert_eq!(identity.status, LoginStatus::Authenticated);
        assert_eq!(identity.email.as_deref(), Some("me@example.com"));
        assert_eq!(identity.plan, None);
    }

    #[test]
    fn claude_identity_metadata_does_not_override_credential_status() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            claude_identity_at(dir.path(), LoginStatus::Unauthenticated),
            identity(LoginStatus::Unauthenticated),
        );
        std::fs::write(
            dir.path().join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"stale@example.com"}}"#,
        )
        .unwrap();
        let logged_out = claude_identity_at(dir.path(), LoginStatus::Unauthenticated);
        assert_eq!(logged_out.status, LoginStatus::Unauthenticated);
        assert_eq!(logged_out.email.as_deref(), Some("stale@example.com"));
        std::fs::write(dir.path().join(".claude.json"), "not-json").unwrap();
        assert_eq!(
            claude_identity_at(dir.path(), LoginStatus::Unknown),
            identity(LoginStatus::Unknown),
        );
    }

    #[cfg(target_os = "macos")]
    fn security(arguments: &[&str]) -> bool {
        use hebbian_bounded_process::CommandSpec;
        let mut command = CommandSpec::new("/usr/bin/security");
        command.args(arguments);
        hebbian_bounded_process::run(&command, std::time::Duration::from_secs(10), 64 * 1024)
            .expect("the private keychain fixture must finish without user interaction")
            .status
            .success()
    }

    /// A keychain outside Library/Keychains is private: create never adds it
    /// to the user's search list. Every write and lookup names this file.
    #[cfg(target_os = "macos")]
    fn private_keychain(directory: &Path) -> PathBuf {
        let keychain = directory.join("fixture.keychain");
        assert!(security(&[
            "create-keychain",
            "-p",
            "disposable-fixture",
            keychain.to_str().unwrap(),
        ]));
        keychain
    }

    #[test]
    fn reads_the_profile_credential_file_and_reports_a_missing_one_as_absent() {
        let home = tempfile::tempdir().unwrap();
        #[cfg(target_os = "macos")]
        let keychain = Some(private_keychain(home.path()));
        #[cfg(not(target_os = "macos"))]
        let keychain: Option<PathBuf> = None;
        let read =
            || read_claude_stored_login(home.path(), home.path().to_str(), keychain.as_deref());
        assert_eq!(read(), Ok(None));
        std::fs::write(home.path().join(CLAUDE_CREDENTIAL_FILE), b"{}").unwrap();
        assert_eq!(read(), Ok(Some(b"{}".to_vec())));
    }

    /// Without a Keychain item the credential file answers, and only a
    /// `claudeAiOauth` login in it counts.
    #[test]
    fn a_claude_credential_file_counts_only_with_a_claude_login() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("claude-file-test");
        std::fs::create_dir(&directory).unwrap();
        #[cfg(target_os = "macos")]
        let keychain = Some(private_keychain(home.path()));
        #[cfg(not(target_os = "macos"))]
        let keychain: Option<PathBuf> = None;
        let status =
            || stored_claude_login_status(&directory, directory.to_str(), keychain.as_deref());
        let file = directory.join(CLAUDE_CREDENTIAL_FILE);
        assert_eq!(status(), LoginStatus::Unauthenticated);
        std::fs::write(
            &file,
            r#"{"mcpOAuth":{"server":{"accessToken":"mcp-fixture"}}}"#,
        )
        .unwrap();
        assert_eq!(status(), LoginStatus::Unauthenticated);
        std::fs::write(&file, r#"{"claudeAiOauth":{"accessToken":""}}"#).unwrap();
        assert_eq!(status(), LoginStatus::Unauthenticated);
        // Claude Code renews an expired access token on next use.
        std::fs::write(
            &file,
            r#"{"claudeAiOauth":{"accessToken":"fixture-token","expiresAt":1}}"#,
        )
        .unwrap();
        assert_eq!(status(), LoginStatus::Authenticated);
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(status(), LoginStatus::Unknown);
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(status(), LoginStatus::Unknown);
    }

    /// Claude Code keeps MCP server sign-ins in the same Keychain item as its
    /// own login, so the item can outlive the login (#1293).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_claude_keychain_item_without_a_claude_login_is_signed_out() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("claude-keychain-test");
        std::fs::create_dir(&directory).unwrap();
        let config_root = directory.to_str().unwrap();
        let keychain = private_keychain(home.path());
        let write = |secret: &str| {
            assert!(security(&[
                "add-generic-password",
                "-U",
                "-s",
                &claude_keychain_service(Some(config_root)),
                "-a",
                "dure-login-test",
                "-w",
                secret,
                keychain.to_str().unwrap(),
            ]));
        };
        let status = || stored_claude_login_status(&directory, Some(config_root), Some(&keychain));
        write(r#"{"mcpOAuth":{"server":{"accessToken":"mcp-fixture"}}}"#);
        assert_eq!(status(), LoginStatus::Unauthenticated);
        write(r#"{"claudeAiOauth":{"accessToken":"fixture-token"}}"#);
        assert_eq!(status(), LoginStatus::Authenticated);
        assert_eq!(
            stored_claude_login_status(&directory, Some("/elsewhere"), Some(&keychain)),
            LoginStatus::Unauthenticated
        );
    }

    /// An SSH transfer reads the selected profile's Keychain login, and never
    /// Claude Code's default login in its place.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_profile_credential_read_never_falls_back_to_the_default_login() {
        let home = tempfile::tempdir().unwrap();
        let keychain = private_keychain(home.path());
        let add = |service: &str, secret: &str| {
            assert!(security(&[
                "add-generic-password",
                "-s",
                service,
                "-a",
                "dure-transfer-test",
                "-w",
                secret,
                keychain.to_str().unwrap(),
            ]));
        };
        let profile = home.path().join("claude-profile");
        let profile = profile.to_str().unwrap();
        let other = home.path().join("claude-other");
        let other = other.to_str().unwrap();
        let login = r#"{"claudeAiOauth":{"accessToken":"profile-fixture"}}"#;
        add(&claude_keychain_service(Some(profile)), login);
        add(
            &claude_keychain_service(None),
            r#"{"claudeAiOauth":{"accessToken":"default-fixture"}}"#,
        );
        let read = |root: &str| read_claude_keychain_credential_from(root, Some(&keychain));
        let bytes = read(profile).unwrap().unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap().trim_end(), login);
        assert_eq!(read(other), Ok(None));
    }

    /// The Keychain item's stamp moves when Claude Code writes the login
    /// again, from its attributes alone.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_claude_keychain_item_stamp_moves_with_each_write_and_never_holds_the_secret() {
        let home = tempfile::tempdir().unwrap();
        let config_root = home.path().join("claude-stamp-test");
        let config_root = config_root.to_str().unwrap();
        let service = claude_keychain_service(Some(config_root));
        let keychain = private_keychain(home.path());
        let keychain_path = keychain.to_str().unwrap();
        let stamp = || claude_keychain_item_stamp(Some(config_root), Some(&keychain));
        assert_eq!(stamp(), StoredLoginStamp::Absent);
        let write = |secret: &str| {
            assert!(security(&[
                "add-generic-password",
                "-U",
                "-s",
                &service,
                "-a",
                "dure-stamp-test",
                "-w",
                secret,
                keychain_path,
            ]));
        };
        write("first-secret");
        let first = stamp();
        let StoredLoginStamp::KeychainItem(attributes) = &first else {
            panic!("a stored item has attributes: {first:?}");
        };
        assert!(!attributes
            .windows(b"first-secret".len())
            .any(|window| window == b"first-secret"));
        assert_eq!(stamp(), first);
        // The item records its modification time to the second.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write("other-secret");
        assert_ne!(stamp(), first);
        assert_eq!(
            claude_keychain_item_stamp(Some("/elsewhere"), Some(&keychain)),
            StoredLoginStamp::Absent
        );
    }

    #[cfg(unix)]
    mod claude_launch {
        use super::*;
        use dure_provider_profile::usage_check::launch::{LaunchCommand, LaunchError, Launches};
        use std::os::unix::fs::PermissionsExt;

        struct Fixture;

        impl Launches for Fixture {
            async fn launch_command(
                program: &'static str,
                home: &Path,
            ) -> Result<LaunchCommand, LaunchError> {
                assert_eq!(program, "claude");
                let executable = home.join(program);
                if !executable.exists() {
                    return Err(LaunchError::Unavailable);
                }
                Ok(LaunchCommand {
                    executable,
                    environment: [
                        ("HOME", home.to_str().unwrap()),
                        ("CLAUDE_CODE_OAUTH_TOKEN", "fixture"),
                        ("CLAUDE_CONFIG_DIR", "/elsewhere"),
                        ("ANTHROPIC_CONFIG_DIR", "/elsewhere"),
                    ]
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
                    .into(),
                })
            }
        }

        async fn check(
            script: Option<&str>,
            account: bool,
            stored: Option<&str>,
        ) -> (LoginStatus, usize) {
            let temp = tempfile::tempdir().unwrap();
            let home = temp.path();
            let folder = home.join(".dure/accounts/claude-example");
            let dir = account.then(|| folder.to_str().unwrap());
            let directory = dir
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"));
            std::fs::create_dir_all(&directory).unwrap();
            if let Some(stored) = stored {
                std::fs::write(directory.join(CLAUDE_CREDENTIAL_FILE), stored).unwrap();
            }
            if let Some(script) = script {
                let program = home.join("claude");
                let body = format!(
                    r#"#!/bin/sh
echo called >> "$HOME/calls"
[ "$*" = "auth status --json" ] || exit 9
{script}
"#
                );
                std::fs::write(&program, body).unwrap();
                std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            #[cfg(target_os = "macos")]
            let keychain = Some(private_keychain(home));
            #[cfg(not(target_os = "macos"))]
            let keychain: Option<PathBuf> = None;
            let status =
                claude_login_status::<Fixture>(home.to_str().unwrap(), dir, keychain.as_deref())
                    .await;
            let calls = std::fs::read_to_string(home.join("calls")).unwrap_or_default();
            (status, calls.lines().count())
        }

        #[tokio::test]
        async fn system_login_keeps_ambient_auth_but_no_config_directory() {
            let script = r#"[ -z "$CLAUDE_CONFIG_DIR$ANTHROPIC_CONFIG_DIR" ] || exit 9
[ "$CLAUDE_CODE_OAUTH_TOKEN" = fixture ] || exit 9
echo '{"loggedIn":true}'"#;
            assert_eq!(
                check(Some(script), false, None).await,
                (LoginStatus::Authenticated, 1)
            );
        }

        #[tokio::test]
        async fn an_account_with_only_mcp_logins_asks_in_its_own_folder_without_ambient_auth() {
            let script = r#"[ "$CLAUDE_CONFIG_DIR" = "$HOME/.dure/accounts/claude-example" ] || exit 9
[ "$ANTHROPIC_CONFIG_DIR" = "$CLAUDE_CONFIG_DIR" ] || exit 9
[ -z "$CLAUDE_CODE_OAUTH_TOKEN" ] || exit 9
echo '{"loggedIn":true}'"#;
            let mcp = r#"{"mcpOAuth":{"server":{"accessToken":"fixture"}}}"#;
            assert_eq!(
                check(Some(script), true, Some(mcp)).await,
                (LoginStatus::Authenticated, 1)
            );
        }

        #[tokio::test]
        async fn a_stored_or_unreadable_login_never_starts_claude() {
            let login = r#"{"claudeAiOauth":{"accessToken":"fixture","expiresAt":1}}"#;
            assert_eq!(
                check(Some("exit 2"), true, Some(login)).await,
                (LoginStatus::Authenticated, 0)
            );
            assert_eq!(
                check(Some("exit 2"), true, Some("bad")).await,
                (LoginStatus::Unknown, 0)
            );
        }

        #[tokio::test]
        async fn a_missing_program_leaves_an_absent_login_signed_out() {
            assert_eq!(
                check(None, false, None).await,
                (LoginStatus::Unauthenticated, 0)
            );
        }

        #[tokio::test]
        async fn claude_can_confirm_sign_out_with_exit_one() {
            let script = r#"echo '{"loggedIn":false}'; exit 1"#;
            assert_eq!(
                check(Some(script), false, None).await,
                (LoginStatus::Unauthenticated, 1)
            );
        }

        #[tokio::test]
        async fn an_expired_login_is_signed_out() {
            let script = r#"echo '{"loggedIn":true,"loginExpiresAt":"2001-01-01T00:00:00Z"}'"#;
            assert_eq!(
                check(Some(script), false, None).await,
                (LoginStatus::Unauthenticated, 1)
            );
        }

        #[tokio::test]
        async fn a_failed_process_cannot_confirm_sign_out() {
            let script = r#"echo '{"loggedIn":false}'; exit 2"#;
            assert_eq!(
                check(Some(script), true, None).await,
                (LoginStatus::Unknown, 1)
            );
        }

        #[tokio::test]
        async fn malformed_output_leaves_the_login_unknown() {
            assert_eq!(
                check(Some("echo invalid"), true, None).await,
                (LoginStatus::Unknown, 1)
            );
        }

        #[tokio::test]
        async fn excessive_output_leaves_the_login_unknown() {
            let script = r#"printf '%70000s' ' '; echo '{"loggedIn":false}'"#;
            assert_eq!(
                check(Some(script), false, None).await,
                (LoginStatus::Unknown, 1)
            );
        }

        #[tokio::test]
        async fn a_timeout_leaves_the_login_unknown() {
            let script = r#"/bin/sleep 15; echo '{"loggedIn":false}'"#;
            assert_eq!(
                check(Some(script), false, None).await,
                (LoginStatus::Unknown, 1)
            );
        }
    }

    #[test]
    fn codex_reads_email_and_plan_from_id_token_payload() {
        let dir = tempfile::tempdir().unwrap();
        let payload = encode_payload(&serde_json::json!({
            "email": "dev@example.com",
            "https://api.openai.com/auth": { "chatgpt_plan_type": "pro" },
        }));
        std::fs::write(
            dir.path().join("auth.json"),
            format!(r#"{{"tokens":{{"id_token":"e30.{payload}.sig","access_token":"secret"}}}}"#),
        )
        .unwrap();
        let identity = codex_identity_at(dir.path(), &dir.path().join("etc/codex"));
        assert_eq!(identity.email.as_deref(), Some("dev@example.com"));
        assert_eq!(identity.plan.as_deref(), Some("pro"));
    }

    #[test]
    fn codex_profile_claim_is_the_email_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let payload = encode_payload(&serde_json::json!({
            "https://api.openai.com/profile": { "email": "profile@example.com" },
        }));
        std::fs::write(
            dir.path().join("auth.json"),
            format!(r#"{{"tokens":{{"id_token":"e30.{payload}.sig"}}}}"#),
        )
        .unwrap();
        assert_eq!(
            codex_identity_at(dir.path(), &dir.path().join("etc/codex"))
                .email
                .as_deref(),
            Some("profile@example.com"),
        );
    }

    #[test]
    fn codex_api_key_login_is_authenticated_without_identity() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("auth.json"), r#"{"OPENAI_API_KEY":"sk-x"}"#).unwrap();
        assert_eq!(
            codex_identity_at(dir.path(), &dir.path().join("etc/codex")),
            identity(LoginStatus::Authenticated),
        );
    }

    #[test]
    fn codex_missing_file_only_proves_sign_out_for_file_storage() {
        use LoginStatus::{Unauthenticated, Unknown};
        for (local, system, required, expected) in [
            (None, None, None, Unauthenticated),
            (Some("file"), None, None, Unauthenticated),
            (Some("keyring"), None, None, Unknown),
            (Some("auto"), None, None, Unknown),
            (Some("other"), None, None, Unknown),
            (None, Some("keyring"), None, Unknown),
            (None, Some("auto"), None, Unknown),
            (None, Some("file"), None, Unauthenticated),
            (Some("file"), None, Some("keyring"), Unknown),
            (None, Some("keyring"), Some("file"), Unauthenticated),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let etc = home.join("etc/codex");
            std::fs::create_dir_all(&etc).unwrap();
            for (path, store) in [
                (home.join("config.toml"), local),
                (etc.join("config.toml"), system),
                (etc.join("requirements.toml"), required),
            ] {
                if let Some(store) = store {
                    std::fs::write(path, format!("cli_auth_credentials_store = '{store}'"))
                        .unwrap();
                }
            }
            let read = || codex_identity_at(home, &etc);
            assert_eq!(
                read(),
                identity(expected),
                "{local:?} {system:?} {required:?}"
            );
            let fixture = serde_json::json!({"OPENAI_API_KEY": dir.path().to_string_lossy()});
            std::fs::write(home.join("auth.json"), fixture.to_string()).unwrap();
            assert_eq!(read(), identity(LoginStatus::Authenticated));
        }
    }

    #[test]
    fn codex_missing_credentials_are_unauthenticated() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            codex_identity_at(dir.path(), &dir.path().join("etc/codex")),
            identity(LoginStatus::Unauthenticated),
        );
    }
}
