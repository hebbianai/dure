//! The account- and project-dependent settings of a Claude launch.
//!
//! A launch's one flag-settings document ([`crate::claude_settings`]) is
//! composed before the account it runs as is known. Once the account's launch
//! environment and the working directory are, this step sets the settings that
//! depend on them: the per-project memory directory of a Dure account
//! ([`crate::claude_memory`]) and the account's stored permission mode
//! ([`dure_provider_adapter::claude_permission_mode`]).

use super::claude_memory::{self, MemoryUpdate};
use super::{claude_permission_mode, claude_settings};
use dure_provider_adapter::claude_permission_mode::{declare, declares};
use hmux_runtime_contract::ProviderStateEnvironment;
use serde_json::{Map, Value};
use std::path::Path;

/// Read one `--settings` value, refusing a changed document this step
/// published in an account profile.
pub(crate) fn read_argument(value: &str) -> Result<Map<String, Value>, String> {
    if claude_memory::generated_settings_path(value) {
        claude_settings::read_published(Path::new(value))
    } else {
        claude_settings::read(value)
    }
}

/// A document Dure composed, whose permission mode this step owns. Any other
/// `--settings` value is an explicit choice with the authority of user
/// settings. Managed launches pass only Dure's own settings, so an explicit
/// mode that memory has since composed into an account profile reads as
/// Dure's on resume and follows the account.
fn composed(value: &str) -> bool {
    claude_memory::generated_settings_path(value) || claude_settings::is_composition(value)
}

/// Compose the account- and project-dependent settings into the launch's one
/// `--settings` value. One value avoids last-flag-wins loss of the managed
/// lifecycle hooks.
pub fn prepare_arguments(
    home: Option<&Path>,
    environment: &ProviderStateEnvironment,
    cwd: &Path,
    arguments: &[String],
) -> Result<Vec<String>, String> {
    let config = environment.values().get("CLAUDE_CONFIG_DIR").map(Path::new);
    let memory = claude_memory::update(home, config, cwd, arguments)?;
    // Claude's own config directory when the account names none.
    let provider_default = home.map(|home| home.join(".claude"));
    let mode = config
        .or(provider_default.as_deref())
        .and_then(|config| claude_permission_mode::offered(config, cwd));
    match compose(arguments, &memory, mode.as_deref()) {
        Ok(composed) => Ok(composed.unwrap_or_else(|| arguments.to_vec())),
        // The mode only closes an offer; it never stops a launch.
        Err(_) if matches!(memory, MemoryUpdate::Unchanged) => Ok(arguments.to_vec()),
        Err(error) => Err(error),
    }
}

