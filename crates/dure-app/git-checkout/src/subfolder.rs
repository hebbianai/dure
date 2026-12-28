//! Same-checkout subfolder checks shared by backend conversation resume and
//! desktop managed-writer ownership.

use std::path::{Path, PathBuf};

/// `folder` in canonical form when it is `root` itself or a subfolder of
/// `root` in the same checkout. A path reached through a symlink is rejected,
/// and any `.git` entry between `folder` and `root` (or one that cannot be
/// ruled out) marks another checkout.
#[must_use]
pub fn same_checkout_directory(root: &Path, folder: &Path) -> Option<PathBuf> {
    let root = dunce::canonicalize(root).ok()?;
    let canonical = dunce::canonicalize(folder).ok()?;
    if canonical != dunce::simplified(folder)
        || !canonical.is_dir()
        || !canonical.starts_with(&root)
    {
        return None;
    }
    canonical
        .ancestors()
        .take_while(|above| *above != root)
        .all(|above| {
            let git = above.join(".git").symlink_metadata();
            git.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
        .then_some(canonical)
}

/// `folder` in canonical form when it is a strict subfolder of `root` in the
/// same checkout.
#[must_use]
pub fn same_checkout_subfolder(root: &Path, folder: &Path) -> Option<PathBuf> {
    let root = dunce::canonicalize(root).ok()?;
    let canonical = same_checkout_directory(&root, folder)?;
    (canonical != root).then_some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn accepts_root_and_same_checkout_subfolder_and_rejects_other_checkouts() {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap().join("repo");
        let app = root.join("packages/app");
        let nested_worktree = root.join(".worktrees/other/packages/app");
        let nested_repo = root.join("vendor/subrepo/src");
        let outside = dunce::canonicalize(temp.path()).unwrap().join("other");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&nested_worktree).unwrap();
        fs::create_dir_all(&nested_repo).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join(".worktrees/other/.git"), "gitdir: elsewhere\n").unwrap();
        fs::create_dir(root.join("vendor/subrepo/.git")).unwrap();

        assert_eq!(same_checkout_directory(&root, &root), Some(root.clone()));
        assert_eq!(same_checkout_subfolder(&root, &root), None);
        assert_eq!(same_checkout_directory(&root, &app), Some(app.clone()));
        assert_eq!(same_checkout_subfolder(&root, &app), Some(app.clone()));

        for rejected in [
            nested_worktree,
            nested_repo,
            outside,
            root.join("packages/missing"),
        ] {
            assert_eq!(
                same_checkout_directory(&root, &rejected),
                None,
                "{}",
                rejected.display()
            );
            assert_eq!(
                same_checkout_subfolder(&root, &rejected),
                None,
                "{}",
                rejected.display()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_pointing_inside_or_outside_the_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap().join("repo");
        let real = root.join("packages/real");
        let outside = dunce::canonicalize(temp.path()).unwrap().join("outside");
        fs::create_dir_all(&real).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let link_inside = root.join("packages/link-inside");
        let link_outside = root.join("packages/link-outside");
        std::os::unix::fs::symlink(&real, &link_inside).unwrap();
        std::os::unix::fs::symlink(&outside, &link_outside).unwrap();

        assert_eq!(same_checkout_directory(&root, &link_inside), None);
        assert_eq!(same_checkout_subfolder(&root, &link_inside), None);
        assert_eq!(same_checkout_directory(&root, &link_outside), None);
        assert_eq!(same_checkout_subfolder(&root, &link_outside), None);
    }
}
