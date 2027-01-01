//! Where a backend's local addresses come from on Windows.
//!
//! They are named pipes, whose names every account can list and any program
//! may take first. So each one is made from a random value that only this
//! account can read, kept beside the backend's records.

use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use dure_backend_client::local_stream::is_pipe_of_a_backend;
use dure_private_files::{assert_owner_directory, create_private_directory};
use sha2::{Digest, Sha256};

use super::{ControlPlaneError, private_record};

use dure_provider_runtime::backend_runtime_root as endpoint;
pub(crate) use endpoint::endpoint_in;
use endpoint::pipe_named;

const NAMES_FILE: &str = "local-names";

fn random_bytes() -> Result<[u8; 32], ControlPlaneError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        ControlPlaneError::Message(format!("random names for the backend failed: {error}"))
    })?;
    Ok(bytes)
}

/// What the names are made from that stay when a backend starts again.
#[derive(Clone, Eq, PartialEq)]
struct Names([u8; 32]);

impl fmt::Debug for Names {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Names")
    }
}

impl Names {
    fn read(root: &Path) -> Result<Option<Self>, ControlPlaneError> {
        let Some(bytes) = private_record::read(&root.join(NAMES_FILE))? else {
            return Ok(None);
        };
        bytes
            .try_into()
            .map(|bytes| Some(Self(bytes)))
            .map_err(|_| {
                ControlPlaneError::Message(format!(
                    "{} is damaged; delete it, and the backend makes a new one",
                    root.join(NAMES_FILE).display()
                ))
            })
    }

    fn make(root: &Path) -> Result<Self, ControlPlaneError> {
        // Another process may have made them meanwhile: the first ones stay.
        private_record::create_bytes(&root.join(NAMES_FILE), &random_bytes()?)?;
        Self::read(root)?.ok_or(ControlPlaneError::Invalid(
            "the backend's local names are missing",
        ))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BackendRuntimeRoot {
    durable: PathBuf,
    names: Names,
}

impl BackendRuntimeRoot {
    pub(crate) fn durable(&self) -> &Path {
        &self.durable
    }

    /// The pipe that stands for `durable_path`, which is a name in this
    /// backend's folder and no file.
    pub(crate) fn address_for(&self, durable_path: &Path) -> Result<PathBuf, ControlPlaneError> {
        let relative = durable_path
            .strip_prefix(&self.durable)
            .map_err(|_| ControlPlaneError::Invalid("runtime path is outside the backend root"))?;
        let mut digest = Sha256::new_with_prefix(self.names.0);
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(ControlPlaneError::Invalid("runtime path is invalid"));
            };
            let name = name
                .to_str()
                .ok_or(ControlPlaneError::Invalid("runtime path is invalid"))?;
            digest.update(name.as_bytes());
            digest.update([0]);
        }
        Ok(pipe_named(digest))
    }

    /// The pipe of the backend `generation`, which starts and holds its lock: a
    /// new one at every start. It is kept before the backend listens there, for
    /// who looks for one that has not published its record yet.
    pub(crate) fn socket_to_serve(&self, generation: &str) -> Result<PathBuf, ControlPlaneError> {
        let socket = self.fresh_pipe()?;
        private_record::write_bytes(
            &socket_name_path(&self.durable, generation),
            socket.as_os_str().as_encoded_bytes(),
        )?;
        Ok(socket)
    }

    /// A pipe nobody served before, and whose name nobody can guess.
    #[expect(clippy::unused_self, reason = "the other names are the root's too")]
    pub(crate) fn fresh_pipe(&self) -> Result<PathBuf, ControlPlaneError> {
        Ok(pipe_named(Sha256::new_with_prefix(random_bytes()?)))
    }

    /// Whether a backend's record can name `socket`. Which pipe it is stands
    /// only there, in a file that nobody but this account can write.
    #[expect(clippy::unused_self, reason = "on macOS and Linux it takes the root")]
    pub(crate) fn may_serve_at(
        &self,
        schema_version: u16,
        _generation: &str,
        socket: &Path,
    ) -> bool {
        // The first backend for Windows writes schema 5.
        schema_version == 5 && is_pipe_of_a_backend(socket)
    }
}

/// Where the backend `generation` serves, of which `recorded` is kept. That
/// may be from before it started again; the name of its last start is not.
pub(crate) fn socket_served(
    root: &Path,
    generation: &str,
    recorded: Option<PathBuf>,
) -> Option<PathBuf> {
    let started_with = || {
        let name = private_record::read(&socket_name_path(root, generation)).ok()??;
        let socket = PathBuf::from(String::from_utf8(name).ok()?);
        is_pipe_of_a_backend(&socket).then_some(socket)
    };
    started_with().or(recorded)
}

