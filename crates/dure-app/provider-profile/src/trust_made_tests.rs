use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::trust_grants::tests::{AGY, Homes};
use crate::{
    FolderTrustGrant, TrustAnsweredOn, claude_shared_state, grant_folder_trust,
    prune_worktree_trust, trust_project, workspace_trusted,
};

/// What a caller creates for one agent, private to the user.
fn make(homes: &Homes, name: &str) -> PathBuf {
    let folder = homes.home.join("Dure").join("Agents").join(name);
    crate::platform::private_folders(folder.parent().unwrap()).unwrap();
    dure_private_files::create_private_directory(&folder).unwrap();
    folder
}

fn trust(
    homes: &Homes,
    agent: &str,
    provider: &str,
    account: Option<&str>,
    folder: &Path,
) -> Result<bool, String> {
    trust_made_folder(&homes.dure(), &homes.home, agent, provider, account, folder)
}

fn trusted(homes: &Homes, provider: &str, account: &str, folder: &Path) -> bool {
    workspace_trusted(provider, &homes.file(account, ""), folder)
        .unwrap()
        .unwrap()
}

fn made(homes: &Homes) -> Vec<MadeFolder> {
    let ledger = TrustLedger::existing(&homes.dure()).unwrap();
    ledger.map_or(Vec::new(), |ledger| ledger.made().unwrap())
}

/// What removing the agent does.
fn take_back(homes: &Homes, agent: &str) -> Result<(), String> {
    assert_eq!(end_made_trust(&homes.dure(), agent), Ok(true));
    prune_worktree_trust(&homes.dure(), &homes.home)
}

fn prune(homes: &Homes) {
    prune_worktree_trust(&homes.dure(), &homes.home).unwrap();
}

const PROVIDERS: [(&str, Option<&str>); 6] = [
    ("codex", None),
    ("codex", Some("codex-work")),
    ("antigravity", None),
    ("antigravity", Some("antigravity-work")),
    ("claude", None),
    ("claude", Some("claude-work")),
];

#[test]
fn a_made_folder_is_trusted_alone_until_its_agent_is_removed() {
    for (provider, account) in PROVIDERS {
        let homes = Homes::new().with_codex();
        let (first, second) = (make(&homes, "first"), make(&homes, "second"));
        let at = account.unwrap_or_default();
        if cfg!(windows) && account.is_some() {
            let refused = crate::require_multiple_accounts().unwrap_err();
            assert_eq!(
                trust(&homes, "agent-1", provider, account, &first),
                Err(refused)
            );
            assert!(!trusted(&homes, provider, at, &first));
            assert!(made(&homes).is_empty());
            continue;
        }
        assert_eq!(
            trust(&homes, "agent-1", provider, account, &first),
            Ok(true)
        );
        assert!(trusted(&homes, provider, at, &first));
        // Neither another agent's folder nor the one above comes with it.
        assert!(!trusted(&homes, provider, at, &second));
        assert!(!trusted(&homes, provider, at, first.parent().unwrap()));
        prune(&homes);
        assert!(trusted(&homes, provider, at, &first), "{provider} {at}");

        assert_eq!(
            trust(&homes, "agent-2", provider, account, &second),
            Ok(true)
        );
        take_back(&homes, "agent-1").unwrap();
        assert!(!trusted(&homes, provider, at, &first), "{provider} {at}");
        assert!(trusted(&homes, provider, at, &second), "{provider} {at}");
        assert_eq!(made(&homes).len(), 1);
    }
    let homes = Homes::new();
    let folder = make(&homes, "other");
    assert_eq!(trust(&homes, "agent-1", "other", None, &folder), Ok(false));
    assert!(made(&homes).is_empty());
}

