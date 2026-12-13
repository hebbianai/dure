//! Saving the files a person hands to an agent, privately.
//!
//! One message's files go to a directory of their own, created for it and
//! never reused: `0700`, each file created new (`create_new`) and `0600`,
//! named by its place in the message and a sanitized form of its name
//! ([`stored_file_name`]). A message is written whole or not at all: a file
//! that fails takes the directory with it, and so does a message dropped
//! before it is kept, on any path out of its caller.
//!
//! # Who uses it
//!
//! - The desktop app, for a paste or drop into a terminal
//!   (`src-tauri/src/dropped_files.rs`, `save_temp_files`).
//! - The phone hubs, for the pictures a person attaches on the phone
//!   (`dure-phone-hub`'s `prompt_images`, #1749).
//!
//! The desktop's composers still save a message's files with the app's own
//! publish step (`save_chat_attachments`), which keeps the person's file
//! names in a folder per conversation.
//!
//! Both keep the same limits per message ([`MAX_FILES`], [`MAX_BYTES`]), and
//! [`PrivateFiles::add`] enforces them, so no caller writes a message past
//! them. Where a message's directory lives, and who may send one, is the
//! caller's to decide.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The most files one message carries.
pub const MAX_FILES: usize = 5;
/// The most bytes one message's files carry together.
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
/// The longest name a person's file may have, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// The longest sanitized name a stored file keeps, in bytes.
pub const MAX_STORED_NAME_BYTES: usize = 160;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// `file_name` with nothing but letters, digits, `.`, `-` and `_`, cut to
/// [`MAX_STORED_NAME_BYTES`]: no path, quote or shell syntax survives.
#[must_use]
pub fn safe_file_name(file_name: &str) -> String {
    let mut safe = String::new();
    for character in file_name.chars() {
        let replacement = if character.is_alphanumeric()
            || character == '.'
            || character == '-'
            || character == '_'
        {
            character
        } else {
            '_'
        };
        if safe.len() + replacement.len_utf8() > MAX_STORED_NAME_BYTES {
            break;
        }
        safe.push(replacement);
    }
    if safe.is_empty() {
        "file".to_string()
    } else {
        safe
    }
}

/// The name the `index`th file of a message is stored under, so two files of
/// one name stay apart.
#[must_use]
pub fn stored_file_name(index: usize, file_name: &str) -> String {
    format!("{index}-{}", safe_file_name(file_name))
}

/// Create `path` as a new directory only its owner can read (`0700` on Unix).
///
/// # Errors
/// When it exists already or cannot be created.
pub fn create_private_directory(path: &Path) -> std::io::Result<()> {
    private_directory_builder().create(path)
}

/// A `0700` directory builder (on Unix).
fn private_directory_builder() -> fs::DirBuilder {
    #[cfg(unix)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    builder
}

/// Create a new private directory under `root` whose name starts with
/// `prefix`, never one that exists: an existing name is passed over, not
/// opened.
///
/// # Errors
/// When no new directory could be created.
pub fn create_unique_directory(root: &Path, prefix: &str) -> Result<PathBuf, String> {
    for _ in 0..32 {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = root.join(format!(
            "{prefix}{}-{nanos:x}-{sequence:x}",
            std::process::id()
        ));
        match create_private_directory(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("dropped_files_directory_create_failed: {error}"));
            }
        }
    }
    Err("dropped_files_directory_collision: could not allocate a unique directory".to_string())
}

/// Create `path` as a new file only its owner can read (`0600` on Unix).
///
/// # Errors
/// When it exists already or cannot be created.
pub fn create_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// One message's files, written one at a time into the directory created
/// for them. Kept with [`Self::keep`]; removed whole with [`Self::discard`],
/// or when dropped unkept.
#[derive(Debug)]
pub struct PrivateFiles {
    directory: PathBuf,
    paths: Vec<PathBuf>,
    bytes: usize,
    kept: bool,
}

