//! A provider's start: whether it reports one, and what its own state says
//! stands in the way while it is silent.
//!
//! Claude Code runs its session-start hook and reports its program status once
//! its prompt is up, new or resumed. Its onboarding, which ends with the
//! sign-in, comes before both and says nothing (2.1.358).

use std::path::Path;

use serde_json::Value;

use crate::claude_config::{self, Document, Environment};

/// Whether the provider `provider_id`, started by this command, reports its
/// own start, so that its silence means something stands in the way.
///
/// Gemini's managed extension reports SessionStart when the launch gives
/// it a hook path. Claude Code receives its hooks through `--settings`,
/// directly or in a shell command. A Chat relay reports for itself. Other
/// providers such as Codex and Antigravity may stay silent until a turn.
#[must_use]
pub fn reports_start(
    provider_id: &str,
    program: &Path,
    arguments: &[String],
    environment: Environment<'_>,
) -> bool {
    if provider_id == "gemini" {
        return ["DURE_GEMINI_HOOK_V2_PATH", "DURE_GEMINI_HOOK_PATH"]
            .into_iter()
            .any(|name| environment(name).is_some_and(|path| !path.is_empty()));
    }
    if !provider_reports_start(provider_id) {
        return false;
    }
    let program = program.to_string_lossy();
    let mut words = std::iter::once(program.as_ref())
        .chain(arguments.iter().map(String::as_str))
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_matches(['\'', '"']));
    words.any(is_claude) && words.any(|word| word == "--settings")
}

/// Whether `provider_id` is one that reports its own start at all.
#[must_use]
pub fn provider_reports_start(provider_id: &str) -> bool {
    matches!(provider_id, "claude" | "gemini")
}

/// Whether the account `provider_id` starts on is known before it runs: the
/// launch names its folder (`launch_sets` a variable), or `program` is the provider
/// itself, and not a shell whose profile may name another.
#[must_use]
pub fn account_is_known(
    provider_id: &str,
    program: &Path,
    launch_sets: impl Fn(&str) -> bool,
) -> bool {
    provider_id == "claude"
        && (launch_sets(claude_config::CONFIG_FOLDER) || is_claude(&program.to_string_lossy()))
}

fn is_claude(word: &str) -> bool {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    name.eq_ignore_ascii_case("claude") || name.eq_ignore_ascii_case("claude.exe")
}

/// What Claude Code takes in place of a sign-in, from its environment.
const CLAUDE_CREDENTIAL_VARIABLES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// Whether the account `provider_id` starts on, chosen by `environment`, was
/// never signed in or was signed out, so its onboarding asks for that first.
/// `owner` is the user its state must belong to, where the platform has one.
/// Only a positive reading counts: a state that cannot be read, or a
/// credential given another way, is not known to lack a sign-in.
///
/// Claude Code records a finished onboarding (`hasCompletedOnboarding`) and the
/// account (`oauthAccount`) in its global config and takes both away on
/// `/logout`. A login that expired leaves them, and Claude then starts and
/// reports its sign-in itself.
#[must_use]
pub fn sign_in_missing(
    provider_id: &str,
    environment: Environment<'_>,
    owner: Option<u32>,
) -> bool {
    if provider_id != "claude"
        || CLAUDE_CREDENTIAL_VARIABLES
            .iter()
            .any(|name| environment(name).is_some_and(|value| !value.is_empty()))
    {
        return false;
    }
    let Some(path) = claude_config::global_config(environment) else {
        return false;
    };
    match claude_config::read(&path, owner) {
        Document::Read(config) => {
            config.get("hasCompletedOnboarding") != Some(&Value::Bool(true))
                && ["oauthAccount", "primaryApiKey"]
                    .iter()
                    .all(|key| config.get(*key).is_none_or(Value::is_null))
        }
        Document::Absent => true,
        Document::Unreadable => false,
    }
}

