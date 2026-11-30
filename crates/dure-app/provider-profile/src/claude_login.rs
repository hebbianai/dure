//! Whether Claude Code keeps a login for one config directory, answered
//! without reading the secret: its credential file, or on macOS the Keychain
//! item Claude Code names after that directory.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keychain_item_is_named_by_the_config_directory_hash() {
        // The same vector the app's native login check pins.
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
