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
use dure_provider_profile::claude_login::CLAUDE_CREDENTIAL_FILE;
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

/// How one place a provider keeps a login was last written, read without the
/// secret. A sign-in, sign-out, account switch or token refresh rewrites it.
/// It is only compared, never stored or shown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StoredLoginStamp {
    Absent,
    /// The store could not be looked at, so it says nothing.
    Unknown,
    /// A credential file's metadata, never its contents.
    File {
        len: u64,
        modified: Option<std::time::SystemTime>,
        node: FileNode,
    },
    /// A Keychain item's attributes, its modification time included, never
    /// its secret.
    #[cfg(target_os = "macos")]
    KeychainItem(Vec<u8>),
}

/// The inode and its last status change, which a replace by rename or any
/// rewrite moves even within one modification-time tick.
#[cfg(unix)]
type FileNode = (u64, i64, i64);
#[cfg(not(unix))]
type FileNode = ();

/// A credential file's stamp, through a symlink as the provider reads it.
pub(crate) fn credential_file_stamp(path: &Path) -> StoredLoginStamp {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return StoredLoginStamp::Absent,
        Err(_) => return StoredLoginStamp::Unknown,
    };
    #[cfg(unix)]
    let node = {
        use std::os::unix::fs::MetadataExt as _;
        (metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
    };
    #[cfg(not(unix))]
    let node = ();
    StoredLoginStamp::File {
        len: metadata.len(),
        modified: metadata.modified().ok(),
        node,
    }
}

/// A stored Claude login that could not be read, so it says nothing.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct StoredLoginUnreadable;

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

fn read_credential_file(path: &Path) -> Result<Option<Vec<u8>>, StoredLoginUnreadable> {
    use std::io::Read as _;
    const MAX_CREDENTIAL_BYTES: u64 = 4 * 1024 * 1024;
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StoredLoginUnreadable),
    };
    if !metadata.is_file() || metadata.len() > MAX_CREDENTIAL_BYTES {
        return Err(StoredLoginUnreadable);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_CREDENTIAL_BYTES).read_to_end(&mut bytes))
        .map_err(|_| StoredLoginUnreadable)?;
    Ok(Some(bytes))
}

/// The Claude login in a stored credential. No `Debug`: it holds the token.
pub(crate) struct ClaudeOAuthLogin {
    pub(crate) access_token: String,
    /// When the access token expires; Claude Code renews it on next use.
    pub(crate) expires_at_ms: Option<u64>,
}

