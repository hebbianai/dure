//! A real repository whose linked worktrees the checkout authority created,
//! for tests that classify or measure them.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use dure_app_protocol::OperationIdV1;
use tempfile::TempDir;

use crate::tests::git;
use crate::{
    capture_git_checkout_registration, prepare_git_checkout_creation,
    release_git_checkout_registration,
};

pub(crate) fn operation(value: &str) -> OperationIdV1 {
    OperationIdV1::new(value).unwrap()
}

pub(crate) struct Repository {
    _temporary: TempDir,
    pub(crate) root: PathBuf,
}

impl Repository {
    pub(crate) fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temporary.path())
            .unwrap()
            .join("repository");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Reclaim Test"]);
        git(&root, &["config", "user.email", "reclaim@example.invalid"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        fs::write(root.join("tracked.txt"), "base\n").unwrap();
        git(&root, &["add", "tracked.txt"]);
        git(&root, &["commit", "-m", "base"]);
        fs::create_dir(root.join(".worktrees")).unwrap();
        // As Dure does: nested checkouts never show in Git status.
        crate::exclude_worktree_directory(&root, &root.join(".worktrees")).unwrap();
        Self {
            _temporary: temporary,
            root,
        }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.root.join(".worktrees").join(name)
    }

    /// A checkout the authority created whose Run still holds its claim.
    pub(crate) fn running_checkout(&self, name: &str) -> PathBuf {
        self.running_checkout_at(self.path(name), name)
    }

    /// The same at `target`, on branch `name`.
    pub(crate) fn running_checkout_at(&self, target: PathBuf, name: &str) -> PathBuf {
        let creation = prepare_git_checkout_creation(
            &self.root,
            &target,
            &operation(&format!("spawn-{name}")),
            &["HEAD"],
        )
        .unwrap()
        .expect("a fresh path admits creation")
        .admit()
        .unwrap();
        git(
            &self.root,
            &[
                "worktree",
                "add",
                "-b",
                name,
                target.to_str().unwrap(),
                "HEAD",
            ],
        );
        creation.activate().unwrap();
        target
    }

    /// A checkout the authority created whose Run released it on finishing.
    pub(crate) fn finished_checkout(&self, name: &str) -> PathBuf {
        let target = self.running_checkout(name);
        release_git_checkout_registration(
            &capture_git_checkout_registration(&target).unwrap().unwrap(),
            &operation(&format!("spawn-{name}")),
            &operation(&format!("release-{name}")),
        )
        .unwrap();
        target
    }

    pub(crate) fn has_branch(&self, name: &str) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ])
            .output()
            .unwrap()
            .status
            .success()
    }
}
