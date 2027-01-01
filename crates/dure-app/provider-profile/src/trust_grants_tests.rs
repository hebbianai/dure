use super::*;
use serde_json::{Value, json};

pub(crate) const AGY: &str = ".gemini/antigravity-cli/settings.json";

pub(crate) struct Homes {
    _root: crate::TrustRoot,
    pub(crate) home: PathBuf,
    folder: PathBuf,
}

impl Homes {
    pub(crate) fn new() -> Self {
        let root = crate::TrustRoot::new().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap().join("home");
        let folder = home.join("elsewhere").join("outside");
        crate::platform::private_folders(&folder).unwrap();
        let homes = Self {
            _root: root,
            home,
            folder,
        };
        for account in ["", "antigravity-work", "antigravity-spare"] {
            homes.put(
                account,
                AGY,
                &json!({"keepMe": 1, "trustedWorkspaces": ["/theirs"]}),
            );
        }
        for account in ["", "claude-work"] {
            let theirs = json!({"/theirs": {"hasTrustDialogAccepted": true}});
            homes.put(
                account,
                ".claude.json",
                &json!({"keepMe": 1, "projects": theirs}),
            );
        }
        homes
    }

    pub(crate) fn for_project() -> Self {
        let homes = Self::new();
        // On Windows a project can only be trusted in the person's own home.
        #[cfg(windows)]
        std::fs::remove_dir_all(homes.dure().join("accounts")).unwrap();
        homes
    }

    pub(crate) fn dure(&self) -> PathBuf {
        self.home.join(".dure")
    }

    pub(crate) fn file(&self, account: &str, path: &str) -> PathBuf {
        match account {
            "" => self.home.join(path),
            account => self.dure().join("accounts").join(account).join(path),
        }
    }

    pub(crate) fn put(&self, account: &str, path: &str, document: &Value) {
        let file = self.file(account, path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, document.to_string()).unwrap();
    }

    pub(crate) fn read(&self, account: &str, path: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.file(account, path)).unwrap()).unwrap()
    }

    /// Codex's record in the person's home and in an account.
    pub(crate) fn with_codex(self) -> Self {
        for (account, path) in [("", ".codex/config.toml"), ("codex-work", "config.toml")] {
            let file = self.file(account, path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "# mine\nmodel = \"x\"\n").unwrap();
        }
        self
    }

    fn answer(&self, provider: &str, account: Option<&str>) -> FolderTrustGrant {
        FolderTrustGrant {
            provider: provider.into(),
            account: account.map(str::to_string),
            folder: self.folder.to_str().unwrap().into(),
            answered_on: TrustAnsweredOn::Window,
            phone: None,
            at_ms: 7,
        }
    }

    fn grant(&self, grant: &FolderTrustGrant) -> Result<bool, String> {
        grant_folder_trust(&self.dure(), &self.home, grant, || Ok(()))
    }

    fn refuses_registered(&self, grant: &FolderTrustGrant) -> bool {
        if grant.account.is_some()
            && let Err(refused) = crate::require_multiple_accounts(&grant.provider)
        {
            assert_eq!(self.grant(grant), Err(refused.clone()));
            assert_eq!(self.take_back(grant), Err(refused));
            assert!(self.grants().is_empty());
            return true;
        }
        false
    }

    fn grants(&self) -> Vec<FolderTrustGrant> {
        folder_trust_grants(&self.dure(), &self.home).unwrap()
    }

    fn take_back(&self, grant: &FolderTrustGrant) -> Result<(), String> {
        take_back_folder_trust(&self.dure(), &self.home, grant)
    }
}

#[test]
fn an_answer_trusts_one_folder_for_one_provider_and_account_and_is_recorded() {
    let homes = Homes::new();
    let all = |homes: &Homes| {
        [
            homes.read("", AGY),
            homes.read("antigravity-spare", AGY),
            homes.read("", ".claude.json"),
            homes.read("claude-work", ".claude.json"),
        ]
    };
    let others = all(&homes);
    let answer = homes.answer("antigravity", Some("antigravity-work"));
    if homes.refuses_registered(&answer) {
        return;
    }
    assert_eq!(homes.grant(&answer), Ok(true));
    assert_eq!(
        homes.read("antigravity-work", AGY),
        json!({"keepMe": 1, "trustedWorkspaces": ["/theirs", homes.folder]})
    );
    assert_eq!(all(&homes), others);
    assert_eq!(homes.grants(), std::slice::from_ref(&answer));
    // Answered already: nothing more to record.
    assert_eq!(homes.grant(&answer), Ok(false));
    assert_eq!(homes.grants().len(), 1);
}

