use super::*;
use serde_json::json;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

struct Homes {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Homes {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap().join("home");
        let project = home.join("code").join("project");
        std::fs::create_dir_all(&project).unwrap();
        Self {
            _root: root,
            home,
            project,
        }
    }

    fn put(&self, file: &str, content: &serde_json::Value) -> PathBuf {
        let path = self.home.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec_pretty(content).unwrap()).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        path
    }

    fn trust(&self, folder: &Path) -> Result<(), String> {
        let app = self.home.join(".dure");
        #[cfg(windows)]
        if app.join("accounts").is_dir() {
            // Only Codex's accounts count there yet, and they need no record of
            // their own. The rules are tried on these accounts all the same.
            let accounts = account_folders(&app.join("accounts"))?;
            return trust_project_in_homes(&app, &self.home, folder.to_str().unwrap(), &accounts);
        }
        trust_project(&app, &self.home, folder)
    }
}

fn read(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

const AGY: &str = ".gemini/antigravity-cli/settings.json";

#[test]
fn a_chosen_project_is_recorded_in_every_home_that_has_a_record() {
    let homes = Homes::new();
    let claude = json!({"numStartups": 3, "projects": {"/other": {"history": [1]}}});
    let agy = json!({"keepMe": {"x": [1]}});
    let state: Vec<_> = [".claude.json", ".dure/accounts/claude-work/.claude.json"]
        .map(|file| homes.put(file, &claude))
        .into();
    let settings: Vec<_> = [AGY, &format!(".dure/accounts/antigravity-work/{AGY}")]
        .map(|file| homes.put(file, &agy))
        .into();
    std::fs::create_dir_all(homes.home.join(".dure/accounts/claude-new")).unwrap();
    homes.trust(&homes.project).unwrap();

    let project = homes.project.to_str().unwrap();
    let mut expected = claude;
    expected["projects"][crate::claude_shared_state::project_key(project)] =
        json!({"hasTrustDialogAccepted": true});
    for file in &state {
        assert_eq!(read(file), expected);
    }
    for file in &settings {
        assert_eq!(
            read(file),
            json!({"keepMe": {"x": [1]}, "trustedWorkspaces": [project]})
        );
    }
    let new = homes.home.join(".dure/accounts/claude-new/.claude.json");
    assert!(!new.exists(), "no record is made where there is none");

    let stamps = || {
        let files = state.iter().chain(&settings);
        files
            .map(|file| read_settings_file(file).unwrap().unwrap().1)
            .collect::<Vec<_>>()
    };
    let written = stamps();
    #[cfg(unix)]
    assert!(written.iter().all(|stamp| stamp.mode & 0o7777 == 0o640));
    homes.trust(&homes.project).unwrap();
    assert!(stamps() == written, "already trusted: nothing is written");
}

#[cfg(unix)]
#[test]
fn a_codex_answer_follows_launches_and_leaves_the_accounts_own_choices_alone() {
    let homes = Homes::new();
    let dure = homes.home.join(".dure");
    let config = homes.home.join(".codex/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "# mine\n").unwrap();
    let folder = homes.project.to_str().unwrap();
    let outside = homes.home.join("elsewhere");
    std::fs::create_dir(&outside).unwrap();
    let account = |name| dure.join("accounts").join(format!("codex-{name}"));
    let prepare = |name| {
        let root = account(name);
        std::fs::create_dir_all(&root).unwrap();
        prepare_provider_profile_launch("codex", &dure, &homes.home, &root, None).unwrap();
        let trusted = |path: &Path| workspace_trusted("codex", &root, path).unwrap();
        assert_eq!(trusted(&outside), Ok(false));
        assert_eq!(trusted(homes.project.parent().unwrap()), Ok(false));
        trusted(&homes.project)
    };
    let choose = |name, level| {
        let choice = format!("[projects.{}]\ntrust_level = '{level}'\n", json!(folder));
        std::fs::write(account(name).join("config.toml"), choice).unwrap();
    };
    for name in ["work", "spare", "trusted", "untrusted"] {
        std::fs::create_dir_all(account(name)).unwrap();
        std::fs::write(account(name).join("config.toml"), "# account\n").unwrap();
        assert_eq!(prepare(name), Ok(false));
    }
    choose("trusted", "trusted");
    choose("untrusted", "untrusted");
    let shared = || shared_trust(&homes.home, "codex", &homes.project);
    assert_eq!(shared(), Some(false));
    let answer = FolderTrustGrant {
        provider: "codex".into(),
        account: None,
        folder: folder.into(),
        answered_on: TrustAnsweredOn::Window,
        phone: None,
        at_ms: 7,
    };
    let grant = || grant_folder_trust(&dure, &homes.home, &answer, || Ok(()));
    assert_eq!(grant(), Ok(true));
    let once = std::fs::read(&config).unwrap();
    assert_eq!(grant(), Ok(false));
    assert_eq!(std::fs::read(&config).unwrap(), once);
    assert_eq!(shared(), Some(true));
    // Twice, as the second launch knows what the first one wrote.
    for name in ["work", "spare", "later", "trusted"].repeat(2) {
        assert_eq!(prepare(name), Ok(true), "{name}");
    }
    assert!(prepare("untrusted").is_err());
    let grants = folder_trust_grants(&dure, &homes.home).unwrap();
    assert_eq!(grants, std::slice::from_ref(&answer));
    take_back_folder_trust(&dure, &homes.home, &answer).unwrap();
    for name in ["work", "spare", "later"] {
        assert_eq!(prepare(name), Ok(false), "{name}");
    }
    assert_eq!(prepare("trusted"), Ok(true));
    assert!(prepare("untrusted").is_err());
}

/// The accounts' own settings stay as they are: no file is made in the
/// person's home, which would then come before them.
#[test]
fn without_codex_settings_of_the_persons_own_an_answer_names_its_account() {
    let homes = Homes::new();
    for provider in ["codex", "claude", "antigravity"] {
        let shared = shared_trust(&homes.home, provider, &homes.project);
        assert_eq!(shared, None, "{provider}");
    }
    assert!(!homes.home.join(".codex").exists());
}

#[test]
fn a_folder_claude_opens_without_asking_is_not_recorded_again() {
    let homes = Homes::new();
    let parent = homes.project.parent().unwrap().to_str().unwrap();
    let state = json!({"projects": {crate::claude_shared_state::project_key(parent): {"hasTrustDialogAccepted": true}}});
    let file = homes.put(".claude.json", &state);
    homes.trust(&homes.project).unwrap();
    assert_eq!(read(&file), state);
}

#[cfg(unix)]
#[test]
fn a_record_that_cannot_be_written_is_named_and_the_others_are_written() {
    let homes = Homes::new();
    let odd = json!({"projects": "mine"});
    let file = homes.put(".claude.json", &odd);
    let target = homes.put("dotfiles.json", &json!({}));
    let linked = homes.home.join(".dure/accounts/claude-work/.claude.json");
    std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    let settings = homes.put(AGY, &json!({}));
    let error = homes.trust(&homes.project).unwrap_err();
    for refused in [&file, &linked] {
        assert!(error.contains(refused.to_str().unwrap()), "{error}");
    }
    assert_eq!(read(&file), odd);
    assert_eq!(read(&target), json!({}));
    assert!(linked.is_symlink());
    assert_eq!(
        read(&settings),
        json!({"trustedWorkspaces": [homes.project]})
    );
}

#[test]
fn claude_records_wait_for_whoever_else_writes_them() {
    let homes = Homes::new();
    let file = homes.put(".claude.json", &json!({}));
    homes.put(".dure/accounts/claude-work/.claude.json", &json!({}));
    let held = claude_shared_state::lock(&homes.home.join(".dure/accounts")).unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| homes.trust(&homes.project));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(read(&file), json!({}));
        drop(held);
        writer.join().unwrap().unwrap();
    });
    assert!(
        workspace_trusted("claude", &homes.home, &homes.project)
            .unwrap()
            .unwrap()
    );
}

