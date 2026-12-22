//! The folders Antigravity's CLI (`agy`) trusts, in its own record.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::trust_file::{LOCK_WAIT, TrustFile};
use crate::trust_ledger::{Claim, TrustLedger};

/// The largest settings document read; agy's is a few kilobytes.
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

const TRUSTED_FOLDERS: &str = "trustedWorkspaces";

/// Whether agy trusts `workspace`: its `settings.json` lists that exact folder
/// in `trustedWorkspaces`, where agy records each folder a person trusts at
/// its prompt. agy 1.5.30 asks again in a folder below a trusted one, so a
/// listed parent does not count. A missing record trusts nothing. This never
/// accepts the prompt itself.
pub(crate) fn workspace_trusted(settings: &Path, workspace: &Path) -> Result<bool, String> {
    let Some(document) = read(settings)? else {
        return Ok(false);
    };
    let workspace = resolved(workspace)?;
    Ok(trusted_folders(&document)?
        .iter()
        .any(|entry| canonical(entry) == workspace))
}

/// Whether agy's settings list exactly this text.
fn lists(settings: &Path, folder: &str) -> Result<bool, String> {
    match read(settings)? {
        Some(document) => Ok(trusted_folders(&document)?.contains(&folder)),
        None if settings.is_symlink() => Err("agy settings are a link to nothing".into()),
        None => Ok(false),
    }
}

fn read(settings: &Path) -> Result<Option<Value>, String> {
    let source = match std::fs::metadata(settings) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
        Ok(metadata) if !metadata.is_file() || metadata.len() > MAX_SETTINGS_BYTES => {
            return Err("agy settings are not a readable settings file".into());
        }
        Ok(_) => std::fs::read(settings).map_err(|error| error.to_string())?,
    };
    serde_json::from_slice(&source)
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Adds `worktree` to the folders agy trusts when it already trusts
/// `repository`, the main folder of the repository that names `worktree` as its
/// linked worktree, and says whether it did. agy 1.6.1 asks in every worktree
/// of a trusted repository.
///
/// Both are compared as agy compares them, by the entry's text. A link that
/// was trusted may lead to another repository by now, so it gives no trust.
///
/// The entry outlives the worktree until `prune_worktree_trust` takes it back.
/// Inside the trusted folder, whatever comes to its path meanwhile is still in
/// a folder the person trusted. Anywhere else, only the user may be able to put
/// a folder there.
///
/// Only that entry is added. A settings file that is not the user's own
/// regular file under one name, or that changes meanwhile, is left as it is.
pub(crate) fn carry_repository_trust(
    settings: &Path,
    dure_home: &Path,
    repository: &Path,
    worktree: &Path,
) -> Result<bool, String> {
    carry_with_hook(settings, dure_home, repository, worktree, LOCK_WAIT, || {})
}

fn carry_with_hook(
    settings: &Path,
    dure_home: &Path,
    repository: &Path,
    worktree: &Path,
    lock_wait: Duration,
    before_publish: impl FnOnce(),
) -> Result<bool, String> {
    let (repository, worktree) = (resolved(repository)?, resolved(worktree)?);
    if dure_git_checkout::linked_worktree_repository(&worktree).as_ref() != Some(&repository) {
        return Ok(false);
    }
    let [Some(from), Some(entry)] = [repository.to_str(), worktree.to_str()] else {
        return Err("a folder's path is not valid Unicode".into());
    };
    if !lists(settings, from)? {
        return Ok(false);
    }
    if !worktree.starts_with(&repository) {
        require_only_the_user_can_replace(&worktree)?;
    }
    let ledger = TrustLedger::open(dure_home)?;
    // What an earlier worktree at this path left behind. Another record that
    // can't be written is no reason to refuse this one; the next prune reports it.
    let _ = prune_claims(&ledger, lock_wait);
    if lists(settings, entry)? {
        return Ok(false);
    }
    let claim = Claim::new(settings, entry, &repository)?;
    add_claimed(&ledger, &claim, lock_wait, before_publish, |trusted| {
        trusted.contains(&from)
    })
}

