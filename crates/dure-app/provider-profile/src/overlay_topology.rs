//! Reviewed provider-profile overlay topology.

use super::{OverlayPolicy, require_canonical_entry, sync_parent_directory, typed_error};
use std::fs::{DirBuilder, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub(super) fn reserve_reviewed_sources(
    canonical: &Path,
    policy: &OverlayPolicy,
) -> Result<(), String> {
    for name in policy.shared_directories {
        reserve_directory(&canonical.join(name))?;
    }
    for name in policy.append_files {
        reserve_append_file(&canonical.join(name))?;
    }
    Ok(())
}

/// What the overlay found at one reviewed shared entry of a profile.
pub(super) enum SharedEntry {
    /// The overlay published the shared link now.
    Linked,
    /// The shared link was already in place.
    Unchanged,
    /// The profile's own entry, or a link elsewhere, holds the place, as after
    /// the provider ran with the profile as its home. The overlay never
    /// merges, replaces or removes it. Carries the refusal code.
    Blocked(&'static str),
}

/// The longest run of names one refusal lists before counting the rest, so
/// it stays a short line within the backend's public check of 240 bytes.
const LISTED_NAME_BYTES: usize = 80;

/// The shared entries one preparation linked, and those it found blocked.
/// Every entry is inspected before refusing, so one refusal names each folder
/// or file to move, not only the first.
#[derive(Default)]
pub(super) struct SharedEntries {
    linked: Vec<String>,
    blocked: Vec<&'static str>,
    blocked_code: Option<&'static str>,
}

impl SharedEntries {
    pub(super) fn record(&mut self, name: &'static str, entry: SharedEntry) {
        match entry {
            SharedEntry::Linked => self.linked.push(name.to_string()),
            SharedEntry::Unchanged => {}
            SharedEntry::Blocked(code) => {
                self.blocked_code.get_or_insert(code);
                // A nested path is named by its top folder: moving that out
                // clears it, and the name stays free of path separators.
                let folder = name.split('/').next().unwrap_or(name);
                if !self.blocked.contains(&folder) {
                    self.blocked.push(folder);
                }
            }
        }
    }

    /// The linked entries, or one refusal naming every blocked entry under
    /// the first one's code, which the app's account recovery reads.
    pub(super) fn into_linked(self) -> Result<Vec<String>, String> {
        let Some(code) = self.blocked_code else {
            return Ok(self.linked);
        };
        Err(typed_error(
            code,
            format!(
                "the account folder has its own {} where Dure links the shared ones from \
                 the provider's home; move them out of the folder and try again",
                listed_names(&self.blocked)
            ),
        ))
    }
}

/// "a, b and c", or "a, b and 3 more" once the names pass the byte budget.
fn listed_names(names: &[&str]) -> String {
    let mut bytes = 0;
    let listed = names
        .iter()
        .take_while(|name| {
            bytes += name.len() + ", ".len();
            bytes <= LISTED_NAME_BYTES + ", ".len()
        })
        .count()
        .max(1);
    match names.split_at(listed) {
        ([only], []) => (*only).to_string(),
        ([shown @ .., last], []) => format!("{} and {last}", shown.join(", ")),
        (shown, hidden) => format!("{} and {} more", shown.join(", "), hidden.len()),
    }
}

pub(super) fn reserve_directory(path: &Path) -> Result<(), String> {
    let created = match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {
                    if let Err(error) =
                        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                    {
                        let _ = std::fs::remove_dir(path);
                        return Err(typed_error(
                            "credential_overlay_io",
                            format!("secure canonical shared directory: {error}"),
                        ));
                    }
                    true
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
                Err(error) => {
                    return Err(typed_error(
                        "credential_overlay_io",
                        format!("reserve canonical shared directory: {error}"),
                    ));
                }
            }
        }
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect canonical shared directory: {error}"),
            ));
        }
    };
    require_canonical_entry(path, true)?;
    if created {
        sync_parent_directory(path)?;
    }
    Ok(())
}