const WORK: &str = ".dure/accounts/antigravity-work";
const SPARE: &str = ".dure/accounts/antigravity-spare";

impl Homes {
    /// agy's settings in the person's own home and in two accounts.
    fn agy(&self, own: &[&Path], work: &[&Path]) -> [PathBuf; 3] {
        let none: &[&Path] = &[];
        [("", own), (WORK, work), (SPARE, none)].map(|(home, trusted)| {
            let settings = json!({"keepMe": home, "trustedWorkspaces": trusted});
            self.put(&Path::new(home).join(AGY).to_string_lossy(), &settings)
        })
    }

    /// A launch in `folder` on the spare account.
    fn on_spare(&self, provider: &str, folder: &Path) -> Result<bool, String> {
        self.on(SPARE, provider, folder)
    }

    fn on(&self, account: &str, provider: &str, folder: &Path) -> Result<bool, String> {
        let (root, dure_home) = (self.home.join(account), self.home.join(".dure"));
        let result = carry_account_trust(provider, &root, &dure_home, &self.home, folder);
        #[cfg(unix)]
        return result;
        #[cfg(windows)]
        {
            assert_eq!(
                result,
                platform::multiple_accounts_of("antigravity").map(|()| false)
            );
            // Exercise the copy rules directly on the isolated settings.
            antigravity_trust::carry_account_trust(
                &root.join(AGY),
                &self.agy_files(),
                &dure_home,
                folder,
            )
        }
    }

