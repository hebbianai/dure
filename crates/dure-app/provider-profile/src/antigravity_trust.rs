//! The folders Antigravity's CLI (`agy`) trusts, in its own record.

use std::fs::{File, Permissions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde_json::Value;

use super::{
    FaultInjection, OverlayTransaction, atomic_replace_regular_file, read_settings_file,
    require_owned_real_directory,
};

/// The largest settings document read; agy's is a few kilobytes.
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

const TRUSTED_FOLDERS: &str = "trustedWorkspaces";

/// How long an agent's start waits for another's write to the settings.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// Whether agy trusts `workspace`: its `settings.json` lists that exact folder
/// in `trustedWorkspaces`, where agy records each folder a person trusts at
/// its prompt. agy 1.5.30 asks again in a folder below a trusted one, so a
/// listed parent does not count. A missing record trusts nothing. This never
/// accepts the prompt itself.
pub(crate) fn workspace_trusted(settings: &Path, workspace: &Path) -> Result<bool, String> {
    let source = match std::fs::metadata(settings) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
        Ok(metadata) if !metadata.is_file() || metadata.len() > MAX_SETTINGS_BYTES => {
            return Err("agy settings are not a readable settings file".into());
        }
        Ok(_) => std::fs::read(settings).map_err(|error| error.to_string())?,
    };
    let document: Value = serde_json::from_slice(&source).map_err(|error| error.to_string())?;
    let workspace = resolved(workspace)?;
    Ok(trusted_folders(&document)?
        .iter()
        .any(|entry| canonical(entry) == workspace))
}

/// Adds `worktree` to the folders agy trusts when it already trusts
/// `repository`, the main folder of the repository that `worktree` is a linked
/// worktree of, and says whether it did. agy 1.6.1 asks in every worktree of a
/// trusted repository. The caller vouches for the two folders' relation.
///
/// Both are compared as agy compares them, by the entry's text. A link that
/// was trusted may lead to another repository by now, so it gives no trust.
///
/// The worktree must lie inside the repository's main folder.
///
/// Only that entry is added. A settings file that is not the user's own
/// regular file under one name, or that changes meanwhile, is left as it is.
pub(crate) fn carry_repository_trust(
    settings: &Path,
    repository: &Path,
    worktree: &Path,
) -> Result<bool, String> {
    carry_with_hook(settings, repository, worktree, LOCK_WAIT, || {})
}

