//! The one-time questions (first-run prompts) a provider asks before it turns
//! on a launch feature, and where it records the person's answer.
//!
//! Claude Code 2.1.346 asks once per account whether to turn on Code Mode,
//! which the launch asked for, before it runs any hook or reports any program
//! status. "Yes" writes `codeModeCaveatsAcceptedV1` and
//! `codeModeAutoModeCaveatAcceptedV1` to its global config
//! (`$CLAUDE_CONFIG_DIR/.claude.json`, or `~/.claude.json` without one); it
//! asks again at every start until both are true, and "No" writes nothing.
//! `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=0` in its environment is its documented
//! way to start without Code Mode and without the question, whatever its
//! settings say (2.1.358). A conversation that ran in Code Mode then goes on
//! with the ordinary tools for good, as after "No".
//!
//! Launchers name a launch's questions (`first_run_prompts`) and the Hmux
//! runtime, which runs where the provider runs, reads the answer here. It
//! only reads, bounds the read and checks the file's owner, and an answer it
//! cannot read counts as missing: the person then sees the question as theirs
//! to answer, which they can always do in the terminal. Only an answer known
//! to be missing lets a start decline the question for them
//! ([`first_run_prompts_off`]).

use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The environment a provider starts with, by variable name.
pub type Environment<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The largest global config read; Claude Code's own stays far below it.
const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;

/// One provider's one-time question for one launch feature.
struct FirstRunPrompt {
    provider: &'static str,
    feature: &'static str,
    /// The file the provider records the answer in, from its environment.
    record: fn(Environment<'_>) -> Option<PathBuf>,
    /// Whether the recorded document says the person said yes.
    answered: fn(&Value) -> bool,
    /// The provider's own switch, in its environment, that keeps the feature
    /// off and so asks nothing.
    off: (&'static str, &'static str),
}

/// What the provider's record says of one question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecordedAnswer {
    Yes,
    /// The record holds no yes, or the provider has written none yet.
    Missing,
    /// The record is there and cannot be read, or its place is unknown.
    Unreadable,
}

/// The Host raises each of these as `first_run_prompt`, and readers name that
/// reason as the Code Mode question. Another question needs a reason of its
/// own, which a reader that predates it takes for a plain input wait.
const FIRST_RUN_PROMPTS: &[FirstRunPrompt] = &[FirstRunPrompt {
    provider: "claude",
    feature: "experimental_code_mode",
    record: claude_global_config,
    answered: |document| {
        [
            "codeModeCaveatsAcceptedV1",
            "codeModeAutoModeCaveatAcceptedV1",
        ]
        .iter()
        .all(|key| document.get(*key) == Some(&Value::Bool(true)))
    },
    off: ("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE", "0"),
}];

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

fn prompt(provider: &str, feature: &str) -> Option<&'static FirstRunPrompt> {
    FIRST_RUN_PROMPTS
        .iter()
        .find(|prompt| prompt.provider == provider && prompt.feature == feature)
}

/// Whether `provider` asks about launch `feature` once before it turns it on.
pub fn asks_first_run_prompt(provider: &str, feature: &str) -> bool {
    prompt(provider, feature).is_some()
}

/// The launch features of `provider` that it asks about once before it turns
/// them on, in the order given: the launch's first-run prompts.
pub fn first_run_prompts<'a>(
    provider: &str,
    features: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    features
        .into_iter()
        .filter(|feature| asks_first_run_prompt(provider, feature))
        .map(str::to_owned)
        .collect()
}

/// Whether `provider`, started with `environment`, asks its one-time question
/// for launch `feature`: the answer it records is not yes, or cannot be read.
/// `owner` is the user the record must belong to, where the platform has one.
/// `None` when the provider asks no question for `feature` that Dure reads.
pub fn first_run_prompt_unanswered(
    provider: &str,
    feature: &str,
    environment: Environment<'_>,
    owner: Option<u32>,
) -> Option<bool> {
    let prompt = prompt(provider, feature)?;
    Some(prompt.recorded(environment, owner) != RecordedAnswer::Yes)
}

