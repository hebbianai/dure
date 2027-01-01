//! Where Claude Code stores a login for one config directory and what
//! Claude Code itself reports for a launch with that login.

use crate::login_usage::{LoginSignedOutV1, SignedOutObservation};
use crate::usage_check::launch::{LaunchError, Launches};
use hmux_runtime_contract::ProviderStateEnvironment;
use serde_json::Value;
use std::io::ErrorKind;
use std::path::Path;

use sha2::{Digest as _, Sha256};

/// The file Claude Code keeps a login in when it does not use the Keychain.
pub const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";

/// `security find-generic-password` exits with this code when no item has the
/// service name.
const KEYCHAIN_ITEM_NOT_FOUND: i32 = 44;

/// Whether a credential is stored where Claude Code looks for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredCredential {
    Present,
    Absent,
    /// The store could not be read, so it says nothing.
    Unknown,
}

/// The Keychain service Claude Code keeps a login under: its default login
/// (`None`), or a CLAUDE_CONFIG_DIR login named by the first eight hex digits
/// of that exact directory string's SHA-256.
pub fn claude_keychain_service(scoped_config_root: Option<&str>) -> String {
    match scoped_config_root {
        None => "Claude Code-credentials".to_string(),
        Some(root) => {
            let digest = format!("{:x}", Sha256::digest(root.as_bytes()));
            format!("Claude Code-credentials-{}", &digest[..8])
        }
    }
}

/// A credential file holds a login only as a non-empty regular file.
pub fn credential_file(path: &Path) -> StoredCredential {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 => StoredCredential::Present,
        Ok(_) => StoredCredential::Unknown,
        Err(error) if error.kind() == ErrorKind::NotFound => StoredCredential::Absent,
        Err(_) => StoredCredential::Unknown,
    }
}

/// The Keychain item, from how `security find-generic-password -s SERVICE`
/// (without `-w`, so it never asks for the secret) exited: `None` when it did
/// not exit with a code.
pub fn keychain_item(exit_code: Option<i32>) -> StoredCredential {
    match exit_code {
        Some(0) => StoredCredential::Present,
        Some(KEYCHAIN_ITEM_NOT_FOUND) => StoredCredential::Absent,
        _ => StoredCredential::Unknown,
    }
}

/// Whether Claude Code has a login stored for the directory: its credential
/// file or, on macOS (`keychain` is `Some`), its Keychain item. Only a
/// confirmed absence of both is false; anything unreadable is unknown.
pub fn stored_login(file: StoredCredential, keychain: Option<StoredCredential>) -> Option<bool> {
    match (file, keychain) {
        (StoredCredential::Present, _) | (_, Some(StoredCredential::Present)) => Some(true),
        (StoredCredential::Absent, None | Some(StoredCredential::Absent)) => Some(false),
        _ => None,
    }
}

/// What Claude Code's `auth status --json` reported about the login.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudeAuthStatus {
    SignedIn { login_expires_at_ms: Option<i64> },
    NotSignedIn,
    Expired { expired_at_ms: i64 },
}

impl ClaudeAuthStatus {
    pub fn is_signed_in(self) -> bool {
        matches!(self, Self::SignedIn { .. })
    }

    pub fn login_expires_at_ms(self) -> Option<i64> {
        match self {
            Self::SignedIn {
                login_expires_at_ms,
            } => login_expires_at_ms,
            Self::NotSignedIn | Self::Expired { .. } => None,
        }
    }

    pub fn signed_out_detail(self) -> Option<LoginSignedOutV1> {
        match self {
            Self::SignedIn { .. } => None,
            Self::NotSignedIn => Some(LoginSignedOutV1 {
                since_ms: None,
                last_seen: Some(SignedOutObservation::NotSignedIn),
            }),
            Self::Expired { expired_at_ms } => Some(LoginSignedOutV1 {
                since_ms: Some(expired_at_ms),
                last_seen: Some(SignedOutObservation::LoginExpired),
            }),
        }
    }
}

