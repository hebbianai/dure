//! Where a provider keeps a login on disk, read for the usage check: a
//! credential file's stamp, compared to tell one login from the next, its
//! bytes, and the Claude login they hold (#3202).

use std::io::ErrorKind;
use std::path::Path;

/// How one place a provider keeps a login was last written, read without the
/// secret. A sign-in, sign-out, account switch or token refresh rewrites it.
/// It is only compared, never stored or shown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoredLoginStamp {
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
pub type FileNode = (u64, i64, i64);

#[cfg(windows)]
pub type FileNode = dure_private_files::FileId;

/// The largest stored credential read: no login is larger.
pub const MAX_CREDENTIAL_BYTES: usize = 4 * 1024 * 1024;

/// A credential file's stamp, through a symlink as the provider reads it.
pub fn credential_file_stamp(path: &Path) -> StoredLoginStamp {
    let entry = match dure_private_files::Entry::behind(path) {
        Ok(entry) => entry,
        Err(error) if error.kind() == ErrorKind::NotFound => return StoredLoginStamp::Absent,
        Err(_) => return StoredLoginStamp::Unknown,
    };
    let metadata = entry.metadata();
    #[cfg(windows)]
    let node = entry.id();
    #[cfg(unix)]
    let node = {
        use std::os::unix::fs::MetadataExt as _;
        (metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
    };
    StoredLoginStamp::File {
        len: metadata.len(),
        modified: metadata.modified().ok(),
        node,
    }
}

/// A stored Claude login that could not be read, so it says nothing.
#[derive(Debug, Eq, PartialEq)]
pub struct StoredLoginUnreadable;

/// A credential file's bytes, `Ok(None)` when there is none. A file larger
/// than any login, or anything but a file, is unreadable.
pub fn read_credential_file(path: &Path) -> Result<Option<Vec<u8>>, StoredLoginUnreadable> {
    use std::io::Read as _;
    let max_bytes = MAX_CREDENTIAL_BYTES as u64;
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StoredLoginUnreadable),
    };
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(StoredLoginUnreadable);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(max_bytes).read_to_end(&mut bytes))
        .map_err(|_| StoredLoginUnreadable)?;
    Ok(Some(bytes))
}

/// The Claude login in a stored credential. No `Debug`: it holds the token.
pub(crate) struct ClaudeOAuthLogin {
    pub access_token: String,
    /// When the access token expires; Claude Code renews it on next use.
    pub expires_at_ms: Option<u64>,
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

/// Whether a stored credential holds a Claude login, told without its token.
pub fn claude_login_present(credential: &[u8]) -> Result<bool, StoredLoginUnreadable> {
    claude_oauth_login(credential).map(|login| login.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // Same length and modification time: only the file identity tells.
        assert_ne!(credential_file_stamp(&path), rewritten);

        std::fs::remove_file(&path).unwrap();
        assert_eq!(credential_file_stamp(&path), StoredLoginStamp::Absent);
    }
}