#[test]
fn taking_an_answer_back_removes_only_what_it_wrote() {
    for (provider, account, path) in [
        ("antigravity", None, AGY),
        ("antigravity", Some("antigravity-work"), AGY),
        ("claude", None, ".claude.json"),
        ("claude", Some("claude-work"), ".claude.json"),
    ] {
        let homes = Homes::new();
        let answer = homes.answer(provider, account);
        if homes.refuses_registered(&answer) {
            continue;
        }
        assert_eq!(homes.grant(&answer), Ok(true), "{provider} {account:?}");
        let trusted = || {
            let root = homes.file(account.unwrap_or(""), "");
            crate::workspace_trusted(provider, &root, &homes.folder).unwrap()
        };
        assert_eq!(trusted(), Ok(true));
        homes.take_back(&answer).unwrap();
        assert_eq!(trusted(), Ok(false));
        assert!(homes.grants().is_empty());
        let left = homes.read(account.unwrap_or(""), path);
        assert_eq!(left["keepMe"], 1);
        assert!(left.to_string().contains("/theirs"), "{left}");
        // Only what is recorded can be taken back.
        assert!(homes.take_back(&answer).is_err());
    }
}

#[test]
fn trust_the_person_gave_elsewhere_cannot_be_taken_back_here() {
    let homes = Homes::new();
    let mut theirs = homes.answer("antigravity", None);
    theirs.folder = "/theirs".into();
    assert!(homes.take_back(&theirs).is_err());
    // Nor after the provider's own dialog trusted the folder.
    let trusted = json!({"trustedWorkspaces": [homes.folder]});
    homes.put("", AGY, &trusted);
    let answer = homes.answer("antigravity", None);
    assert_eq!(homes.grant(&answer), Ok(false));
    assert!(homes.grants().is_empty());
    assert!(homes.take_back(&answer).is_err());
    assert_eq!(homes.read("", AGY), trusted);
}

#[test]
fn an_entry_the_person_makes_later_is_not_taken_for_dures() {
    let answered = |homes: &Homes| {
        let answer = homes.answer("antigravity", None);
        assert_eq!(homes.grant(&answer), Ok(true));
        answer
    };
    // They took Dure's entry out and later made one in the provider's dialog.
    let homes = Homes::new();
    let answer = answered(&homes);
    homes.put("", AGY, &json!({"trustedWorkspaces": []}));
    crate::prune_worktree_trust(&homes.dure(), &homes.home).unwrap();
    let theirs = json!({"trustedWorkspaces": [homes.folder]});
    homes.put("", AGY, &theirs);
    assert!(homes.grants().is_empty());
    assert!(homes.take_back(&answer).is_err());
    assert_eq!(homes.read("", AGY), theirs);
    // Or they made the folder a project.
    let homes = Homes::for_project();
    let answer = answered(&homes);
    crate::trust_project(&homes.dure(), &homes.home, &homes.folder).unwrap();
    assert!(homes.grants().is_empty());
    assert!(homes.take_back(&answer).is_err());
}

#[test]
fn an_answer_can_be_written_only_where_the_provider_has_a_record() {
    let homes = Homes::new();
    assert!(crate::takes_folder_trust("antigravity", &homes.home));
    assert!(!crate::takes_folder_trust("codex", &homes.home));
    let new_account = homes.dure().join("accounts/antigravity-new");
    std::fs::create_dir_all(&new_account).unwrap();
    assert!(!crate::takes_folder_trust("antigravity", &new_account));
    // Nor where the write would be refused: another name for the file, or a
    // settings folder linked from elsewhere.
    let settings = homes.file("antigravity-work", AGY);
    let work = homes.file("antigravity-work", "");
    assert!(crate::takes_folder_trust("antigravity", &work));
    let kept = homes.home.join("kept.json");
    std::fs::hard_link(&settings, &kept).unwrap();
    assert!(!crate::takes_folder_trust("antigravity", &work));
    std::fs::remove_file(&kept).unwrap();
    #[cfg(unix)]
    {
        let folder = settings.parent().unwrap();
        let moved = homes.home.join("dotfiles");
        std::fs::rename(folder, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, folder).unwrap();
        assert!(!crate::takes_folder_trust("antigravity", &work));
        let mut answer = homes.answer("antigravity", Some("antigravity-work"));
        assert!(homes.grant(&answer).is_err());
        answer.account = None;
        assert_eq!(homes.grant(&answer), Ok(true));
    }
}

