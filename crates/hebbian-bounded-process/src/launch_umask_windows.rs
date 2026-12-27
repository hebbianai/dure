//! Windows has no umask: a new file gets the access list of the folder it is
//! made in, so what a service makes in the person's folders is the person's.
//! The service makes its own files private one by one.

use std::fs;
use std::io;
use std::path::Path;

pub fn keep_own_files_private() {}

/// [`fs::create_dir`], by the name the callers have for every system.
///
/// # Errors
/// As [`fs::create_dir`].
pub fn create_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

/// [`fs::create_dir_all`], by the name the callers have for every system.
///
/// # Errors
/// As [`fs::create_dir_all`].
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}