/// Adds a claimed entry when `allowed` still says so of the folders trusted
/// then. The claim comes first: an entry nobody claims would stay for good,
/// while a claim without its entry goes at the next prune.
fn add_claimed(
    ledger: &TrustLedger,
    claim: &Claim,
    lock_wait: Duration,
    before_publish: impl FnOnce(),
    allowed: impl FnOnce(&[&str]) -> bool,
) -> Result<bool, String> {
    let (settings, entry) = (claim.settings.as_path(), claim.entry.as_str());
    ledger.add(claim)?;
    let added = settings_file(settings).edit_with_hook(lock_wait, before_publish, |document| {
        let trusted = trusted_folders(document)?;
        if trusted.contains(&entry) || !allowed(&trusted) {
            return Ok(false);
        }
        add_folder(document, entry)
    });
    let written = match &added {
        Ok(added) => *added,
        Err(_) => lists(settings, entry).unwrap_or(true),
    };
    if !written {
        ledger.remove(claim)?;
    }
    added
}

/// Adds `folder` to the folders agy trusts in `settings` when one of the
/// person's `other` settings lists that exact text, and says whether it did.
/// Each agy account keeps its own list, but the trust is the person's.
///
/// In a worktree of a repository trusted there, the entry may be Dure's, so it
/// is claimed here too and goes with the worktree.
pub(crate) fn carry_account_trust(
    settings: &Path,
    others: &[PathBuf],
    dure_home: &Path,
    folder: &Path,
) -> Result<bool, String> {
    let folder = resolved(folder)?;
    let entry = folder
        .to_str()
        .ok_or("the folder's path is not valid Unicode")?;
    if !settings.exists() || lists(settings, entry)? {
        return Ok(false);
    }
    // Settings that can't be read say nothing about the folder.
    let trusts = |other: &PathBuf, text| lists(other, text).unwrap_or(false);
    let listing = || others.iter().filter(|other| trusts(other, entry));
    if listing().next().is_none() {
        return Ok(false);
    }
    let ledger = TrustLedger::open(dure_home)?;
    // An entry that has outlived its worktree is no evidence.
    let _ = prune_claims(&ledger, LOCK_WAIT);
    let claims = ledger.claims()?;
    let repository = dure_git_checkout::linked_worktree_repository(&folder);
    for other in listing() {
        if let Some(repository) = &repository
            && repository.to_str().is_some_and(|text| trusts(other, text))
        {
            let claim = Claim::new(settings, entry, repository)?;
            return add_claimed(&ledger, &claim, LOCK_WAIT, || {}, |_| true);
        }
        // Only an answer of the person's own holds without the repository's.
        if !claims.iter().any(|claim| claim.entry == entry) {
            return trust_folder(settings, entry);
        }
    }
    Ok(false)
}

/// Takes back each entry Dure added for a worktree that is gone, was replaced,
/// or is no longer the recorded repository's. An entry that can't be taken back
/// stays claimed for the next time, and is named in the error.
pub(crate) fn prune_worktree_trust(dure_home: &Path) -> Result<(), String> {
    TrustLedger::existing(dure_home)?.map_or(Ok(()), |ledger| prune_claims(&ledger, LOCK_WAIT))
}

fn prune_claims(ledger: &TrustLedger, lock_wait: Duration) -> Result<(), String> {
    let mut refused = Vec::new();
    for claim in ledger.claims()? {
        // An entry that is gone from the settings is no longer Dure's: one that
        // comes back is the person's.
        let settled = lists(&claim.settings, &claim.entry).and_then(|listed| {
            if listed && claim.holds() {
                return Ok(false);
            }
            if listed {
                remove_folder(&claim.settings, &claim.entry, lock_wait)?;
            }
            Ok(true)
        });
        match settled {
            Ok(true) => ledger.remove(&claim)?,
            Ok(false) => {}
            Err(error) => refused.push(format!("{}: {error}", claim.settings.display())),
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("; "))
    }
}

