//! Closing what is in a folder to other accounts, at Dure's start: on Windows
//! what `tighten` is on macOS and Linux.
//!
//! A new file or folder takes its access list from the folder it is made in,
//! and follows that list when it changes. Another program can give an account
//! access to the folder, as a sandbox does for its own accounts, and then
//! everything in it that has no list of its own is open too.
//!
//! So each entry directly in the folder gets a list of its own, for this
//! account and the system alone, and hands it down to what is inside. What has
//! one already is only read. An entry further inside that names somebody stays.
//!
//! Windows changes what is inside first and the folder itself last. So a pass
//! that ends midway leaves the folder open, and the next one goes on.
//!
//! In a folder that others may change nothing is closed: they could put a link
//! in an entry's place meanwhile, and what they wrote would pass for this
//! account's own.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;

use crate::Entry;
use crate::entry::refused;

/// What [`close_entries`] changed and could not change.
#[derive(Debug, Default)]
pub struct Closed {
    pub closed: usize,
    /// The entries that are still open to others, and why.
    pub left: Vec<(OsString, io::Error)>,
}

/// Lets only this account and the system open each entry of `folder` that
/// `which` names, now and when the folder's own list changes. The first time,
/// Windows goes through all that is inside one: 50,000 files take some seconds.
/// Links stay as they are, and so does everything on a drive without access
/// lists.
///
/// # Errors
/// When `folder` cannot be read, or others may change it: then nothing in it is
/// closed. An entry that cannot be closed, or that another account owns or may
/// change, is no error: [`Closed::left`] names it.
pub fn close_entries(folder: &Path, which: impl Fn(&OsStr) -> bool) -> io::Result<Closed> {
    let mut closed = Closed::default();
    let here = Entry::behind(folder)?;
    if here.drive_way_out().is_some() {
        return Ok(closed);
    }
    if !here.only_owner_changes() {
        return Err(refused("others may change the folder"));
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if !which(&entry.file_name()) {
            continue;
        }
        match Entry::close(&entry.path()) {
            Ok(changed) => closed.closed += usize::from(changed),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => closed.left.push((entry.file_name(), error)),
        }
    }
    Ok(closed)
}
