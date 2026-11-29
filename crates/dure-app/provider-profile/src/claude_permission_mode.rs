//! The account's stored permission mode, declared again in Dure's flag settings.
//!
//! Claude Code 2.1.332 offers once, when a session is idle, to make auto mode
//! the account's default permission mode. It makes the offer when the account's
//! user settings store a `permissions.defaultMode` other than `auto` and no
//! project, local, flag or policy settings set one. Yes has focus, so a lone
//! Enter written by automation rewrites the account's settings for every later
//! session. Repeating the stored mode in the launch's flag settings closes the
//! offer and changes nothing else: without a project or local mode the merged
//! settings already resolve to the stored one, and launch flags such as
//! `--permission-mode` outrank every settings layer. The launch's own mode
//! would not be neutral: with no stored mode an unflagged launch starts in auto
//! when auto is available, and `default` in the flag settings turns that off.

use crate::claude_settings::{self, ProjectRoots};
use serde_json::{Map, Value};
use std::path::Path;

/// The stored modes Claude 2.1.332 accepts (`manual` is its alias for
/// `default`), less `auto`, which makes no offer. Other values are never
/// copied: an invalid flag-settings document would also lose Dure's hooks.
const OFFERED_MODES: &[&str] = &[
    "acceptEdits",
    "bypassPermissions",
    "default",
    "dontAsk",
    "manual",
    "plan",
];

fn default_mode(document: &Map<String, Value>) -> Option<&str> {
    document
        .get("permissions")?
        .get("defaultMode")?
        .as_str()
        .filter(|mode| !mode.is_empty())
}

/// The mode a launch in `cwd` declares for the account whose Claude config
/// directory is `config`, or `None` when Claude would make no offer or Dure
/// cannot tell. A project or local mode already closes the offer, and the flag
/// layer would override it, so a launch that has one, or a settings layer Dure
/// cannot read, declares none.
pub(crate) fn offered(config: &Path, cwd: &Path) -> Option<String> {
    for layer in ProjectRoots::locate(cwd).ok()?.settings_layers() {
        if claude_settings::read_layer(&layer)
            .ok()?
            .is_some_and(|document| declares(&document))
        {
            return None;
        }
    }
    let user = claude_settings::read_layer(&config.join("settings.json")).ok()??;
    default_mode(&user)
        .filter(|mode| OFFERED_MODES.contains(mode))
        .map(str::to_owned)
}

pub(crate) fn declares(document: &Map<String, Value>) -> bool {
    default_mode(document).is_some()
}

/// Declare `mode` in `document`, or remove the declaration, keeping every
/// other permission setting.
pub(crate) fn declare(document: &mut Map<String, Value>, mode: Option<&str>) {
    match mode {
        Some(mode) => {
            let permissions = document
                .entry("permissions")
                .or_insert_with(|| Value::Object(Map::new()));
            if !permissions.is_object() {
                *permissions = Value::Object(Map::new());
            }
            if let Value::Object(permissions) = permissions {
                permissions.insert("defaultMode".into(), mode.into());
            }
        }
        None => {
            if let Some(Value::Object(permissions)) = document.get_mut("permissions") {
                permissions.remove("defaultMode");
                if permissions.is_empty() {
                    document.remove("permissions");
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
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
    fn every_stored_mode_that_prompts_the_offer_is_declared() {
        for stored in OFFERED_MODES {
            assert_eq!(
                Fixture::new().user(mode(stored)).offered().as_deref(),
                Some(*stored)
            );
        }
    }

    #[test]
    fn no_offer_or_an_unreadable_account_means_no_declaration() {
        let f = Fixture::new();
        assert_eq!(f.offered(), None, "no user settings");
        for settings in [
            json!({}),
            json!({ "permissions": { "allow": [] } }),
            mode("auto"),
            mode(""),
            mode("a-future-mode"),
            json!({ "permissions": { "defaultMode": 1 } }),
        ] {
            assert_eq!(f.user(settings.clone()).offered(), None, "{settings}");
        }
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
        // A FIFO is refused at once instead of waiting for a writer.
        let fifo = std::ffi::CString::new(local.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(f.offered(), None, "FIFO local settings");
        fs::remove_file(&local).unwrap();
        let oversized = fs::File::create(&local).unwrap();
        oversized.set_len(16 * 1024 * 1024 + 1).unwrap();
        assert_eq!(f.offered(), None, "oversized local settings");
        fs::remove_file(&local).unwrap();
        assert_eq!(f.offered().as_deref(), Some("acceptEdits"));
    }

    #[test]
    fn linked_user_settings_are_read_like_claude_reads_them() {
        let f = Fixture::new();
        let shared = f.config.parent().unwrap().join("dotfiles-settings.json");
        fs::write(&shared, mode("plan").to_string()).unwrap();
        std::os::unix::fs::symlink(&shared, f.config.join("settings.json")).unwrap();
        assert_eq!(f.offered().as_deref(), Some("plan"));
    }

    #[test]
    fn declaring_keeps_every_other_permission_setting() {
        let mut document = json!({
            "hooks": { "Stop": [] },
            "permissions": { "allow": ["Bash(ls)"] },
        })
        .as_object()
        .cloned()
        .unwrap();
        assert!(!declares(&document));
        declare(&mut document, Some("acceptEdits"));
        assert!(declares(&document));
        assert_eq!(
            Value::Object(document.clone()),
            json!({
                "hooks": { "Stop": [] },
                "permissions": { "allow": ["Bash(ls)"], "defaultMode": "acceptEdits" },
            })
        );
        declare(&mut document, None);
        assert_eq!(
            Value::Object(document.clone()),
            json!({ "hooks": { "Stop": [] }, "permissions": { "allow": ["Bash(ls)"] } })
        );

        let mut hooks_only = json!({ "hooks": {} }).as_object().cloned().unwrap();
        declare(&mut hooks_only, Some("default"));
        declare(&mut hooks_only, None);
        assert_eq!(Value::Object(hooks_only), json!({ "hooks": {} }));
    }
}
