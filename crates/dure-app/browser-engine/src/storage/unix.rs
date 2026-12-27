use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

// create_private_file is write-only on Unix. Claims and resumable uploads
// must be read back through the same descriptor that wrote them.
pub(super) fn create_read_write(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)
}