/// Whether nobody but the user (and root) can put another folder at `worktree`'s
/// path: its parent is the user's own, closed to others and not a shared folder
/// like /tmp, and no folder above lets others swap what lies below it.
fn require_only_the_user_can_replace(worktree: &Path) -> Result<(), String> {
    let user = unsafe { libc::geteuid() };
    for (above, folder) in worktree.ancestors().skip(1).enumerate() {
        let metadata = std::fs::symlink_metadata(folder).map_err(|error| error.to_string())?;
        let (owner, mode) = (metadata.uid(), metadata.mode());
        let (open, sticky) = (mode & 0o022 != 0, mode & 0o1000 != 0);
        let safe = if above == 0 {
            owner == user && !open && !sticky
        } else {
            (owner == user || owner == 0) && (!open || sticky)
        };
        if !safe {
            return Err(format!(
                "the worktree is outside the repository, and others can change {}",
                folder.display()
            ));
        }
    }
    Ok(())
}

/// Adds `folder`, which the person chose as a project, to the folders agy
/// trusts, and says whether it wrote.
pub(crate) fn trust_folder(settings: &Path, folder: &str) -> Result<bool, String> {
    settings_file(settings).edit(|document| {
        if trusted_folders(document)?.contains(&folder) {
            return Ok(false);
        }
        add_folder(document, folder)
    })
}

fn settings_file(path: &Path) -> TrustFile<'_> {
    TrustFile {
        path,
        name: "agy settings",
        max_bytes: MAX_SETTINGS_BYTES,
    }
}

fn add_folder(document: &mut Value, folder: &str) -> Result<bool, String> {
    document
        .as_object_mut()
        .ok_or("agy settings are not an object")?
        .entry(TRUSTED_FOLDERS)
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or("agy trustedWorkspaces is not a list")?
        .push(folder.into());
    Ok(true)
}

