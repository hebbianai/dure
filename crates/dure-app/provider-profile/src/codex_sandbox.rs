//! Whether Codex's own settings run its commands in a sandbox, when a launch
//! says nothing about it.

use std::path::Path;

const OFF: &str = "danger-full-access";

/// Whether Codex sandboxes its commands on the login in `login_home`, for a
/// project in `project_root`. `None` when these files don't settle it:
///
/// - A project's own settings count only once Codex trusts the project, so any
///   that name a sandbox leave it open.
/// - A launch on an account writes its settings again from `person_home`
///   first, so the two have to agree.
pub fn codex_sandboxed_by_settings(
    login_home: &Path,
    person_home: &Path,
    project_root: &Path,
) -> Option<bool> {
    let project = settings(&project_root.join(".codex"));
    if ["sandbox_mode", "default_permissions", "profile"]
        .iter()
        .any(|name| project.contains_key(*name))
    {
        return None;
    }
    let sandboxed = !disables_sandbox(&settings(login_home));
    (sandboxed != disables_sandbox(&settings(person_home))).then_some(sandboxed)
}

/// The settings in `directory`; none from a file that can't be read.
fn settings(directory: &Path) -> toml::Table {
    std::fs::read_to_string(directory.join("config.toml"))
        .ok()
        .and_then(|content| toml::from_str(&content).ok())
        .unwrap_or_default()
}

/// Where Codex with these settings in `home` sends its requests, when they
/// name another address than its own (#4529).
#[must_use]
pub fn codex_base_url(home: &Path) -> Option<String> {
    let settings = settings(home);
    let provider = active_profile(&settings)
        .and_then(|profile| profile.get("model_provider"))
        .or_else(|| settings.get("model_provider"))
        .and_then(toml::Value::as_str)
        .and_then(|name| settings.get("model_providers")?.get(name)?.get("base_url"));
    let address = provider.or_else(|| settings.get("openai_base_url"))?;
    address
        .as_str()
        .filter(|address| !address.trim().is_empty())
        .map(str::to_owned)
}

fn active_profile(settings: &toml::Table) -> Option<&toml::Table> {
    let name = settings.get("profile")?.as_str()?;
    settings.get("profiles")?.get(name)?.as_table()
}

/// The active profile's mode counts before the file's own.
fn disables_sandbox(settings: &toml::Table) -> bool {
    let mode = |table: &toml::Table| Some(table.get("sandbox_mode")?.as_str()? == OFF);
    active_profile(settings)
        .and_then(mode)
        .or_else(|| mode(settings))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISABLED: &str = "sandbox_mode = 'danger-full-access'";

    #[test]
    fn the_chosen_provider_names_where_requests_go() {
        let mine = "[model_providers.mine]\nbase_url = 'https://mine.test/v1'";
        for (content, expected) in [
            (String::new(), None),
            (mine.to_owned(), None),
            (
                format!("model_provider = 'mine'\n{mine}"),
                Some("https://mine.test/v1"),
            ),
            (
                format!("profile = 'work'\n{mine}\n[profiles.work]\nmodel_provider = 'mine'"),
                Some("https://mine.test/v1"),
            ),
            (
                "openai_base_url = 'https://other.test'".to_owned(),
                Some("https://other.test"),
            ),
            ("openai_base_url = ''".to_owned(), None),
        ] {
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("config.toml"), &content).unwrap();
            assert_eq!(
                codex_base_url(home.path()).as_deref(),
                expected,
                "{content}"
            );
        }
    }

    #[test]
    fn the_active_profile_decides_before_the_file() {
        for (content, disabled) in [
            ("", false),
            ("sandbox_mode = 'read-only'", false),
            (DISABLED, true),
            ("[profiles.a]\nsandbox_mode = 'danger-full-access'", false),
            (
                "profile = 'a'\n[profiles.a]\nsandbox_mode = 'danger-full-access'",
                true,
            ),
            (
                "profile = 'a'\nsandbox_mode = 'danger-full-access'\n[profiles.a]\nmodel = 'm'",
                true,
            ),
            (
                "profile = 'a'\nsandbox_mode = 'danger-full-access'\n[profiles.a]\nsandbox_mode = 'read-only'",
                false,
            ),
        ] {
            assert_eq!(
                disables_sandbox(&toml::from_str(content).unwrap()),
                disabled,
                "{content}"
            );
        }
    }

    #[test]
    fn settings_that_do_not_settle_it_give_no_answer() {
        for (login, person, project, sandboxed) in [
            (None, None, None, Some(true)),
            (Some("not toml"), None, None, Some(true)),
            (Some(DISABLED), Some(DISABLED), None, Some(false)),
            (Some(DISABLED), None, None, None),
            (None, Some(DISABLED), None, None),
            (None, None, Some(DISABLED), None),
            (None, None, Some("model = 'm'"), Some(true)),
        ] {
            let root = tempfile::tempdir().unwrap();
            let folder = |name: &str, content: Option<&str>| {
                let folder = root.path().join(name);
                std::fs::create_dir_all(&folder).unwrap();
                if let Some(content) = content {
                    std::fs::write(folder.join("config.toml"), content).unwrap();
                }
                folder
            };
            folder("project/.codex", project);
            assert_eq!(
                codex_sandboxed_by_settings(
                    &folder("login", login),
                    &folder("person", person),
                    &root.path().join("project"),
                ),
                sandboxed,
                "{login:?} {person:?} {project:?}"
            );
        }
    }
}