/// The launch's arguments with the composed document, or `None` when the
/// document they name already holds these settings.
fn compose(
    arguments: &[String],
    memory: &MemoryUpdate,
    mode: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    let indices: Vec<_> = arguments
        .iter()
        .enumerate()
        .filter_map(|(i, value)| (value == "--settings").then_some(i))
        .collect();
    if indices.len() > 1 || arguments.iter().any(|arg| arg.starts_with("--settings=")) {
        return Err(claude_settings::error("ambiguous Claude launch settings"));
    }
    let value = indices
        .first()
        .map(|index| {
            arguments
                .get(index + 1)
                .ok_or_else(|| claude_settings::error("missing Claude settings"))
        })
        .transpose()?;
    let mut document = value
        .map(|value| read_argument(value))
        .transpose()?
        .unwrap_or_default();
    let read = document.clone();
    memory.apply(&mut document);
    if value.is_some_and(|value| composed(value)) || !declares(&document) {
        declare(&mut document, mode);
    }
    // Keep settings contents out of argv and durable command recipes.
    let published = match (memory.profile(), value) {
        (Some(profile), _) => claude_memory::publish_settings(profile, &document)?,
        (None, _) if document == read => return Ok(None),
        (None, Some(value)) => claude_settings::publish_beside(value, &document)?,
        // Without Dure's settings there is nothing to compose beside.
        (None, None) => return Ok(None),
    };
    let mut arguments = arguments.to_vec();
    match indices.first() {
        Some(index) => arguments[index + 1] = published,
        None => arguments
            .splice(0..0, ["--settings".into(), published])
            .for_each(drop),
    }
    Ok(Some(arguments))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// A home with Dure's root, the provider-default Claude config directory, a
    /// Dure account profile and a project.
    struct Fixture {
        _root: tempfile::TempDir,
        home: PathBuf,
        account: PathBuf,
        cwd: PathBuf,
        managed: String,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let home = dunce::canonicalize(root.path()).unwrap();
            let account = home.join(".dure/accounts/claude-work");
            let cwd = home.join("project");
            for directory in [&account, &cwd, &home.join(".claude"), &home.join("control")] {
                fs::create_dir_all(directory).unwrap();
            }
            let managed = home.join("control/managed-claude-settings.json");
            fs::write(&managed, br#"{"hooks":{"Stop":[{"hooks":[]}]}}"#).unwrap();
            #[cfg(unix)]
            fs::set_permissions(&managed, fs::Permissions::from_mode(0o600)).unwrap();
            Self {
                _root: root,
                home,
                account,
                cwd,
                managed: managed.to_string_lossy().into_owned(),
            }
        }

        fn store(&self, config: &Path, mode: &str) {
            let settings = json!({ "theme": "dark", "permissions": { "defaultMode": mode } });
            fs::write(config.join("settings.json"), settings.to_string()).unwrap();
        }

        fn provider_default(&self) -> ProviderStateEnvironment {
            ProviderStateEnvironment::from_mutations(
                BTreeMap::new(),
                BTreeSet::from(["CLAUDE_CONFIG_DIR".into()]),
            )
            .unwrap()
        }

        fn account_environment(&self) -> ProviderStateEnvironment {
            ProviderStateEnvironment::new(BTreeMap::from([(
                "CLAUDE_CONFIG_DIR".into(),
                self.account.to_string_lossy().into_owned(),
            )]))
            .unwrap()
        }

        fn prepare(
            &self,
            environment: &ProviderStateEnvironment,
            arguments: &[String],
        ) -> Vec<String> {
            prepare_arguments(Some(&self.home), environment, &self.cwd, arguments).unwrap()
        }

        fn launch(&self) -> Vec<String> {
            vec![
                "--settings".into(),
                self.managed.clone(),
                "--permission-mode".into(),
                "plan".into(),
            ]
        }
    }

    fn document(arguments: &[String]) -> Value {
        Value::Object(read_argument(&arguments[1]).unwrap())
    }

    #[test]
    fn every_launch_mode_declares_the_stored_mode_beside_dure_hooks() {
        let f = Fixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        let user_settings = fs::read(f.home.join(".claude/settings.json")).unwrap();
        // Dure's default, auto-edit, plan and skip-permissions launches.
        for flags in [
            &[][..],
            &["--permission-mode", "acceptEdits"],
            &["--permission-mode", "plan"],
            &["--dangerously-skip-permissions"],
        ] {
            let launch: Vec<String> = ["--settings", f.managed.as_str()]
                .iter()
                .chain(flags)
                .map(|argument| argument.to_string())
                .collect();
            let prepared = f.prepare(&f.provider_default(), &launch);
            assert_eq!(
                document(&prepared),
                json!({
                    "hooks": { "Stop": [{ "hooks": [] }] },
                    "permissions": { "defaultMode": "acceptEdits" },
                }),
                "{flags:?}"
            );
            assert_eq!(
                Path::new(&prepared[1]).parent().unwrap(),
                f.home.join("control/claude-launch-settings")
            );
            dure_private_files::assert_owner_regular_file(Path::new(&prepared[1])).unwrap();
            #[cfg(unix)]
            assert_eq!(
                fs::metadata(&prepared[1]).unwrap().permissions().mode() & 0o777,
                0o600
            );
            // The launch's own flag still selects the session's mode.
            assert_eq!(&prepared[2..], flags);
            // The same launch reuses the same immutable composition.
            assert_eq!(f.prepare(&f.provider_default(), &launch), prepared);
        }
        // The account's own settings stay as they are.
        assert_eq!(
            fs::read(f.home.join(".claude/settings.json")).unwrap(),
            user_settings
        );
    }

    #[test]
    fn a_dure_account_declares_its_own_stored_mode_with_its_memory() {
        let f = Fixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        f.store(&f.account, "plan");
        let prepared = f.prepare(&f.account_environment(), &f.launch());
        let settings = document(&prepared);
        assert!(Path::new(&prepared[1]).starts_with(&f.account));
        assert_eq!(settings["permissions"]["defaultMode"], "plan");
        assert!(settings["autoMemoryDirectory"].is_string());
        assert_eq!(settings["hooks"]["Stop"], json!([{ "hooks": [] }]));
    }

    #[test]
    fn launches_without_an_offer_keep_their_arguments() {
        let f = Fixture::new();
        assert_eq!(f.prepare(&f.provider_default(), &f.launch()), f.launch());
        f.store(&f.home.join(".claude"), "auto");
        assert_eq!(f.prepare(&f.provider_default(), &f.launch()), f.launch());
        f.store(&f.home.join(".claude"), "acceptEdits");
        fs::create_dir(f.cwd.join(".claude")).unwrap();
        fs::write(
            f.cwd.join(".claude/settings.local.json"),
            r#"{"permissions":{"defaultMode":"plan"}}"#,
        )
        .unwrap();
        assert_eq!(f.prepare(&f.provider_default(), &f.launch()), f.launch());
    }

    #[test]
    fn a_resumed_composition_follows_the_account_and_explicit_settings_keep_theirs() {
        let f = Fixture::new();
        let config = f.home.join(".claude");
        f.store(&config, "acceptEdits");
        let launched = f.prepare(&f.provider_default(), &f.launch());

        f.store(&config, "dontAsk");
        let resumed = f.prepare(&f.provider_default(), &launched);
        assert_eq!(document(&resumed)["permissions"]["defaultMode"], "dontAsk");

        f.store(&config, "auto");
        let resumed = f.prepare(&f.provider_default(), &launched);
        assert_eq!(
            document(&resumed),
            json!({ "hooks": { "Stop": [{ "hooks": [] }] } })
        );

        let explicit = f.home.join("my-settings.json");
        fs::write(&explicit, r#"{"permissions":{"defaultMode":"plan"}}"#).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&explicit, fs::Permissions::from_mode(0o600)).unwrap();
        f.store(&config, "acceptEdits");
        let arguments = vec!["--settings".into(), explicit.to_string_lossy().into_owned()];
        assert_eq!(f.prepare(&f.provider_default(), &arguments), arguments);
    }

    #[test]
    fn a_main_checkout_local_mode_keeps_its_precedence_in_a_linked_worktree() {
        let f = Fixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        let main = f.home.join("repository");
        let linked = f.home.join("repository-linked");
        crate::claude_permission_mode::tests::linked_worktree(&main, &linked);
        fs::create_dir(main.join(".claude")).unwrap();
        fs::write(
            main.join(".claude/settings.local.json"),
            r#"{"permissions":{"defaultMode":"plan"}}"#,
        )
        .unwrap();
        for environment in [f.provider_default(), f.account_environment()] {
            let prepared =
                prepare_arguments(Some(&f.home), &environment, &linked, &f.launch()).unwrap();
            assert!(!document(&prepared)["permissions"].is_object());
        }
        assert_eq!(
            prepare_arguments(Some(&f.home), &f.provider_default(), &linked, &f.launch()).unwrap(),
            f.launch()
        );
    }

    #[test]
    fn the_mode_never_stops_a_launch() {
        let f = Fixture::new();
        f.store(&f.home.join(".claude"), "acceptEdits");
        for arguments in [
            vec!["--settings".into(), "/missing/settings.json".into()],
            vec!["--settings=/managed.json".into()],
            vec!["--settings".into(), r#"{"hooks":{}}"#.into()],
            // Without Dure's settings there is nothing to compose beside.
            vec!["--resume".into(), "conversation".into()],
        ] {
            assert_eq!(f.prepare(&f.provider_default(), &arguments), arguments);
        }
        // Without a home the provider-default account's settings are unknown.
        assert_eq!(
            prepare_arguments(None, &f.provider_default(), &f.cwd, &f.launch()).unwrap(),
            f.launch()
        );
        assert!(prepare_arguments(None, &f.account_environment(), &f.cwd, &f.launch()).is_err());
    }
}
