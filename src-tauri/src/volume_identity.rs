//! Names the volume a directory is on, for identities that are stored.
//!
//! A volume gets its device number when it is mounted, and macOS may give the
//! same one another number at the next boot. A stored identity therefore uses
//! the ID the filesystem keeps for itself.

use std::fs::File;
use std::io;

// Dure binds plugin targets on macOS and Linux alone.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VolumeIdentity {
    /// The filesystem's own ID. A block-for-block copy of the volume has the
    /// same one.
    Filesystem(u128),
    /// The device number, for a filesystem without an ID of its own. It may
    /// change when the volume is mounted again.
    Mount(u64),
}

#[cfg_attr(not(unix), allow(dead_code))]
impl VolumeIdentity {
    #[cfg(unix)]
    pub(crate) fn of(directory: &File) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;

        let device = directory.metadata()?.dev();
        Ok(Self::new(filesystem_id(directory), device))
    }

    #[cfg(not(unix))]
    pub(crate) fn of(_directory: &File) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Filesystems report a missing ID as zero, too.
    pub(crate) fn new(filesystem_id: Option<u128>, device: u64) -> Self {
        match filesystem_id {
            Some(id) if id != 0 => Self::Filesystem(id),
            _ => Self::Mount(device),
        }
    }

    pub(crate) fn to_bytes(self) -> [u8; 17] {
        let (kind, id) = match self {
            Self::Mount(device) => (0, u128::from(device)),
            Self::Filesystem(id) => (1, id),
        };
        let mut bytes = [kind; 17];
        bytes[1..].copy_from_slice(&id.to_be_bytes());
        bytes
    }
}

/// The volume's UUID.
#[cfg(target_os = "macos")]
fn filesystem_id(directory: &File) -> Option<u128> {
    use std::os::fd::AsRawFd;

    #[repr(C)]
    struct VolumeUuid {
        length: u32,
        uuid: [u8; 16],
    }

    let mut request = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut answer = VolumeUuid {
        length: 0,
        uuid: [0; 16],
    };
    let size = std::mem::size_of::<VolumeUuid>();
    // SAFETY: the descriptor is open, and the kernel writes at most `size`
    // bytes into `answer`, whose layout is the one this request asks for.
    let status = unsafe {
        libc::fgetattrlist(
            directory.as_raw_fd(),
            (&raw mut request).cast(),
            (&raw mut answer).cast(),
            size,
            0,
        )
    };
    (status == 0 && answer.length as usize == size).then(|| u128::from_be_bytes(answer.uuid))
}

/// `f_fsid`. ext4 and Btrfs, for example, derive it from their UUID. Others,
/// such as XFS and FAT, use the device number, so there a renumbered volume
/// still reads as another one.
#[cfg(target_os = "linux")]
fn filesystem_id(directory: &File) -> Option<u128> {
    use std::os::fd::AsRawFd;

    let mut answer = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the descriptor is open, and `answer` is read only once the call
    // reports that it filled it in.
    let answer = unsafe {
        (libc::fstatvfs(directory.as_raw_fd(), answer.as_mut_ptr()) == 0)
            .then(|| answer.assume_init())
    };
    answer.map(|answer| u128::from(answer.f_fsid))
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn filesystem_id(_directory: &File) -> Option<u128> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_filesystem_id_outlives_the_device_number() {
        let before = VolumeIdentity::new(Some(7), 41);
        assert_eq!(before, VolumeIdentity::new(Some(7), 42));
        assert_ne!(before, VolumeIdentity::new(Some(8), 41));
    }

    #[test]
    fn without_a_filesystem_id_the_device_number_names_the_volume() {
        for missing in [None, Some(0)] {
            let volume = VolumeIdentity::new(missing, 41);
            assert_eq!(volume, VolumeIdentity::Mount(41));
            assert_ne!(volume, VolumeIdentity::new(missing, 42));
        }
        assert_ne!(
            VolumeIdentity::Mount(41).to_bytes(),
            VolumeIdentity::Filesystem(41).to_bytes()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn directories_on_one_volume_share_its_filesystem_id() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("child");
        std::fs::create_dir(&child).unwrap();
        let volume = VolumeIdentity::of(&File::open(root.path()).unwrap()).unwrap();
        assert!(matches!(volume, VolumeIdentity::Filesystem(_)));
        assert_eq!(
            volume,
            VolumeIdentity::of(&File::open(&child).unwrap()).unwrap()
        );
    }
}