    fn carry_repository(&self, root: &Path, worktree: &Path) -> Result<bool, String> {
        let dure_home = self.home.join(".dure");
        let (home, project) = (&self.home, &self.project);
        let result =
            carry_repository_trust("antigravity", root, &dure_home, home, project, worktree);
        #[cfg(unix)]
        return result;
        #[cfg(windows)]
        {
            assert_eq!(
                result,
                platform::multiple_accounts_of("antigravity").map(|()| false)
            );
            antigravity_trust::carry_repository_trust(
                &root.join(AGY),
                &self.agy_files(),
                &dure_home,
                project,
                worktree,
            )
        }
    }

    #[cfg(windows)]
    fn agy_files(&self) -> Vec<PathBuf> {
        ["", WORK, SPARE]
            .into_iter()
            .map(|root| self.home.join(root).join(AGY))
            .collect()
    }

    fn prune(&self) -> Result<(), String> {
        #[cfg(unix)]
        return prune_worktree_trust(&self.home.join(".dure"), &self.home);
        #[cfg(windows)]
        antigravity_trust::prune_worktree_trust(&self.home.join(".dure"), &self.agy_files())
    }

    /// The project as a repository, with a linked worktree in it.
    fn worktree(&self) -> PathBuf {
        let worktree = self.project.join(".worktrees").join("task");
        for arguments in [
            &["init", "--quiet"][..],
            &["commit", "--quiet", "--allow-empty", "-m", "one"],
            &["worktree", "add", "--quiet", "--detach", ".worktrees/task"],
        ] {
            let status = std::process::Command::new("git")
                .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(arguments)
                .current_dir(&self.project)
                .status();
            assert!(status.unwrap().success(), "git {arguments:?}");
        }
        worktree
    }
}

fn git(folder: &Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(arguments)
        .current_dir(folder)
        .status();
    assert!(status.unwrap().success(), "git {arguments:?}");
}

