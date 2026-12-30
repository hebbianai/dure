//! What sets the pipes of one launch apart from those of an earlier launch of
//! the same runtime on Windows. Every account can list pipes, so a name that
//! was used is known, and somebody could wait under it for the next launch.
//!
//! It stays in the launch's folder: a launch asked for again, or found again
//! after a restart, has the same names, and one in a new folder has new ones.

use std::path::Path;

use crate::private_record;

use super::{Error, conflict, unavailable};

const FILE: &str = "launch-name";
const LENGTH: usize = 32;

/// The name kept in `directory`, or a new one that nothing knows yet.
pub(super) fn of(directory: &Path) -> Result<String, Error> {
    if let Some(name) = kept(directory)? {
        return Ok(name);
    }
    let mut bytes = [0_u8; LENGTH / 2];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Keeps `name` in the new `directory` before anything listens under it. A
/// folder that holds another one is another launch's.
pub(super) fn keep(directory: &Path, name: &str) -> Result<(), Error> {
    private_record::create_bytes(&directory.join(FILE), name.as_bytes())
        .map_err(|_| unavailable())?;
    if kept(directory)?.as_deref() != Some(name) {
        return Err(conflict());
    }
    Ok(())
}

pub(super) fn forget(directory: &Path) {
    let _ = std::fs::remove_file(directory.join(FILE));
}

fn kept(directory: &Path) -> Result<Option<String>, Error> {
    let Some(bytes) = private_record::read(&directory.join(FILE)).map_err(|_| unavailable())?
    else {
        return Ok(None);
    };
    let name = String::from_utf8(bytes).map_err(|_| conflict())?;
    if name.len() != LENGTH || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(conflict());
    }
    Ok(Some(name))
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_launch_in_the_same_folder_has_the_same_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("r.one");
        let launch = || {
            let name = of(&folder).unwrap();
            dure_private_files::create_private_directory(&folder).unwrap();
            keep(&folder, &name).unwrap();
            name
        };
        let first = launch();
        assert_eq!(of(&folder).unwrap(), first);
        keep(&folder, &first).unwrap();
        assert!(keep(&folder, &"0".repeat(LENGTH)).is_err());

        forget(&folder);
        std::fs::remove_dir(&folder).unwrap();
        assert_ne!(launch(), first);

        std::fs::write(folder.join(FILE), "not a name").unwrap();
        assert!(of(&folder).is_err());
    }
}
