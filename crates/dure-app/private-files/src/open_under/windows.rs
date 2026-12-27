//! The walk on Windows, which has no `openat`. Each part is looked at on the
//! way, for a clear refusal; what decides is the path the system gives for the
//! open file, so a folder that became a link meanwhile is found out too.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use hmux_local_platform::private_storage::{final_path, open_entry};

use crate::Entry;
use crate::entry::{open_without_following, refused};

pub(super) fn open(
    root: &Path,
    folders: &[&OsStr],
    file_name: &OsStr,
    judge: &dyn Fn(usize, &Entry) -> io::Result<()>,
) -> io::Result<File> {
    folder(&Entry::at(root)?)?;
    let start = open_entry(root)?;
    let opened = Entry::of(&start)?;
    folder(&opened)?;
    judge(0, &opened)?;
    let mut path = root.to_path_buf();
    let mut expected = final_path(root, &start)?;
    for (above, name) in folders.iter().enumerate() {
        path.push(name);
        expected.push(name);
        let entry = Entry::at(&path)?;
        folder(&entry)?;
        judge(above + 1, &entry)?;
    }
    path.push(file_name);
    expected.push(file_name);
    // What is no file is refused before it is opened for reading, which
    // Windows answers for a folder with "access denied" alone.
    if !Entry::at(&path)?.metadata().is_file() {
        return Err(refused("the path names no plain file"));
    }
    let file = open_without_following(&path, OpenOptions::new().read(true))?;
    if !same_path(&final_path(&path, &file)?, &expected) {
        return Err(refused("the path leads out of its folder"));
    }
    Ok(file)
}

fn folder(entry: &Entry) -> io::Result<()> {
    if entry.is_link() {
        return Err(refused("the path goes through a link"));
    }
    if !entry.metadata().is_dir() {
        return Err(refused("a part of the path is not a folder"));
    }
    Ok(())
}

/// Windows takes a name in any case and answers with the stored one. A short
/// name (`PICTUR~1.PNG`) is answered with the long one, so it is refused.
pub(crate) fn same_path(one: &PathBuf, other: &PathBuf) -> bool {
    match (one.to_str(), other.to_str()) {
        (Some(one), Some(other)) => one.to_lowercase() == other.to_lowercase(),
        _ => one == other,
    }
}