#[cfg(unix)]
fn chmod(folder: &Path, mode: u32) {
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_repository_is_asked_about_only_where_its_trust_covers_the_worktree() {
    let homes = Homes::new();
    let inside = homes.worktree();
    let project = homes.project.as_path();
    let shared = homes.home.join("shared");
    std::fs::create_dir(&shared).unwrap();
    let outside = shared.join("task");
    let add = ["worktree", "add", "--quiet", "--detach"];
    git(project, &[&add[..], &[outside.to_str().unwrap()]].concat());
    let asked =
        |provider, worktree: &Path| repository_to_trust(provider, &homes.home, project, worktree);
    let main = Some(homes.project.clone());
    // Others can put a folder there, which agy's copied trust would then cover.
    #[cfg(unix)]
    for (mode, agy) in [(0o700, &main), (0o775, &None)] {
        chmod(&shared, mode);
        assert_eq!(asked("antigravity", &inside), main);
        assert_eq!(asked("antigravity", &outside), *agy);
        assert_eq!(asked("claude", &outside), main);
        assert_eq!(asked("codex", &outside), main);
    }
    assert_eq!(asked("claude", &inside), main);
    assert_eq!(asked("antigravity", &inside), main);
    assert_eq!(asked("codex", &outside), main);
    assert_eq!(asked("cursor", &inside), None);
    assert_eq!(asked("claude", project), None);
    // A repository that is the home folder, or holds it.
    let within = project.join("home");
    std::fs::create_dir(&within).unwrap();
    for home in [project, &within] {
        assert_eq!(repository_to_trust("claude", home, project, &inside), None);
        #[cfg(windows)]
        assert_eq!(
            repository_to_trust("claude", &home.canonicalize().unwrap(), project, &inside),
            None
        );
    }
}

#[test]
fn a_folder_that_only_holds_the_repository_is_not_asked_about() {
    let homes = Homes::new();
    let folder = |name: &str| {
        let folder = homes.home.join("code").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let asked = |project: &Path, worktree: &Path| {
        repository_to_trust("claude", &homes.home, project, worktree)
    };
    let add = |from: &Path, name: &str| {
        let worktree = homes.home.join("code").join(name);
        let path = worktree.to_str().unwrap();
        git(from, &["worktree", "add", "--quiet", "--detach", path]);
        worktree
    };
    // Its files are in `files`, which has only a `.git` file.
    let (holder, files) = (folder("holder"), folder("files"));
    let separate = format!("--separate-git-dir={}", holder.join(".git").display());
    git(&files, &["init", "--quiet", &separate]);
    git(&files, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
    let worktree = add(&files, "of-separate");
    assert_eq!(asked(&files, &worktree), None);

    // A bare repository has no files at all.
    let bare = folder("bare");
    git(&files, &["clone", "--quiet", "--bare", ".", "../bare/.git"]);
    let worktree = add(&bare.join(".git"), "of-bare");
    assert_eq!(asked(&bare, &worktree), None);

    // A project that is a worktree itself can't say where the main files are.
    let first = homes.worktree();
    let second = add(&first, "second");
    assert_eq!(asked(&first, &second), None);
    assert_eq!(asked(&homes.project, &second), Some(homes.project.clone()));
    // Nor one that is gone, or in no repository.
    assert_eq!(asked(&folder("plain"), &second), None);
    assert_eq!(asked(&homes.home.join("gone"), &second), None);
}

fn trusted(settings: &Path) -> serde_json::Value {
    read(settings)["trustedWorkspaces"].clone()
}

/// The person changes agy's list themselves.
fn set_trusted(settings: &Path, folders: &[&Path]) {
    let mut document = match std::fs::read(settings).map(|text| serde_json::from_slice(&text)) {
        Ok(Ok(document)) => document,
        _ => json!({}),
    };
    document["trustedWorkspaces"] = json!(folders);
    std::fs::write(settings, document.to_string()).unwrap();
}

#[cfg(windows)]
#[test]
fn pruning_the_default_login_leaves_an_old_account_copy_alone() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    let [own, _, spare] = homes.agy(&[project], &[]);
    assert_eq!(homes.on_spare("antigravity", project), Ok(true));
    set_trusted(&own, &[]);
    prune_worktree_trust(&homes.home.join(".dure"), &homes.home).unwrap();
    assert_eq!(trusted(&spare), json!([project]));
}

#[test]
fn a_folder_trusted_on_one_agy_account_is_trusted_on_the_next() {
    for on_account in [false, true] {
        let homes = Homes::new();
        let project = homes.project.as_path();
        let [own, work, spare] = if on_account {
            homes.agy(&[], &[project])
        } else {
            homes.agy(&[project], &[])
        };
        let before = [read(&own), read(&work)];
        assert_eq!(homes.on_spare("antigravity", project), Ok(true));
        assert_eq!(
            read(&spare),
            json!({"keepMe": SPARE, "trustedWorkspaces": [project]})
        );
        assert_eq!([read(&own), read(&work)], before, "only the account in use");
        assert_eq!(homes.on_spare("antigravity", project), Ok(false));
        // As long as the person's own entry is there, the copy is too.
        std::fs::remove_dir_all(project).unwrap();
        homes.prune().unwrap();
        assert_eq!(trusted(&spare), json!([project]));
    }
}

#[cfg(unix)]
#[test]
fn only_the_exact_folder_counts_on_another_account() {
    let homes = Homes::new();
    let below = homes.project.join("below");
    std::fs::create_dir(&below).unwrap();
    let above = homes.project.parent().unwrap();
    let link = homes.home.join("link");
    std::os::unix::fs::symlink(&homes.project, &link).unwrap();
    let [own, _, spare] = homes.agy(&[above, &below, &link], &[]);
    assert_eq!(homes.on_spare("antigravity", &homes.project), Ok(false));
    assert_eq!(trusted(&spare), json!([]));
    // Settings that can't be read trust nothing.
    std::fs::write(&own, "not json").unwrap();
    assert_eq!(homes.on_spare("antigravity", &below), Ok(false));
    for provider in ["claude", "codex"] {
        assert_eq!(homes.on_spare(provider, &below), Ok(false));
    }
    // An account agy never ran on gets no record.
    std::fs::remove_file(&spare).unwrap();
    homes.agy(&[&below], &[]);
    std::fs::remove_file(&spare).unwrap();
    assert_eq!(homes.on_spare("antigravity", &below), Ok(false));
    assert!(!spare.exists());
}

#[test]
fn a_worktrees_trust_goes_on_every_account_it_was_carried_to() {
    let homes = Homes::new();
    let worktree = homes.worktree();
    let [_, work, spare] = homes.agy(&[], &[&homes.project]);
    let root = homes.home.join(WORK);
    let carried = homes.carry_repository(&root, &worktree);
    assert_eq!(carried, Ok(true));
    assert_eq!(homes.on_spare("antigravity", &worktree), Ok(true));
    assert_eq!(trusted(&spare), json!([worktree]));

    std::fs::remove_dir_all(&worktree).unwrap();
    homes.prune().unwrap();
    assert_eq!(trusted(&work), json!([homes.project]));
    assert_eq!(trusted(&spare), json!([]));
}

#[test]
fn a_persons_answer_for_a_worktree_is_copied_as_theirs() {
    let homes = Homes::new();
    let worktree = homes.worktree();
    let [own, _, spare] = homes.agy(&[&worktree], &[]);
    assert_eq!(homes.on_spare("antigravity", &worktree), Ok(true));
    homes.prune().unwrap();
    assert_eq!(trusted(&spare), json!([worktree]));
    set_trusted(&own, &[]);
    homes.prune().unwrap();
    assert_eq!(trusted(&spare), json!([]));
}

#[test]
fn a_copy_is_no_source_for_a_third_account() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    let [own, work, spare] = homes.agy(&[project], &[]);
    assert_eq!(homes.on(WORK, "antigravity", project), Ok(true));
    // Only the copy is left. Its own source can't be read, so it stays for now.
    std::fs::write(&own, "not json").unwrap();
    assert_eq!(homes.on_spare("antigravity", project), Ok(false));
    assert_eq!(trusted(&work), json!([project]));
    assert_eq!(trusted(&spare), json!([]));
}

#[test]
fn a_copy_of_the_repositorys_trust_is_no_evidence_for_a_worktree() {
    let homes = Homes::new();
    let worktree = homes.worktree();
    let [own, work, _] = homes.agy(&[&homes.project], &[]);
    assert_eq!(homes.on(WORK, "antigravity", &homes.project), Ok(true));
    let root = homes.home.join(WORK);
    std::fs::write(&own, "not json").unwrap();
    assert_eq!(homes.carry_repository(&root, &worktree), Ok(false));
    assert_eq!(trusted(&work), json!([homes.project]));
    set_trusted(&own, &[&homes.project]);
    assert_eq!(homes.carry_repository(&root, &worktree), Ok(true));
}

#[test]
fn an_account_added_again_under_a_removed_ones_name_is_another() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    homes.agy(&[project], &[]);
    assert_eq!(homes.on_spare("antigravity", project), Ok(true));
    std::fs::remove_dir_all(homes.home.join(SPARE)).unwrap();
    homes.prune().unwrap();
    homes.agy(&[project], &[]);
    assert_eq!(homes.on_spare("antigravity", project), Ok(true));
}

