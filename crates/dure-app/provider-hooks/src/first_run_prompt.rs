//! The one-time questions (first-run prompts) a provider asks before it starts
//! work, and where it records the person's answer.
//!
//! Claude Code asks two such questions from its global config
//! (`$CLAUDE_CONFIG_DIR/.claude.json`, or `~/.claude.json` without one):
//! - Folder trust (`workspace_trust`), on every launch until the working
//!   directory (or an ancestor without a nearer refusal) has
//!   `projects[<folder>].hasTrustDialogAccepted == true`. Newer Claude builds
//!   report this dialog `blocked` over OSC 7501, which sets the Host's wait
//!   aside; older builds that stay silent behind it are raised after the grace.
//! - Experimental Code Mode (`experimental_code_mode`), when the launch turns
//!   that feature on, until both `codeModeCaveatsAcceptedV1` and
//!   `codeModeAutoModeCaveatAcceptedV1` are true; Claude Code 2.1.346 asks
//!   this before running any hook or reporting any program status, and "No"
//!   writes nothing.
//!
//! Launchers name a launch's questions (`first_run_prompts`) and the Hmux
//! runtime, which runs where the provider runs, reads the answer here. It
//! only reads, bounds the read and checks the file's owner, and an answer it
//! cannot read counts as missing: the person then sees the question as theirs
//! to answer, which they can always do in the terminal.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The environment a provider starts with, by variable name.
pub type Environment<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The largest global config read; Claude Code's own stays far below it.
const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;

/// One provider's one-time question, asked either on every launch
/// (`feature: None`) or when the launch turns on `feature`.
struct FirstRunPrompt {
    provider: &'static str,
    name: &'static str,
    feature: Option<&'static str>,
    /// The file the provider records the answer in, from its environment.
    record: fn(Environment<'_>) -> Option<PathBuf>,
    /// Whether the recorded document says the person already answered it for
    /// a launch in `working_directory`.
    answered: fn(&Value, &Path) -> bool,
}

const FIRST_RUN_PROMPTS: &[FirstRunPrompt] = &[
    FirstRunPrompt {
        provider: "claude",
        name: "workspace_trust",
        feature: None,
        record: claude_global_config,
        answered: claude_workspace_trusted,
    },
    FirstRunPrompt {
        provider: "claude",
        name: "experimental_code_mode",
        feature: Some("experimental_code_mode"),
        record: claude_global_config,
        answered: |document, _| claude_code_mode_accepted(document),
    },
];

fn claude_code_mode_accepted(document: &Value) -> bool {
    [
        "codeModeCaveatsAcceptedV1",
        "codeModeAutoModeCaveatAcceptedV1",
    ]
    .iter()
    .all(|key| document.get(*key) == Some(&Value::Bool(true)))
}

/// Whether Claude Code's `.claude.json` trusts `working_directory`.
/// Claude keys `projects` by the folder's canonical path and accepts trusted
/// ancestors; a nearer explicit refusal or malformed entry stops the walk as
/// untrusted.
fn claude_workspace_trusted(document: &Value, working_directory: &Path) -> bool {
    let Some(projects) = document.get("projects").and_then(Value::as_object) else {
        return false;
    };
    let Ok(workspace) = fs::canonicalize(working_directory) else {
        return false;
    };
    let workspace = normalize_workspace_path(&workspace);
    for ancestor in workspace.ancestors() {
        let Some(key) = ancestor.to_str() else {
            return false;
        };
        if let Some(entry) = project_entry(projects, key) {
            let Some(project) = entry.as_object() else {
                return false;
            };
            if let Some(value) = project.get("hasTrustDialogAccepted") {
                return value == &Value::Bool(true);
            }
        }
    }
    false
}

#[cfg(windows)]
fn normalize_workspace_path(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

#[cfg(not(windows))]
fn normalize_workspace_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

fn project_entry<'a>(projects: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a Value> {
    if let Some(entry) = projects.get(key) {
        return Some(entry);
    }
    #[cfg(windows)]
    if key.contains('\\') {
        let forward = key.replace('\\', "/");
        return projects.get(&forward);
    }
    None
}

/// Claude Code's global config for the account its environment selects: in
/// its config folder, or else in the home folder it resolves.
fn claude_global_config(environment: Environment<'_>) -> Option<PathBuf> {
    #[cfg(windows)]
    const HOME_VARIABLES: [&str; 2] = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    const HOME_VARIABLES: [&str; 1] = ["HOME"];
    let directory = |name: &str| environment(name).filter(|value| !value.is_empty());
    directory("CLAUDE_CONFIG_DIR")
        .or_else(|| HOME_VARIABLES.iter().find_map(|name| directory(name)))
        .map(|root| PathBuf::from(root).join(".claude.json"))
}

fn prompt(provider: &str, name: &str) -> Option<&'static FirstRunPrompt> {
    FIRST_RUN_PROMPTS
        .iter()
        .find(|prompt| prompt.provider == provider && prompt.name == name)
}

