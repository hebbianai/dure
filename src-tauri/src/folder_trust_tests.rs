use std::process::Command;

use dure_provider_profile::{
    carry_account_trust, carry_repository_trust, prepare_provider_default_profile_state,
    workspace_trusted,
};

use super::*;

const RECORDS: [(&str, &str); 2] = [
    ("claude", ".claude.json"),
    ("antigravity", ".gemini/antigravity-cli/settings.json"),
];

/// A person's home with a record of each provider, there and in one account
/// each, and a repository nobody has trusted.
pub(super) struct Person {
    _root: tempfile::TempDir,
    pub(super) home: PathBuf,
    pub(super) dure_home: PathBuf,
    pub(super) folder: PathBuf,
}

fn git(folder: &Path, arguments: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
        .args(arguments)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(done.status.success(), "{arguments:?}: {done:?}");
}

impl Person {
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap().join("home");
        let folder = home.join("elsewhere").join("outside");
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q", "-b", "main"]);
        git(&folder, &["commit", "-q", "--allow-empty", "-m", "QA"]);
        let person = Self {
            dure_home: home.join(".dure"),
            _root: root,
            home,
            folder,
        };
        for (provider, record) in RECORDS {
            for profile in [person.home.clone(), person.account(provider)] {
                let file = profile.join(record);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, r#"{"keepMe":1}"#).unwrap();
            }
        }
        person
    }

    fn account(&self, provider: &str) -> PathBuf {
        self.dure_home
            .join("accounts")
            .join(format!("{provider}-work"))
    }

    pub(super) fn records(&self) -> Vec<String> {
        RECORDS
            .iter()
            .flat_map(|(provider, record)| {
                [self.home.join(record), self.account(provider).join(record)]
            })
            .map(|file| std::fs::read_to_string(file).unwrap())
            .collect()
    }

    fn asks(&self, provider: &str) -> FolderQuestion {
        FolderQuestion {
            folder: self.folder.to_str().unwrap().into(),
            provider: provider.into(),
            account: None,
        }
    }

    fn give(&self, held: &Value, question: FolderQuestion) -> Result<(), String> {
        give(&self.dure_home, &self.home, held, question, None, || Ok(()))
    }
}

/// The backend's answer while a start waits for `question`.
fn held(question: &FolderQuestion) -> Value {
    json!({ "schemaVersion": 1, "questions": [{
        "folder": question.folder,
        "providerId": question.provider,
        "account": question.account,
        "accountGone": false,
    }] })
}

#[test]
fn only_a_question_that_is_held_can_be_answered() {
    let person = Person::new();
    let before = person.records();
    let asked = person.asks("claude");
    let waiting = held(&asked);
    let other = person.home.join("elsewhere");
    let answers = [
        FolderQuestion {
            folder: other.to_str().unwrap().into(),
            ..asked.clone()
        },
        FolderQuestion {
            folder: format!("{}/", asked.folder),
            ..asked.clone()
        },
        FolderQuestion {
            provider: "antigravity".into(),
            ..asked.clone()
        },
        FolderQuestion {
            account: Some("claude-work".into()),
            ..asked.clone()
        },
    ];
    // A start whose account is gone names no account: that is no question
    // about the person's own login.
    let mut gone = waiting.clone();
    gone["questions"][0]["account"] = Value::Null;
    gone["questions"][0]["accountGone"] = json!(true);
    let nothing = json!({ "schemaVersion": 1, "questions": [] });
    let refusals = answers
        .into_iter()
        .map(|answer| (&waiting, answer))
        .chain([&gone, &nothing, &Value::Null].map(|held| (held, asked.clone())));
    for (held, answer) in refusals {
        let named = format!("{answer:?}");
        let refused = person.give(held, answer).unwrap_err();
        assert!(
            refused.starts_with("folder_trust_give_refused"),
            "{named}: {refused}"
        );
        assert_eq!(person.records(), before, "{named}");
    }
    let given = dure_provider_profile::folder_trust_grants(&person.dure_home, &person.home);
    assert!(given.unwrap().is_empty());

    person.give(&waiting, asked).unwrap();
    assert_ne!(person.records(), before);
}

/// What the card says trust covers is what the provider's record then covers.
#[test]
fn the_card_says_what_trust_covers() {
    let words = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/locales/en/agents.ts"),
    )
    .unwrap();
    let says = |key: &str| {
        let line = words
            .lines()
            .find(|line| line.contains(&format!("\"{key}\"")));
        line.unwrap_or_else(|| panic!("{key} is gone")).to_string()
    };
    let person = Person::new();
    let folder = &person.folder;
    let inner = folder.join("inside");
    std::fs::create_dir(&inner).unwrap();
    let repository = folder.join("another");
    std::fs::create_dir(&repository).unwrap();
    git(&repository, &["init", "-q"]);
    let worktree = folder.join(".worktrees/one");
    git(
        folder,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "one",
            worktree.to_str().unwrap(),
        ],
    );

    for (provider, inner_too, words) in [
        ("claude", true, says("agents.folderTrust.effectClaude")),
        (
            "antigravity",
            false,
            says("agents.folderTrust.effectAntigravity"),
        ),
    ] {
        let asked = person.asks(provider);
        person.give(&held(&asked), asked.clone()).unwrap();
        let (dure_home, home) = (&person.dure_home, &person.home);
        let account = person.account(provider);
        // As a start does before it launches.
        prepare_provider_default_profile_state(provider, dure_home, home);
        // Antigravity can't have a second account on Windows yet.
        let shared = cfg!(unix) || provider == "claude";
        if shared {
            carry_account_trust(provider, &account, dure_home, home, folder).unwrap();
        }
        carry_repository_trust(provider, home, dure_home, home, folder, &worktree).unwrap();
        let trusts = |root: &Path, folder: &Path| {
            workspace_trusted(provider, root, folder).unwrap().unwrap()
        };

        assert!(
            trusts(home, folder) && words.contains("what is in this folder"),
            "{words}"
        );
        assert!(
            trusts(home, &worktree) && words.contains("worktrees"),
            "{words}"
        );
        assert_eq!(trusts(&account, folder), shared, "{provider}");
        assert!(words.contains("accounts {where} too"), "{words}");
        assert_eq!(trusts(home, &inner), inner_too, "{provider}");
        assert_eq!(
            words.contains("the folders inside it and"),
            inner_too,
            "{words}"
        );
        assert_eq!(
            words.contains("asks again for other folders inside it"),
            !inner_too,
            "{words}"
        );
        assert!(!trusts(home, &repository), "{provider}");
        assert_eq!(
            words.contains("asks again for other Git repositories inside it"),
            inner_too,
            "{words}"
        );
        assert!(!trusts(home, folder.parent().unwrap()), "{provider}");
    }
}
