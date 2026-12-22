use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

struct Homes {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Homes {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap().join("home");
        let project = home.join("code/project");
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
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        path
    }

    fn trust(&self, folder: &Path) -> Result<(), String> {
        trust_project(&self.home.join(".dure"), &self.home, folder)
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
    expected["projects"][project] = json!({"hasTrustDialogAccepted": true});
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
    assert!(written.iter().all(|stamp| stamp.mode & 0o7777 == 0o640));
    homes.trust(&homes.project).unwrap();
    assert!(stamps() == written, "already trusted: nothing is written");
}

#[test]
fn a_folder_claude_opens_without_asking_is_not_recorded_again() {
    let homes = Homes::new();
    let parent = homes.project.parent().unwrap().to_str().unwrap();
    let state = json!({"projects": {parent: {"hasTrustDialogAccepted": true}}});
    let file = homes.put(".claude.json", &state);
    homes.trust(&homes.project).unwrap();
    assert_eq!(read(&file), state);
}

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