/// Whether `provider` asks the first-run prompt `name`.
pub fn asks_first_run_prompt(provider: &str, name: &str) -> bool {
    prompt(provider, name).is_some()
}

/// The first-run prompts `provider` can ask on a launch that turns on
/// `features`: every unconditional prompt of `provider`, plus each prompt
/// whose launch feature is in `features`, in table order without duplicates.
pub fn first_run_prompts<'a>(
    provider: &str,
    features: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let enabled: Vec<&'a str> = features.into_iter().collect();
    FIRST_RUN_PROMPTS
        .iter()
        .filter(|prompt| {
            prompt.provider == provider
                && prompt
                    .feature
                    .is_none_or(|required| enabled.contains(&required))
        })
        .map(|prompt| prompt.name.to_owned())
        .collect()
}

/// Whether `provider`, started in `working_directory` with `environment`,
/// asks its one-time question `name`: the answer it records is not yes, or
/// cannot be read. `owner` is the user the record must belong to, where the
/// platform has one. `None` when the provider asks no question named `name`
/// that Dure reads.
pub fn first_run_prompt_unanswered(
    provider: &str,
    name: &str,
    working_directory: &Path,
    environment: Environment<'_>,
    owner: Option<u32>,
) -> Option<bool> {
    let prompt = prompt(provider, name)?;
    let answered = (prompt.record)(environment)
        .and_then(|path| read_owned_document(&path, owner))
        .is_some_and(|document| (prompt.answered)(&document, working_directory));
    Some(!answered)
}

