//! How much room a person's files leave on the disk they land on.
//!
//! A phone's prompt pictures and its terminal pastes are saved on the
//! computer, or the server, that runs the session, with no one at its screen
//! to see a full disk coming. Each is saved only while the disk keeps
//! [`FREE_SPACE_FLOOR`] free past it, so the machine keeps room to work. The
//! system's temporary folder, where pastes land, is memory on several Linux
//! systems (`tmpfs`), which makes the floor matter there too.

use std::path::Path;

/// What stays free on the disk a person's files land on, past them.
pub const FREE_SPACE_FLOOR: u64 = 512 * 1024 * 1024;

/// Whether `announced` more bytes leave [`FREE_SPACE_FLOOR`] of a disk's
/// `free` space. Windows requires a measurement. Unix keeps accepting a
/// message where the disk does not report its free space.
#[must_use]
pub fn leaves_the_floor(announced: u64, free: Option<u64>) -> bool {
    room_for(announced, free, cfg!(windows))
}

fn room_for(announced: u64, free: Option<u64>, require_measurement: bool) -> bool {
    free.map_or(!require_measurement, |free| {
        announced.saturating_add(FREE_SPACE_FLOOR) <= free
    })
}

/// The free space where `root` is, or would be created.
#[must_use]
pub fn free_space(root: &Path) -> Option<u64> {
    let existing = root.ancestors().find(|folder| folder.exists())?;
    fs2::available_space(existing).ok()
}

/// Whether `announced` more bytes fit where `root` is, past the floor.
#[must_use]
pub fn has_room_for(root: &Path, announced: u64) -> bool {
    leaves_the_floor(announced, free_space(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_stays_free() {
        assert!(!leaves_the_floor(10, Some(FREE_SPACE_FLOOR + 9)));
        assert!(leaves_the_floor(10, Some(FREE_SPACE_FLOOR + 10)));
        assert_eq!(leaves_the_floor(u64::MAX, None), !cfg!(windows));
        assert!(!leaves_the_floor(u64::MAX, Some(FREE_SPACE_FLOOR)));
    }

    #[test]
    fn a_required_measurement_must_leave_the_floor() {
        assert!(!room_for(1, None, true));
        assert!(room_for(1, None, false));
        assert!(!room_for(1, Some(FREE_SPACE_FLOOR), true));
        assert!(room_for(1, Some(FREE_SPACE_FLOOR + 1), true));
    }

    #[test]
    fn a_folder_not_made_yet_is_measured_where_it_would_be() {
        let home = tempfile::tempdir().unwrap();
        assert!(free_space(&home.path().join("not-yet").join("made")).is_some());
    }
}
