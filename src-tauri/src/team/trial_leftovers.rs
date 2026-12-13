//! The internal trial's keys, which builds before #1441 kept in the login
//! keychain. Workspaces made in the trial don't move to the protected
//! keychain (ruled on #1682): they are made again. On a Mac that had the
//! trial, the first release that keeps keys in the protected keychain deletes
//! this app home's old items, by name and unread, and sets the trial's
//! records aside. It does so once. An item it may not delete without asking
//! is left, and a note in the app home says how to delete it.

use std::path::Path;

use super::keystore::{self, KeystoreError, Leftovers};
use super::record::RECORDS;

/// What a maintainer's trial offer leaves in the app home. Taking the offer
/// back keeps the file, so it also marks a Mac that had the trial earlier.
const TRIAL_FILE: &str = "phone-hub-team-trial.json";

/// Written once nothing is left, so later starts don't look again.
const SWEPT_FILE: &str = "team-trial-keys-swept";

/// Written when some are left: the command for each, by its exact name.
const NOTE_FILE: &str = "team-trial-keys-left.txt";

/// Where the trial's records go, beside the app home's records: their keys
/// are gone, so no build may hold them against an organization joined again.
const TRIAL_RECORDS: &str = "organizations-trial";

/// What became of the trial's leftovers at this start.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Swept {
    /// This Mac had no trial, or the trial's items are already gone.
    Nothing,
    /// So many were deleted, and none is left.
    Deleted(usize),
    /// So many were deleted, and so many are left: the note names them.
    Kept { deleted: usize, kept: usize },
    /// The keychain couldn't be searched. The next start tries again.
    Refused(KeystoreError),
}

/// Deletes this app home's trial leftovers, if this Mac had the trial, and
/// logs what it did.
pub(super) fn sweep(app_root: &Path) -> Swept {
    let swept = sweep_with(app_root, keystore::delete_login_keychain_leftovers);
    match &swept {
        Swept::Nothing | Swept::Deleted(0) => {}
        Swept::Deleted(count) => eprintln!(
            "team: deleted {count} item(s) the internal trial left in the login keychain; trial workspaces are made again (#1441)"
        ),
        Swept::Kept { deleted, kept } => eprintln!(
            "team: deleted {deleted} item(s) the internal trial left in the login keychain; {kept} more this build may not delete are named in {}",
            app_root.join(NOTE_FILE).display()
        ),
        Swept::Refused(error) => eprintln!(
            "team: the internal trial's items in the login keychain could not be looked for ({error}); Dure tries again at its next start"
        ),
    }
    swept
}

fn sweep_with(
    app_root: &Path,
    delete: impl FnOnce(&Path) -> Result<Option<Leftovers>, KeystoreError>,
) -> Swept {
    if !app_root.join(TRIAL_FILE).exists() || app_root.join(SWEPT_FILE).exists() {
        return Swept::Nothing;
    }
    let leftovers = match delete(app_root) {
        Ok(Some(leftovers)) => leftovers,
        // A build that still keeps keys in the login keychain neither looks
        // nor marks: the first one that keeps them in the protected keychain
        // still does.
        Ok(None) => return Swept::Nothing,
        Err(error) => return Swept::Refused(error),
    };
    set_records_aside(app_root);
    let note = app_root.join(NOTE_FILE);
    if leftovers.kept.is_empty() {
        let _ = std::fs::remove_file(&note);
    } else {
        let _ = std::fs::write(&note, note_text(&leftovers));
    }
    // Once, also when something is left: what a later build keeps in the
    // login keychain, with the release switch off, is never looked for. A
    // marker that couldn't be written only means one more look.
    let _ = std::fs::write(app_root.join(SWEPT_FILE), b"");
    if leftovers.kept.is_empty() {
        Swept::Deleted(leftovers.deleted)
    } else {
        Swept::Kept {
            deleted: leftovers.deleted,
            kept: leftovers.kept.len(),
        }
    }
}

