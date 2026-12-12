//! What the app's data directory remembers of its phone hub.
//!
//! "Handed over" is a recorded fact. Once it holds, the app hosts no hub and
//! mints no identity, whatever a backend says: a second identity would be a hub
//! no paired phone knows.

use crate::identity::{self, IdentityError};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// What the backend renames the app's identity files to when it has taken them:
/// a name no app loads.
pub const MOVED_SUFFIX: &str = ".moved-to-dure-home";

/// Written when the backend first reports a home of this app. The renamed files
/// alone would miss an identity the backend minted itself, which leaves the
/// app's directory untouched.
const MARKER: &str = "hub-in-backend";
const MARKER_TEXT: &str =
    "The phone connection of this app lives in the Dure backend.\nDo not delete this file.\n";

/// The app's data directory, as far as the hub is concerned.
#[derive(Clone, Debug)]
pub struct AppData(PathBuf);

impl AppData {
    #[must_use]
    pub fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.0
    }

    /// Whether the phones moved to the backend. A directory that cannot be read
    /// counts as moved: hosting here might be a second host.
    #[must_use]
    pub fn handed_over(&self) -> bool {
        let moved = format!("{}{MOVED_SUFFIX}", identity::CERTIFICATE_FILE);
        [MARKER, &moved]
            .iter()
            .any(|name| self.0.join(name).try_exists().unwrap_or(true))
    }

    /// Remember that they did.
    pub fn mark_handed_over(&self) -> io::Result<()> {
        let path = self.0.join(MARKER);
        if path.try_exists()? {
            return Ok(());
        }
        fs::create_dir_all(&self.0)?;
        let mut marker = fs::File::create(&path)?;
        marker.write_all(MARKER_TEXT.as_bytes())?;
        marker.sync_all()?;
        fs::File::open(&self.0)?.sync_all()
    }

    /// The server id of the identity that is still here.
    #[must_use]
    pub fn server_id(&self) -> Option<String> {
        identity::load_server_id(&self.0).ok()
    }

    /// Make the identity whole before it moves. One from before there was a
    /// relay has a certificate and no server id, and dialing the relay would
    /// have given it one.
    pub fn complete_identity(&self) -> Result<(), IdentityError> {
        match identity::load_certificate(&self.0) {
            Ok(_) => identity::load_or_create_server_id(&self.0).map(drop),
            Err(IdentityError::Missing(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_data() -> (tempfile::TempDir, AppData) {
        let root = tempfile::tempdir().unwrap();
        let app_data = AppData::new(root.path().to_path_buf());
        (root, app_data)
    }

    #[test]
    fn the_move_is_remembered() {
        let (_root, app_data) = app_data();
        identity::load_or_create_certificate(app_data.directory()).unwrap();
        assert!(!app_data.handed_over());
        app_data.mark_handed_over().unwrap();
        app_data.mark_handed_over().unwrap();
        assert!(app_data.handed_over());
    }

    /// The app can stop between the backend's move and its own note.
    #[test]
    fn files_the_backend_took_say_so_too() {
        let (root, app_data) = app_data();
        identity::load_or_create_certificate(root.path()).unwrap();
        let certificate = root.path().join(identity::CERTIFICATE_FILE);
        let taken = format!("{}{MOVED_SUFFIX}", identity::CERTIFICATE_FILE);
        fs::rename(certificate, root.path().join(taken)).unwrap();
        assert!(app_data.handed_over());
    }

    #[test]
    fn an_identity_from_before_the_relay_gets_its_server_id() {
        let (root, app_data) = app_data();
        app_data.complete_identity().unwrap();
        assert_eq!(
            app_data.server_id(),
            None,
            "there is no identity to complete"
        );

        identity::load_or_create_certificate(root.path()).unwrap();
        app_data.complete_identity().unwrap();
        let server_id = app_data.server_id().expect("a server id");
        app_data.complete_identity().unwrap();
        assert_eq!(app_data.server_id(), Some(server_id));
    }
}