fn carry_with_hook(
    settings: &Path,
    repository: &Path,
    worktree: &Path,
    lock_wait: Duration,
    before_publish: impl FnOnce(),
) -> Result<bool, String> {
    if !settings.try_exists().map_err(|error| error.to_string())? {
        return Ok(false);
    }
    let folder = settings.parent().ok_or("agy settings have no folder")?;
    // Two agents that start at once each add their own worktree. The lock is
    // on the folder itself, so it needs no lock file among agy's.
    let lock = File::open(require_owned_real_directory(folder, "agy settings folder")?)
        .map_err(|error| error.to_string())?;
    let deadline = Instant::now() + lock_wait;
    while let Err(error) = lock.try_lock_exclusive() {
        if error.kind() != std::io::ErrorKind::WouldBlock || Instant::now() >= deadline {
            return Err(format!("agy settings are in use: {error}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let Some(before) = read_settings_file(settings)? else {
        return Ok(false);
    };
    let (source, generation) = &before;
    if source.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("agy settings are not a readable settings file".into());
    }
    if generation.link_count != 1 {
        return Err(
            "agy settings have another hard link, which a new file would leave behind".into(),
        );
    }
    let mut document: Value = serde_json::from_slice(source).map_err(|error| error.to_string())?;
    let trusted = trusted_folders(&document)?;
    let (repository, worktree) = (resolved(repository)?, resolved(worktree)?);
    let inside = worktree.starts_with(&repository);
    let [Some(repository), Some(worktree)] = [repository.to_str(), worktree.to_str()] else {
        return Err("a folder's path is not valid Unicode".into());
    };
    if trusted.contains(&worktree) || !trusted.contains(&repository) {
        return Ok(false);
    }
    // The entry outlives the worktree. Inside the trusted folder, whatever comes
    // to its path later is still in a folder the person trusted.
    if !inside {
        return Err("the worktree is outside the repository's main folder".into());
    }
    if let Some(entries) = document
        .get_mut(TRUSTED_FOLDERS)
        .and_then(Value::as_array_mut)
    {
        entries.push(worktree.into());
    }
    let mut next = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
    if source.ends_with(b"\n") {
        next.push(b'\n');
    }
    let mut transaction = OverlayTransaction::default();
    atomic_replace_regular_file(
        settings,
        &mut transaction,
        &mut FaultInjection::default(),
        |file| {
            file.write_all(&next)
                .and_then(|()| {
                    file.set_permissions(Permissions::from_mode(generation.mode & 0o7777))
                })
                .map_err(|error| error.to_string())
        },
        || {
            before_publish();
            if read_settings_file(settings)?.as_ref() == Some(&before) {
                Ok(())
            } else {
                Err("agy settings changed meanwhile".into())
            }
        },
    )?;
    // The file is in place. A backup that can't be removed is a leftover.
    let _ = transaction.commit();
    Ok(true)
}

fn trusted_folders(document: &Value) -> Result<Vec<&str>, String> {
    match document.get(TRUSTED_FOLDERS) {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()
            .ok_or_else(|| "agy trustedWorkspaces lists a value that is not a path".into()),
        Some(_) => Err("agy trustedWorkspaces is not a list".into()),
    }
}

fn resolved(folder: &Path) -> Result<PathBuf, String> {
    folder
        .canonicalize()
        .map_err(|_| "workspace is unavailable".to_string())
}

/// A recorded folder as the file system names it now; one that no longer
/// exists keeps its recorded spelling.
fn canonical(path: &str) -> PathBuf {
    Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trusted(settings: &str, workspace: &Path, root: &Path) -> Result<bool, String> {
        let file = root.join("settings.json");
        std::fs::write(&file, settings).unwrap();
        workspace_trusted(&file, workspace)
    }

    #[test]
    fn only_the_listed_folder_itself_is_trusted() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("parent/project");
        std::fs::create_dir_all(&project).unwrap();
        let listed =
            |folder: &Path| format!(r#"{{"trustedWorkspaces":[{}]}}"#, serde_json::json!(folder));
        assert_eq!(trusted(&listed(&project), &project, root.path()), Ok(true));
        // agy 1.5.30 asks again below a trusted folder.
        assert_eq!(
            trusted(&listed(&root.path().join("parent")), &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            trusted(&listed(&project.join("child")), &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            trusted(r#"{"trustedWorkspaces":[]}"#, &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            trusted(r#"{"colorScheme":"dark"}"#, &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            workspace_trusted(&root.path().join("missing.json"), &project),
            Ok(false)
        );
    }

    #[test]
    fn an_unreadable_record_claims_nothing() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        for settings in [
            "not json",
            r#"{"trustedWorkspaces":"/"}"#,
            r#"{"trustedWorkspaces":[1]}"#,
        ] {
            assert!(
                trusted(settings, &project, root.path()).is_err(),
                "{settings}"
            );
        }
        assert!(workspace_trusted(root.path(), &project).is_err());
    }

    /// A repository and a linked worktree's folder, and agy's settings with
    /// `trusted` in them, as agy itself lays them out.
    struct Home {
        _root: tempfile::TempDir,
        repository: PathBuf,
        worktree: PathBuf,
        settings: PathBuf,
    }

    impl Home {
        fn trusting(trusted: impl FnOnce(&Path) -> PathBuf) -> Self {
            let root = tempfile::tempdir().unwrap();
            let base = root.path().canonicalize().unwrap();
            let repository = base.join("parent/project");
            let worktree = repository.join(".worktrees/task");
            std::fs::create_dir_all(&worktree).unwrap();
            let settings = base.join("agy/settings.json");
            std::fs::create_dir(settings.parent().unwrap()).unwrap();
            let document = serde_json::json!({
                "keepMe": {"nested": [1, null, "x"]},
                "modelProvider": "gemini",
                "trustedWorkspaces": [trusted(&base)],
            });
            std::fs::write(
                &settings,
                format!("{}\n", serde_json::to_string_pretty(&document).unwrap()),
            )
            .unwrap();
            std::fs::set_permissions(&settings, Permissions::from_mode(0o640)).unwrap();
            Self {
                _root: root,
                repository,
                worktree,
                settings,
            }
        }

        fn trusting_the_repository() -> Self {
            Self::trusting(|base| base.join("parent/project"))
        }

        fn carry(&self) -> Result<bool, String> {
            carry_repository_trust(&self.settings, &self.repository, &self.worktree)
        }

        fn text(&self) -> String {
            std::fs::read_to_string(&self.settings).unwrap()
        }

        fn files(&self) -> usize {
            std::fs::read_dir(self.settings.parent().unwrap())
                .unwrap()
                .count()
        }
    }

    #[test]
    fn a_trusted_repository_carries_its_trust_to_a_worktree_and_changes_nothing_else() {
        let home = Home::trusting_the_repository();
        assert_eq!(workspace_trusted(&home.settings, &home.worktree), Ok(false));
        let before: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(home.carry(), Ok(true));
        assert_eq!(workspace_trusted(&home.settings, &home.worktree), Ok(true));

        let mut expected = before;
        expected["trustedWorkspaces"] = serde_json::json!([home.repository, home.worktree]);
        assert_eq!(
            home.text(),
            format!("{}\n", serde_json::to_string_pretty(&expected).unwrap())
        );
        let mode = std::fs::metadata(&home.settings).unwrap().permissions();
        assert_eq!(mode.mode() & 0o7777, 0o640);
        assert_eq!(home.files(), 1, "no lock, backup or temporary file stays");

        // Already there: the file is not written again.
        let generation = |path: &Path| read_settings_file(path).unwrap().unwrap().1;
        let written = generation(&home.settings);
        assert_eq!(home.carry(), Ok(false));
        assert_eq!(generation(&home.settings), written);
    }

    #[test]
    fn only_the_repository_itself_gives_its_worktree_trust() {
        type Entry = fn(&Path) -> PathBuf;
        let others: [Entry; 3] = [
            |base| base.join("parent"),
            |base| base.join("parent/project/.worktrees/other"),
            |base| base.join("elsewhere"),
        ];
        for entry in others {
            let home = Home::trusting(entry);
            let before = home.text();
            assert_eq!(home.carry(), Ok(false), "{before}");
            assert_eq!(home.text(), before);
        }
        let home = Home::trusting_the_repository();
        std::fs::remove_file(&home.settings).unwrap();
        assert_eq!(home.carry(), Ok(false));
        assert_eq!(home.files(), 0, "no record is made where agy has none");
    }

    #[test]
    fn a_worktree_outside_the_repository_is_not_recorded() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        // The first one's path starts with the same text as the repository's.
        for outside in ["project-other", "beside"] {
            let worktree = home.repository.with_file_name(outside);
            std::fs::create_dir(&worktree).unwrap();
            // A link inside the repository doesn't bring it in.
            let link = home.repository.join(outside);
            std::os::unix::fs::symlink(&worktree, &link).unwrap();
            for named in [&worktree, &link] {
                assert_eq!(
                    carry_repository_trust(&home.settings, &home.repository, named),
                    Err("the worktree is outside the repository's main folder".into()),
                    "{}",
                    named.display()
                );
            }
        }
        assert_eq!(home.text(), before);
    }

    #[test]
    fn a_link_that_was_trusted_gives_no_trust_to_where_it_leads_now() {
        let home = Home::trusting(|base| base.join("link"));
        let link = home.repository.ancestors().nth(2).unwrap().join("link");
        std::os::unix::fs::symlink(&home.repository, link).unwrap();
        let before = home.text();
        assert_eq!(home.carry(), Ok(false));
        assert_eq!(home.text(), before);
    }

    #[test]
    fn a_project_opened_through_a_link_is_recorded_under_its_own_path() {
        let home = Home::trusting_the_repository();
        let link = home.repository.with_file_name("link");
        std::os::unix::fs::symlink(&home.repository, &link).unwrap();
        let worktree = link.join(".worktrees/task");
        assert_eq!(
            carry_repository_trust(&home.settings, &link, &worktree),
            Ok(true)
        );
        let document: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(
            document[TRUSTED_FOLDERS],
            serde_json::json!([home.repository, home.worktree])
        );
    }

    #[test]
    fn settings_another_process_holds_are_left_after_a_short_wait() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        let held = File::open(home.settings.parent().unwrap()).unwrap();
        held.lock_exclusive().unwrap();
        let wait = Duration::from_millis(50);
        let refused = carry_with_hook(
            &home.settings,
            &home.repository,
            &home.worktree,
            wait,
            || {},
        )
        .unwrap_err();
        assert!(refused.starts_with("agy settings are in use"), "{refused}");
        assert_eq!(home.text(), before);
    }

    #[test]
    fn settings_that_change_meanwhile_are_left_as_they_are() {
        let home = Home::trusting_the_repository();
        let theirs = r#"{"trustedWorkspaces":[],"colorScheme":"dark"}"#;
        let refused = carry_with_hook(
            &home.settings,
            &home.repository,
            &home.worktree,
            LOCK_WAIT,
            || std::fs::write(&home.settings, theirs).unwrap(),
        );
        assert_eq!(refused, Err("agy settings changed meanwhile".into()));
        assert_eq!(home.text(), theirs);
        assert_eq!(home.files(), 1);
    }

    #[test]
    fn settings_that_are_not_the_users_own_file_are_left_as_they_are() {
        let home = Home::trusting_the_repository();
        let target = home.settings.with_file_name("dotfiles.json");
        std::fs::rename(&home.settings, &target).unwrap();
        std::os::unix::fs::symlink(&target, &home.settings).unwrap();
        let before = home.text();
        assert!(home.carry().is_err());
        assert_eq!(home.text(), before);
        assert!(home.settings.is_symlink());

        let home = Home::trusting_the_repository();
        let other = home.settings.with_file_name("dotfiles.json");
        std::fs::hard_link(&home.settings, &other).unwrap();
        let before = home.text();
        assert!(home.carry().is_err());
        assert_eq!(home.text(), before);

        let home = Home::trusting_the_repository();
        std::fs::write(&home.settings, "not json").unwrap();
        assert!(home.carry().is_err());
        assert_eq!(home.text(), "not json");
    }

    #[test]
    fn agents_that_start_at_once_each_record_their_worktree() {
        let home = Home::trusting_the_repository();
        let worktrees: Vec<PathBuf> = (0..4)
            .map(|index| home.repository.join(format!(".worktrees/task-{index}")))
            .collect();
        std::thread::scope(|scope| {
            for worktree in &worktrees {
                std::fs::create_dir(worktree).unwrap();
                let home = &home;
                scope.spawn(move || {
                    assert_eq!(
                        carry_repository_trust(&home.settings, &home.repository, worktree),
                        Ok(true)
                    );
                });
            }
        });
        for worktree in &worktrees {
            assert_eq!(workspace_trusted(&home.settings, worktree), Ok(true));
        }
    }
}
