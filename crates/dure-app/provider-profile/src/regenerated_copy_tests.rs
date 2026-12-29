use super::*;
use crate::overlay_topology::{check_links, link_shared_state};
use crate::prepare_codex_overlay_for_test;
use dure_private_files::{folder_link_leads_to, link_folder};

/// A Codex account's folder and the home whose `.codex` it shares.
fn codex_account(tmp: &Path) -> (PathBuf, PathBuf) {
    let home = tmp.join("home");
    let account = home.join(".dure/accounts/codex-work");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(account.join("auth.json"), b"{}\n").unwrap();
    (home, account)
}

/// Codex's system skills, as its App Server leaves them in a folder it ran in.
fn codex_copy(account: &Path) {
    let system = account.join("skills/.system");
    std::fs::create_dir_all(system.join("imagegen")).unwrap();
    std::fs::write(system.join(".codex-system-skills.marker"), b"0.180.0\n").unwrap();
    std::fs::write(system.join("imagegen/SKILL.md"), b"skill").unwrap();
}

fn kept_copies(account: &Path) -> Vec<PathBuf> {
    let mut kept = std::fs::read_dir(account)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("skills.codex-system-"))
        })
        .collect::<Vec<_>>();
    kept.sort();
    kept
}

/// Every path under `folder` with what it is, without following links.
fn listing(folder: &Path) -> Vec<(PathBuf, bool, bool)> {
    let mut found = Vec::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(directory) = waiting.pop() {
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            let metadata = std::fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                waiting.push(path.clone());
            }
            found.push((path, metadata.is_dir(), metadata.file_type().is_symlink()));
        }
    }
    found.sort();
    found
}

fn link_file(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(target, link)
}

fn linked_to_the_shared_skills(home: &Path, account: &Path) -> bool {
    let shared = std::fs::canonicalize(home.join(".codex"))
        .unwrap()
        .join("skills");
    folder_link_leads_to(&account.join("skills"), &shared).unwrap_or(false)
}

#[test]
fn a_launch_sets_codex_s_own_skills_aside_and_links_the_shared_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, account) = codex_account(tmp.path());
    codex_copy(&account);
    take_reported();

    check_links("codex", &home, &account).unwrap();
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();

    assert!(linked_to_the_shared_skills(&home, &account));
    let kept = kept_copies(&account);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        std::fs::read(kept[0].join(".system/imagegen/SKILL.md")).unwrap(),
        b"skill"
    );
    assert!(
        kept[0]
            .join(".system/.codex-system-skills.marker")
            .is_file()
    );
    assert_eq!(take_reported(), [SetAside::CodexSystemSkills]);

    // The next launch finds the link and has nothing to set aside.
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    assert!(take_reported().is_empty());
    assert_eq!(kept_copies(&account), kept);
}

#[test]
fn the_usage_check_sets_the_copy_aside_as_a_launch_does() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, account) = codex_account(tmp.path());
    codex_copy(&account);
    take_reported();

    link_shared_state("codex", &home, &account).unwrap();

    assert!(linked_to_the_shared_skills(&home, &account));
    assert_eq!(kept_copies(&account).len(), 1);
    assert_eq!(take_reported(), [SetAside::CodexSystemSkills]);
    check_links("codex", &home, &account).unwrap();
}

/// Gives an account's folder content of its own.
type Shape = fn(&Path);

#[test]
fn any_other_content_of_the_folder_s_own_is_refused_as_before() {
    let shapes: [(&str, Shape); 7] = [
        ("an entry beside .system", |account| {
            codex_copy(account);
            std::fs::write(account.join("skills/mine.md"), b"mine").unwrap();
        }),
        (".system without the marker", |account| {
            codex_copy(account);
            std::fs::remove_file(account.join("skills/.system/.codex-system-skills.marker"))
                .unwrap();
        }),
        ("the marker as a link", |account| {
            codex_copy(account);
            let marker = account.join("skills/.system/.codex-system-skills.marker");
            std::fs::remove_file(&marker).unwrap();
            std::fs::write(account.join("elsewhere"), b"0.180.0\n").unwrap();
            link_file(&account.join("elsewhere"), &marker).unwrap();
        }),
        ("the marker as a directory", |account| {
            codex_copy(account);
            let marker = account.join("skills/.system/.codex-system-skills.marker");
            std::fs::remove_file(&marker).unwrap();
            std::fs::create_dir(marker).unwrap();
        }),
        (".system as a link", |account| {
            let elsewhere = account.join("elsewhere/.system");
            std::fs::create_dir_all(&elsewhere).unwrap();
            std::fs::write(elsewhere.join(".codex-system-skills.marker"), b"").unwrap();
            std::fs::create_dir(account.join("skills")).unwrap();
            link_folder(&elsewhere, &account.join("skills/.system")).unwrap();
        }),
        ("a file named skills", |account| {
            std::fs::write(account.join("skills"), b"mine").unwrap();
        }),
        ("the same shape under another shared name", |account| {
            let system = account.join("rules/.system");
            std::fs::create_dir_all(&system).unwrap();
            std::fs::write(system.join(".codex-system-skills.marker"), b"").unwrap();
        }),
    ];
    for (shape, make) in shapes {
        let tmp = tempfile::tempdir().unwrap();
        let (home, account) = codex_account(tmp.path());
        make(&account);
        let before = listing(&account);
        take_reported();

        let refused = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert!(
            refused.starts_with("credential_overlay_wrong_type:"),
            "{shape}: {refused}"
        );
        assert!(check_links("codex", &home, &account).is_err(), "{shape}");
        let after = listing(&account)
            .into_iter()
            .filter(|(path, _, _)| !path.ends_with(".overlay-locks"))
            .collect::<Vec<_>>();
        assert_eq!(after, before, "{shape}");
        assert!(take_reported().is_empty(), "{shape}");
    }
}