impl Drop for PrivateFiles {
    fn drop(&mut self) {
        if !self.kept {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

impl PrivateFiles {
    /// A new private directory for one message, under `root` with a name
    /// that starts with `prefix`. A missing `root`, and any folder above it,
    /// is created private too; one that exists keeps its mode.
    ///
    /// # Errors
    /// When the directory cannot be created.
    pub fn create(root: &Path, prefix: &str) -> Result<Self, String> {
        let mut builder = private_directory_builder();
        builder
            .recursive(true)
            .create(root)
            .map_err(|error| format!("dropped_files_directory_create_failed: {error}"))?;
        Ok(Self::in_directory(create_unique_directory(root, prefix)?))
    }

    /// Write into `directory`, a private directory the caller created for
    /// this message alone.
    #[must_use]
    pub fn in_directory(directory: PathBuf) -> Self {
        Self {
            directory,
            paths: Vec::new(),
            bytes: 0,
            kept: false,
        }
    }

    /// Write the message's next file, after those already written, within
    /// the message's limits. On an error nothing of this file is left, and
    /// the caller decides whether the message goes on.
    ///
    /// # Errors
    /// When the message would pass [`MAX_FILES`] or [`MAX_BYTES`], or the
    /// file cannot be written.
    pub fn add(&mut self, file_name: &str, data: &[u8]) -> Result<&Path, String> {
        if self.paths.len() >= MAX_FILES {
            return Err(format!(
                "dropped_files_count_limit: at most {MAX_FILES} files are allowed"
            ));
        }
        let bytes = self
            .bytes
            .checked_add(data.len())
            .filter(|bytes| *bytes <= MAX_BYTES)
            .ok_or_else(|| "dropped_files_total_limit: files exceed 50 MiB combined".to_string())?;
        let path = self
            .directory
            .join(stored_file_name(self.paths.len(), file_name));
        let written = create_private_file(&path)
            .map_err(|error| format!("dropped_file_create_failed: {error}"))
            .and_then(|mut file| {
                file.write_all(data)
                    .map_err(|error| format!("dropped_file_write_failed: {error}"))?;
                file.sync_all()
                    .map_err(|error| format!("dropped_file_sync_failed: {error}"))
            });
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        self.bytes = bytes;
        self.paths.push(path);
        Ok(self.paths.last().expect("just pushed"))
    }

    /// Write a whole message: every file, or none of them and no directory.
    ///
    /// # Errors
    /// As [`Self::add`], for the first file that fails.
    pub fn write_all<'a>(
        mut self,
        files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<Vec<PathBuf>, String> {
        for (file_name, data) in files {
            self.add(file_name, data)?;
        }
        Ok(self.keep())
    }

    /// The message's directory.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The files written so far, in order.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Keep the message's files where they are.
    #[must_use]
    pub fn keep(mut self) -> Vec<PathBuf> {
        self.kept = true;
        std::mem::take(&mut self.paths)
    }

    /// Remove the message's directory and everything written into it: what
    /// dropping it unkept does.
    pub fn discard(self) {
        drop(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_preserve_unicode_and_remove_path_or_shell_syntax() {
        assert_eq!(
            stored_file_name(2, "../hello world-한글'$(x).txt"),
            "2-.._hello_world-한글___x_.txt"
        );
        assert_eq!(safe_file_name(""), "file");
        assert_eq!(
            safe_file_name(&"가".repeat(100)).len(),
            MAX_STORED_NAME_BYTES / 3 * 3
        );
    }

    /// Whichever way its caller leaves, a message it did not keep is gone.
    #[test]
    fn a_message_dropped_unkept_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut files = PrivateFiles::create(root.path(), "phone-").unwrap();
        files.add("shot.png", b"png").unwrap();
        let directory = files.directory().to_owned();
        drop(files);
        assert!(!directory.exists());

        let left = std::panic::catch_unwind(|| {
            let mut files = PrivateFiles::create(root.path(), "phone-").unwrap();
            files.add("shot.png", b"png").unwrap();
            let directory = files.directory().to_owned();
            std::panic::panic_any(directory);
        })
        .unwrap_err();
        assert!(!left.downcast_ref::<PathBuf>().unwrap().exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

        let mut files = PrivateFiles::create(root.path(), "phone-").unwrap();
        files.add("shot.png", b"png").unwrap();
        let kept = files.keep();
        assert!(kept[0].is_file());
    }

    #[test]
    fn a_message_is_private_and_keeps_order_and_distinct_duplicate_names() {
        let root = tempfile::tempdir().unwrap();
        let paths = PrivateFiles::create(&root.path().join("attachments"), "phone-")
            .unwrap()
            .write_all([
                ("same name.txt", b"first".as_slice()),
                ("same name.txt", b"second".as_slice()),
            ])
            .unwrap();
        assert_eq!(fs::read(&paths[0]).unwrap(), b"first");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"second");
        assert_ne!(paths[0], paths[1]);
        let directory = paths[0].parent().unwrap();
        assert!(
            directory
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("phone-")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(directory), 0o700);
            assert_eq!(mode(&paths[0]), 0o600);
            // The root it made for them is private too.
            assert_eq!(mode(&root.path().join("attachments")), 0o700);
        }
    }

    #[test]
    fn each_message_gets_a_new_directory() {
        let root = tempfile::tempdir().unwrap();
        let first = PrivateFiles::create(root.path(), "phone-").unwrap();
        let second = PrivateFiles::create(root.path(), "phone-").unwrap();
        assert_ne!(first.directory(), second.directory());
    }

    #[test]
    fn a_message_that_fails_late_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("owned");
        create_private_directory(&directory).unwrap();
        // Something already holds the second file's name.
        fs::create_dir(directory.join(stored_file_name(1, "second.txt"))).unwrap();
        let written = PrivateFiles::in_directory(directory.clone()).write_all([
            ("first.txt", b"first".as_slice()),
            ("second.txt", b"second".as_slice()),
        ]);
        assert!(
            written
                .unwrap_err()
                .starts_with("dropped_file_create_failed:")
        );
        assert!(!directory.exists());
    }

    #[test]
    fn keeps_a_message_within_its_limits() {
        let root = tempfile::tempdir().unwrap();
        let mut files = PrivateFiles::create(root.path(), "x-").unwrap();
        for index in 0..MAX_FILES {
            files.add(&format!("{index}.png"), b"x").unwrap();
        }
        assert!(
            files
                .add("one-more.png", b"x")
                .unwrap_err()
                .starts_with("dropped_files_count_limit:")
        );
        assert_eq!(files.paths().len(), MAX_FILES);
        files.discard();

        let mut files = PrivateFiles::create(root.path(), "x-").unwrap();
        files.add("most.bin", &vec![0; MAX_BYTES - 1]).unwrap();
        assert!(
            files
                .add("over.bin", b"ab")
                .unwrap_err()
                .starts_with("dropped_files_total_limit:")
        );
        let directory = files.directory().to_path_buf();
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        files.discard();
        assert!(!directory.exists());
    }

    /// A name someone placed where the next directory would go is passed
    /// over, never written into.
    #[test]
    fn an_existing_directory_is_never_reused() {
        let root = tempfile::tempdir().unwrap();
        let created = create_unique_directory(root.path(), "phone-").unwrap();
        fs::write(created.join("planted"), b"x").unwrap();
        let next = create_unique_directory(root.path(), "phone-").unwrap();
        assert_ne!(created, next);
        assert_eq!(fs::read_dir(&next).unwrap().count(), 0);
    }
}