#[test]
fn copies_of_an_answer_go_with_it() {
    let homes = Homes::new();
    let answer = homes.answer("antigravity", Some("antigravity-work"));
    if homes.refuses_registered(&answer) {
        return;
    }
    assert_eq!(homes.grant(&answer), Ok(true));
    let spare = homes.file("antigravity-spare", "");
    let carried = crate::carry_account_trust(
        "antigravity",
        &spare,
        &homes.dure(),
        &homes.home,
        &homes.folder,
    );
    assert_eq!(carried, Ok(true), "an answer in Dure is the person's own");
    homes.take_back(&answer).unwrap();
    let listed = homes.read("antigravity-spare", AGY)["trustedWorkspaces"].clone();
    assert_eq!(listed, json!(["/theirs"]));
}

#[test]
fn claude_accounts_share_an_answer_and_its_taking_back() {
    let homes = Homes::new();
    let accounts = homes.dure().join("accounts");
    let converge = || claude_shared_state::converge(&homes.home, &accounts, None, None).unwrap();
    let trusted = |account| {
        crate::workspace_trusted("claude", &homes.file(account, ""), &homes.folder).unwrap()
    };
    let answer = homes.answer("claude", Some("claude-work"));
    if homes.refuses_registered(&answer) {
        return;
    }
    assert_eq!(homes.grant(&answer), Ok(true));
    converge();
    assert_eq!(trusted(""), Ok(true));
    homes.take_back(&answer).unwrap();
    converge();
    for account in ["", "claude-work"] {
        assert_eq!(trusted(account), Ok(false), "{account}");
    }
}

#[test]
fn an_answer_given_meanwhile_in_another_claude_account_stays_the_persons() {
    let homes = Homes::new();
    let accounts = homes.dure().join("accounts");
    let converge = || claude_shared_state::converge(&homes.home, &accounts, None, None).unwrap();
    converge();
    let mut own = homes.read("", ".claude.json");
    own["projects"][crate::claude_shared_state::project_key(homes.folder.to_str().unwrap())] =
        json!({"hasTrustDialogAccepted": true});
    homes.put("", ".claude.json", &own);
    let answer = homes.answer("claude", Some("claude-work"));
    if homes.refuses_registered(&answer) {
        return;
    }
    assert_eq!(homes.grant(&answer), Ok(false));
    assert!(homes.grants().is_empty());
}

/// A phone removed while its answer waited trusts nothing. One that stands is
/// kept with the phone it came from, and taken back as any other.
#[test]
fn a_phones_answer_is_asked_for_last_and_kept_with_its_phone() {
    let homes = Homes::new();
    let answer = FolderTrustGrant {
        phone: Some(AnsweredPhone {
            name: "Phone".into(),
            device_id: "device-1".into(),
        }),
        ..homes.answer("claude", None)
    };
    let before = homes.read("", ".claude.json");
    let removed = grant_folder_trust(&homes.dure(), &homes.home, &answer, || Err("gone".into()));
    assert_eq!(removed, Err("gone".into()));
    assert_eq!(homes.read("", ".claude.json"), before);
    assert!(homes.grants().is_empty());

    assert_eq!(homes.grant(&answer), Ok(true));
    assert_eq!(homes.grants(), std::slice::from_ref(&answer));
    let kept = serde_json::to_value(&answer).unwrap();
    assert_eq!(
        kept["phone"],
        json!({"name": "Phone", "deviceId": "device-1"})
    );
    // All that a released version reads there.
    assert_eq!(kept["answeredOn"], "window");
    // Also where the provider trusts the folder already, a removed phone's
    // answer is none.
    let removed = grant_folder_trust(&homes.dure(), &homes.home, &answer, || Err("gone".into()));
    assert_eq!(removed, Err("gone".into()));
    homes.take_back(&answer).unwrap();
    assert!(homes.grants().is_empty());
}

