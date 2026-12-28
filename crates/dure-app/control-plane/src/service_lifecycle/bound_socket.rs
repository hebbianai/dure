use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};

use dure_backend_client::local_stream::LocalListener;

use crate::ControlPlaneError;

/// The socket a backend listens on, whose path goes with it.
pub(super) struct BoundSocket {
    listener: Option<LocalListener>,
    path: Option<PathBuf>,
}

impl BoundSocket {
    pub(super) fn bind(path: PathBuf) -> Result<Self, ControlPlaneError> {
        // A pipe leaves nothing behind, and one that is there is served.
        #[cfg(unix)]
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => return Err(ControlPlaneError::Invalid("socket path is not a socket")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let listener = LocalListener::bind(&path)?;
        let socket = Self {
            listener: Some(listener),
            path: Some(path),
        };
        #[cfg(unix)]
        fs::set_permissions(socket.path(), fs::Permissions::from_mode(0o600))?;
        Ok(socket)
    }

    pub(super) fn listener(&self) -> &LocalListener {
        self.listener
            .as_ref()
            .expect("bound control-plane socket listens while serving")
    }

    /// Stops listening and removes the socket's path, so a client finds no
    /// backend here at once rather than waiting for this one's end. A path
    /// that can't go yet stays for [`Self::cleanup`].
    pub(super) fn close(&mut self) {
        self.listener = None;
        let _ = self.cleanup();
    }

    pub(super) fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("bound control-plane socket retains its path while serving")
    }

    pub(super) fn cleanup(&mut self) -> io::Result<()> {
        let Some(path) = self.path.take() else {
            return Ok(());
        };
        // A pipe is gone with its listener.
        if cfg!(windows) {
            return Ok(());
        }
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                self.path = Some(path);
                Err(error)
            }
        }
    }
}

impl Drop for BoundSocket {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