/// Takes out one entry with this text, the last, and leaves every other.
fn remove_folder(settings: &Path, folder: &str, lock_wait: Duration) -> Result<bool, String> {
    settings_file(settings).edit_with_hook(
        lock_wait,
        || {},
        |document| {
            let entries = document
                .get_mut(TRUSTED_FOLDERS)
                .and_then(Value::as_array_mut)
                .ok_or("agy trustedWorkspaces is not a list")?;
            let last = entries.iter().rposition(|entry| entry == folder);
            Ok(last.map(|index| entries.remove(index)).is_some())
        },
    )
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
    use crate::read_settings_file;
    use fs2::FileExt;
    use std::fs::{File, Permissions};
    use std::os::unix::fs::PermissionsExt;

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

    fn git(folder: &Path, arguments: &[&str]) {
        let mut command = std::process::Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let status = command
            .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(arguments)
            .current_dir(folder)
            .status();
        assert!(status.unwrap().success(), "git {arguments:?}");
    }

    fn add_worktree(repository: &Path, worktree: &Path) {
        let path = worktree.to_str().unwrap();
        git(
            repository,
            &["worktree", "add", "--quiet", "--detach", path],
        );
    }

    /// A repository and a linked worktree's folder, and agy's settings with
    /// `trusted` in them, as agy itself lays them out.
    struct Home {
        _root: tempfile::TempDir,
        dure_home: PathBuf,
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
            std::fs::create_dir_all(&repository).unwrap();
            git(&repository, &["init", "--quiet"]);
            git(
                &repository,
                &["commit", "--quiet", "--allow-empty", "-m", "one"],
            );
            add_worktree(&repository, &worktree);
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
                dure_home: base.join("dure"),
                repository,
                worktree,
                settings,
            }
        }

        fn trusting_the_repository() -> Self {
            Self::trusting(|base| base.join("parent/project"))
        }

        fn carry(&self) -> Result<bool, String> {
            self.carry_to(&self.worktree)
        }

        fn carry_to(&self, worktree: &Path) -> Result<bool, String> {
            carry_repository_trust(&self.settings, &self.dure_home, &self.repository, worktree)
        }

        /// A worktree beside the repository.
        fn outside(&self, name: &str) -> PathBuf {
            let worktree = self.repository.with_file_name(name);
            add_worktree(&self.repository, &worktree);
            worktree
        }

        fn prune(&self) -> Result<(), String> {
            prune_worktree_trust(&self.dure_home)
        }

        fn claims(&self) -> usize {
            TrustLedger::existing(&self.dure_home)
                .unwrap()
                .map_or(0, |ledger| ledger.claims().unwrap().len())
        }

        /// The folders agy trusts besides the repository.
        fn carried(&self) -> Vec<PathBuf> {
            let document: Value = serde_json::from_str(&self.text()).unwrap();
            let folders = trusted_folders(&document).unwrap();
            assert_eq!(Path::new(folders[0]), self.repository);
            folders[1..].iter().map(PathBuf::from).collect()
        }

        fn person_trusts(&self, folder: &Path) {
            assert_eq!(
                trust_folder(&self.settings, folder.to_str().unwrap()),
                Ok(true)
            );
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
    fn a_worktree_beside_the_repository_is_trusted_until_it_goes() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        // The first one's path starts with the same text as the repository's.
        let [first, second] = ["project-other", "beside"].map(|name| home.outside(name));
        for worktree in [&first, &second] {
            assert_eq!(home.carry_to(worktree), Ok(true));
        }
        home.prune().unwrap();
        assert_eq!(home.carried(), [first.clone(), second.clone()]);

        git(
            &home.repository,
            &["worktree", "remove", first.to_str().unwrap()],
        );
        home.prune().unwrap();
        assert_eq!(home.carried(), std::slice::from_ref(&second));
        // Removed by hand: Git's record of it is still there.
        std::fs::remove_dir_all(&second).unwrap();
        home.prune().unwrap();
        assert_eq!(home.text(), before);
        assert_eq!(home.claims(), 0);
        let mode = std::fs::metadata(&home.settings).unwrap().permissions();
        assert_eq!(mode.mode() & 0o7777, 0o640);
    }

    #[test]
    fn a_folder_that_took_a_worktrees_place_loses_the_entry() {
        let home = Home::trusting_the_repository();
        let worktree = home.outside("beside");
        assert_eq!(home.carry_to(&worktree), Ok(true));
        // The old one still exists, so the new one is another directory. It
        // holds the same Git file, and the repository's record still names it.
        let old = worktree.with_file_name("old");
        std::fs::rename(&worktree, &old).unwrap();
        std::fs::create_dir(&worktree).unwrap();
        std::fs::copy(old.join(".git"), worktree.join(".git")).unwrap();
        assert_eq!(
            dure_git_checkout::linked_worktree_repository(&worktree).as_ref(),
            Some(&home.repository)
        );
        home.prune().unwrap();
        assert_eq!(home.carried(), Vec::<PathBuf>::new());
        assert_eq!(home.claims(), 0);
    }

    #[test]
    fn a_worktree_the_repository_no_longer_names_loses_the_entry() {
        let home = Home::trusting_the_repository();
        let worktree = home.outside("beside");
        assert_eq!(home.carry_to(&worktree), Ok(true));
        std::fs::remove_dir_all(home.repository.join(".git/worktrees/beside")).unwrap();
        home.prune().unwrap();
        assert_eq!(home.carried(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_worktree_that_became_another_repositorys_loses_the_entry() {
        let home = Home::trusting_the_repository();
        let worktree = home.outside("beside");
        assert_eq!(home.carry_to(&worktree), Ok(true));
        let other = home.repository.with_file_name("other");
        std::fs::create_dir(&other).unwrap();
        git(&other, &["init", "--quiet"]);
        git(&other, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
        let theirs = home.repository.with_file_name("theirs");
        add_worktree(&other, &theirs);
        // The same directory, now linked to the other repository both ways.
        std::fs::copy(theirs.join(".git"), worktree.join(".git")).unwrap();
        std::fs::write(
            other.join(".git/worktrees/theirs/gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        )
        .unwrap();
        assert_eq!(
            dure_git_checkout::linked_worktree_repository(&worktree),
            Some(other)
        );
        home.prune().unwrap();
        assert_eq!(home.carried(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_folder_the_repository_does_not_name_gets_no_entry() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        for folder in [
            home.repository.with_file_name("planted"),
            home.repository.join("planted"),
        ] {
            std::fs::create_dir(&folder).unwrap();
            assert_eq!(home.carry_to(&folder), Ok(false));
            std::fs::copy(home.worktree.join(".git"), folder.join(".git")).unwrap();
            assert_eq!(home.carry_to(&folder), Ok(false));
        }
        assert_eq!(home.text(), before);
    }

    #[test]
    fn a_worktree_where_others_can_put_a_folder_gets_no_entry() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        let shared = home.repository.with_file_name("shared");
        std::fs::create_dir_all(shared.join("own")).unwrap();
        let [beside, below] = [shared.join("task"), shared.join("own/task")];
        for worktree in [&beside, &below] {
            add_worktree(&home.repository, worktree);
        }
        let mode = |mode| std::fs::set_permissions(&shared, Permissions::from_mode(mode)).unwrap();
        for open in [0o777, 0o775, 0o757, 0o1777, 0o1755] {
            mode(open);
            let refused = home.carry_to(&beside).unwrap_err();
            assert!(refused.contains(shared.to_str().unwrap()), "{refused}");
        }
        // Whoever can write to a folder above can swap the closed one in it.
        mode(0o777);
        assert!(home.carry_to(&below).is_err());
        assert_eq!(home.text(), before);
        assert_eq!(home.claims(), 0);
        mode(0o755);
        for worktree in [&beside, &below] {
            assert_eq!(home.carry_to(worktree), Ok(true));
        }
    }

    #[test]
    fn an_entry_the_person_made_is_never_taken_back() {
        let home = Home::trusting_the_repository();
        // Theirs before Dure looked: it is not claimed.
        let worktree = home.outside("theirs");
        home.person_trusts(&worktree);
        assert_eq!(home.carry_to(&worktree), Ok(false));
        assert_eq!(home.claims(), 0);
        // Dure's, taken out by the person and put back later: theirs now.
        let again = home.outside("again");
        assert_eq!(home.carry_to(&again), Ok(true));
        assert_eq!(
            remove_folder(&home.settings, again.to_str().unwrap(), LOCK_WAIT),
            Ok(true)
        );
        home.prune().unwrap();
        home.person_trusts(&again);
        for folder in [&worktree, &again] {
            std::fs::remove_dir_all(folder).unwrap();
        }
        home.prune().unwrap();
        assert_eq!(home.carried(), [worktree, again]);
    }

    /// Dure ended after it claimed the entry and before it wrote it.
    #[test]
    fn a_claim_without_its_entry_takes_nothing_back_later() {
        let home = Home::trusting_the_repository();
        let worktree = home.outside("beside");
        let entry = worktree.to_str().unwrap();
        let claim = Claim::new(&home.settings, entry, &home.repository).unwrap();
        TrustLedger::open(&home.dure_home)
            .unwrap()
            .add(&claim)
            .unwrap();
        home.prune().unwrap();
        home.person_trusts(&worktree);
        std::fs::remove_dir_all(&worktree).unwrap();
        home.prune().unwrap();
        assert_eq!(home.carried(), [worktree]);
    }

    #[test]
    fn an_entry_that_cannot_be_taken_back_is_named_and_tried_again() {
        let home = Home::trusting_the_repository();
        let worktree = home.outside("beside");
        assert_eq!(home.carry_to(&worktree), Ok(true));
        std::fs::remove_dir_all(&worktree).unwrap();
        let target = home.settings.with_file_name("dotfiles.json");
        std::fs::rename(&home.settings, &target).unwrap();
        std::os::unix::fs::symlink(&target, &home.settings).unwrap();
        let refused = home.prune().unwrap_err();
        assert!(
            refused.contains(home.settings.to_str().unwrap()),
            "{refused}"
        );
        assert_eq!(home.carried(), std::slice::from_ref(&worktree));
        // The link's target is away for now.
        let away = target.with_file_name("away");
        std::fs::rename(&target, &away).unwrap();
        assert!(home.prune().is_err());
        assert_eq!(home.claims(), 1);
        std::fs::rename(&away, &home.settings).unwrap();
        home.prune().unwrap();
        assert_eq!(home.carried(), Vec::<PathBuf>::new());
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
            carry_repository_trust(&home.settings, &home.dure_home, &link, &worktree),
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
            &home.dure_home,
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
            &home.dure_home,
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
            .map(|index| home.outside(&format!("task-{index}")))
            .collect();
        std::thread::scope(|scope| {
            for worktree in &worktrees {
                let home = &home;
                scope.spawn(move || assert_eq!(home.carry_to(worktree), Ok(true)));
            }
        });
        for worktree in &worktrees {
            assert_eq!(workspace_trusted(&home.settings, worktree), Ok(true));
        }
        assert_eq!(home.claims(), worktrees.len());
    }
}