/// An answer a later version recorded is listed and taken back, and stays as it
/// was written while others come and go.
#[test]
fn an_answer_given_where_only_a_later_version_knows_is_kept_as_written() {
    let homes = Homes::new();
    let theirs = homes.answer("claude", None);
    assert_eq!(homes.grant(&theirs), Ok(true));
    let file = ".dure/worktree-trust/antigravity.json";
    let mut ledger = homes.read("", file);
    ledger["grants"][0]["answeredOn"] = json!("phone");
    ledger["grants"][0]["later"] = json!({"kept": true});
    homes.put("", file, &ledger);

    let other = homes.answer("antigravity", None);
    assert_eq!(homes.grant(&other), Ok(true));
    homes.take_back(&other).unwrap();
    assert_eq!(homes.read("", file)["grants"], ledger["grants"]);

    let listed = homes.grants();
    assert_eq!(listed[0].answered_on, TrustAnsweredOn::Unknown);
    // As the page hands it back.
    let handed = serde_json::to_value(&listed[0]).unwrap();
    homes
        .take_back(&serde_json::from_value(handed).unwrap())
        .unwrap();
    assert!(homes.grants().is_empty());
}

#[cfg(unix)]
#[test]
fn an_answer_for_anything_but_the_folder_itself_is_refused() {
    let homes = Homes::new();
    let link = homes.home.join("link");
    std::os::unix::fs::symlink(&homes.folder, &link).unwrap();
    let mut answer = homes.answer("antigravity", None);
    for folder in [link, homes.home.join("gone")] {
        answer.folder = folder.to_str().unwrap().into();
        assert!(homes.grant(&answer).is_err());
    }
    for account in [
        "../antigravity-work",
        "claude-work",
        "antigravity-work/x",
        "",
    ] {
        assert!(
            homes
                .grant(&homes.answer("antigravity", Some(account)))
                .is_err()
        );
    }
    assert!(homes.grant(&homes.answer("codex", None)).is_err());
    // A provider that never ran in the account has nowhere to keep it.
    std::fs::remove_file(homes.file("antigravity-spare", AGY)).unwrap();
    let nowhere = homes.answer("antigravity", Some("antigravity-spare"));
    assert!(homes.grant(&nowhere).is_err());
    assert!(!homes.file("antigravity-spare", AGY).exists());
    assert!(homes.grants().is_empty());
}

#[test]
fn a_codex_answer_is_written_in_that_home_and_taken_back() {
    for account in [None, Some("codex-work")] {
        let homes = Homes::new().with_codex();
        let at = |account: Option<&str>| match account {
            None => homes.file("", ".codex/config.toml"),
            Some(account) => homes.file(account, "config.toml"),
        };
        let other = account.map_or(Some("codex-work"), |_| None);
        let before = std::fs::read(at(other)).unwrap();
        let root = homes.file(account.unwrap_or_default(), "");
        assert!(crate::takes_folder_trust("codex", &root));
        let answer = homes.answer("codex", account);
        if homes.refuses_registered(&answer) {
            continue;
        }
        assert_eq!(homes.grant(&answer), Ok(true));
        let trusted = || crate::workspace_trusted("codex", &root, &homes.folder).unwrap();
        assert_eq!(trusted(), Ok(true));
        assert_eq!(homes.grants(), std::slice::from_ref(&answer));
        assert_eq!(std::fs::read(at(other)).unwrap(), before);
        let once = std::fs::read(at(account)).unwrap();
        assert_eq!(homes.grant(&answer), Ok(false));
        assert_eq!(std::fs::read(at(account)).unwrap(), once);
        assert_eq!(homes.grants(), std::slice::from_ref(&answer));
        homes.take_back(&answer).unwrap();
        assert_eq!(trusted(), Ok(false));
        let left = std::fs::read_to_string(at(account)).unwrap();
        assert_eq!(left.trim_end(), "# mine\nmodel = \"x\"");
    }
}

