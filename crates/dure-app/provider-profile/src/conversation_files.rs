//! File operations for `conversation_sharing`: copies that are checked, names
//! that are never replaced, and two entries that change places in one step.

use std::ffi::{CString, OsString};
use std::fs::{File, Metadata, Permissions};
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// A socket or pipe holds nothing to keep.
fn is_content(metadata: &Metadata) -> bool {
    let kind = metadata.file_type();
    kind.is_file() || kind.is_dir() || kind.is_symlink()
}

/// The names in `directory` that hold content, sorted; none without it.
pub(super) fn entries(directory: &Path) -> std::io::Result<Vec<OsString>> {
    let read = match std::fs::read_dir(directory) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        read => read?,
    };
    let mut names = Vec::new();
    for entry in read {
        let entry = entry?;
        if is_content(&entry.metadata()?) {
            names.push(entry.file_name());
        }
    }
    names.sort();
    Ok(names)
}

/// Copies one entry with its modes and times. The standard copy clones the
/// file where the disk can, so it takes no space there.
pub(super) fn copy_entry(source: &Path, copy: &Path) -> std::io::Result<()> {
    copy_tree(source, copy)?;
    // The contents of a folder aren't synced one by one: the original stays.
    if std::fs::symlink_metadata(copy)?.is_file() {
        File::open(copy)?.sync_all()?;
    }
    Ok(())
}

fn copy_tree(source: &Path, copy: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(source)?, copy);
    }
    if metadata.is_dir() {
        std::fs::DirBuilder::new().mode(0o700).create(copy)?;
        for name in entries(source)? {
            copy_tree(&source.join(&name), &copy.join(&name))?;
        }
    } else {
        std::fs::copy(source, copy)?;
    }
    let times = std::fs::FileTimes::new()
        .set_accessed(metadata.accessed()?)
        .set_modified(metadata.modified()?);
    // A read-only file takes its times through a read handle too.
    File::open(copy)?.set_times(times)?;
    std::fs::set_permissions(copy, metadata.permissions())
}

