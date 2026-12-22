use std::fs;
use std::path::{Path, PathBuf};

const MAX_POINTER_BYTES: u64 = 16 * 1024;

/// The main folder of the repository `checkout` is a linked worktree of, or
/// the repository's own folder when it is bare. None for any other folder.
///
/// A folder can hold any `.git` file, so its word alone proves nothing. The
/// repository's own record of the worktree has to name this folder back. No
/// Git runs, and no configuration in the folder is read.
#[must_use]
pub fn linked_worktree_repository(checkout: &Path) -> Option<PathBuf> {
    let checkout = dunce::canonicalize(checkout).ok()?;
    let marker = checkout.join(".git");
    let record = pointed(&checkout, read_pointer(&marker)?.strip_prefix("gitdir: ")?)?;
    let worktrees = record.parent()?;
    let common = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees"
        || pointed(&record, &read_pointer(&record.join("commondir"))?)? != common
        || pointed(&record, &read_pointer(&record.join("gitdir"))?)? != marker
    {
        return None;
    }
    if common.file_name()? == ".git" {
        common.parent().map(Path::to_path_buf)
    } else {
        Some(common.to_path_buf())
    }
}

/// The one line of a Git pointer file; a link or another kind of file is none.
fn read_pointer(path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_POINTER_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(&text);
    (!line.is_empty() && !line.contains(['\n', '\r'])).then(|| line.to_string())
}

fn pointed(folder: &Path, pointer: &str) -> Option<PathBuf> {
    dunce::canonicalize(folder.join(pointer)).ok()
}