/// The JSON document at `path`, when it is a regular file of at most
/// `MAX_CONFIG_BYTES` owned by `owner`. A link, another user's file, an
/// oversized or unparsable one reads as nothing.
fn read_owned_document(path: &Path, owner: Option<u32>) -> Option<Value> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return None;
    }
    #[cfg(unix)]
    if let Some(owner) = owner {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != owner {
            return None;
        }
    }
    #[cfg(not(unix))]
    let _ = owner;
    let file = fs::File::open(path).ok()?;
    // What was opened is the file checked above, not a link put in its place
    // since.
    let opened = file.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
            return None;
        }
    }
    if !opened.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > MAX_CONFIG_BYTES {
        return None;
    }
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn environment(values: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let values: BTreeMap<String, OsString> = values
            .iter()
            .map(|(name, path)| ((*name).to_owned(), path.as_os_str().to_owned()))
            .collect();
        move |name| values.get(name).cloned()
    }

    #[cfg(unix)]
    fn owner_of(path: &Path) -> Option<u32> {
        use std::os::unix::fs::MetadataExt;
        Some(fs::metadata(path).unwrap().uid())
    }

    #[cfg(not(unix))]
    fn owner_of(_: &Path) -> Option<u32> {
        None
    }

    #[test]
    fn claude_asks_folder_trust_always_and_code_mode_when_turned_on() {
        assert_eq!(first_run_prompts("claude", []), ["workspace_trust"]);
        assert_eq!(
            first_run_prompts("claude", ["experimental_code_mode", "other"]),
            ["workspace_trust", "experimental_code_mode"]
        );
        assert_eq!(
            first_run_prompts(
                "claude",
                ["experimental_code_mode", "experimental_code_mode"]
            ),
            ["workspace_trust", "experimental_code_mode"]
        );
        assert!(first_run_prompts("codex", []).is_empty());
        assert!(first_run_prompts("codex", ["experimental_code_mode"]).is_empty());
        assert!(asks_first_run_prompt("claude", "workspace_trust"));
        assert!(asks_first_run_prompt("claude", "experimental_code_mode"));
        assert!(!asks_first_run_prompt("codex", "workspace_trust"));
        let none = environment(&[]);
        assert_eq!(
            first_run_prompt_unanswered(
                "codex",
                "experimental_code_mode",
                Path::new("/"),
                &none,
                None
            ),
            None
        );
        assert_eq!(
            first_run_prompt_unanswered("codex", "workspace_trust", Path::new("/"), &none, None),
            None
        );
    }

    /// An account folder (`CLAUDE_CONFIG_DIR`), as Dure's accounts and a
    /// remote Host's are, needs both keys Claude writes for "Yes"; the file is
    /// only read.
    #[test]
    fn an_account_folder_needs_both_keys_claude_writes_for_yes() {
        let root = tempfile::tempdir().unwrap();
        let account = root.path().join("accounts/claude-pool");
        fs::create_dir_all(&account).unwrap();
        let config = account.join(".claude.json");
        let environment = environment(&[("CLAUDE_CONFIG_DIR", &account), ("HOME", root.path())]);
        let unanswered = || {
            first_run_prompt_unanswered(
                "claude",
                "experimental_code_mode",
                root.path(),
                &environment,
                owner_of(&account),
            )
        };
        assert_eq!(unanswered(), Some(true), "no record yet");
        for (document, expected) in [
            (r#"{"codeModeCaveatsAcceptedV1":true}"#, true),
            (r#"{"codeModeAutoModeCaveatAcceptedV1":true}"#, true),
            (
                r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":"true"}"#,
                true,
            ),
            ("not json", true),
            (
                r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#,
                false,
            ),
        ] {
            fs::write(&config, document).unwrap();
            assert_eq!(unanswered(), Some(expected), "{document}");
            assert_eq!(fs::read_to_string(&config).unwrap(), document);
        }
    }

    /// Without an account folder Claude reads the home folder's config.
    #[test]
    fn the_home_config_answers_for_the_default_login() {
        let home = tempfile::tempdir().unwrap();
        let workspace = home.path().join("repo");
        fs::create_dir(&workspace).unwrap();
        let canonical = fs::canonicalize(&workspace).unwrap();
        let key = normalize_workspace_path(&canonical)
            .to_str()
            .unwrap()
            .to_owned();
        let config = serde_json::json!({
            "codeModeCaveatsAcceptedV1": true,
            "codeModeAutoModeCaveatAcceptedV1": true,
            "projects": {
                key: { "hasTrustDialogAccepted": true }
            }
        });
        fs::write(
            home.path().join(".claude.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        let environment = environment(&[("HOME", home.path())]);
        assert_eq!(
            first_run_prompt_unanswered(
                "claude",
                "experimental_code_mode",
                &workspace,
                &environment,
                owner_of(home.path())
            ),
            Some(false)
        );
        assert_eq!(
            first_run_prompt_unanswered(
                "claude",
                "workspace_trust",
                &workspace,
                &environment,
                owner_of(home.path())
            ),
            Some(false)
        );
    }

    /// Folder trust is read from the account's `.claude.json` keyed by the
    /// canonical working directory, honoring trusted ancestors and nearer
    /// explicit refusals without ever writing the config.
    #[test]
    fn folder_trust_reads_canonical_cwd_ancestors_and_refusals_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let account = root.path().join("accounts/ssh-claude");
        let workspace = root.path().join("project");
        let child = workspace.join("sub/dir");
        let sibling = root.path().join("project-sibling");
        fs::create_dir_all(&account).unwrap();
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let workspace_key = normalize_workspace_path(&fs::canonicalize(&workspace).unwrap())
            .to_str()
            .unwrap()
            .to_owned();
        let child_key = normalize_workspace_path(&fs::canonicalize(&child).unwrap())
            .to_str()
            .unwrap()
            .to_owned();
        let sub_key = normalize_workspace_path(&fs::canonicalize(workspace.join("sub")).unwrap())
            .to_str()
            .unwrap()
            .to_owned();

        // HOME has trust, CLAUDE_CONFIG_DIR does not: CLAUDE_CONFIG_DIR wins.
        let home_trusted = serde_json::json!({
            "projects": { &workspace_key: { "hasTrustDialogAccepted": true } }
        });
        fs::write(
            root.path().join(".claude.json"),
            serde_json::to_vec(&home_trusted).unwrap(),
        )
        .unwrap();

        let environment = environment(&[("CLAUDE_CONFIG_DIR", &account), ("HOME", root.path())]);
        let owner = owner_of(&account);
        let unanswered = |cwd: &Path| {
            first_run_prompt_unanswered("claude", "workspace_trust", cwd, &environment, owner)
        };
        let config = account.join(".claude.json");

        assert_eq!(unanswered(&workspace), Some(true), "missing account config");
        assert!(!config.exists(), "must never create config");

        // Exact workspace, trailing slash, and child of trusted ancestor.
        let trusted = serde_json::json!({
            "projects": {
                &workspace_key: { "hasTrustDialogAccepted": true },
                &sub_key: { "allowedTools": [] }
            }
        });
        let trusted_bytes = serde_json::to_vec(&trusted).unwrap();
        fs::write(&config, &trusted_bytes).unwrap();
        assert_eq!(unanswered(&workspace), Some(false), "trusted workspace");
        assert_eq!(
            unanswered(Path::new(&format!("{}/", workspace.display()))),
            Some(false),
            "trailing slash normalizes to same key"
        );
        assert_eq!(
            unanswered(&child),
            Some(false),
            "child inherits trusted ancestor past entry without trust field"
        );
        assert_eq!(unanswered(&sibling), Some(true), "sibling is untrusted");
        assert_eq!(
            unanswered(&root.path().join("does-not-exist")),
            Some(true),
            "missing cwd counts as untrusted"
        );
        assert_eq!(fs::read(&config).unwrap(), trusted_bytes, "never written");

        // Nearer explicit refusal overrides trusted ancestor.
        let refused = serde_json::json!({
            "projects": {
                &workspace_key: { "hasTrustDialogAccepted": true },
                &child_key: { "hasTrustDialogAccepted": false }
            }
        });
        fs::write(&config, serde_json::to_vec(&refused).unwrap()).unwrap();
        assert_eq!(unanswered(&workspace), Some(false));
        assert_eq!(unanswered(&child), Some(true), "nearer refusal wins");

        // Malformed trust value or non-object project entry counts as untrusted.
        for malformed in [
            serde_json::json!({
                "projects": {
                    &workspace_key: { "hasTrustDialogAccepted": true },
                    &child_key: { "hasTrustDialogAccepted": "true" }
                }
            }),
            serde_json::json!({
                "projects": {
                    &workspace_key: { "hasTrustDialogAccepted": true },
                    &child_key: "bad"
                }
            }),
            serde_json::json!({ "projects": "bad" }),
        ] {
            fs::write(&config, serde_json::to_vec(&malformed).unwrap()).unwrap();
            assert_eq!(unanswered(&child), Some(true), "{malformed}");
        }

        fs::write(&config, "not json").unwrap();
        assert_eq!(unanswered(&workspace), Some(true), "invalid json");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cwd_matches_canonical_project_key() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real-repo");
        let link = root.path().join("link-repo");
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let key = fs::canonicalize(&real)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        fs::write(
            root.path().join(".claude.json"),
            serde_json::to_vec(&serde_json::json!({
                "projects": { key: { "hasTrustDialogAccepted": true } }
            }))
            .unwrap(),
        )
        .unwrap();
        let environment = environment(&[("HOME", root.path())]);
        assert_eq!(
            first_run_prompt_unanswered(
                "claude",
                "workspace_trust",
                &link,
                &environment,
                owner_of(root.path())
            ),
            Some(false)
        );
    }

    /// A record that is a link, belongs to someone else or is oversized
    /// reads as no answer.
    #[cfg(unix)]
    #[test]
    fn an_untrusted_record_reads_as_no_answer() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        let key = fs::canonicalize(&workspace)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let yes = serde_json::to_string(&serde_json::json!({
            "codeModeCaveatsAcceptedV1": true,
            "codeModeAutoModeCaveatAcceptedV1": true,
            "projects": { key: { "hasTrustDialogAccepted": true } }
        }))
        .unwrap();
        let source = root.path().join("source.json");
        fs::write(&source, &yes).unwrap();
        let account = root.path().join("account");
        fs::create_dir(&account).unwrap();
        std::os::unix::fs::symlink(&source, account.join(".claude.json")).unwrap();
        let environment = environment(&[("CLAUDE_CONFIG_DIR", &account)]);
        let owner = owner_of(&source);
        let unanswered = |name: &str, owner| {
            first_run_prompt_unanswered("claude", name, &workspace, &environment, owner)
        };
        for name in ["experimental_code_mode", "workspace_trust"] {
            assert_eq!(unanswered(name, owner), Some(true), "{name}: a link");
        }

        fs::remove_file(account.join(".claude.json")).unwrap();
        fs::write(account.join(".claude.json"), &yes).unwrap();
        for name in ["experimental_code_mode", "workspace_trust"] {
            assert_eq!(unanswered(name, owner), Some(false), "{name}: valid file");
            assert_eq!(
                unanswered(name, owner.map(|uid| uid.wrapping_add(1))),
                Some(true),
                "{name}: another user's file"
            );
        }

        let oversized = fs::File::create(account.join(".claude.json")).unwrap();
        oversized.set_len(MAX_CONFIG_BYTES + 1).unwrap();
        for name in ["experimental_code_mode", "workspace_trust"] {
            assert_eq!(unanswered(name, owner), Some(true), "{name}: oversized");
        }
    }
}
