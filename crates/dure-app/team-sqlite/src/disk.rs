//! What the disk under the organization has left, against two floors.

use std::path::Path;

use dure_team::host::Disk;

const MIB: u64 = 1024 * 1024;

/// How much stays free. Below `files` the host takes no more files, below
/// `everything` nothing that adds.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Floors {
    pub(crate) files: u64,
    pub(crate) everything: u64,
}

impl Default for Floors {
    /// Far below where Dure warns that a disk runs low. The lower floor
    /// leaves the host's own computer room to work, and this store room to
    /// delete.
    fn default() -> Self {
        Self {
            files: 2048 * MIB,
            everything: 512 * MIB,
        }
    }
}

impl Floors {
    pub(crate) fn measure(&self, directory: &Path) -> std::io::Result<Disk> {
        Ok(self.of(fs2::available_space(directory)?))
    }

    fn of(&self, free: u64) -> Disk {
        if free < self.everything {
            Disk::Full
        } else if free < self.files {
            Disk::Low
        } else {
            Disk::Enough
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_is_full_below_the_lower_floor_and_low_below_the_upper_one() {
        let floors = Floors::default();
        assert_eq!(floors.of(0), Disk::Full);
        assert_eq!(floors.of(floors.everything - 1), Disk::Full);
        assert_eq!(floors.of(floors.everything), Disk::Low);
        assert_eq!(floors.of(floors.files - 1), Disk::Low);
        assert_eq!(floors.of(floors.files), Disk::Enough);
    }
}