/// Whether two entries hold the same: names, kinds, link targets and bytes.
pub(super) fn same_content(left: &Path, right: &Path) -> std::io::Result<bool> {
    let (one, two) = (
        std::fs::symlink_metadata(left)?,
        std::fs::symlink_metadata(right)?,
    );
    if one.file_type() != two.file_type() {
        return Ok(false);
    }
    if one.file_type().is_symlink() {
        return Ok(std::fs::read_link(left)? == std::fs::read_link(right)?);
    }
    if one.is_dir() {
        let names = entries(left)?;
        if names != entries(right)? {
            return Ok(false);
        }
        for name in names {
            if !same_content(&left.join(&name), &right.join(&name))? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if one.len() != two.len() {
        return Ok(false);
    }
    let (mut one, mut two) = (File::open(left)?, File::open(right)?);
    let (mut a, mut b) = (vec![0; 256 * 1024], vec![0; 256 * 1024]);
    loop {
        let read = one.read(&mut a)?;
        if read == 0 {
            return Ok(two.read(&mut b)? == 0);
        }
        if two.read_exact(&mut b[..read]).is_err() || a[..read] != b[..read] {
            return Ok(false);
        }
    }
}

/// One entry below a folder, as any write to it changes it.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Stamp {
    path: PathBuf,
    inode: u64,
    length: u64,
    modified: (i64, i64),
}

/// A file, or every entry below a folder by its path inside it. A rename
/// changes none of it. Fails on a file or folder that can't be read, which
/// could not be copied either.
pub(super) fn stamps(entry: &Path) -> std::io::Result<Vec<Stamp>> {
    let mut found = Vec::new();
    let mut waiting = vec![PathBuf::new()];
    while let Some(inside) = waiting.pop() {
        let whole = if inside.as_os_str().is_empty() {
            entry.to_path_buf()
        } else {
            entry.join(&inside)
        };
        let metadata = std::fs::symlink_metadata(&whole)?;
        if metadata.is_dir() {
            waiting.extend(entries(&whole)?.into_iter().map(|name| inside.join(name)));
            if inside.as_os_str().is_empty() {
                continue;
            }
        } else if metadata.is_file() {
            require_readable(&whole)?;
        }
        found.push(Stamp {
            path: inside,
            inode: metadata.ino(),
            length: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
        });
    }
    found.sort();
    Ok(found)
}

/// `stamps` of an entry as one word, to keep and compare later.
pub(super) fn digest(entry: &Path) -> std::io::Result<String> {
    let mut digest = Sha256::new();
    for stamp in stamps(entry)? {
        digest.update(format!("{stamp:?}\n"));
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// How much space a copy of `entry` takes: each file in whole blocks.
pub(super) fn size(entry: &Path) -> std::io::Result<u64> {
    const BLOCK: u64 = 4096;
    Ok(stamps(entry)?
        .iter()
        .map(|stamp| stamp.length.div_ceil(BLOCK).max(1) * BLOCK)
        .sum())
}

/// What a disk offers copies.
pub(super) struct Disk {
    pub(super) free: u64,
    /// Whether a copy on it shares the original's blocks until one changes.
    pub(super) clones: bool,
}

impl Disk {
    /// The disk of `folder`, where it tries a clone of a file of its own.
    pub(super) fn of(folder: &Path) -> std::io::Result<Self> {
        let probe = |part: &str| {
            super::unique_sidecar_path(&folder.join("probe"), part).map_err(std::io::Error::other)
        };
        let (from, to) = (probe("clone-from")?, probe("clone-to")?);
        std::fs::write(&from, [1; 8192])?;
        let clones = clone(&from, &to);
        for probe in [&from, &to] {
            let _ = std::fs::remove_file(probe);
        }
        Ok(Self {
            free: fs2::available_space(folder)?,
            clones: clones.is_ok(),
        })
    }
}

#[cfg(target_os = "macos")]
fn clone(from: &Path, to: &Path) -> std::io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn clone(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let (from, to) = (File::open(from)?, File::create(to)?);
    if unsafe { libc::ioctl(to.as_raw_fd(), libc::FICLONE as _, from.as_raw_fd()) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn require_readable(path: &Path) -> std::io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    if unsafe { libc::access(path.as_ptr(), libc::R_OK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Removes a folder of Dure's own copies. A copied folder may be read-only,
/// which would keep its entries.
pub(super) fn remove_copies(folder: &Path) -> std::io::Result<()> {
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        std::fs::set_permissions(&next, Permissions::from_mode(0o700))?;
        for entry in std::fs::read_dir(&next)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    std::fs::remove_dir_all(folder)
}

/// Gives `from` the name `to`, which must be free. A read-only folder is
/// opened for the move, since it can't change its parent otherwise.
pub(super) fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    const NOREPLACE: libc::c_uint = libc::RENAME_EXCL;
    #[cfg(not(target_os = "macos"))]
    const NOREPLACE: libc::c_uint = libc::RENAME_NOREPLACE;
    let metadata = std::fs::symlink_metadata(from)?;
    let read_only = metadata.is_dir() && metadata.mode() & 0o200 == 0;
    if read_only {
        std::fs::set_permissions(from, Permissions::from_mode(0o700))?;
    }
    let renamed = rename_with(from, to, NOREPLACE);
    if read_only {
        let at = if renamed.is_ok() { to } else { from };
        std::fs::set_permissions(at, metadata.permissions())?;
    }
    renamed
}

/// Two entries change places in one step.
pub(super) fn exchange(one: &Path, other: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    return rename_with(one, other, libc::RENAME_SWAP);
    #[cfg(not(target_os = "macos"))]
    return rename_with(one, other, libc::RENAME_EXCHANGE);
}

fn rename_with(from: &Path, to: &Path, flags: libc::c_uint) -> std::io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) };
    #[cfg(not(target_os = "macos"))]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if result == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