#[test]
fn trust_goes_with_the_folder_and_stays_out_of_the_one_in_its_place() {
    for (provider, account) in PROVIDERS {
        let homes = Homes::new().with_codex();
        let folder = make(&homes, "agent");
        let at = account.unwrap_or_default();
        let result = trust(&homes, "agent-1", provider, account, &folder);
        if cfg!(windows) && account.is_some() {
            let refused = crate::require_multiple_accounts().unwrap_err();
            assert_eq!(result, Err(refused));
            assert!(made(&homes).is_empty());
            continue;
        }
        result.unwrap();
        // Moved, not removed, so that the new one is surely another directory.
        std::fs::rename(&folder, homes.home.join("moved")).unwrap();
        make(&homes, "agent");
        settle_made_trust(&homes.dure(), &homes.home, &folder).unwrap();
        assert!(!trusted(&homes, provider, at, &folder), "{provider} {at}");
        assert!(made(&homes).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn only_a_private_folder_nobody_else_can_replace_is_trusted() {
    use std::os::unix::fs::PermissionsExt;
    let homes = Homes::new();
    let refused = |folder: &Path| {
        assert!(trust(&homes, "agent-1", "claude", None, folder).is_err());
        assert!(!trusted(&homes, "claude", "", folder));
        assert!(made(&homes).is_empty());
    };
    let open = |folder: &Path, mode| {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let folder = make(&homes, "agent");
    open(&folder, 0o755);
    refused(&folder);
    open(&folder, 0o700);
    open(folder.parent().unwrap(), 0o777);
    refused(&folder);
    open(folder.parent().unwrap(), 0o700);
    let link = folder.with_file_name("link");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    refused(&link);
    assert_eq!(trust(&homes, "agent-1", "claude", None, &folder), Ok(true));
}

#[test]
fn what_the_person_does_with_the_entry_stays_theirs() {
    let homes = Homes::for_project();
    let folder = make(&homes, "agent");
    trust(&homes, "agent-1", "antigravity", None, &folder).unwrap();
    // They took it out, then trusted the folder themselves.
    homes.put("", AGY, &json!({"trustedWorkspaces": ["/theirs"]}));
    prune(&homes);
    assert!(made(&homes).is_empty());
    homes.put("", AGY, &json!({"trustedWorkspaces": [folder]}));
    assert_eq!(end_made_trust(&homes.dure(), "agent-1"), Ok(false));
    prune(&homes);
    assert!(trusted(&homes, "antigravity", "", &folder));

    // They chose it as a project.
    let chosen = make(&homes, "chosen");
    trust(&homes, "agent-2", "claude", None, &chosen).unwrap();
    trust_project(&homes.dure(), &homes.home, &chosen).unwrap();
    assert_eq!(end_made_trust(&homes.dure(), "agent-2"), Ok(false));
    prune(&homes);
    assert!(trusted(&homes, "claude", "", &chosen));
}

#[test]
fn copies_on_other_accounts_go_with_it() {
    let homes = Homes::new();
    let folder = make(&homes, "agent");
    trust(&homes, "agent-1", "antigravity", None, &folder).unwrap();
    let spare = homes.file("antigravity-spare", "");
    let carried =
        crate::carry_account_trust("antigravity", &spare, &homes.dure(), &homes.home, &folder);
    if cfg!(windows) {
        let refused = crate::require_multiple_accounts().unwrap_err();
        assert_eq!(carried, Err(refused));
        assert!(!trusted(
            &homes,
            "antigravity",
            "antigravity-spare",
            &folder
        ));
        take_back(&homes, "agent-1").unwrap();
        assert!(made(&homes).is_empty());
        return;
    }
    assert_eq!(carried, Ok(true), "its agent moved to that account");
    take_back(&homes, "agent-1").unwrap();
    assert!(!trusted(
        &homes,
        "antigravity",
        "antigravity-spare",
        &folder
    ));

    let folder = make(&homes, "claude");
    trust(&homes, "agent-2", "claude", Some("claude-work"), &folder).unwrap();
    let accounts = homes.dure().join("accounts");
    let converge = || claude_shared_state::converge(&homes.home, &accounts, None, None).unwrap();
    converge();
    take_back(&homes, "agent-2").unwrap();
    converge();
    for account in ["", "claude-work"] {
        assert!(!trusted(&homes, "claude", account, &folder), "{account}");
    }
}

/// An entry that can't be taken out when its agent is removed goes later.
#[test]
fn a_take_back_that_failed_is_tried_again() {
    let homes = Homes::new();
    let folder = make(&homes, "agent");
    trust(&homes, "agent-1", "antigravity", None, &folder).unwrap();
    let written = homes.read("", AGY);
    homes.put("", AGY, &json!({"trustedWorkspaces": "unreadable"}));
    assert!(take_back(&homes, "agent-1").is_err());
    homes.put("", AGY, &written);
    assert!(trusted(&homes, "antigravity", "", &folder));
    prune(&homes);
    assert!(!trusted(&homes, "antigravity", "", &folder));
    assert!(made(&homes).is_empty());
}

/// Claude's accounts share the entry, which outlives the one it was made in.
#[test]
fn removing_the_account_first_leaves_nothing_behind() {
    let homes = Homes::new();
    let folder = make(&homes, "agent");
    let result = trust(&homes, "agent-1", "claude", Some("claude-work"), &folder);
    if cfg!(windows) {
        let refused = crate::require_multiple_accounts().unwrap_err();
        assert_eq!(result, Err(refused));
        assert!(made(&homes).is_empty());
        return;
    }
    result.unwrap();
    let accounts = homes.dure().join("accounts");
    claude_shared_state::converge(&homes.home, &accounts, None, None).unwrap();
    std::fs::rename(accounts.join("claude-work"), homes.home.join("removed")).unwrap();
    prune(&homes);
    assert!(trusted(&homes, "claude", "", &folder), "its agent goes on");
    take_back(&homes, "agent-1").unwrap();
    assert!(!trusted(&homes, "claude", "", &folder));
    assert!(made(&homes).is_empty());
}

/// The person answered for the folder that took its place: that is theirs, also
/// while an entry in another account can't be taken out.
#[test]
fn an_answer_for_the_folder_in_its_place_stays() {
    let homes = Homes::new();
    let folder = make(&homes, "agent");
    trust(&homes, "agent-1", "claude", None, &folder).unwrap();
    std::fs::rename(&folder, homes.home.join("moved")).unwrap();
    make(&homes, "agent");
    std::fs::write(homes.file("claude-work", ".claude.json"), "{").unwrap();
    let settle = || settle_made_trust(&homes.dure(), &homes.home, &folder);
    #[cfg(unix)]
    assert!(settle().is_err());
    // A broken record in a different account cannot block the default login.
    #[cfg(windows)]
    assert_eq!(settle(), Ok(()));
    assert!(!trusted(&homes, "claude", "", &folder));
    let answer = FolderTrustGrant {
        provider: "claude".into(),
        account: None,
        folder: folder.to_str().unwrap().into(),
        answered_on: TrustAnsweredOn::Window,
        phone: None,
        at_ms: 7,
    };
    let granted = grant_folder_trust(&homes.dure(), &homes.home, &answer, || Ok(()));
    assert_eq!(granted, Ok(true));
    assert_eq!(settle(), Ok(()));
    prune(&homes);
    assert!(trusted(&homes, "claude", "", &folder));
}

/// Folders and agents without a row don't wait for the ledger, or fail with it.
#[cfg(unix)]
#[test]
fn a_ledger_that_cannot_be_used_stops_nothing_else() {
    let homes = Homes::new();
    let elsewhere = homes.home.join("ledger");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("antigravity.json"), "{").unwrap();
    std::os::unix::fs::symlink(&elsewhere, homes.dure().join("worktree-trust")).unwrap();
    let settled = settle_made_trust(&homes.dure(), &homes.home, &homes.home);
    assert_eq!(settled, Ok(()));
    assert_eq!(end_made_trust(&homes.dure(), "agent-1"), Ok(false));
}

#[test]
fn first_setup_needs_no_settings_to_trust_only_the_made_folder() {
    for account in [None, Some("antigravity-work")] {
        if cfg!(windows) && account.is_some() {
            continue;
        }
        let homes = Homes::new();
        let at = account.unwrap_or_default();
        let settings = homes.file(at, AGY);
        std::fs::remove_file(&settings).unwrap();
        let folder = make(&homes, "new");
        assert_eq!(
            trust(&homes, "one", "antigravity", account, &folder),
            Ok(true)
        );
        assert_eq!(homes.read(at, AGY), json!({"trustedWorkspaces": [folder]}));
        assert!(
            !settings
                .parent()
                .unwrap()
                .join("cache/onboarding.json")
                .exists()
        );
        take_back(&homes, "one").unwrap();
        assert!(!trusted(&homes, "antigravity", at, &folder));
    }
}
