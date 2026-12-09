//! The cursors of a host in memory.

use sha2::{Digest, Sha256};

use crate::frame::Cursor;
use crate::host::{CursorAt, CursorFor, Cursors};

/// Cursors that keep nothing secret, so that a test makes and reads them as a
/// host does. Like any other they are bound to whom they are for, and all of
/// one length.
#[derive(Clone, Copy, Debug)]
pub struct PlainCursors;

impl PlainCursors {
    fn write(watcher: &CursorFor<'_>, at: &str) -> String {
        let device = watcher.device.map(ToString::to_string);
        let whose = (
            watcher.organization.as_str(),
            watcher.principal.as_str(),
            device,
            at,
        );
        let bound = Sha256::digest(format!("{whose:?}"));
        format!("{at}{bound:x}")
    }
}

impl Cursors for PlainCursors {
    fn seal(&self, watcher: &CursorFor<'_>, at: CursorAt) -> Cursor {
        let at = format!("{:016x}{:016x}", at.seq, at.at_ms);
        Cursor::new(Self::write(watcher, &at)).expect("within the bound")
    }

    fn open(&self, watcher: &CursorFor<'_>, cursor: &Cursor) -> Option<CursorAt> {
        let at = cursor.as_str().get(..32)?;
        if Self::write(watcher, at) != cursor.as_str() {
            return None;
        }
        Some(CursorAt {
            seq: u64::from_str_radix(&at[..16], 16).ok()?,
            at_ms: u64::from_str_radix(&at[16..], 16).ok()? as i64,
        })
    }
}