/// Moves the records of the trial's workspaces aside, unread. Nothing is
/// deleted, and records already set aside are never written over.
fn set_records_aside(app_root: &Path) {
    let team = app_root.join("team");
    let (records, aside) = (team.join(RECORDS), team.join(TRIAL_RECORDS));
    if records.exists() && !aside.exists() {
        let _ = std::fs::rename(&records, &aside);
    }
}

/// The note: why the items are left, and one command per item by its exact
/// name, so no other app home's keys go with them. Each name and the
/// keychain's path are quoted for the shell, whatever they hold; a name with
/// a control character isn't put in a command at all.
fn note_text(leftovers: &Leftovers) -> String {
    let keychain = shell_quoted(&leftovers.keychain.to_string_lossy());
    let mut text = String::from(
        "Dure's internal trial kept team keys in the login keychain. Trial workspaces don't move to the\n\
         protected keychain (#1441), so Dure deletes these at start. It may not delete the ones below\n\
         without asking, for example because a development build made them. If you don't use them,\n\
         delete each one:\n\n",
    );
    let mut unusual = 0;
    for name in &leftovers.kept {
        if name.chars().any(char::is_control) {
            unusual += 1;
            continue;
        }
        text.push_str(&format!(
            "security delete-generic-password -s io.hebbian.ade.team -a {} {keychain}\n",
            shell_quoted(name)
        ));
    }
    if unusual > 0 {
        text.push_str(&format!(
            "\n{unusual} more have names with control characters. Keychain Access lists them under io.hebbian.ade.team.\n"
        ));
    }
    text
}

