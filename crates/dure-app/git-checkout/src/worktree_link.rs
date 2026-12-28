use std::fs;
use std::path::{Path, PathBuf};

const MAX_POINTER_BYTES: u64 = 16 * 1024;

/// Resolves a standard linked worktree's bidirectional `.git` / `gitdir` /
/// `commondir` pointers without running Git: returns `(canonical_checkout,
/// canonical_git_dir, canonical_common_dir)`.
pub(crate) fn linked_worktree_pointers(checkout: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let checkout = dunce::canonicalize(checkout).ok()?;
    let marker = checkout.join(".git");
    let record = pointed(&checkout, read_pointer(&marker)?.strip_prefix("gitdir: ")?)?;
    let worktrees = record.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    let common = pointed(&record, &read_pointer(&record.join("commondir"))?)?;
    if worktrees.parent()? != common
        || pointed(&record, &read_pointer(&record.join("gitdir"))?)? != marker
    {
        return None;
    }
    Some((checkout, record, common))
}

/// The main folder of the repository `checkout` is a linked worktree of. None
/// for any other folder, and for a worktree of a bare repository, which has no
/// main folder.
///
/// A folder can hold any `.git` file, so its word alone proves nothing. The
/// repository's own record of the worktree has to name this folder back. No
/// Git runs, and no configuration in the folder is read.
#[must_use]
pub fn linked_worktree_repository(checkout: &Path) -> Option<PathBuf> {
    let (_, _, common) = linked_worktree_pointers(checkout)?;
    if common.file_name()? != ".git" {
        return None;
    }
    common.parent().map(Path::to_path_buf)
}

/// That main folder, where it is sure to be the repository's checkout:
/// `project` lies in it, its own `.git` is the repository itself, and it has
/// the index every checkout has.
///
/// `linked_worktree_repository` names the folder that holds the repository.
/// Nothing in there says when the files are elsewhere, as after
/// `git init --separate-git-dir`: only the `.git` file beside them does.
#[must_use]
pub fn main_checkout_of_worktree(worktree: &Path, project: &Path) -> Option<PathBuf> {
    let main = linked_worktree_repository(worktree)?;
    let kind = |path: PathBuf| fs::symlink_metadata(path).ok().map(|it| it.file_type());
    let project = dunce::canonicalize(project).ok()?;
    let checkout = project
        .ancestors()
        .find(|folder| kind(folder.join(".git")).is_some())?;
    (checkout == main
        && kind(main.join(".git")).is_some_and(|it| it.is_dir())
        && kind(main.join(".git/index")).is_some_and(|it| it.is_file()))
    .then_some(main)
}

/// The folder to trust when the person chose `folder` as a project: that folder
/// itself, or the main folder of the repository it is a worktree of. Only the
/// repository's own record says so; what Git reports there follows files in the
/// folder.
///
/// None for the home folder and those above it. Claude trusts what lies below a
/// trusted plain folder, so one choice would cover almost everything.
pub fn project_folder_to_trust(home: &Path, folder: &Path) -> Result<Option<PathBuf>, String> {
    let resolve = |path: &Path| {
        dunce::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let folder = resolve(folder)?;
    let folder = linked_worktree_repository(&folder).unwrap_or(folder);
    Ok((!resolve(home)?.starts_with(&folder)).then_some(folder))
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
