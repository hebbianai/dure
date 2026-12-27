//! Where a backend's local addresses come from on Windows.
//!
//! They are named pipes, whose names every account can list and any program
//! may take first. So each one is made from a random value that only this
//! account can read, kept beside the backend's records.

use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use dure_private_files::{assert_owner_directory, create_private_directory};
use sha2::{Digest, Sha256};

use super::{ControlPlaneError, private_record};

const PIPES: &str = r"\\.\pipe\dure-";
const NAMES_FILE: &str = "local-names";
const NAME_DIGEST_HEX: usize = 32;

/// The pipe `name` of the runtime `directory` below an address root, which
/// nobody but this account knows. The pipe's own name doesn't show it.
pub(crate) fn endpoint_in(address_root: &Path, directory: &str, name: &str) -> PathBuf {
    let mut digest = Sha256::new_with_prefix(address_root.as_os_str().as_encoded_bytes());
    for part in [directory, name] {
        digest.update([0]);
        digest.update(part.as_bytes());
    }
    pipe_named(digest)
}

fn pipe_named(digest: Sha256) -> PathBuf {
    let digest = format!("{:x}", digest.finalize());
    format!("{PIPES}{}", &digest[..NAME_DIGEST_HEX]).into()
}

/// Whether `address` can be a pipe of a backend, by its name alone.
pub(crate) fn is_pipe_of_a_backend(address: &Path) -> bool {
    address
        .to_str()
        .and_then(|address| address.strip_prefix(PIPES))
        .is_some_and(|digest| {
            digest.len() == NAME_DIGEST_HEX
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// What the names are made from.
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
            .map_err(|_| ControlPlaneError::Invalid("the backend's local names are damaged"))
    }

    fn make(root: &Path) -> Result<Self, ControlPlaneError> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| {
            ControlPlaneError::Message(format!("random names for the backend failed: {error}"))
        })?;
        // Another process may have made them meanwhile: the first ones stay.
        private_record::create_bytes(&root.join(NAMES_FILE), &bytes)?;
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

    pub(crate) fn control_plane_socket(
        &self,
        schema_version: u16,
        generation: &str,
    ) -> Result<PathBuf, ControlPlaneError> {
        // The first backend for Windows writes schema 5.
        if schema_version != 5 {
            return Err(ControlPlaneError::Invalid(
                "control-plane descriptor schema is unsupported",
            ));
        }
        self.address_for(&generation_socket_path(&self.durable, generation))
    }
}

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

#[cfg(test)]
mod tests {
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
    fn a_path_outside_the_backend_has_no_address() {
        let home = tempfile::tempdir().unwrap();
        let root = ensure(&home.path().join("dure")).unwrap();
        for outside in [home.path().to_path_buf(), root.durable().join(r"..\other")] {
            assert!(root.address_for(&outside).is_err(), "{outside:?}");
        }
    }
}