#[test]
fn an_interrupted_launch_puts_the_copy_back_where_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, account) = codex_account(tmp.path());
    codex_copy(&account);
    let copy = Entry::at(&account.join("skills")).unwrap();
    take_reported();
    // Each launch stops at its next step until one gets through.
    let mut stopped = 0;
    for fail_after in 1.. {
        let Err(error) = prepare_codex_overlay_for_test(&home, &account, Some(fail_after)) else {
            break;
        };
        assert!(
            error.starts_with("credential_overlay_fault_injected:"),
            "{error}"
        );
        stopped += 1;
        let back = Entry::at(&account.join("skills")).unwrap();
        assert!(back.metadata().is_dir() && !back.is_link());
        assert_eq!(back.id(), copy.id());
        assert!(account.join("skills/.system/imagegen/SKILL.md").is_file());
        assert!(
            kept_copies(&account).is_empty(),
            "stopped after {fail_after}"
        );
        assert!(take_reported().is_empty());
    }
    assert!(stopped > 6, "{stopped}");
    assert!(linked_to_the_shared_skills(&home, &account));
    assert_eq!(kept_copies(&account).len(), 1);
    assert_eq!(take_reported(), [SetAside::CodexSystemSkills]);
}

#[test]
fn a_copy_that_changed_after_its_inspection_is_not_moved() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, account) = codex_account(tmp.path());
    codex_copy(&account);
    let policy = crate::reviewed_overlay_policy("codex").unwrap();
    let entries = crate::overlay_topology::SharedEntries::inspect(&home, &account, policy).unwrap();
    std::fs::write(account.join("skills/mine.md"), b"mine").unwrap();
    let before = listing(&account);
    take_reported();

    let mut transaction = crate::OverlayTransaction::default();
    let refused = crate::overlay_topology::publish_shared_links(
        &home,
        &account,
        policy,
        entries,
        &mut transaction,
        &mut crate::FaultInjection::default(),
    )
    .unwrap_err();
    drop(transaction);

    assert!(
        refused.starts_with("credential_overlay_wrong_type:"),
        "{refused}"
    );
    assert_eq!(listing(&account), before);
    assert!(take_reported().is_empty());
}

#[test]
fn a_copy_that_cannot_go_back_stays_set_aside_and_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, account) = codex_account(tmp.path());
    codex_copy(&account);
    let skills = account.join("skills");
    let set_aside = CODEX_SYSTEM_SKILLS.set_aside(&skills).unwrap();
    take_reported();
    // Codex, run outside the profile lock, wrote a new copy in its place.
    codex_copy(&account);

    set_aside.restore();

    assert_eq!(kept_copies(&account).len(), 1);
    // The new copy keeps its place; the old one stays beside it.
    assert!(skills.join(".system/.codex-system-skills.marker").is_file());
    assert_eq!(take_reported(), [SetAside::CodexSystemSkills]);
}

#[test]
fn a_kept_name_already_taken_is_never_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, account) = codex_account(tmp.path());
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for taken in [seconds, seconds + 1] {
        std::fs::create_dir(account.join(format!("skills.codex-system-{taken}"))).unwrap();
    }
    codex_copy(&account);

    let set_aside = CODEX_SYSTEM_SKILLS
        .set_aside(&account.join("skills"))
        .unwrap();

    let kept = kept_copies(&account);
    assert_eq!(kept.len(), 3, "{kept:?}");
    let holding_it = kept
        .iter()
        .filter(|kept| kept.join(".system/.codex-system-skills.marker").is_file())
        .count();
    assert_eq!(holding_it, 1);
    assert!(set_aside.put_back());
}