/// The environment that starts `provider` without the one-time questions its
/// record holds no yes to, whether Dure or the provider's own settings turn
/// their features on: "no" gives no consent, so a start nobody watches may say
/// it. A login shell between the two that exports the variable itself has the
/// last word. Empty for a question the
/// person said yes to, and for a record that cannot be read, which may hold
/// their yes.
pub fn first_run_prompts_off(
    provider: &str,
    environment: Environment<'_>,
    owner: Option<u32>,
) -> Vec<(&'static str, &'static str)> {
    FIRST_RUN_PROMPTS
        .iter()
        .filter(|prompt| prompt.provider == provider)
        .filter(|prompt| prompt.recorded(environment, owner) == RecordedAnswer::Missing)
        .map(|prompt| prompt.off)
        .collect()
}

impl FirstRunPrompt {
    fn recorded(&self, environment: Environment<'_>, owner: Option<u32>) -> RecordedAnswer {
        let Some(path) = (self.record)(environment) else {
            return RecordedAnswer::Unreadable;
        };
        match read_owned_document(&path, owner) {
            Some(document) if (self.answered)(&document) => RecordedAnswer::Yes,
            Some(_) => RecordedAnswer::Missing,
            None if is_absent(&path) => RecordedAnswer::Missing,
            None => RecordedAnswer::Unreadable,
        }
    }
}

fn is_absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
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
    fn only_code_mode_asks_once() {
        assert_eq!(
            first_run_prompts("claude", ["experimental_code_mode", "other"]),
            ["experimental_code_mode"]
        );
        assert!(first_run_prompts("codex", ["experimental_code_mode"]).is_empty());
        let none = environment(&[]);
        assert_eq!(
            first_run_prompt_unanswered("codex", "experimental_code_mode", &none, None),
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

    /// The question is declined only where the record is known to hold no yes:
    /// a yes stands, and a record that cannot be read may hold one.
    #[test]
    fn only_an_answer_known_to_be_missing_is_declined() {
        let account = tempfile::tempdir().unwrap();
        let config = account.path().join(".claude.json");
        let nowhere = environment(&[]);
        let environment = environment(&[("CLAUDE_CONFIG_DIR", account.path())]);
        let owner = owner_of(account.path());
        let off = || first_run_prompts_off("claude", &environment, owner);
        let declined = vec![("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE", "0")];
        assert_eq!(off(), declined, "no record yet");
        for (document, expected) in [
            ("{}", declined.clone()),
            (r#"{"codeModeCaveatsAcceptedV1":true}"#, declined.clone()),
            (
                r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#,
                Vec::new(),
            ),
            ("not json", Vec::new()),
        ] {
            fs::write(&config, document).unwrap();
            assert_eq!(off(), expected, "{document}");
        }
        assert!(first_run_prompts_off("codex", &environment, owner).is_empty());
        assert!(first_run_prompts_off("claude", &nowhere, owner).is_empty());
    }

    /// Without an account folder Claude reads the home folder's config.
    #[test]
    fn the_home_config_answers_for_the_default_login() {
        let home = tempfile::tempdir().unwrap();
        fs::write(
            home.path().join(".claude.json"),
            r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#,
        )
        .unwrap();
        let environment = environment(&[("HOME", home.path())]);
        assert_eq!(
            first_run_prompt_unanswered(
                "claude",
                "experimental_code_mode",
                &environment,
                owner_of(home.path())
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
        let yes = r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#;
        let source = root.path().join("source.json");
        fs::write(&source, yes).unwrap();
        let account = root.path().join("account");
        fs::create_dir(&account).unwrap();
        std::os::unix::fs::symlink(&source, account.join(".claude.json")).unwrap();
        let environment = environment(&[("CLAUDE_CONFIG_DIR", &account)]);
        let owner = owner_of(&source);
        let unanswered = |owner| {
            first_run_prompt_unanswered("claude", "experimental_code_mode", &environment, owner)
        };
        assert_eq!(unanswered(owner), Some(true), "a link");
        assert!(
            first_run_prompts_off("claude", &environment, owner).is_empty(),
            "a link may lead to a yes"
        );

        fs::remove_file(account.join(".claude.json")).unwrap();
        fs::write(account.join(".claude.json"), yes).unwrap();
        assert_eq!(unanswered(owner), Some(false));
        assert_eq!(
            unanswered(owner.map(|uid| uid.wrapping_add(1))),
            Some(true),
            "another user's file"
        );

        let oversized = fs::File::create(account.join(".claude.json")).unwrap();
        oversized.set_len(MAX_CONFIG_BYTES + 1).unwrap();
        assert_eq!(unanswered(owner), Some(true), "oversized");
    }
}