#[test]
fn trust_taken_back_at_its_source_leaves_every_copy() {
    for at_a_start in [false, true] {
        let homes = Homes::new();
        let project = homes.project.as_path();
        let [own, work, spare] = homes.agy(&[project], &[]);
        for account in [WORK, SPARE] {
            assert_eq!(homes.on(account, "antigravity", project), Ok(true));
        }
        homes.prune().unwrap();
        assert_eq!(trusted(&spare), json!([project]));
        set_trusted(&own, &[]);
        if at_a_start {
            assert_eq!(homes.on_spare("antigravity", project), Ok(false));
        } else {
            homes.prune().unwrap();
        }
        for settings in [&own, &work, &spare] {
            assert_eq!(trusted(settings), json!([]));
        }
        // That was Dure, not the person: trusted again, it is copied again.
        set_trusted(&own, &[project]);
        assert_eq!(homes.on_spare("antigravity", project), Ok(true));
    }
}

#[test]
fn a_copy_the_person_took_out_is_not_copied_back() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    let [own, _, spare] = homes.agy(&[project], &[]);
    assert_eq!(homes.on_spare("antigravity", project), Ok(true));
    set_trusted(&spare, &[]);
    for _ in 0..2 {
        assert_eq!(homes.on_spare("antigravity", project), Ok(false));
        homes.prune().unwrap();
    }
    // Not after a new answer elsewhere either.
    set_trusted(&own, &[]);
    homes.prune().unwrap();
    set_trusted(&own, &[project]);
    assert_eq!(homes.on_spare("antigravity", project), Ok(false));
    assert_eq!(trusted(&spare), json!([]));
    // Trusted there by the person, it is theirs.
    set_trusted(&spare, &[project]);
    set_trusted(&own, &[]);
    homes.prune().unwrap();
    assert_eq!(trusted(&spare), json!([project]));
    assert_eq!(homes.on(WORK, "antigravity", project), Ok(true));
}

