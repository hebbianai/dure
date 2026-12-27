//! The stored permission mode of a launch on this machine: its settings
//! layers read from local files, for the rule every launch applies
//! ([`dure_provider_adapter::claude_permission_mode`]).

use crate::claude_settings::{self, ProjectRoots};
use dure_provider_adapter::claude_permission_mode::{self as rule, USER_SETTINGS_FILE};
use std::path::Path;

/// The mode a launch in `cwd` declares for the account whose Claude config
/// directory is `config`, or `None` when Claude would make no offer or Dure
/// cannot tell.
pub(crate) fn offered(config: &Path, cwd: &Path) -> Option<String> {
    let roots = ProjectRoots::locate(cwd).ok()?;
    rule::offered(
        claude_settings::read_layer(&config.join(USER_SETTINGS_FILE)),
        roots
            .settings_layers()
            .iter()
            .map(|layer| claude_settings::read_layer(layer)),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    struct Fixture {
        _root: tempfile::TempDir,
        config: PathBuf,
        cwd: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let config = root.path().join("config");
            let cwd = root.path().join("project");
            fs::create_dir_all(&config).unwrap();
            fs::create_dir_all(cwd.join(".claude")).unwrap();
            Self {
                _root: root,
                config,
                cwd,
            }
        }

        fn user(&self, settings: Value) -> &Self {
            fs::write(self.config.join("settings.json"), settings.to_string()).unwrap();
            self
        }

        fn offered(&self) -> Option<String> {
            offered(&self.config, &self.cwd)
        }
    }

    fn mode(mode: &str) -> Value {
        json!({ "permissions": { "defaultMode": mode, "allow": ["Bash(ls)"] } })
    }

    pub(crate) fn git(directory: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(arguments)
            .current_dir(directory)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap();
        assert!(status.success(), "git {arguments:?}");
    }

    /// A repository at `main` and a linked worktree of it at `linked`.
    pub(crate) fn linked_worktree(main: &Path, linked: &Path) {
        fs::create_dir_all(main).unwrap();
        git(main, &["init", "--quiet"]);
        fs::write(main.join("README.md"), "# project\n").unwrap();
        git(main, &["add", "README.md"]);
        git(main, &["commit", "--quiet", "-m", "start"]);
        git(
            main,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "linked",
                linked.to_str().unwrap(),
            ],
        );
    }

    #[test]
    fn the_stored_mode_is_read_from_the_account() {
        for stored in ["acceptEdits", "plan"] {
            assert_eq!(
                Fixture::new().user(mode(stored)).offered().as_deref(),
                Some(stored)
            );
        }
    }

    #[test]
    fn no_offer_or_an_unreadable_account_means_no_declaration() {
        let f = Fixture::new();
        assert_eq!(f.offered(), None, "no user settings");
        assert_eq!(f.user(mode("auto")).offered(), None);
        fs::write(f.config.join("settings.json"), "{ not json").unwrap();
        assert_eq!(f.offered(), None, "invalid user settings");
    }

    #[test]
    fn a_project_or_local_mode_keeps_its_precedence() {
        for file in ["settings.json", "settings.local.json"] {
            let f = Fixture::new();
            f.user(mode("acceptEdits"));
            fs::write(f.cwd.join(".claude").join(file), mode("plan").to_string()).unwrap();
            assert_eq!(f.offered(), None, "{file}");
        }
        let f = Fixture::new();
        f.user(mode("acceptEdits"));
        fs::write(
            f.cwd.join(".claude/settings.json"),
            json!({ "permissions": { "allow": [] } }).to_string(),
        )
        .unwrap();
        assert_eq!(f.offered().as_deref(), Some("acceptEdits"));
    }

    #[test]
    fn a_main_checkout_local_mode_keeps_its_precedence_in_a_linked_worktree() {
        let f = Fixture::new();
        f.user(mode("acceptEdits"));
        let main = f.cwd.join("repository");
        let linked = f.cwd.join("repository-linked");
        linked_worktree(&main, &linked);
        assert_eq!(offered(&f.config, &linked).as_deref(), Some("acceptEdits"));
        fs::create_dir(main.join(".claude")).unwrap();
        fs::write(
            main.join(".claude/settings.local.json"),
            mode("plan").to_string(),
        )
        .unwrap();
        assert_eq!(offered(&f.config, &linked), None);
        // The repository's top level, seen from one of its subdirectories.
        let nested = main.join("nested");
        fs::create_dir(&nested).unwrap();
        assert_eq!(offered(&f.config, &nested), None);
    }

    #[test]
    fn a_settings_layer_dure_cannot_read_means_no_declaration() {
        let f = Fixture::new();
        f.user(mode("acceptEdits"));
        let local = f.cwd.join(".claude/settings.local.json");
        fs::write(&local, "{ not json").unwrap();
        assert_eq!(f.offered(), None, "invalid local settings");
        fs::remove_file(&local).unwrap();
        #[cfg(unix)]
        {
            // A FIFO is refused at once instead of waiting for a writer.
            let fifo = std::ffi::CString::new(local.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            assert_eq!(f.offered(), None, "FIFO local settings");
            fs::remove_file(&local).unwrap();
        }
        let oversized = fs::File::create(&local).unwrap();
        oversized.set_len(16 * 1024 * 1024 + 1).unwrap();
        assert_eq!(f.offered(), None, "oversized local settings");
        fs::remove_file(&local).unwrap();
        assert_eq!(f.offered().as_deref(), Some("acceptEdits"));
    }

    #[cfg(unix)]
    #[test]
    fn linked_user_settings_are_read_like_claude_reads_them() {
        let f = Fixture::new();
        let shared = f.config.parent().unwrap().join("dotfiles-settings.json");
        fs::write(&shared, mode("plan").to_string()).unwrap();
        std::os::unix::fs::symlink(&shared, f.config.join("settings.json")).unwrap();
        assert_eq!(f.offered().as_deref(), Some("plan"));
    }
}