#[cfg(unix)]
#[test]
fn an_earlier_codex_answer_stays_in_its_account_until_taken_back() {
    let homes = Homes::new().with_codex();
    let old = homes.answer("codex", Some("codex-work"));
    let work = homes.file("codex-work", "config.toml");
    crate::codex_trust::trust_folder(&work, &old.folder).unwrap();
    TrustLedger::open(&homes.dure())
        .unwrap()
        .add_grant(&old)
        .unwrap();
    let prepare = |account| {
        let root = homes.file(account, "");
        std::fs::create_dir_all(&root).unwrap();
        crate::prepare_provider_profile_launch("codex", &homes.dure(), &homes.home, &root, None)
            .unwrap();
        crate::workspace_trusted("codex", &root, &homes.folder)
    };
    assert_eq!(prepare("codex-work"), Some(Ok(true)));
    assert_eq!(prepare("codex-spare"), Some(Ok(false)));
    assert_eq!(homes.grants(), std::slice::from_ref(&old));
    let shared = homes.answer("codex", None);
    assert_eq!(homes.grant(&shared), Ok(true));
    assert_eq!(prepare("codex-work"), Some(Ok(true)));
    assert_eq!(prepare("codex-spare"), Some(Ok(true)));
    homes.take_back(&shared).unwrap();
    assert_eq!(prepare("codex-work"), Some(Ok(true)));
    assert_eq!(prepare("codex-spare"), Some(Ok(false)));
    assert_eq!(homes.grants(), std::slice::from_ref(&old));
    homes.take_back(&old).unwrap();
    assert_eq!(prepare("codex-work"), Some(Ok(false)));
    assert!(homes.grants().is_empty());
}

/// Trust in a project reaches every provider, and each answer goes on its own.
#[test]
fn a_projects_answers_are_recorded_for_each_provider_and_taken_back() {
    let homes = Homes::new().with_codex();
    let folder = homes.folder.to_str().unwrap();
    let on_record = || crate::project_trust(&homes.dure(), &homes.home, &homes.folder).unwrap();
    let trust = |may: Result<(), String>| {
        grant_project_trust(&homes.dure(), &homes.home, folder, 7, move || may.clone())
    };
    assert_eq!(on_record(), ProjectTrust::Asked);
    let refused = trust(Err("changed".into())).unwrap_err();
    assert_eq!(refused.matches("changed").count(), 3, "{refused}");
    assert!(homes.grants().is_empty());
    assert_eq!(on_record(), ProjectTrust::Asked);

    trust(Ok(())).unwrap();
    assert_eq!(on_record(), ProjectTrust::Trusted);
    let answers = ["claude", "antigravity", "codex"].map(|provider| homes.answer(provider, None));
    assert_eq!(homes.grants(), answers);
    // Said again, it adds nothing.
    trust(Ok(())).unwrap();
    assert_eq!(homes.grants().len(), 3);
    for answer in &answers {
        homes.take_back(answer).unwrap();
    }
    assert!(homes.grants().is_empty());
    assert_eq!(on_record(), ProjectTrust::Asked);

    // Where the person refused one provider, it is no trust, though none asks.
    // Nor is it where no provider has a record.
    trust(Ok(())).unwrap();
    let refused = format!(
        "[projects.{}]\ntrust_level = \"untrusted\"\n",
        json!(folder)
    );
    std::fs::write(homes.file("", ".codex/config.toml"), refused).unwrap();
    assert_eq!(on_record(), ProjectTrust::Unknown);
    let none = tempfile::tempdir().unwrap();
    let nowhere = crate::project_trust(none.path(), none.path(), &homes.folder);
    assert_eq!(nowhere, Ok(ProjectTrust::Unknown));
}

/// With no record in the person's own login, their accounts have the answer.
#[test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
fn a_project_is_trusted_in_the_accounts_where_the_own_login_has_no_record() {
    let homes = Homes::new();
    std::fs::remove_file(homes.file("", AGY)).unwrap();
    std::fs::remove_file(homes.file("", ".claude.json")).unwrap();
    let folder = homes.folder.to_str().unwrap();
    grant_project_trust(&homes.dure(), &homes.home, folder, 7, || Ok(())).unwrap();
    for (provider, account) in [
        ("claude", "claude-work"),
        ("antigravity", "antigravity-work"),
        ("antigravity", "antigravity-spare"),
    ] {
        let trusted = crate::workspace_trusted(provider, &homes.file(account, ""), &homes.folder);
        assert_eq!(trusted, Some(Ok(true)), "{account}");
    }
    assert!(!homes.file("", AGY).exists());
}