#[test]
fn an_entry_the_person_made_survives_every_prune() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    let [own, work, spare] = homes.agy(&[project], &[project]);
    assert_eq!(homes.on_spare("antigravity", project), Ok(true));
    set_trusted(&own, &[]);
    homes.prune().unwrap();
    assert_eq!(trusted(&work), json!([project]));
    assert_eq!(trusted(&spare), json!([project]), "one source is left");
    std::fs::remove_dir_all(project).unwrap();
    homes.prune().unwrap();
    assert_eq!(trusted(&work), json!([project]));
}

#[test]
fn a_copy_becomes_the_persons_when_they_choose_the_folder_in_dure() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    let [own, work, spare] = homes.agy(&[project], &[]);
    for account in [WORK, SPARE] {
        assert_eq!(homes.on(account, "antigravity", project), Ok(true));
    }
    set_trusted(&work, &[]);
    homes.prune().unwrap();
    homes.trust(project).unwrap();
    set_trusted(&own, &[]);
    homes.prune().unwrap();
    for settings in [&work, &spare] {
        assert_eq!(trusted(settings), json!([project]));
    }
}

#[cfg(unix)]
#[test]
fn a_copy_is_known_through_a_link_to_its_home() {
    let homes = Homes::new();
    let project = homes.project.as_path();
    let [own, _, spare] = homes.agy(&[project], &[]);
    let link = homes.home.with_file_name("link");
    std::os::unix::fs::symlink(&homes.home, &link).unwrap();
    let carry = |home: &Path, account: &str| {
        let dure_home = homes.home.join(".dure");
        carry_account_trust(
            "antigravity",
            &home.join(account),
            &dure_home,
            &homes.home,
            project,
        )
    };
    assert_eq!(carry(&link, SPARE), Ok(true));
    std::fs::write(&own, "not json").unwrap();
    assert_eq!(carry(&homes.home, WORK), Ok(false));
    set_trusted(&own, &[project]);
    set_trusted(&spare, &[]);
    assert_eq!(carry(&homes.home, SPARE), Ok(false));
}