/// `text` as one word for a POSIX shell.
fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn left(deleted: usize, kept: &[&str]) -> Option<Leftovers> {
        Some(Leftovers {
            keychain: PathBuf::from("/Users/person/Library/Keychains/login.keychain-db"),
            deleted,
            kept: kept.iter().map(|name| name.to_string()).collect(),
        })
    }

    #[test]
    fn only_a_mac_that_had_the_trial_looks() {
        let root = tempfile::tempdir().unwrap();
        let never =
            |_: &Path| -> Result<Option<Leftovers>, KeystoreError> { panic!("no trial, no look") };
        assert_eq!(sweep_with(root.path(), never), Swept::Nothing);

        // An offer taken back keeps the file with `on: false`.
        std::fs::write(root.path().join(TRIAL_FILE), br#"{"on":false}"#).unwrap();
        assert_eq!(
            sweep_with(root.path(), |_| Err(KeystoreError::Unavailable)),
            Swept::Refused(KeystoreError::Unavailable)
        );
        assert!(!root.path().join(SWEPT_FILE).exists());
    }

    #[test]
    fn once_none_is_left_later_starts_don_t_look() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(TRIAL_FILE), b"{}").unwrap();
        assert_eq!(
            sweep_with(root.path(), |_| Ok(left(3, &[]))),
            Swept::Deleted(3)
        );
        let never =
            |_: &Path| -> Result<Option<Leftovers>, KeystoreError> { panic!("swept already") };
        assert_eq!(sweep_with(root.path(), never), Swept::Nothing);
    }

    /// A release without the access group keeps its keys in the login
    /// keychain, so it deletes nothing there and leaves no marker: the first
    /// entitled release on this Mac still sweeps.
    #[test]
    fn a_build_that_keeps_keys_in_the_login_keychain_neither_looks_nor_marks() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(TRIAL_FILE), b"{}").unwrap();
        assert_eq!(sweep_with(root.path(), |_| Ok(None)), Swept::Nothing);
        assert!(!root.path().join(SWEPT_FILE).exists());
        assert!(!root.path().join(NOTE_FILE).exists());
        assert_eq!(
            sweep_with(root.path(), |_| Ok(left(2, &[]))),
            Swept::Deleted(2)
        );
        assert!(root.path().join(SWEPT_FILE).exists());
    }

    #[test]
    fn what_is_left_is_named_one_command_each_until_it_is_gone() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(TRIAL_FILE), b"{}").unwrap();
        let kept = ["0f.seal.ab.1", "0f.cafe"];
        assert_eq!(
            sweep_with(root.path(), |_| Ok(left(2, &kept))),
            Swept::Kept {
                deleted: 2,
                kept: 2
            }
        );
        let note = std::fs::read_to_string(root.path().join(NOTE_FILE)).unwrap();
        let commands: Vec<&str> = note
            .lines()
            .filter(|line| line.starts_with("security "))
            .collect();
        assert_eq!(
            commands,
            [
                "security delete-generic-password -s io.hebbian.ade.team -a '0f.seal.ab.1' '/Users/person/Library/Keychains/login.keychain-db'",
                "security delete-generic-password -s io.hebbian.ade.team -a '0f.cafe' '/Users/person/Library/Keychains/login.keychain-db'",
            ]
        );
        // Once, also so: a later start doesn't look, and the note stays.
        assert!(root.path().join(SWEPT_FILE).exists());
        let never =
            |_: &Path| -> Result<Option<Leftovers>, KeystoreError> { panic!("swept already") };
        assert_eq!(sweep_with(root.path(), never), Swept::Nothing);
        assert!(root.path().join(NOTE_FILE).exists());
    }

    /// The trial's records go aside, unread: their keys are gone. Records
    /// set aside before are never written over.
    #[test]
    fn the_trial_s_records_go_aside() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(TRIAL_FILE), b"{}").unwrap();
        let team = root.path().join("team");
        std::fs::create_dir_all(team.join(RECORDS)).unwrap();
        std::fs::write(team.join(RECORDS).join("org-harbor"), b"trial").unwrap();
        assert_eq!(
            sweep_with(root.path(), |_| Ok(left(1, &[]))),
            Swept::Deleted(1)
        );
        assert!(!team.join(RECORDS).exists());
        assert_eq!(
            std::fs::read(team.join(TRIAL_RECORDS).join("org-harbor")).unwrap(),
            b"trial"
        );

        let again = tempfile::tempdir().unwrap();
        std::fs::write(again.path().join(TRIAL_FILE), b"{}").unwrap();
        let team = again.path().join("team");
        for (folder, text) in [(RECORDS, "new"), (TRIAL_RECORDS, "earlier")] {
            std::fs::create_dir_all(team.join(folder)).unwrap();
            std::fs::write(team.join(folder).join("org-harbor"), text).unwrap();
        }
        sweep_with(again.path(), |_| Ok(left(0, &[])));
        for (folder, text) in [(RECORDS, "new"), (TRIAL_RECORDS, "earlier")] {
            let kept = std::fs::read_to_string(team.join(folder).join("org-harbor")).unwrap();
            assert_eq!(kept, text);
        }
    }

    /// A name, or the keychain's path, can hold anything another program
    /// put there. Each stays one word when the person runs the command, and
    /// a name with a control character isn't put in one.
    #[cfg(unix)]
    #[test]
    fn a_name_in_the_note_is_one_word_whatever_it_holds() {
        let scratch = tempfile::tempdir().unwrap();
        let ran = scratch.path().join("ran");
        let name = format!("0f.x'; touch '{}'; echo '", ran.display());
        let keychain = scratch.path().join("it's.keychain-db");
        let leftovers = Leftovers {
            keychain: keychain.clone(),
            deleted: 0,
            kept: vec![name.clone(), "0f.line\nbreak".to_string()],
        };
        let note = note_text(&leftovers);
        let commands: Vec<&str> = note
            .lines()
            .filter(|line| line.starts_with("security "))
            .collect();
        assert_eq!(commands.len(), 1);
        assert!(note.contains("1 more have names with control characters"));
        // The words the shell makes of it, with `printf` standing in.
        let words = commands[0].replacen(
            "security delete-generic-password -s io.hebbian.ade.team -a ",
            "printf '%s\\n' ",
            1,
        );
        let printed = std::process::Command::new("sh")
            .args(["-c", &words])
            .output()
            .unwrap();
        assert!(printed.status.success());
        assert_eq!(
            String::from_utf8(printed.stdout).unwrap(),
            format!("{name}\n{}\n", keychain.display())
        );
        assert!(!ran.exists());
    }
}