/// The `claudeAiOauth` login a stored credential holds, `Ok(None)` when it
/// holds none. The same store keeps Claude Code's other sign-ins, such as MCP
/// servers', so a stored item alone is not a Claude login.
pub(crate) fn claude_oauth_login(
    credential: &[u8],
) -> Result<Option<ClaudeOAuthLogin>, StoredLoginUnreadable> {
    let stored: serde_json::Value =
        serde_json::from_slice(credential).map_err(|_| StoredLoginUnreadable)?;
    let Some(oauth) = stored
        .get("claudeAiOauth")
        .filter(|oauth| oauth.is_object())
    else {
        return Ok(None);
    };
    Ok(oauth
        .get("accessToken")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty())
        .map(|token| ClaudeOAuthLogin {
            access_token: token.to_owned(),
            expires_at_ms: oauth.get("expiresAt").and_then(serde_json::Value::as_u64),
        }))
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
    const MAX_CREDENTIAL_BYTES: usize = 4 * 1024 * 1024;
    let output =
        find_claude_keychain_item(scoped_config_root, keychain, &["-w"], MAX_CREDENTIAL_BYTES)
            .map_err(|_| {
                "credential_transfer_unavailable: cannot read Claude Keychain".to_string()
            })?;
    if output.status.code() == Some(44) {
        return Ok(None);
    }
    if output.exceeded_limit {
        return Err(
            "credential_transfer_too_large: Claude Keychain credential exceeds 4 MiB".to_string(),
        );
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
fn claude_login_status(
    directory: &Path,
    scoped_config_root: Option<&str>,
    keychain: Option<&Path>,
) -> LoginStatus {
    let Ok(stored) = read_claude_stored_login(directory, scoped_config_root, keychain) else {
        return LoginStatus::Unknown;
    };
    match stored.as_deref().map(claude_oauth_login) {
        None | Some(Ok(None)) => LoginStatus::Unauthenticated,
        Some(Ok(Some(_))) => LoginStatus::Authenticated,
        Some(Err(StoredLoginUnreadable)) => LoginStatus::Unknown,
    }
}

/// CODEX_HOME 루트의 `auth.json`에서 `tokens.id_token` JWT payload의
/// 이메일·플랜만 읽는다. 서명 검증은 하지 않는다 — 로컬 파일의 표시용
/// 파싱일 뿐이다. API 키 로그인(auth.json에 tokens 없음)은 빈 정체성.
fn codex_identity_at(codex_home: &Path) -> LoginIdentity {
    let value: serde_json::Value = match std::fs::read_to_string(codex_home.join("auth.json")) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => return identity(LoginStatus::Unknown),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => {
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

/// `dir`은 계정 overlay 디렉터리(accounts 모듈이 만든 것), 비어 있으면 시스템
/// 기본 로그인(canonical 홈)을 읽는다. 파일 읽기가 있으므로 async 러너에서
/// 돈다 — 느린 홈(네트워크/FUSE)에서 IPC 디스패치를 막지 않는다.
#[tauri::command(async)]
pub fn account_login_identity(
    provider: String,
    dir: Option<String>,
) -> Result<LoginIdentity, String> {
    let home = std::env::var("HOME").map_err(|e| e.to_string())?;
    let dir = dir.as_deref().filter(|value| !value.is_empty());
    let root = dir.map(PathBuf::from);
    Ok(match provider.as_str() {
        "claude" => {
            let identity_root = root.as_deref().unwrap_or_else(|| Path::new(&home));
            let credential_root = root
                .clone()
                .unwrap_or_else(|| PathBuf::from(&home).join(".claude"));
            let status = claude_login_status(&credential_root, dir, None);
            claude_identity_at(identity_root, status)
        }
        "codex" => codex_identity_at(&root.unwrap_or_else(|| PathBuf::from(&home).join(".codex"))),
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

    #[test]
    fn an_antigravity_account_is_signed_in_while_its_login_files_are_there() {
        let account = tempfile::tempdir().unwrap();
        let dir = account.path().to_str().unwrap().to_string();
        let status = || {
            account_login_identity("antigravity".into(), Some(dir.clone()))
                .unwrap()
                .status
        };
        assert_eq!(status(), LoginStatus::Unauthenticated);
        let login = account.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&login).unwrap();
        std::fs::write(login.join("antigravity-oauth-token-unified"), b"token").unwrap();
        assert_eq!(status(), LoginStatus::Authenticated);
        // The person's own login is in the keychain and stays unknown.
        assert_eq!(
            account_login_identity("antigravity".into(), None)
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
        let status = || claude_login_status(&directory, directory.to_str(), keychain.as_deref());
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
        let status = || claude_login_status(&directory, Some(config_root), Some(&keychain));
        write(r#"{"mcpOAuth":{"server":{"accessToken":"mcp-fixture"}}}"#);
        assert_eq!(status(), LoginStatus::Unauthenticated);
        write(r#"{"claudeAiOauth":{"accessToken":"fixture-token"}}"#);
        assert_eq!(status(), LoginStatus::Authenticated);
        assert_eq!(
            claude_login_status(&directory, Some("/elsewhere"), Some(&keychain)),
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

    /// A credential file's stamp holds while the file is untouched and moves
    /// with every sign-in that rewrites or replaces it.
    #[test]
    fn a_credential_file_stamp_moves_with_each_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        assert_eq!(credential_file_stamp(&path), StoredLoginStamp::Absent);
        std::fs::write(&path, "first-secret").unwrap();
        let first = credential_file_stamp(&path);
        assert_eq!(credential_file_stamp(&path), first);

        let rewritten_at = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::write(&path, "other-secret").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(rewritten_at)
            .unwrap();
        let rewritten = credential_file_stamp(&path);
        assert_ne!(rewritten, first);

        let replacement = dir.path().join("auth.json.tmp");
        std::fs::write(&replacement, "third-secret").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(rewritten_at)
            .unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        // Same length and modification time: only a Unix inode tells.
        #[cfg(unix)]
        assert_ne!(credential_file_stamp(&path), rewritten);

        std::fs::remove_file(&path).unwrap();
        assert_eq!(credential_file_stamp(&path), StoredLoginStamp::Absent);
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
        let identity = codex_identity_at(dir.path());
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
            codex_identity_at(dir.path()).email.as_deref(),
            Some("profile@example.com"),
        );
    }

    #[test]
    fn codex_api_key_login_is_authenticated_without_identity() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("auth.json"), r#"{"OPENAI_API_KEY":"sk-x"}"#).unwrap();
        assert_eq!(
            codex_identity_at(dir.path()),
            identity(LoginStatus::Authenticated),
        );
    }

    #[test]
    fn codex_missing_credentials_are_unauthenticated() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            codex_identity_at(dir.path()),
            identity(LoginStatus::Unauthenticated),
        );
    }
}
