//! A shared directory a provider fills with a copy of its own each time it
//! starts, in an account's folder where Dure links the shared one (#3866).
//!
//! Codex's App Server installs its system skills into `skills/.system` of the
//! home it runs in. Run in an account's folder before the folder had its
//! `skills` link, as the usage check did, it left that copy there, and every
//! launch refused the folder. A launch or the usage check now sets exactly
//! that shape aside under a new name beside it, never removing it, so the link
//! can take its place. Any other content of the folder's own is refused as
//! before.
//!
//! The backend's log holds no text from run time (#2570): it is told which
//! copy was set aside, of a closed list. Any other process prints that.

#[cfg(unix)]
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use super::{FileGeneration, sync_parent_directory, typed_error};

/// A copy of its own that a provider left where Dure links the shared one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetAside {
    /// Codex's system skills, in `skills/.system`.
    CodexSystemSkills,
    /// The account's session index before it rejoined the shared one.
    CodexSessionIndex,
}

#[cfg(unix)]
impl SetAside {
    fn words(self) -> &'static str {
        match self {
            Self::CodexSystemSkills => "codex system skills set aside",
            Self::CodexSessionIndex => "codex session index set aside",
        }
    }
}

/// A shared directory a provider regenerates, and the one shape of it that is
/// set aside.
#[cfg(unix)]
#[derive(Clone, Copy)]
pub(crate) struct RegeneratedCopy {
    /// The shared directory, as the overlay links it.
    pub(crate) directory: &'static str,
    /// Its only entry: a directory that holds the provider's marker file.
    entry: &'static str,
    marker: &'static str,
    /// The start of the name the copy is kept under, beside it.
    kept_as: &'static str,
    what: SetAside,
}

#[cfg(unix)]
pub(crate) const CODEX_SYSTEM_SKILLS: RegeneratedCopy = RegeneratedCopy {
    directory: "skills",
    entry: ".system",
    marker: ".codex-system-skills.marker",
    kept_as: "skills.codex-system",
    what: SetAside::CodexSystemSkills,
};

#[cfg(unix)]
impl RegeneratedCopy {
    /// The folder's own copy at `destination`, when it has exactly this shape:
    /// a real directory the person owns whose only entry is a real directory
    /// they own, which holds the marker as a real file.
    pub(crate) fn found_at(&self, destination: &Path) -> Option<FileGeneration> {
        let euid = unsafe { libc::geteuid() };
        let owned_directory = |path: &Path| {
            std::fs::symlink_metadata(path)
                .ok()
                .filter(|metadata| metadata.is_dir() && metadata.uid() == euid)
        };
        let copy = owned_directory(destination)?;
        let mut items = std::fs::read_dir(destination).ok()?;
        let only = items.next()?.ok()?;
        if only.file_name() != self.entry || items.next().is_some() {
            return None;
        }
        let entry = destination.join(self.entry);
        owned_directory(&entry)?;
        std::fs::symlink_metadata(entry.join(self.marker))
            .ok()
            .filter(|marker| marker.is_file())?;
        Some(FileGeneration::from(&copy))
    }

    /// Move the copy at `destination` to a new name beside it, under the
    /// profile lock. Returns what undoes the move until the overlay commits.
    pub(crate) fn set_aside(&self, destination: &Path) -> Result<SetAsideDirectory, String> {
        let parent = destination.parent().ok_or_else(|| {
            typed_error(
                "credential_overlay_io",
                "overlay entry has no parent directory",
            )
        })?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let kept = (1..=100)
            .map(|attempt| match attempt {
                1 => parent.join(format!("{}-{seconds}", self.kept_as)),
                attempt => parent.join(format!("{}-{seconds}-{attempt}", self.kept_as)),
            })
            .find(|kept| {
                std::fs::symlink_metadata(kept)
                    .is_err_and(|error| error.kind() == ErrorKind::NotFound)
            })
            .ok_or_else(|| {
                typed_error(
                    "credential_overlay_io",
                    "no free name to keep the provider's copy under",
                )
            })?;
        std::fs::rename(destination, &kept).map_err(|error| {
            typed_error(
                "credential_overlay_io",
                format!("set aside the provider's copy: {error}"),
            )
        })?;
        let _ = sync_parent_directory(destination);
        Ok(SetAsideDirectory {
            path: destination.to_path_buf(),
            kept,
            what: self.what,
        })
    }
}

/// A copy an overlay transaction set aside.
#[cfg(unix)]
pub(crate) struct SetAsideDirectory {
    path: PathBuf,
    kept: PathBuf,
    what: SetAside,
}

#[cfg(unix)]
impl SetAsideDirectory {
    /// Whether what moved is the directory inspected as `original`: a
    /// process outside the profile lock could have put another in its place.
    pub(crate) fn moved(&self, original: FileGeneration) -> bool {
        std::fs::symlink_metadata(&self.kept)
            .is_ok_and(|kept| FileGeneration::from(&kept).identity() == original.identity())
    }

    /// Move it back where it was, unless something took that place.
    pub(crate) fn put_back(&self) -> bool {
        let put_back = std::fs::symlink_metadata(&self.path)
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
            && std::fs::rename(&self.kept, &self.path).is_ok();
        if put_back {
            let _ = sync_parent_directory(&self.path);
        }
        put_back
    }

    /// Undo the move for an overlay that did not commit. A copy that can't
    /// go back stays set aside, and is reported as one.
    pub(crate) fn restore(&self) {
        if !self.put_back() {
            self.report();
        }
    }

    /// Once the overlay that set it aside committed.
    pub(crate) fn report(&self) {
        report(self.what);
    }
}

static REPORTER: OnceLock<fn(SetAside)> = OnceLock::new();

/// From now on what is set aside in this process goes to `reporter` and is
/// not printed. The first one stays.
pub fn report_to(reporter: fn(SetAside)) {
    let _ = REPORTER.set(reporter);
}

#[cfg(unix)]
#[allow(clippy::print_stderr)]
pub(super) fn report(what: SetAside) {
    #[cfg(all(test, unix))]
    REPORTED.with_borrow_mut(|reported| reported.push(what));
    match REPORTER.get() {
        Some(reporter) => reporter(what),
        None => eprintln!("{}", what.words()),
    }
}

#[cfg(all(test, unix))]
thread_local! {
    static REPORTED: std::cell::RefCell<Vec<SetAside>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What this test's thread set aside since it last asked.
#[cfg(all(test, unix))]
pub(crate) fn take_reported() -> Vec<SetAside> {
    REPORTED.take()
}

#[cfg(all(test, unix))]
#[path = "regenerated_copy_tests.rs"]
mod tests;