/// Claude Code's own `auth status --json` answer: not logged in, or a login
/// past `loginExpiresAt` (its refresh token's end), is signed out. A future
/// `loginExpiresAt` is kept alongside `SignedIn`.
pub fn claude_auth_status_detail(output: &[u8], observed_at_ms: i64) -> Option<ClaudeAuthStatus> {
    let status: Value = serde_json::from_slice(output).ok()?;
    if !status.get("loggedIn")?.as_bool()? {
        return Some(ClaudeAuthStatus::NotSignedIn);
    }
    let expires_at = status
        .get("loginExpiresAt")
        .and_then(Value::as_str)
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.timestamp_millis());
    Some(match expires_at {
        Some(expired_at_ms) if expired_at_ms <= observed_at_ms => {
            ClaudeAuthStatus::Expired { expired_at_ms }
        }
        login_expires_at_ms => ClaudeAuthStatus::SignedIn {
            login_expires_at_ms,
        },
    })
}

/// Ask through the desktop launch adapter, applying the same state roots and
/// credential removals as a managed launch without preparing or writing a profile.
pub async fn auth_status<L: Launches>(
    home: &str,
    scoped_config_root: Option<&str>,
    observed_at_ms: i64,
) -> Result<ClaudeAuthStatus, LaunchError> {
    let selection = match scoped_config_root {
        Some(root) => crate::provider_state_environment("claude", home, root.into()),
        None => crate::provider_default_state_environment("claude"),
    }
    .map_err(|_| LaunchError::Failed)?;
    let launch = L::launch_command("claude", Path::new(home)).await?;
    let ambient = launch
        .environment
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
    ask_claude_auth_status_detail(&launch.executable, ambient, &selection, observed_at_ms)
        .await
        .ok_or(LaunchError::Failed)
}

/// Run the provider's status command with this host's launch environment
/// and the login's selection. Only the parsed status leaves this function.
pub async fn ask_claude_auth_status_detail(
    executable: &Path,
    ambient: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    environment: &ProviderStateEnvironment,
    observed_at_ms: i64,
) -> Option<ClaudeAuthStatus> {
    use hebbian_bounded_process::{CommandSpec, OutputLimitAction, run_async};
    let mut command = CommandSpec::new(executable);
    command
        .args(["auth", "status", "--json"])
        .clear_env()
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    for (name, value) in ambient {
        if name.to_str().is_none_or(|name| {
            !environment.removals().contains(name) && !environment.values().contains_key(name)
        }) {
            command.env(name, value);
        }
    }
    for (name, value) in environment.values() {
        command.env(name, value);
    }
    let output = run_async(
        &command,
        std::time::Duration::from_secs(10),
        64 * 1024,
        tokio::time::sleep,
    )
    .await
    .ok()?;
    // Claude Code exits 1 when it is not logged in.
    if !output.status.success() && output.status.code() != Some(1) {
        return None;
    }
    claude_auth_status_detail(&output.stdout, observed_at_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keychain_item_is_named_by_the_config_directory_hash() {
        assert_eq!(claude_keychain_service(None), "Claude Code-credentials");
        assert_eq!(
            claude_keychain_service(Some("/tmp/claude-work")),
            "Claude Code-credentials-bfc1769a"
        );
    }

    #[test]
    fn only_a_non_empty_regular_file_holds_a_login() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(CLAUDE_CREDENTIAL_FILE);
        assert_eq!(credential_file(&file), StoredCredential::Absent);
        std::fs::write(&file, b"").unwrap();
        assert_eq!(credential_file(&file), StoredCredential::Unknown);
        std::fs::write(&file, b"{}").unwrap();
        assert_eq!(credential_file(&file), StoredCredential::Present);
        assert_eq!(credential_file(root.path()), StoredCredential::Unknown);
    }

    #[test]
    fn only_a_confirmed_absence_is_no_stored_login() {
        use StoredCredential::{Absent, Present, Unknown};
        assert_eq!(keychain_item(Some(0)), Present);
        assert_eq!(keychain_item(Some(44)), Absent);
        assert_eq!(keychain_item(Some(51)), Unknown);
        assert_eq!(keychain_item(None), Unknown);
        // Outside macOS the credential file alone answers.
        assert_eq!(stored_login(Present, None), Some(true));
        assert_eq!(stored_login(Absent, None), Some(false));
        assert_eq!(stored_login(Unknown, None), None);
        // On macOS either store holds the login.
        assert_eq!(stored_login(Absent, Some(Present)), Some(true));
        assert_eq!(stored_login(Present, Some(Unknown)), Some(true));
        assert_eq!(stored_login(Absent, Some(Absent)), Some(false));
        assert_eq!(stored_login(Absent, Some(Unknown)), None);
        assert_eq!(stored_login(Unknown, Some(Absent)), None);
    }
}