/// Keeps the name of the pipe that the backend `generation` started with last.
pub(crate) fn socket_name_path(root: &Path, generation: &str) -> PathBuf {
    root.join(format!("control-plane.{generation}.pipe"))
}

#[cfg(test)]
pub(crate) fn generation_socket_path(root: &Path, generation: &str) -> PathBuf {
    root.join(dure_app::generation_socket_name(generation))
}

pub(crate) fn from_durable(root: &Path) -> Result<BackendRuntimeRoot, ControlPlaneError> {
    assert_owner_directory(root)?;
    Ok(BackendRuntimeRoot {
        durable: root.to_path_buf(),
        names: Names::read(root)?.ok_or(ControlPlaneError::Invalid(
            "the backend's local names are missing",
        ))?,
    })
}

pub(crate) fn ensure(home: &Path) -> Result<BackendRuntimeRoot, ControlPlaneError> {
    if !home.is_absolute() {
        return Err(ControlPlaneError::Invalid("DURE_HOME must be absolute"));
    }
    // The Dure home is private to this account before anything is put in it.
    dure_session_runtime::application_home::ensure_application_home(home)
        .map_err(io::Error::from)?;
    let durable = home.join("backend");
    match create_private_directory(&durable) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    assert_owner_directory(&durable)?;
    let names = match Names::read(&durable)? {
        Some(names) => names,
        None => Names::make(&durable)?,
    };
    Ok(BackendRuntimeRoot { durable, names })
}

/// Gives `root` names of its own, for a test whose descriptor is there and not
/// in the folder [`ensure`] makes.
#[cfg(test)]
pub(crate) fn name_for_test(root: &Path) {
    Names::make(root).unwrap();
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn an_address_is_this_backends_own_and_stays() {
        let home = tempfile::tempdir().unwrap();
        let root = ensure(&home.path().join("dure")).unwrap();
        let address = |root: &BackendRuntimeRoot, name: &str| {
            root.address_for(&root.durable().join(name)).unwrap()
        };
        let first = address(&root, "claude/host");
        assert!(first.to_str().unwrap().starts_with(r"\\.\pipe\dure-"));
        assert_ne!(first, address(&root, "claude/other"));
        assert_ne!(first, address(&root, "claudehost"));

        let again = from_durable(root.durable()).unwrap();
        assert_eq!(address(&again, "claude/host"), first);
        assert_eq!(ensure(&home.path().join("dure")).unwrap(), root);

        let other = ensure(&home.path().join("other")).unwrap();
        assert_ne!(address(&other, "claude/host"), first);
    }

    #[test]
    fn every_start_of_a_backend_gets_a_name_of_its_own() {
        let home = tempfile::tempdir().unwrap();
        let root = ensure(&home.path().join("dure")).unwrap();
        let start = || root.socket_to_serve("local-v1-same").unwrap();
        let served = |recorded: Option<&PathBuf>| {
            let recorded = recorded.cloned();
            socket_served(root.durable(), "local-v1-same", recorded)
        };
        assert_eq!(served(None), None);
        let first = start();
        // One of an earlier release kept no name, so its record counts.
        fs::remove_file(socket_name_path(root.durable(), "local-v1-same")).unwrap();
        assert_eq!(served(Some(&first)).as_ref(), Some(&first));
        let second = start();
        assert_ne!(first, second);
        assert_eq!(served(None).as_ref(), Some(&second));
        assert_eq!(served(Some(&first)).as_ref(), Some(&second));
        for socket in [&first, &second] {
            assert!(root.may_serve_at(5, "local-v1-same", socket));
        }

        assert!(!root.may_serve_at(4, "local-v1-same", &first));
        for other in [r"\\.\pipe\other", r"C:\Users\Pat\file", ""] {
            assert!(
                !root.may_serve_at(5, "local-v1-same", Path::new(other)),
                "{other:?}"
            );
        }
    }

    #[test]
    fn a_path_outside_the_backend_has_no_address() {
        let home = tempfile::tempdir().unwrap();
        let root = ensure(&home.path().join("dure")).unwrap();
        for outside in [home.path().to_path_buf(), root.durable().join(r"..\other")] {
            assert!(root.address_for(&outside).is_err(), "{outside:?}");
        }
    }
}