#[test]
fn dures_own_entry_counts_only_while_the_repository_is_trusted() {
    let homes = Homes::new();
    let worktree = homes.worktree();
    let [_, work, spare] = homes.agy(&[], &[&homes.project]);
    let root = homes.home.join(WORK);
    homes.carry_repository(&root, &worktree).unwrap();
    // The person took their trust in the repository back.
    let settings = json!({"trustedWorkspaces": [worktree]});
    std::fs::write(&work, settings.to_string()).unwrap();
    assert_eq!(homes.on_spare("antigravity", &worktree), Ok(false));
    assert_eq!(trusted(&spare), json!([]));
}

/// A launch that broke off, or a full disk, leaves no record of what an account
/// took from the person's own settings.
#[cfg(unix)]
#[test]
fn an_answer_taken_back_leaves_no_copy_whose_origin_is_unknown() {
    // When the records go: before the take-back, with or without a start in
    // between, or after it.
    let cases = ["before", "started", "after"];
    for (project, lost) in [false, true]
        .into_iter()
        .flat_map(|project| cases.map(|lost| (project, lost)))
    {
        let homes = Homes::new();
        let dure = homes.home.join(".dure");
        std::fs::create_dir_all(homes.home.join(".codex")).unwrap();
        std::fs::write(homes.home.join(".codex/config.toml"), "# mine\n").unwrap();
        let folder = homes.project.to_str().unwrap();
        let account = |name: &str| dure.join("accounts").join(format!("codex-{name}"));
        let prepare = |name: &str| {
            let root = account(name);
            std::fs::create_dir_all(&root).unwrap();
            prepare_provider_profile_launch("codex", &dure, &homes.home, &root, None).unwrap();
            workspace_trusted("codex", &root, &homes.project).unwrap()
        };
        let answer = |account: Option<&str>| FolderTrustGrant {
            provider: "codex".into(),
            account: account.map(str::to_owned),
            folder: folder.into(),
            answered_on: TrustAnsweredOn::Window,
            phone: None,
            at_ms: 7,
        };
        let names = ["work", "lost", "answered", "fresh"];
        for name in ["work", "lost", "answered"] {
            assert_eq!(prepare(name), Ok(false));
        }
        // One login is answered before its first start.
        std::fs::create_dir_all(account("fresh")).unwrap();
        std::fs::write(account("fresh").join("config.toml"), "# its own\n").unwrap();
        for alone in ["codex-answered", "codex-fresh"] {
            assert_eq!(
                grant_folder_trust(&dure, &homes.home, &answer(Some(alone)), || Ok(())),
                Ok(true)
            );
        }
        assert_eq!(prepare("fresh"), Ok(true));
        let share = || {
            if project {
                grant_project_trust(&dure, &homes.home, folder, 7, || Ok(())).unwrap();
            } else {
                grant_folder_trust(&dure, &homes.home, &answer(None), || Ok(())).unwrap();
            }
        };
        share();
        for name in names {
            assert_eq!(prepare(name), Ok(true), "{name}");
        }
        let lose_records = || {
            for name in ["lost", "answered", "fresh"] {
                std::fs::remove_file(account(name).join(".dure-written-settings-v2")).unwrap();
            }
        };
        if lost != "after" {
            lose_records();
        }
        if lost == "started" {
            for name in names {
                assert_eq!(prepare(name), Ok(true), "{name}");
            }
        }
        take_back_folder_trust(&dure, &homes.home, &answer(None)).unwrap();
        if lost == "after" {
            lose_records();
        }
        assert_eq!(prepare("work"), Ok(false));
        assert_eq!(prepare("lost"), Ok(false));
        assert_eq!(prepare("answered"), Ok(true));
        assert_eq!(prepare("fresh"), Ok(true));
        share();
        for name in names {
            assert_eq!(prepare(name), Ok(true), "{name} after a new answer");
        }
    }
}