fn reserve_append_file(path: &Path) -> Result<(), String> {
    let created = match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)
            {
                Ok(file) => {
                    if let Err(error) =
                        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(path);
                        return Err(typed_error(
                            "credential_overlay_io",
                            format!("secure canonical append file: {error}"),
                        ));
                    }
                    if let Err(error) = file.sync_all() {
                        drop(file);
                        let _ = std::fs::remove_file(path);
                        return Err(typed_error(
                            "credential_overlay_io",
                            format!("sync canonical append file: {error}"),
                        ));
                    }
                    true
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
                Err(error) => {
                    return Err(typed_error(
                        "credential_overlay_io",
                        format!("reserve canonical append file: {error}"),
                    ));
                }
            }
        }
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect canonical append file: {error}"),
            ));
        }
    };
    require_canonical_entry(path, false)?;
    if created {
        sync_parent_directory(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{
        CODEX_APPEND_FILES, CODEX_SHARED_DIRECTORIES, prepare_claude_overlay,
        prepare_codex_overlay_for_test,
    };
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    const MOVE_OUT: &str = "where Dure links the shared ones from the provider's home; \
                            move them out of the folder and try again";

    fn has_no_entry(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_err()
    }

    #[test]
    fn empty_canonical_profile_reserves_exact_topology_before_provider_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();

        prepare_codex_overlay_for_test(&home, &account, None).unwrap();

        let canonical = std::fs::canonicalize(canonical).unwrap();
        for name in CODEX_SHARED_DIRECTORIES {
            let source = canonical.join(name);
            let source_metadata = std::fs::symlink_metadata(&source).unwrap();
            assert!(source_metadata.is_dir());
            assert!(!source_metadata.file_type().is_symlink());
            assert_eq!(source_metadata.permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::read_link(account.join(name)).unwrap(), source);
        }
        for name in CODEX_APPEND_FILES {
            let source = std::fs::metadata(canonical.join(name)).unwrap();
            let overlay = std::fs::metadata(account.join(name)).unwrap();
            assert_eq!((source.dev(), source.ino()), (overlay.dev(), overlay.ino()));
            assert_eq!(source.permissions().mode() & 0o777, 0o600);
        }

        std::fs::write(account.join("sessions/provider-created"), b"shared").unwrap();
        assert_eq!(
            std::fs::read(canonical.join("sessions/provider-created")).unwrap(),
            b"shared"
        );
    }

    #[test]
    fn existing_codex_profile_converges_onto_canonical_standalone_tooling() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("auth.json"), b"canonical auth").unwrap();
        std::fs::write(account.join("auth.json"), b"work auth").unwrap();

        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
        assert!(!account.join("packages").exists());

        let standalone = canonical.join("packages/standalone");
        std::fs::create_dir_all(standalone.join("current")).unwrap();
        std::fs::write(standalone.join("current/codex"), b"provider binary").unwrap();

        let interrupted = prepare_codex_overlay_for_test(&home, &account, Some(2)).unwrap_err();
        assert!(interrupted.starts_with("credential_overlay_fault_injected:"));
        assert!(!account.join("packages").exists());

        prepare_codex_overlay_for_test(&home, &account, None).unwrap();

        assert_eq!(
            std::fs::read_link(account.join("packages/standalone")).unwrap(),
            std::fs::canonicalize(standalone).unwrap()
        );
        assert_eq!(
            std::fs::read(account.join("packages/standalone/current/codex")).unwrap(),
            b"provider binary"
        );
        assert_eq!(
            std::fs::read(account.join("auth.json")).unwrap(),
            b"work auth"
        );
        assert_eq!(
            std::fs::read(canonical.join("auth.json")).unwrap(),
            b"canonical auth"
        );

        let second_account = home.join(".dure/accounts/codex-personal");
        std::fs::create_dir(&second_account).unwrap();
        prepare_codex_overlay_for_test(&home, &second_account, None).unwrap();
        assert_eq!(
            std::fs::read_link(second_account.join("packages/standalone")).unwrap(),
            std::fs::canonicalize(canonical.join("packages/standalone")).unwrap()
        );
    }

    #[test]
    fn canonical_tooling_rejects_a_symlinked_parent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        let external_packages = tmp.path().join("external-packages");
        std::fs::create_dir(&external_packages).unwrap();
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::os::unix::fs::symlink(&external_packages, canonical.join("packages")).unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert!(error.starts_with("credential_overlay_source_untrusted:"));
        assert!(!account.join("packages").exists());
    }

    #[test]
    fn private_entry_cannot_claim_an_absent_canonical_shared_path() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(account.join("sessions")).unwrap();
        std::fs::write(account.join("sessions/private"), b"preserve").unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert!(error.starts_with("credential_overlay_wrong_type:"));
        assert_eq!(
            std::fs::read(account.join("sessions/private")).unwrap(),
            b"preserve"
        );
        assert!(canonical.join("sessions").is_dir());
    }

    /// The provider started with the profile as its own home leaves real
    /// folders and history where the overlay links the shared ones. A single
    /// refusal names every entry to move, publishes nothing and keeps them.
    #[test]
    fn a_profile_the_provider_ran_in_names_every_entry_to_move_out() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".claude");
        let account = home.join(".dure/accounts/claude-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(account.join("projects/-work")).unwrap();
        std::fs::write(account.join("projects/-work/turn.jsonl"), b"own turn").unwrap();
        std::fs::create_dir_all(account.join("plugins/store")).unwrap();
        std::fs::create_dir(account.join("sessions")).unwrap();
        std::fs::write(account.join("history.jsonl"), b"own history").unwrap();

        let error = prepare_claude_overlay(&home, &account, None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "credential_overlay_wrong_type: the account folder has its own plugins, \
                 projects, sessions and history.jsonl {MOVE_OUT}"
            )
        );
        assert!(has_no_entry(&account.join("agents")));
        assert!(has_no_entry(&account.join("skills")));
        assert_eq!(
            std::fs::read(account.join("projects/-work/turn.jsonl")).unwrap(),
            b"own turn"
        );
        assert_eq!(
            std::fs::read(account.join("history.jsonl")).unwrap(),
            b"own history"
        );

        let moved = tmp.path().join("moved");
        std::fs::create_dir(&moved).unwrap();
        for name in ["plugins", "projects", "sessions", "history.jsonl"] {
            std::fs::rename(account.join(name), moved.join(name)).unwrap();
        }
        prepare_claude_overlay(&home, &account, None).unwrap();
        assert_eq!(
            std::fs::read_link(account.join("projects")).unwrap(),
            std::fs::canonicalize(canonical.join("projects")).unwrap()
        );
    }

    /// Mixed refusals keep the first entry's code, which the app's recovery
    /// reads, and a nested shared path is named by the folder to move.
    #[test]
    fn a_refusal_keeps_the_first_code_and_names_nested_paths_by_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(canonical.join("packages/standalone")).unwrap();
        std::fs::create_dir_all(account.join("packages/standalone")).unwrap();
        std::fs::create_dir_all(account.join("sessions")).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, account.join("plugins")).unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "credential_overlay_wrong_target: the account folder has its own plugins, \
                 sessions and packages {MOVE_OUT}"
            )
        );
        assert!(has_no_entry(&account.join("memories")));
        assert!(account.join("packages/standalone").is_dir());
    }

    /// Every reviewed entry blocked still fits one short line the backend
    /// passes to the client, so the refusal never degrades to its bare code.
    #[test]
    fn a_long_list_of_entries_to_move_stays_one_bounded_line() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        for name in CODEX_SHARED_DIRECTORIES {
            std::fs::create_dir_all(account.join(name)).unwrap();
        }
        for name in CODEX_APPEND_FILES {
            std::fs::write(account.join(name), b"own").unwrap();
        }

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "credential_overlay_wrong_type: the account folder has its own attachments, \
                 memories, plugins, rules, sessions, shell_snapshots, skills and 3 more \
                 {MOVE_OUT}"
            )
        );
    }
}
