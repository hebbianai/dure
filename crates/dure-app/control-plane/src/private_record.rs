//! Bounded owner-only records shared by descriptors and backend policy.
use crate::{ControlPlaneError, now_ms, owner_only};
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>, ControlPlaneError> {
    read_bounded(path, 16 * 1024)
}

pub(crate) fn read_bounded(
    path: &Path,
    maximum_bytes: u64,
) -> Result<Option<Vec<u8>>, ControlPlaneError> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || !owner_only(&metadata) {
        return Err(ControlPlaneError::Invalid(
            "private record must be an owner-only regular file",
        ));
    }
    if metadata.len() > maximum_bytes {
        return Err(ControlPlaneError::Invalid("private record is too large"));
    }
    let mut source = Vec::with_capacity(metadata.len() as usize);
    let mut bounded = std::io::Read::take(&mut file, maximum_bytes.saturating_add(1));
    std::io::Read::read_to_end(&mut bounded, &mut source)?;
    let after = file.metadata()?;
    if source.len() as u64 != metadata.len()
        || after.len() != metadata.len()
        || after.modified()? != metadata.modified()?
    {
        return Err(ControlPlaneError::Invalid(
            "private record changed while it was read",
        ));
    }
    Ok(Some(source))
}

pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), ControlPlaneError> {
    let mut source =
        serde_json::to_vec(value).map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    source.push(b'\n');
    write_bytes(path, &source)
}

/// Replace `path` with `bytes`, owner-only, durably: a reader sees the old
/// file or the new one whole.
pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), ControlPlaneError> {
    replace_bytes(path, bytes, 0o600)
}

/// `write_bytes` with an owner-only file `mode`, such as an executable's.
pub(crate) fn replace_bytes(path: &Path, bytes: &[u8], mode: u32) -> Result<(), ControlPlaneError> {
    publish(path, bytes, mode, |temporary| fs::rename(temporary, path))
}

/// Create `path` with `bytes`, owner-only and durably, unless something is
/// there already: then it stays as it is and this returns false.
pub(crate) fn create_bytes(path: &Path, bytes: &[u8]) -> Result<bool, ControlPlaneError> {
    publish(path, bytes, 0o600, |temporary| {
        let linked = fs::hard_link(temporary, path);
        fs::remove_file(temporary)?;
        linked
    })
    .map(|()| true)
    .or_else(|error| match error {
        ControlPlaneError::Io(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        error => Err(error),
    })
}

/// Write `bytes` to a new temporary file next to `path`, then `place` it.
fn publish(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    place: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), ControlPlaneError> {
    if mode & 0o077 != 0 {
        return Err(ControlPlaneError::Invalid(
            "private record mode must be owner-only",
        ));
    }
    let temporary = path.with_extension(format!("tmp-{}-{}", std::process::id(), now_ms()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        place(&temporary)?;
        File::open(
            path.parent()
                .ok_or(ControlPlaneError::Invalid("invalid private record path"))?,
        )?
        .sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
