//! A settings file that was moved in from a folder others may change keeps what
//! that folder gave them. Dure writes settings as new, private files, so each
//! writer has to refuse it: otherwise what others wrote passes for the person's
//! own. `scripts/account-file-writers.test.mjs` lists the direct writes.

use super::windows_tests::{TrustRoot, give, others};
use super::*;

/// Puts `content` at `path` the way a file moved in from a shared folder stands
/// there.
fn move_in(root: &TrustRoot, path: &Path, content: &[u8]) {
    let shared = root.path().join("shared");
    if !shared.exists() {
        std::fs::create_dir(&shared).unwrap();
        others(&shared, Some("M"));
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(shared.join("moved"), content).unwrap();
    std::fs::rename(shared.join("moved"), path).unwrap();
    assert!(Entry::at(path).unwrap().others_may_write());
}

/// `write` refuses twice, and leaves the file and who may change it alone.
fn refuses(path: &Path, what: &str, write: impl Fn() -> Result<bool, String>) {
    let names = || {
        let mut names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != ".dure-trust.lock")
            .collect();
        names.sort();
        names
    };
    let before = (std::fs::read(path).unwrap(), names());
    for _ in 0..2 {
        let refused = write().expect_err(what);
        assert!(
            refused.starts_with(CHANGEABLE_BY_OTHERS),
            "{what}: {refused}"
        );
        assert_eq!((std::fs::read(path).unwrap(), names()), before, "{what}");
        assert!(Entry::at(path).unwrap().others_may_write(), "{what}");
    }
}

fn replace(path: &Path, old: Old, before_publish: impl FnOnce()) -> Result<bool, String> {
    let mut transaction = OverlayTransaction::default();
    let written = atomic_replace_regular_file(
        path,
        old,
        &mut transaction,
        &mut FaultInjection::default(),
        |file| file.write_all(b"new").map_err(|error| error.to_string()),
        || {
            before_publish();
            Ok(())
        },
    )?;
    transaction.commit()?;
    Ok(written)
}

/// The function every other writer here uses, whatever its caller checked.
#[test]
fn a_file_moved_in_from_a_shared_folder_is_not_replaced() {
    let root = TrustRoot::new().unwrap();
    let path = root.path().join("account/settings.json");
    move_in(&root, &path, b"theirs");
    refuses(&path, "replace", || replace(&path, Old::GoesOn, || ()));
    // The person's own is, unless others get at it while the new one is written.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "own").unwrap();
    assert!(replace(&path, Old::GoesOn, || others(&path, Some("M"))).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"own");
    others(&path, None);
    // Its owner can always change it again.
    give(&path, "*S-1-5-18");
    assert!(!Entry::at(&path).unwrap().others_may_write());
    let refused = replace(&path, Old::GoesOn, || ()).unwrap_err();
    assert!(
        refused.starts_with("credential_overlay_source_untrusted:"),
        "{refused}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"own");
    give(&path, &std::env::var("USERNAME").unwrap());
    assert_eq!(replace(&path, Old::GoesOn, || ()), Ok(true));
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    // A file that is written anew as a whole takes nothing over.
    std::fs::remove_file(&path).unwrap();
    move_in(&root, &path, b"theirs");
    assert_eq!(replace(&path, Old::IsDropped, || ()), Ok(true));
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    assert!(Entry::at(&path).unwrap().owner_only());
}

/// Every provider's answer about a folder, in the person's home and in an
/// account. A provider that is added to the table is covered too.
#[test]
fn no_provider_s_answer_is_written_into_a_file_moved_in_from_a_shared_folder() {
    let root = TrustRoot::new().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let project = dunce::canonicalize(&project).unwrap();
    let project = project.to_str().unwrap();
    for record in WORKSPACE_TRUST_RECORDS {
        let account = root
            .path()
            .join(format!(".dure/accounts/{}-work", record.provider));
        for home in [root.path(), &account] {
            let path = record.at(home);
            let what = |step: &str| format!("{step} {}", path.display());
            let empty: &[u8] = if record.provider == "codex" {
                b""
            } else {
                b"{}"
            };
            move_in(&root, &path, empty);
            refuses(&path, &what("trust"), || (record.trust)(&path, project));
            // The same file, made by the person, takes the answer.
            std::fs::remove_file(&path).unwrap();
            std::fs::write(&path, empty).unwrap();
            assert_eq!(
                (record.trust)(&path, project),
                Ok(true),
                "{}",
                what("trust")
            );
            let trusted = std::fs::read(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            move_in(&root, &path, &trusted);
            refuses(&path, &what("untrust"), || (record.untrust)(&path, project));
        }
    }
}