/// Dure's own folder for an agent is trusted without an answer, and a folder's
/// other settings are no trust.
#[cfg(unix)]
#[test]
fn a_login_without_a_record_keeps_what_was_trusted_for_it() {
    use std::os::unix::fs::PermissionsExt;
    let homes = Homes::new();
    let dure = homes.home.join(".dure");
    std::fs::create_dir_all(homes.home.join(".codex")).unwrap();
    std::fs::write(homes.home.join(".codex/config.toml"), "# mine\n").unwrap();
    let account = dure.join("accounts/codex-work");
    std::fs::create_dir_all(&account).unwrap();
    let project = homes.project.to_str().unwrap();
    let settings = account.join("config.toml");
    std::fs::write(
        &settings,
        format!("[projects.'{project}']\ntrust_level = 'trusted'\nnote = 'kept'\n"),
    )
    .unwrap();
    let made = homes.home.join("made");
    std::fs::create_dir(&made).unwrap();
    std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        crate::trust_made_folder(
            &dure,
            &homes.home,
            "agent-1",
            "codex",
            Some("codex-work"),
            &made
        ),
        Ok(true)
    );
    prepare_provider_profile_launch("codex", &dure, &homes.home, &account, None).unwrap();
    let trusted = |folder| workspace_trusted("codex", &account, folder).unwrap();
    assert_eq!(trusted(&made), Ok(true));
    assert_eq!(trusted(&homes.project), Ok(false));
    let written = std::fs::read_to_string(&settings).unwrap();
    assert!(written.contains("note = "), "{written}");
}

/// Dure still lists an answer whose entry the person took out in Codex. The
/// login's record says that what it has now came from the shared answer.
#[cfg(unix)]
#[test]
fn an_outdated_answer_makes_no_copy_the_logins_own() {
    let homes = Homes::new();
    let dure = homes.home.join(".dure");
    std::fs::create_dir_all(homes.home.join(".codex")).unwrap();
    std::fs::write(homes.home.join(".codex/config.toml"), "# mine\n").unwrap();
    let account = dure.join("accounts/codex-work");
    std::fs::create_dir_all(&account).unwrap();
    let prepare = || {
        prepare_provider_profile_launch("codex", &dure, &homes.home, &account, None).unwrap();
        workspace_trusted("codex", &account, &homes.project).unwrap()
    };
    let folder = homes.project.to_str().unwrap();
    let answer = |account: Option<&str>| FolderTrustGrant {
        provider: "codex".into(),
        account: account.map(str::to_owned),
        folder: folder.into(),
        answered_on: TrustAnsweredOn::Window,
        phone: None,
        at_ms: 7,
    };
    let give = |answer| grant_folder_trust(&dure, &homes.home, &answer, || Ok(()));
    assert_eq!(prepare(), Ok(false));
    assert_eq!(give(answer(Some("codex-work"))), Ok(true));
    assert_eq!(prepare(), Ok(true));
    crate::codex_trust::untrust_folder(&account.join("config.toml"), folder).unwrap();
    assert_eq!(prepare(), Ok(false));
    assert_eq!(give(answer(None)), Ok(true));
    assert_eq!(prepare(), Ok(true));
    assert_eq!(prepare(), Ok(true));
    take_back_folder_trust(&dure, &homes.home, &answer(None)).unwrap();
    assert_eq!(prepare(), Ok(false));
}
