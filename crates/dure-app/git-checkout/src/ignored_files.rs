//! Classifies Git-ignored files in a checkout before plain removal (#4806).

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path};

use serde::Serialize;
use sha2::{Digest, Sha256};

pub(super) const CACHEDIR_TAG_FILE: &str = "CACHEDIR.TAG";
pub(super) const CACHEDIR_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Kept ignored paths named directly before summarizing the rest
/// ("keeps `.env`, `output/` and 2 more").
pub(super) const MAX_NAMED_IGNORED_ENTRIES: usize = 2;

/// Short list in one place of ignored directory names that can be rebuilt or
/// reinstalled. Any other directory needs a valid `CACHEDIR.TAG`; when in
/// doubt, it counts as the person's.
const REGENERABLE_DIRECTORIES: &[&str] = &[
    "node_modules",
    "__pycache__",
    "target",
    "dist",
    "dist-ssr",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".vite",
    ".parcel-cache",
    ".cache",
    ".gradle",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".venv",
];

const REGENERABLE_FILES: &[&str] = &[".DS_Store", "Thumbs.db"];

/// Non-regenerable Git-ignored entries that keep a worktree from plain removal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutIgnoredFiles {
    pub entries: Vec<String>,
    pub more: u32,
    /// SHA-256 hex digest binding the checkout's instance token to every kept
    /// ignored entry in sorted order. Opt-in removal accepts a worktree only
    /// while its current digest matches.
    pub digest: String,
}

impl GitCheckoutIgnoredFiles {
    /// Builds a summary and deterministic digest bound to `instance_token`
    /// from all kept ignored paths.
    pub(super) fn from_raw_entries(
        instance_token: &str,
        mut raw_entries: Vec<Vec<u8>>,
    ) -> Option<Self> {
        if raw_entries.is_empty() {
            return None;
        }
        raw_entries.sort();
        let mut hasher = Sha256::new();
        hasher.update(instance_token.as_bytes());
        hasher.update([0]);
        for raw in &raw_entries {
            hasher.update(raw);
            hasher.update([0]);
        }
        let digest = format!("{:x}", hasher.finalize());
        let mut entries = Vec::with_capacity(MAX_NAMED_IGNORED_ENTRIES.min(raw_entries.len()));
        let mut more = 0_u32;
        for raw in raw_entries {
            if entries.len() < MAX_NAMED_IGNORED_ENTRIES {
                entries.push(String::from_utf8_lossy(&raw).into_owned());
            } else {
                more = more.saturating_add(1);
            }
        }
        Some(Self {
            entries,
            more,
            digest,
        })
    }

    pub fn describe(&self) -> String {
        if self.entries.is_empty() {
            return "ignored files".to_owned();
        }
        let listed = self.entries.join(", ");
        if self.more == 0 {
            listed
        } else {
            format!("{listed} and {} more", self.more)
        }
    }
}

pub(super) fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

pub(super) fn has_valid_cachedir_tag(directory: &Path) -> bool {
    let tag_path = directory.join(CACHEDIR_TAG_FILE);
    let Ok(metadata) = fs::symlink_metadata(&tag_path) else {
        return false;
    };
    if !metadata.file_type().is_file() {
        return false;
    }
    let Ok(mut file) = open_no_follow(&tag_path) else {
        return false;
    };
    let mut buffer = [0_u8; 43];
    file.read_exact(&mut buffer).is_ok() && buffer == CACHEDIR_TAG_SIGNATURE
}

#[cfg(unix)]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

/// True only when an ignored entry from `git status --ignored=matching -z` is
/// a real regenerable directory on the short list (as the ignored directory
/// itself, never merely a tracked ancestor folder that happens to share a name),
/// lies inside a real directory carrying a valid `CACHEDIR.TAG`, or is an OS
/// file-browser metadata file.
pub(super) fn is_regenerable_ignored_entry(checkout: &Path, entry: &str) -> bool {
    let is_dir_entry = entry.ends_with('/');
    let trimmed = entry.trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let mut components = Path::new(trimmed).components().peekable();
    let mut current = checkout.to_path_buf();
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return false;
        };
        current.push(part);
        let last = components.peek().is_none();
        let name = part.to_str();
        if !last || is_dir_entry {
            if is_real_directory(&current)
                && (has_valid_cachedir_tag(&current)
                    || (last
                        && is_dir_entry
                        && name.is_some_and(|name| REGENERABLE_DIRECTORIES.contains(&name))))
            {
                return true;
            }
        } else if name.is_some_and(|name| REGENERABLE_FILES.contains(&name))
            && fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_file())
        {
            return true;
        }
    }
    false
}