/// Whether agy still needs the person's first answers on this login.
/// The launcher's invocation supplies both directories. Neither they nor
/// the cache may redirect the read to another account.
/// Omit the answer when it cannot be read. The launch guard only
/// refuses a known open setup.
#[must_use]
pub fn first_setup_status(
    provider_id: &str,
    [provider, login]: [&Path; 2],
    owner: Option<u32>,
) -> Option<bool> {
    if provider_id != "antigravity" {
        return None;
    }
    let cache = login.join("cache");
    for directory in [provider, login, &cache] {
        match std::fs::symlink_metadata(directory) {
            Ok(meta) if meta.is_dir() && claude_config::owned_by(&meta, owner) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            _ => return None,
        }
    }
    match claude_config::read(&cache.join("onboarding.json"), owner) {
        Document::Read(config) => config
            .get("onboardingComplete")?
            .as_bool()
            .map(|done| !done),
        Document::Unreadable => None,
        Document::Absent => {
            match std::fs::symlink_metadata(login.join("history.jsonl")) {
                Ok(meta) if meta.is_file() && claude_config::owned_by(&meta, owner) => {
                    return Some(false);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return None,
            }
            // agy creates an empty directory at sign-in. Dure can also
            // link it to conversations shared with other logins.
            let conversations = login.join("conversations");
            match std::fs::symlink_metadata(&conversations) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(true),
                Ok(meta) if meta.is_symlink() => Some(true),
                Ok(meta) if meta.is_dir() && claude_config::owned_by(&meta, owner) => {
                    let mut entries = std::fs::read_dir(conversations).ok()?;
                    Some(entries.next().transpose().ok()?.is_none())
                }
                _ => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    #[test]
    fn first_setup_distinguishes_completion_from_an_unknown_answer() {
        let root = tempfile::tempdir().unwrap();
        let login = root.path().join("login");
        let cache = login.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let read = || first_setup_status("antigravity", [root.path(), &login], None);
        assert_eq!(read(), Some(true));
        std::fs::write(login.join("history.jsonl"), "").unwrap();
        assert_eq!(read(), Some(false));
        for (value, expected) in [
            ("true", Some(false)),
            ("false", Some(true)),
            ("null", None),
            ("", None),
        ] {
            std::fs::write(
                cache.join("onboarding.json"),
                format!(r#"{{"onboardingComplete":{value}}}"#),
            )
            .unwrap();
            assert_eq!(read(), expected);
        }
    }

    #[test]
    fn first_setup_requires_a_positive_reading_on_the_selected_login() {
        let root = tempfile::tempdir().unwrap();
        let gemini = root.path().join(".gemini");
        let login = gemini.join("antigravity-cli");
        let cache = login.join("cache");
        let file = cache.join("onboarding.json");
        std::fs::create_dir_all(&login).unwrap();
        let open =
            |provider, owner| first_setup_status(provider, [&gemini, &login], owner) == Some(true);
        let agy = || open("antigravity", None);
        assert!(agy(), "never opened");
        assert!(!open("claude", None));
        assert!(!open("codex", None));
        for name in ["history.jsonl", "conversations"] {
            let used = login.join(name);
            std::fs::write(&used, "").unwrap();
            assert!(!agy(), "{name}");
            std::fs::remove_file(used).unwrap();
        }
        std::fs::create_dir(&cache).unwrap();
        std::fs::create_dir(login.join("conversations")).unwrap();
        let conversations = login.join("conversations");
        assert!(agy(), "agy creates empty conversations before sign-in");
        std::fs::write(conversations.join("used"), "").unwrap();
        assert!(!agy());
        #[cfg(unix)]
        {
            let shared = root.path().join("shared");
            std::fs::rename(&conversations, &shared).unwrap();
            std::os::unix::fs::symlink(shared, &conversations).unwrap();
            assert!(agy(), "a shared transcript belongs to another login");
            std::fs::write(login.join("history.jsonl"), "").unwrap();
            assert!(!agy());
        }
        let unfinished = r#"{"onboardingComplete":false,"consumerOnboardingComplete":true}"#;
        std::fs::write(&file, unfinished).unwrap();
        assert!(agy(), "the flag outranks earlier use");
        #[cfg(unix)]
        assert!(!open("antigravity", Some(u32::MAX)));
        for document in [
            r#"{"onboardingComplete":true,"consumerOnboardingComplete":true,"enterpriseOnboardingComplete":false}"#,
            r#"{"onboardingComplete":"false"}"#,
            "{}",
            "[]",
            "{",
        ] {
            std::fs::write(&file, document).unwrap();
            assert!(!agy(), "{document}");
        }
        let mut oversized = unfinished.as_bytes().to_vec();
        oversized.resize(claude_config::MAX_CONFIG_BYTES as usize + 1, b' ');
        std::fs::write(&file, oversized).unwrap();
        assert!(!agy(), "too large");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = root.path().join("onboarding.json");
            std::fs::write(&outside, unfinished).unwrap();
            std::fs::remove_file(&file).unwrap();
            symlink(&outside, &file).unwrap();
            assert!(!agy());
            std::fs::remove_file(&file).unwrap();
            std::fs::remove_dir(&cache).unwrap();
            symlink(root.path(), &cache).unwrap();
            assert!(!agy());
        }
    }

    fn reports(provider: &str, command: &[&str]) -> bool {
        let arguments: Vec<String> = command[1..].iter().map(|one| (*one).to_owned()).collect();
        reports_start(provider, Path::new(command[0]), &arguments, &|_| None)
    }

    #[test]
    fn only_a_managed_gemini_reports_session_start() {
        assert!(provider_reports_start("gemini"));
        for variable in ["DURE_GEMINI_HOOK_PATH", "DURE_GEMINI_HOOK_V2_PATH"] {
            let managed = |name: &str| (name == variable).then(|| OsString::from("/hook"));
            assert!(reports_start("gemini", Path::new("gemini"), &[], &managed));
            assert!(!reports_start("codex", Path::new("gemini"), &[], &managed));
        }
        assert!(!reports_start("gemini", Path::new("gemini"), &[], &|_| {
            Some(OsString::new())
        }));
        assert!(!reports("gemini", &["gemini"]));
        assert!(!reports("codex", &["gemini"]));
    }

    #[test]
    fn a_claude_with_dures_hooks_reports_its_start_however_it_is_launched() {
        for command in [
            &["/opt/bin/claude", "--settings", "/s.json", "--resume", "id"][..],
            &["claude.exe", "--model", "opus", "--settings", "C:\\s.json"],
            &["/bin/zsh", "-lc", "exec claude --settings '/a b/s.json'"],
            &[
                "/bin/sh",
                "-lc",
                "cd /p && exec '/a b/claude' '--settings' '/s.json'",
            ],
        ] {
            assert!(reports("claude", command), "{command:?}");
        }
        for (provider, command) in [
            ("claude", &["/opt/bin/claude", "--resume", "id"][..]),
            ("claude", &["/opt/dure/relay", "--settings", "/s.json"]),
            ("claude", &["/bin/zsh", "-l"]),
            ("codex", &["/opt/bin/codex", "resume"]),
            ("antigravity", &["agy", "--settings", "{}"]),
            ("openclaude", &["openclaude", "--settings", "/s.json"]),
        ] {
            assert!(!reports(provider, command), "{command:?}");
        }
    }

    #[test]
    fn only_a_shell_on_the_default_folder_leaves_the_account_open() {
        for (program, folder_set, known) in [
            ("/opt/bin/claude", false, true),
            (r"C:\bin\claude.exe", false, true),
            ("/bin/zsh", true, true),
            ("/bin/zsh", false, false),
        ] {
            let sets = |name: &str| folder_set && name == "CLAUDE_CONFIG_DIR";
            assert_eq!(
                account_is_known("claude", Path::new(program), sets),
                known,
                "{program} {folder_set}"
            );
        }
    }

    /// Claude Code keeps to the older `.config.json` in its config folder
    /// where that file is there and not empty (2.1.358).
    #[test]
    fn an_older_config_file_says_who_signed_in() {
        for by_variable in [true, false] {
            let home = tempfile::tempdir().unwrap();
            let folder = home.path().join(".claude");
            std::fs::create_dir(&folder).unwrap();
            let environment = |name: &str| match name {
                "CLAUDE_CONFIG_DIR" if by_variable => Some(folder.clone().into_os_string()),
                "HOME" | "USERPROFILE" => Some(home.path().as_os_str().to_owned()),
                _ => None,
            };
            let older = folder.join(".config.json");
            std::fs::write(&older, "").unwrap();
            assert!(sign_in_missing("claude", &environment, None), "empty");
            std::fs::write(&older, r#"{"hasCompletedOnboarding":true}"#).unwrap();
            assert!(!sign_in_missing("claude", &environment, None));
        }
    }

    #[test]
    fn only_a_known_missing_sign_in_counts() {
        let root = tempfile::tempdir().unwrap();
        let missing = |config: Option<&str>, variable: Option<&str>| {
            let path = root.path().join(".claude.json");
            let _ = std::fs::remove_file(&path);
            if let Some(config) = config {
                std::fs::write(&path, config).unwrap();
            }
            let mut values = BTreeMap::from([(
                "CLAUDE_CONFIG_DIR".to_owned(),
                root.path().as_os_str().to_owned(),
            )]);
            if let Some(name) = variable {
                values.insert(name.to_owned(), OsString::from("1"));
            }
            sign_in_missing("claude", &|name| values.get(name).cloned(), None)
        };
        assert!(missing(None, None), "never started");
        assert!(missing(Some("{}"), None));
        assert!(missing(
            Some(r#"{"oauthAccount":null,"numStartups":3}"#),
            None
        ));
        for signed_in in [
            r#"{"hasCompletedOnboarding":true}"#,
            r#"{"oauthAccount":{"accountUuid":"a"}}"#,
            r#"{"primaryApiKey":"k"}"#,
        ] {
            assert!(!missing(Some(signed_in), None), "{signed_in}");
        }
        assert!(!missing(Some("not json"), None), "unreadable");
        assert!(!missing(None, Some("ANTHROPIC_API_KEY")));
        assert!(!missing(None, Some("CLAUDE_CODE_USE_BEDROCK")));
        assert!(!sign_in_missing("codex", &|_| None, None));
        assert!(
            !sign_in_missing("claude", &|_| None, None),
            "no known place"
        );
    }
}
