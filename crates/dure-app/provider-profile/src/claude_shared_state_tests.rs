use super::*;

#[test]
fn unattended_workspace_trust_reads_prior_decisions_without_writing() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("project");
    let child = workspace.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let workspace = dunce::canonicalize(workspace).unwrap();
    let config = root.path().join(".claude.json");
    assert!(!workspace_trusted(&config, &child).unwrap());
    assert!(!config.exists());
    let mut document = serde_json::json!({"projects": {
        project_key(workspace.to_str().unwrap()): {"hasTrustDialogAccepted": true}
    }, "oauthAccount": "private-fixture"});
    std::fs::write(&config, serde_json::to_vec(&document).unwrap()).unwrap();
    let before = std::fs::read(&config).unwrap();
    assert!(workspace_trusted(&config, &child).unwrap());
    assert_eq!(std::fs::read(&config).unwrap(), before);
    document["projects"][project_key(dunce::canonicalize(&child).unwrap().to_str().unwrap())] =
        serde_json::json!({"hasTrustDialogAccepted": false});
    std::fs::write(&config, serde_json::to_vec(&document).unwrap()).unwrap();
    // Claude Code 2.1.354 starts here too: `false` does not make it ask.
    assert!(workspace_trusted(&config, &child).unwrap());
    let sibling = root.path().join("project-sibling");
    std::fs::create_dir(&sibling).unwrap();
    assert!(!workspace_trusted(&config, &sibling).unwrap());
    std::fs::write(&config, b"invalid").unwrap();
    assert!(workspace_trusted(&config, &child).is_err());
}

/// Each row is what Claude Code 2.1.354 did with that one folder accepted, in
/// folders made the same way: which of them it opened without its question.
#[test]
fn workspace_trust_covers_the_folders_claude_opens_without_asking() {
    let root = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(root.path()).unwrap();
    let git = |directory: &Path, arguments: &[&str]| {
        let mut command = Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let status = command
            .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "protocol.file.allow=always"])
            .args(arguments)
            .current_dir(directory)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        assert!(status.unwrap().success(), "git {arguments:?}");
    };
    let project = base.join("parent/project");
    let source = base.join("source");
    for repository in [&project, &source] {
        std::fs::create_dir_all(repository).unwrap();
        git(repository, &["init", "--quiet"]);
        git(
            repository,
            &["commit", "--quiet", "--allow-empty", "-m", "x"],
        );
    }
    for (branch, path) in [("inner", ".worktrees/inner"), ("beside", "../beside")] {
        git(
            &project,
            &["worktree", "add", "--quiet", "-b", branch, path],
        );
    }
    let source = source.to_str().unwrap();
    git(&project, &["submodule", "add", "--quiet", source, "module"]);
    for folder in [
        "parent/project/child/deep",
        "parent/project/.worktrees/inner/sub",
        "parent/project/nested/sub",
        "parent/plain/sub",
    ] {
        std::fs::create_dir_all(base.join(folder)).unwrap();
    }
    git(&project.join("nested"), &["init", "--quiet"]);
    // Folders whose own Git files point at the project, or above themselves.
    for folder in ["file", "record", "common", "above", "empty/.git"] {
        std::fs::create_dir_all(base.join("parent/planted").join(folder)).unwrap();
    }
    let planted = base.join("parent/planted");
    let dot_git = project.join(".git");
    let point = |file: &str, line: String| std::fs::write(planted.join(file), line).unwrap();
    point("file/.git", format!("gitdir: {}\n", dot_git.display()));
    let record = dot_git.join("worktrees/inner");
    point("record/.git", format!("gitdir: {}\n", record.display()));
    for repository in ["common", "above"] {
        git(&planted.join(repository), &["init", "--quiet"]);
    }
    point("common/.git/commondir", format!("{}\n", dot_git.display()));
    git(
        &planted.join("above"),
        &["config", "core.worktree", "../../.."],
    );
    git(
        &project,
        &["worktree", "add", "--quiet", "-b", "moved", "../moving"],
    );
    std::fs::rename(base.join("parent/moving"), base.join("parent/moved")).unwrap();
    let bare = base.join("parent/bare.git");
    git(
        &base,
        &["clone", "--quiet", "--bare", source, bare.to_str().unwrap()],
    );
    git(
        &bare,
        &["worktree", "add", "--quiet", "-b", "tree", "../bare-tree"],
    );

    let folders = [
        "parent/project",
        "parent/project/child",
        "parent/project/child/deep",
        "parent/project/.worktrees/inner",
        "parent/project/.worktrees/inner/sub",
        "parent/beside",
        "parent/project/nested",
        "parent/project/nested/sub",
        "parent/project/module",
        "parent/plain",
        "parent/plain/sub",
        "parent/planted/file",
        "parent/planted/record",
        "parent/planted/common",
        "parent/planted/above",
        "parent/planted/empty",
        "parent/moved",
        "parent/bare-tree",
    ];
    let config = root.path().join(".claude.json");
    let opened = |accepted: &str, refused: Option<&str>| -> Vec<&str> {
        let mut projects = serde_json::json!({});
        for (folder, answer) in [(Some(accepted), true), (refused, false)] {
            if let Some(folder) = folder {
                let folder = base.join(PathBuf::from_iter(folder.split('/')));
                projects[project_key(folder.to_str().unwrap())] =
                    serde_json::json!({ "hasTrustDialogAccepted": answer });
            }
        }
        let document = serde_json::json!({ "projects": projects });
        std::fs::write(&config, document.to_string()).unwrap();
        folders
            .into_iter()
            .filter(|folder| workspace_trusted(&config, &base.join(folder)).unwrap())
            .collect()
    };
    let (repository, nested, plain) = (&folders[..6], &folders[6..8], &folders[9..11]);
    assert_eq!(opened("parent/project", None), repository);
    assert_eq!(
        opened("parent/project", Some("parent/project/child")),
        repository
    );
    assert_eq!(opened("parent/project/child", None), &folders[1..3]);
    let inner = "parent/project/.worktrees/inner";
    assert_eq!(opened(inner, None), &folders[3..5]);
    assert_eq!(opened(inner, Some("parent/project")), &folders[3..5]);
    assert_eq!(opened("parent/project/.worktrees", None), [""; 0]);
    assert_eq!(opened("parent/project/nested", None), nested);
    assert_eq!(opened("parent", None), plain);
    assert_eq!(opened("parent", Some("parent/plain")), plain);
    assert_eq!(opened("parent", Some("parent/project")), plain);
    let child = "parent/project/child";
    assert_eq!(opened(child, Some("parent/project")), &folders[1..3]);
    assert_eq!(opened("elsewhere", None), [""; 0]);
    assert_eq!(opened("parent/planted", None), [""; 0]);
    // Claude asked about some worktrees of an accepted bare repository and
    // opened others, so Dure counts none.
    assert_eq!(opened("parent/bare.git", None), [""; 0]);
    for folder in &folders[11..] {
        assert_eq!(opened(folder, None), [*folder], "its own answer counts");
    }

    // Git can also write both links relative to the folder they are in.
    let inside = project.join(".worktrees/inner/.git");
    std::fs::write(inside, "gitdir: ../../.git/worktrees/inner\n").unwrap();
    std::fs::write(record.join("gitdir"), "../../../.worktrees/inner/.git\n").unwrap();
    assert_eq!(opened("parent/project", None), repository);
}

#[cfg(unix)]
#[test]
fn unattended_workspace_trust_rejects_symlinked_config() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    std::fs::write(&source, b"{}").unwrap();
    let config = root.path().join(".claude.json");
    std::os::unix::fs::symlink(&source, &config).unwrap();
    assert!(workspace_trusted(&config, root.path()).is_err());
}
use serde_json::json;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::Duration;

struct Fixture {
    _temp: tempfile::TempDir,
    home: PathBuf,
    accounts: PathBuf,
    a: PathBuf,
    b: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let accounts = home.join(".dure/accounts");
        let a = accounts.join("claude-a");
        let b = accounts.join("claude-b");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        Self {
            _temp: temp,
            home,
            accounts,
            a,
            b,
        }
    }

    fn path(&self, source: &str) -> PathBuf {
        match source {
            "default" => self.home.join(STATE_FILE),
            "a" => self.a.join(STATE_FILE),
            "b" => self.b.join(STATE_FILE),
            _ => unreachable!(),
        }
    }

    fn write(&self, source: &str, value: Value) {
        std::fs::write(
            self.path(source),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
    }

    fn read(&self, source: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.path(source)).unwrap()).unwrap()
    }

    fn edit(&self, source: &str, edit: impl FnOnce(&mut Map<String, Value>)) {
        let mut value = self.read(source);
        edit(value.as_object_mut().unwrap());
        self.write(source, value);
    }

    fn converge(&self, current: &Path) -> Result<(), String> {
        converge(&self.home, &self.accounts, Some(current), None)
    }
}

fn identity(name: &str, servers: Value) -> Value {
    json!({
        "oauthAccount": { "accountUuid": name },
        "mcpServers": servers,
        "projects": {
            "/workspace": {
                "hasTrustDialogAccepted": true,
                "lastSessionId": format!("session-{name}")
            }
        }
    })
}

fn server(command: &str) -> Value {
    json!({ "command": command })
}

#[test]
fn independent_add_and_remove_deltas_converge_without_resurrecting_a_server() {
    let fixture = Fixture::new();
    fixture.write(
        "default",
        identity("default", json!({ "keep": server("keep") })),
    );
    fixture.write("a", identity("a", json!({ "remove": server("remove") })));
    fixture.write("b", identity("b", json!({})));
    fixture.converge(&fixture.a).unwrap();

    fixture.edit("a", |document| {
        let servers = document
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .unwrap();
        servers.remove("remove");
        servers.insert("from-a".into(), server("a"));
    });
    fixture.edit("b", |document| {
        document
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("from-b".into(), server("b"));
    });
    fixture.converge(&fixture.b).unwrap();

    for source in ["default", "a", "b"] {
        let document = fixture.read(source);
        assert!(document["mcpServers"]["keep"].is_object());
        assert!(document["mcpServers"]["from-a"].is_object());
        assert!(document["mcpServers"]["from-b"].is_object());
        assert!(document["mcpServers"].get("remove").is_none());
    }
}

#[test]
fn same_key_conflict_uses_the_latest_complete_definition() {
    let fixture = Fixture::new();
    fixture.write(
        "default",
        identity("default", json!({ "same": server("initial") })),
    );
    fixture.write("a", identity("a", json!({})));
    fixture.write("b", identity("b", json!({})));
    fixture.converge(&fixture.a).unwrap();

    fixture.edit("a", |document| {
        document
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("same".into(), server("a"));
    });
    std::thread::sleep(Duration::from_millis(5));
    fixture.edit("b", |document| {
        document
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("same".into(), server("b"));
    });
    fixture.converge(&fixture.b).unwrap();

    for source in ["default", "a", "b"] {
        assert_eq!(fixture.read(source)["mcpServers"]["same"]["command"], "b");
    }
}

#[test]
fn convergence_preserves_unreviewed_project_state_and_empty_project_containers() {
    let fixture = Fixture::new();
    fixture.write(
        "default",
        json!({
            "oauthAccount": { "accountUuid": "default" },
            "projects": {
                "/empty": {},
                "/private": {
                    "lastSessionId": "private-session",
                    "hasTrustDialogAccepted": true
                }
            }
        }),
    );
    fixture.write("a", identity("a", json!({})));
    fixture.write("b", identity("b", json!({})));
    fixture.converge(&fixture.a).unwrap();

    let document = fixture.read("default");
    assert_eq!(document["projects"]["/empty"], json!({}));
    assert_eq!(
        document["projects"]["/private"]["lastSessionId"],
        "private-session"
    );
    assert_eq!(
        document["projects"]["/private"]["hasTrustDialogAccepted"],
        true
    );
}

#[test]
fn fault_rolls_back_published_files_and_never_puts_mcp_secrets_in_the_error() {
    let fixture = Fixture::new();
    fixture.write("default", identity("default", json!({})));
    fixture.write("a", identity("a", json!({})));
    fixture.write("b", identity("b", json!({})));
    fixture.converge(&fixture.a).unwrap();
    let default_before = std::fs::read(fixture.path("default")).unwrap();
    let b_before = std::fs::read(fixture.path("b")).unwrap();
    let manifest = fixture.accounts.join(MANIFEST_FILE);
    let manifest_before = std::fs::read(&manifest).unwrap();

    fixture.edit("a", |document| {
        document.insert(
            "mcpServers".into(),
            json!({
                "secret-server": {
                    "type": "http",
                    "url": "https://fixture.invalid",
                    "headers": { "Authorization": "Bearer never-log-this" }
                }
            }),
        );
    });
    let a_after_edit = std::fs::read(fixture.path("a")).unwrap();
    let error = converge(&fixture.home, &fixture.accounts, Some(&fixture.a), Some(1)).unwrap_err();

    assert!(error.starts_with("credential_overlay_fault_injected:"));
    assert!(!error.contains("never-log-this"));
    assert_eq!(
        std::fs::read(fixture.path("default")).unwrap(),
        default_before
    );
    assert_eq!(std::fs::read(fixture.path("a")).unwrap(), a_after_edit);
    assert_eq!(std::fs::read(fixture.path("b")).unwrap(), b_before);
    assert_eq!(std::fs::read(&manifest).unwrap(), manifest_before);
    fixture.converge(&fixture.b).unwrap();
}

/// `.claude.json.lock` beside a source's file, as Claude makes it.
fn claude_lock(fixture: &Fixture, source: &str) -> PathBuf {
    let lock = fixture.path(source).with_file_name(".claude.json.lock");
    std::fs::create_dir(&lock).unwrap();
    lock
}

fn servers(fixture: &Fixture, source: &str) -> Vec<String> {
    let document = fixture.read(source);
    let servers = document["mcpServers"].as_object();
    servers.map_or(Vec::new(), |servers| servers.keys().cloned().collect())
}

fn put_server(fixture: &Fixture, source: &str, name: &str, definition: Value) {
    fixture.edit(source, |document| {
        object_at(document, "mcpServers").insert(name.into(), definition);
    });
}

fn manifest(fixture: &Fixture) -> Value {
    serde_json::from_slice(&std::fs::read(fixture.accounts.join(MANIFEST_FILE)).unwrap()).unwrap()
}

fn left_out(fixture: &Fixture) -> Value {
    let record = std::fs::read(fixture.accounts.join(LEFT_OUT_FILE)).unwrap();
    serde_json::from_slice::<Value>(&record).unwrap()["accounts"].clone()
}

/// The home and both accounts, which all know `kept`.
fn shared() -> Fixture {
    let fixture = Fixture::new();
    for source in ["default", "a", "b"] {
        fixture.write(source, identity(source, json!({ "kept": server("kept") })));
    }
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(
        manifest(&fixture)["sources"],
        json!(["claude-a", "claude-b", "default"])
    );
    fixture
}

const SETTINGS_LEFT: LeftUndone = LeftUndone::ClaudeSettings;

/// Claude has read its file and writes that older copy back, with a server of
/// its own, `after` a launch began to share one from another account.
fn a_claude_puts_its_older_copy_back(after: Duration) -> (Fixture, Vec<LeftUndone>) {
    let fixture = shared();
    put_server(&fixture, "a", "from-a", server("a"));
    let lock = claude_lock(&fixture, "b");
    let mut older = fixture.read("b");
    older["mcpServers"]["from-b"] = server("b");
    let reported = std::thread::scope(|scope| {
        let launch = scope.spawn(|| {
            fixture.converge(&fixture.a).unwrap();
            left_undone::take_reported()
        });
        std::thread::sleep(after);
        fixture.write("b", older);
        std::fs::remove_dir(&lock).unwrap();
        launch.join().unwrap()
    });
    (fixture, reported)
}

#[test]
fn a_server_survives_claude_putting_its_older_copy_back() {
    let (fixture, reported) = a_claude_puts_its_older_copy_back(Duration::from_millis(300));
    assert_eq!(reported, []);
    fixture.converge(&fixture.b).unwrap();
    for source in ["default", "a", "b"] {
        assert_eq!(servers(&fixture, source), ["from-a", "from-b", "kept"]);
    }
}

#[test]
fn an_account_left_out_for_its_lock_is_not_taken_for_one_that_removed_a_server() {
    let (fixture, reported) = a_claude_puts_its_older_copy_back(Duration::from_millis(3500));
    assert_eq!(reported, [SETTINGS_LEFT]);
    assert_eq!(
        manifest(&fixture)["sources"],
        json!(["claude-a", "default"])
    );
    assert_eq!(servers(&fixture, "default"), ["from-a", "kept"]);
    assert_eq!(servers(&fixture, "b"), ["from-b", "kept"]);

    fixture.converge(&fixture.b).unwrap();
    for source in ["default", "a", "b"] {
        assert_eq!(servers(&fixture, source), ["from-a", "from-b", "kept"]);
    }
}

#[test]
fn a_launch_waits_once_for_all_held_locks_and_leaves_them_there() {
    let fixture = shared();
    put_server(&fixture, "a", "from-a", server("a"));
    let locks = ["default", "b"].map(|source| claude_lock(&fixture, source));
    let start = Instant::now();
    fixture.converge(&fixture.a).unwrap();
    let waited = start.elapsed();
    assert!(waited >= ROUND_WAIT, "{waited:?}");
    assert!(waited < ROUND_WAIT * 2, "{waited:?}");
    assert_eq!(left_undone::take_reported(), [SETTINGS_LEFT; 2]);
    assert!(locks.iter().all(|lock| lock.is_dir()));
    assert!(!fixture.a.join(".claude.json.lock").exists());
    assert_eq!(manifest(&fixture)["sources"], json!(["claude-a"]));
    assert_eq!(servers(&fixture, "default"), ["kept"]);

    // The home is back like any account, with what the others did meanwhile.
    for lock in &locks {
        std::fs::remove_dir(lock).unwrap();
    }
    fixture.converge(&fixture.b).unwrap();
    for source in ["default", "a", "b"] {
        assert_eq!(servers(&fixture, source), ["from-a", "kept"]);
    }
}

#[test]
fn a_launch_with_nothing_to_share_takes_none_of_claudes_locks() {
    let fixture = shared();
    let lock = claude_lock(&fixture, "b");
    let folder = || std::fs::metadata(&fixture.a).unwrap().modified().unwrap();
    let before = folder();
    let start = Instant::now();
    fixture.converge(&fixture.a).unwrap();
    assert!(start.elapsed() < ROUND_WAIT);
    assert_eq!(left_undone::take_reported(), []);
    assert_eq!(folder(), before);
    assert!(lock.is_dir());
}

#[test]
fn a_launch_does_not_wait_for_a_lock_left_behind_and_leaves_it_to_claude() {
    let fixture = shared();
    put_server(&fixture, "a", "from-a", server("a"));
    let lock = claude_lock(&fixture, "b");
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(60);
    let folder = crate::platform::claude_lock_folder(&lock).unwrap();
    folder.set_modified(long_ago).unwrap();
    let start = Instant::now();
    fixture.converge(&fixture.a).unwrap();
    assert!(start.elapsed() < ROUND_WAIT);
    assert_eq!(left_undone::take_reported(), [SETTINGS_LEFT]);
    assert!(lock.is_dir());
    assert_eq!(servers(&fixture, "default"), ["from-a", "kept"]);
    assert_eq!(servers(&fixture, "b"), ["kept"]);
}

#[test]
fn one_unreadable_account_among_three_leaves_out_that_one_alone() {
    let fixture = shared();
    for source in ["default", "a", "b"] {
        put_server(&fixture, source, "gone", server("gone"));
    }
    fixture.converge(&fixture.a).unwrap();
    let whole = fixture.read("b");

    std::fs::write(fixture.path("b"), b"not-json").unwrap();
    fixture.edit("a", |document| {
        let servers = object_at(document, "mcpServers");
        servers.remove("gone");
        servers.insert("from-a".into(), server("a"));
    });
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(left_undone::take_reported(), [SETTINGS_LEFT]);
    assert_eq!(servers(&fixture, "default"), ["from-a", "kept"]);
    assert_eq!(std::fs::read(fixture.path("b")).unwrap(), b"not-json");
    assert!(!fixture.b.join(".claude.json.lock").exists());
    assert_eq!(
        manifest(&fixture)["sources"],
        json!(["claude-a", "default"])
    );

    // What it does before it is back counts everywhere, a removal too. What it
    // missed, here that `gone` was removed, is not undone.
    fixture.write("b", whole);
    fixture.edit("b", |document| {
        let servers = object_at(document, "mcpServers");
        servers.remove("kept");
        servers.insert("from-b".into(), server("b"));
        servers.insert("from-a".into(), server("changed-in-b"));
    });
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(left_undone::take_reported(), []);
    for source in ["default", "a", "b"] {
        assert_eq!(servers(&fixture, source), ["from-a", "from-b"]);
        let document = fixture.read(source);
        assert_eq!(document["mcpServers"]["from-a"], server("changed-in-b"));
    }
    assert_eq!(left_out(&fixture), json!({}));
}

/// The home and both accounts, which share two servers and a trusted folder.
fn sharing_three() -> Fixture {
    let fixture = shared();
    put_server(&fixture, "a", "second", server("second"));
    fixture.converge(&fixture.a).unwrap();
    fixture
}

fn assert_all_share(fixture: &Fixture, expected: &[&str]) {
    for source in ["default", "a", "b"] {
        assert_eq!(servers(fixture, source), expected, "{source}");
        let document = fixture.read(source);
        let trusted = &document["projects"]["/workspace"]["hasTrustDialogAccepted"];
        assert_eq!(trusted, &json!(true), "{source}");
    }
}

/// The time Claude writes into a file it starts now, after the last round.
fn started_now() -> String {
    let pause = Duration::from_millis(20);
    std::thread::sleep(pause);
    let now = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).to_rfc3339();
    std::thread::sleep(pause);
    now
}

/// What Claude leaves after a deleted file, or one it could not read and the
/// person reset: a file without the person's servers and folders, or already
/// with the first new ones, and with the time it was started.
#[test]
fn a_file_made_anew_removes_nothing_and_gets_what_the_others_have() {
    let kept = ["kept", "second"];
    for unreadable in [false, true] {
        for (started, holds, expected) in [
            (false, json!({}), &kept[..]),
            (true, json!({}), &kept[..]),
            (
                true,
                json!({ "mcpServers": { "new": server("new") } }),
                &["kept", "new", "second"][..],
            ),
            // The person trusted the folder again before the next launch.
            (
                true,
                json!({ "projects": { "/workspace": { "hasTrustDialogAccepted": true } } }),
                &kept[..],
            ),
            // Only one entry is missing.
            (
                true,
                json!({
                    "mcpServers": { "kept": server("kept") },
                    "projects": { "/workspace": { "hasTrustDialogAccepted": true } }
                }),
                &kept[..],
            ),
            // Claude's own defaults are no answer.
            (
                true,
                json!({ "projects": { "/workspace": { "hasTrustDialogAccepted": false } } }),
                &kept[..],
            ),
        ] {
            let fixture = sharing_three();
            if unreadable {
                std::fs::write(fixture.path("b"), b"not-json").unwrap();
                fixture.converge(&fixture.a).unwrap();
                assert_eq!(left_undone::take_reported(), [SETTINGS_LEFT]);
            }
            std::fs::remove_file(fixture.path("b")).unwrap();
            let mut fresh = holds;
            if started {
                fresh["firstStartTime"] = json!(started_now());
            }
            fixture.write("b", fresh);
            fixture.converge(&fixture.a).unwrap();
            assert_all_share(&fixture, expected);

            // From then on, what the person removes there counts.
            fixture.edit("b", |document| {
                document.remove("mcpServers");
            });
            fixture.converge(&fixture.a).unwrap();
            assert_all_share(&fixture, &[]);
        }
    }
}

#[test]
fn what_a_person_removes_from_a_file_that_is_not_new_counts_everywhere() {
    // All of it at once, from a file Claude started long ago.
    let fixture = sharing_three();
    fixture.edit("b", |document| {
        document.insert("firstStartTime".into(), json!("2026-01-01T00:00:00.000Z"));
        document.remove("mcpServers");
        document.remove("projects");
    });
    fixture.converge(&fixture.a).unwrap();
    for source in ["default", "a", "b"] {
        assert!(servers(&fixture, source).is_empty(), "{source}");
    }

    // The only entry they share, from a file that doesn't tell its time.
    let fixture = Fixture::new();
    for source in ["default", "a", "b"] {
        fixture.write(source, json!({ "mcpServers": { "only": server("only") } }));
    }
    fixture.converge(&fixture.a).unwrap();
    fixture.write("b", json!({}));
    fixture.converge(&fixture.a).unwrap();
    for source in ["default", "a", "b"] {
        assert!(servers(&fixture, source).is_empty(), "{source}");
    }
}

/// Dure makes the file of a new account, and Claude adds the time when it
/// first starts there. The next launch settles that such a file is known.
#[test]
fn a_file_dure_made_counts_as_known_from_the_launch_after_claudes_first_start() {
    let fixture = sharing_three();
    let started = started_now();
    fixture.edit("b", |document| {
        document.insert("firstStartTime".into(), json!(started));
    });
    let record = || std::fs::read(fixture.accounts.join(MANIFEST_FILE)).unwrap();
    let version = || version(&fixture.accounts.join(MANIFEST_FILE), "").unwrap();
    let (content, first) = (record(), version());
    fixture.converge(&fixture.a).unwrap();
    let second = version();
    assert_eq!(record(), content);
    assert!(second != first);
    fixture.converge(&fixture.a).unwrap();
    assert!(version() == second, "once is enough");

    fixture.edit("b", |document| {
        object_at(document, "mcpServers").remove("second");
    });
    fixture.converge(&fixture.a).unwrap();
    assert_all_share(&fixture, &["kept"]);
}

/// Its older value must not win, and trust the person took back must not
/// come back with it.
#[test]
fn an_account_that_is_back_does_not_undo_what_it_missed() {
    let fixture = shared();
    let lock = claude_lock(&fixture, "b");
    let folder = crate::platform::claude_lock_folder(&lock).unwrap();
    folder
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    let trusted = |source: &str| {
        fixture.read(source)["projects"]["/workspace"]["hasTrustDialogAccepted"] == json!(true)
    };
    assert!(trusted("b"));
    put_server(&fixture, "a", "kept", server("newer"));
    assert!(untrust_folder(&fixture.path("a"), "/workspace").unwrap());
    // Also when several rounds pass meanwhile.
    fixture.converge(&fixture.a).unwrap();
    put_server(&fixture, "a", "later", server("later"));
    fixture.converge(&fixture.a).unwrap();
    assert!(trusted("b") && !trusted("default"));
    let record = fixture.accounts.join(LEFT_OUT_FILE);
    dure_private_files::assert_owner_regular_file(&record).unwrap();
    #[cfg(unix)]
    let mode = std::fs::metadata(&record).unwrap().permissions().mode();
    #[cfg(unix)]
    assert_eq!(mode & 0o777, 0o600);
    left_undone::take_reported();

    // Nothing new to share: the others' locks stay untouched.
    let made = || std::fs::metadata(&fixture.a).unwrap().modified().unwrap();
    let before = made();
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(made(), before);
    assert_eq!(left_undone::take_reported(), [SETTINGS_LEFT]);

    std::fs::remove_dir(&lock).unwrap();
    put_server(&fixture, "b", "from-b", server("b"));
    fixture.converge(&fixture.b).unwrap();
    for source in ["default", "a", "b"] {
        assert!(!trusted(source), "{source}");
        assert_eq!(servers(&fixture, source), ["from-b", "kept", "later"]);
        let document = fixture.read(source);
        assert_eq!(document["mcpServers"]["kept"], server("newer"));
    }
}

#[test]
fn an_unreadable_home_leaves_the_accounts_sharing() {
    let fixture = shared();
    std::fs::write(fixture.path("default"), b"not-json").unwrap();
    put_server(&fixture, "a", "from-a", server("a"));
    fixture.converge(&fixture.b).unwrap();
    assert_eq!(servers(&fixture, "b"), ["from-a", "kept"]);
    assert_eq!(std::fs::read(fixture.path("default")).unwrap(), b"not-json");
    assert_eq!(
        manifest(&fixture)["sources"],
        json!(["claude-a", "claude-b"])
    );
}

#[cfg(unix)]
#[test]
fn a_file_or_folder_that_is_not_the_persons_own_is_left_out_untouched() {
    let fixture = shared();
    let elsewhere = fixture.home.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let target = elsewhere.join("state.json");
    std::fs::rename(fixture.path("b"), &target).unwrap();
    std::os::unix::fs::symlink(&target, fixture.path("b")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fixture.accounts.join("claude-link")).unwrap();
    let before = std::fs::read(&target).unwrap();
    put_server(&fixture, "a", "from-a", server("a"));
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(left_undone::take_reported(), [SETTINGS_LEFT; 2]);
    assert_eq!(servers(&fixture, "default"), ["from-a", "kept"]);
    assert_eq!(std::fs::read(&target).unwrap(), before);
    assert!(fixture.path("b").is_symlink());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
}

#[test]
fn a_missing_file_is_made_and_an_account_that_left_takes_nothing_along() {
    let fixture = shared();
    put_server(&fixture, "a", "from-a", server("a"));
    fixture.converge(&fixture.a).unwrap();
    std::fs::remove_file(fixture.path("b")).unwrap();
    std::fs::remove_dir_all(&fixture.a).unwrap();
    fixture.converge(&fixture.b).unwrap();
    assert_eq!(
        manifest(&fixture)["sources"],
        json!(["claude-b", "default"])
    );
    for source in ["default", "b"] {
        assert_eq!(servers(&fixture, source), ["from-a", "kept"]);
    }
    assert_eq!(left_undone::take_reported(), []);
}

#[test]
fn an_unreadable_record_stops_the_round_and_changes_nothing() {
    let fixture = shared();
    let record = fixture.accounts.join(MANIFEST_FILE);
    std::fs::write(&record, b"not-json").unwrap();
    put_server(&fixture, "a", "from-a", server("a"));
    let error = fixture.converge(&fixture.a).unwrap_err();
    assert!(error.starts_with("credential_shared_state_storage_untrusted:"));
    assert_eq!(servers(&fixture, "default"), ["kept"]);
    assert_eq!(std::fs::read(&record).unwrap(), b"not-json");
    for source in ["default", "a", "b"] {
        std::fs::remove_dir(claude_lock(&fixture, source)).unwrap();
    }
}

#[test]
fn a_later_versions_fields_in_the_record_are_ignored() {
    let fixture = shared();
    let mut record = manifest(&fixture);
    record["later"] = json!({ "any": ["thing"] });
    record["authority"]["later"] = json!(true);
    record["authority"]["projects"]["/workspace"]["disabledMcpServers"] = json!(["kept"]);
    let path = fixture.accounts.join(MANIFEST_FILE);
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    // Nothing to share, nothing to write.
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(manifest(&fixture), record);

    put_server(&fixture, "a", "from-a", server("a"));
    fixture.converge(&fixture.a).unwrap();
    assert_eq!(servers(&fixture, "b"), ["from-a", "kept"]);
    let written = manifest(&fixture);
    let fields: Vec<_> = written.as_object().unwrap().keys().collect();
    assert_eq!(fields, ["authority", "schemaVersion", "sources"]);
    let project = &written["authority"]["projects"]["/workspace"];
    assert_eq!(project, &json!({ "hasTrustDialogAccepted": true }));
}

/// Whoever gets Claude's lock next must find the file as it was.
#[test]
fn a_rollback_is_done_before_claudes_locks_are_given_back() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for _ in 0..40 {
        let fixture = shared();
        put_server(&fixture, "a", "from-a", server("a"));
        let before = std::fs::read(fixture.path("default")).unwrap();
        let lock = fixture.home.join(".claude.json.lock");
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let claude = scope.spawn(|| {
                let mut found = BTreeSet::new();
                while !done.load(Ordering::Relaxed) {
                    if std::fs::create_dir(&lock).is_ok() {
                        found.insert(std::fs::read(fixture.path("default")).unwrap());
                        std::fs::remove_dir(&lock).unwrap();
                        std::thread::sleep(Duration::from_micros(200));
                    }
                }
                found
            });
            let error = converge(&fixture.home, &fixture.accounts, None, Some(1)).unwrap_err();
            assert!(error.starts_with("credential_overlay_fault_injected:"));
            done.store(true, Ordering::Relaxed);
            assert!(claude.join().unwrap().iter().all(|found| *found == before));
        });
        assert_eq!(std::fs::read(fixture.path("default")).unwrap(), before);
    }
}

#[test]
fn recording_or_taking_back_trust_waits_for_claude() {
    let fixture = shared();
    let folder = dunce::canonicalize(&fixture.home).unwrap();
    let folder = folder.to_str().unwrap();
    let state = fixture.path("b");
    for change in [trust_folder, untrust_folder] {
        let lock = claude_lock(&fixture, "b");
        let mut older = fixture.read("b");
        older["saved"] = json!("by Claude");
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| change(&state, folder));
            std::thread::sleep(Duration::from_millis(300));
            fixture.write("b", older);
            std::fs::remove_dir(&lock).unwrap();
            assert_eq!(writer.join().unwrap(), Ok(true));
        });
        assert_eq!(fixture.read("b")["saved"], "by Claude");
        assert!(!lock.exists());
    }
    assert_eq!(lists_folder(&state, folder), Ok(false));

    let lock = claude_lock(&fixture, "b");
    let before = std::fs::read(&state).unwrap();
    let soon = Instant::now() + Duration::from_millis(100);
    assert!(trust_folder_until(&state, folder, soon).is_err());
    assert_eq!(std::fs::read(&state).unwrap(), before);
    assert!(lock.is_dir());
}

#[test]
fn generation_change_after_staging_is_retried_without_overwriting_the_new_writer() {
    let fixture = Fixture::new();
    fixture.write("default", identity("default", json!({})));
    let path = fixture.path("default");
    let expected = version(&path, "credential_shared_state_source_untrusted").unwrap();
    let external = serde_json::to_vec(&json!({ "externalWriter": true })).unwrap();
    let mut transaction = OverlayTransaction::default();
    let mut fault = FaultInjection::default();

    let result = atomic_replace_regular_file(
        &path,
        crate::Old::GoesOn,
        &mut transaction,
        &mut fault,
        |file| {
            file.write_all(b"{\"staged\":true}")
                .map_err(|error| error.to_string())
        },
        || {
            std::fs::write(&path, &external).unwrap();
            unchanged(&path, expected, "credential_shared_state_source_untrusted")
        },
    );

    assert!(
        result
            .unwrap_err()
            .starts_with("credential_shared_state_retry:")
    );
    assert_eq!(std::fs::read(path).unwrap(), external);
}

#[test]
fn rollback_preserves_an_in_place_external_write_to_the_published_generation() {
    let fixture = Fixture::new();
    fixture.write("default", identity("default", json!({})));
    let path = fixture.path("default");
    let external = serde_json::to_vec(&json!({ "externalWriter": true })).unwrap();
    let mut transaction = OverlayTransaction::default();
    let mut fault = FaultInjection::after(Some(1));

    let result = atomic_replace_regular_file(
        &path,
        crate::Old::GoesOn,
        &mut transaction,
        &mut fault,
        |file| {
            file.write_all(b"{\"published\":true}")
                .map_err(|error| error.to_string())
        },
        || Ok(()),
    );
    assert!(
        result
            .unwrap_err()
            .starts_with("credential_overlay_fault_injected:")
    );
    std::fs::write(&path, &external).unwrap();
    drop(transaction);

    assert_eq!(std::fs::read(path).unwrap(), external);
}

#[test]
fn concurrent_profile_prepares_share_one_manifest_and_are_idempotent() {
    let fixture = Fixture::new();
    fixture.write(
        "default",
        identity("default", json!({ "default": server("default") })),
    );
    fixture.write("a", identity("a", json!({ "a": server("a") })));
    fixture.write("b", identity("b", json!({ "b": server("b") })));

    // A start waits `ROUND_WAIT` for another's round and then leaves the sharing
    // to the next one, which a slow machine can need here.
    let share = |account| {
        (0..10)
            .map(|_| fixture.converge(account))
            .find(|shared| {
                !shared
                    .as_ref()
                    .is_err_and(|error| error.starts_with("credential_overlay_lock_failed:"))
            })
            .expect("the other round ends")
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| share(&fixture.a));
        let second = scope.spawn(|| share(&fixture.b));
        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();
    });
    fixture.converge(&fixture.a).unwrap();

    for source in ["default", "a", "b"] {
        let document = fixture.read(source);
        for server in ["default", "a", "b"] {
            assert!(document["mcpServers"][server].is_object());
        }
    }
    dure_private_files::assert_owner_regular_file(&fixture.accounts.join(MANIFEST_FILE)).unwrap();
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(fixture.accounts.join(MANIFEST_FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn convergence_waits_for_an_installer_holding_the_shared_state_lock() {
    use fs2::FileExt;
    // cli/lib/orchestration-integration.mjs locks this exact path around its
    // read-modify-write of the default config.
    let relay = |version: &str| json!({ "command": "relay", "args": [version] });
    let fixture = Fixture::new();
    fixture.write(
        "default",
        identity(
            "default",
            json!({ "dure-orchestration": relay("previous") }),
        ),
    );
    fixture.write("a", identity("a", json!({})));
    fixture.write("b", identity("b", json!({})));
    fixture.converge(&fixture.a).unwrap();

    let installer = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(
            fixture
                .accounts
                .join(".overlay-locks/claude-shared-state-v1.lock"),
        )
        .unwrap();
    installer.lock_exclusive().unwrap();
    std::thread::scope(|scope| {
        let sync = scope.spawn(|| fixture.converge(&fixture.b));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!sync.is_finished());
        fixture.edit("default", |document| {
            document["mcpServers"]["dure-orchestration"] = relay("current");
        });
        FileExt::unlock(&installer).unwrap();
        sync.join().unwrap().unwrap();
    });

    for source in ["default", "a", "b"] {
        assert_eq!(
            fixture.read(source)["mcpServers"]["dure-orchestration"],
            relay("current")
        );
    }
}

#[cfg(unix)]
#[test]
fn provider_launch_converges_shared_state_without_moving_identity_or_session() {
    let fixture = Fixture::new();
    let project = "/workspace/shared";
    fixture.write(
        "default",
        json!({
            "oauthAccount": { "accountUuid": "default-account" },
            "mcpServers": {
                "default-server": { "command": "/bin/default" }
            },
            "projects": {
                project: {
                    "hasTrustDialogAccepted": true,
                    "mcpServers": {
                        "default-local": { "command": "/bin/default-local" }
                    },
                    "lastSessionId": "default-session"
                }
            }
        }),
    );
    fixture.write(
        "a",
        json!({
            "oauthAccount": { "accountUuid": "account-a" },
            "mcpServers": {
                "profile-server": {
                    "command": "/bin/profile",
                    "env": { "PRIVATE_TOKEN": "fixture-secret" }
                }
            },
            "projects": {
                project: {
                    "enabledMcpjsonServers": ["project-server"],
                    "mcpServers": {
                        "profile-local": { "command": "/bin/profile-local" }
                    },
                    "lastSessionId": "profile-a-session"
                }
            }
        }),
    );
    fixture.write(
        "b",
        json!({
            "oauthAccount": { "accountUuid": "account-b" },
            "projects": {
                project: { "lastSessionId": "profile-b-session" }
            }
        }),
    );

    for (credential, profile) in [("acc-a", &fixture.a), ("acc-b", &fixture.b)] {
        crate::prepare_managed_provider_profile(
            "claude",
            fixture.home.to_str().unwrap(),
            Some(credential),
            Some(profile.to_str().unwrap()),
        )
        .unwrap();
    }

    for (source, identity, session) in [
        ("default", "default-account", "default-session"),
        ("a", "account-a", "profile-a-session"),
        ("b", "account-b", "profile-b-session"),
    ] {
        let document = fixture.read(source);
        assert_eq!(document["oauthAccount"]["accountUuid"], identity);
        assert_eq!(document["projects"][project]["lastSessionId"], session);
        assert!(document["mcpServers"]["default-server"].is_object());
        assert!(document["mcpServers"]["profile-server"].is_object());
        assert!(document["projects"][project]["hasTrustDialogAccepted"].is_boolean());
        assert!(document["projects"][project]["mcpServers"]["default-local"].is_object());
        assert!(document["projects"][project]["mcpServers"]["profile-local"].is_object());
        assert_eq!(
            document["projects"][project]["enabledMcpjsonServers"],
            json!(["project-server"])
        );
    }

    fixture.edit("a", |document| {
        document
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("after-profile".into(), server("after-profile"));
        document["projects"][project]["hasTrustDialogAccepted"] = Value::Bool(false);
    });
    crate::prepare_managed_provider_profile("claude", fixture.home.to_str().unwrap(), None, None)
        .unwrap();
    for source in ["default", "b"] {
        let document = fixture.read(source);
        assert!(document["mcpServers"]["after-profile"].is_object());
        assert_eq!(
            document["projects"][project]["hasTrustDialogAccepted"],
            false
        );
        assert!(document["projects"][project]["lastSessionId"].is_string());
    }
}

#[cfg(unix)]
#[test]
fn malformed_optional_shared_state_never_blocks_selected_or_default_launch() {
    let fixture = Fixture::new();
    std::fs::write(fixture.path("default"), b"not-json").unwrap();
    std::fs::write(fixture.path("a"), b"also-not-json").unwrap();

    let selected = crate::prepare_managed_provider_profile(
        "claude",
        fixture.home.to_str().unwrap(),
        Some("acc-work"),
        Some(fixture.a.to_str().unwrap()),
    )
    .unwrap();
    assert_eq!(
        selected
            .values()
            .get("CLAUDE_CONFIG_DIR")
            .map(String::as_str),
        std::fs::canonicalize(&fixture.a).unwrap().to_str()
    );
    let default = crate::prepare_managed_provider_profile(
        "claude",
        fixture.home.to_str().unwrap(),
        None,
        None,
    )
    .unwrap();
    assert!(default.removals().contains("CLAUDE_CONFIG_DIR"));
    assert_eq!(std::fs::read(fixture.path("default")).unwrap(), b"not-json");
    assert_eq!(std::fs::read(fixture.path("a")).unwrap(), b"also-not-json");
}

#[test]
#[ignore = "requires an installed Claude Code CLI"]
fn real_claude_cli_add_remove_and_list_converges_across_default_and_two_profiles() {
    let fixture = Fixture::new();
    let project = fixture.home.join("project");
    std::fs::create_dir(&project).unwrap();
    let run = |profile: Option<&Path>, arguments: &[&str]| {
        let mut command = Command::new("claude");
        command.current_dir(&project).env("HOME", &fixture.home);
        if let Some(profile) = profile {
            command.env("CLAUDE_CONFIG_DIR", profile);
        }
        command.args(arguments).output().unwrap()
    };
    for (profile, name) in [
        (None, "default-user"),
        (Some(fixture.a.as_path()), "profile-a-user"),
        (Some(fixture.b.as_path()), "profile-b-user"),
    ] {
        let output = run(
            profile,
            &["mcp", "add", "--scope", "user", name, "--", "/usr/bin/true"],
        );
        assert!(output.status.success());
    }
    let local = run(
        Some(&fixture.a),
        &[
            "mcp",
            "add",
            "--scope",
            "local",
            "profile-local",
            "--",
            "/usr/bin/true",
        ],
    );
    assert!(local.status.success());
    fixture.converge(&fixture.a).unwrap();

    for profile in [None, Some(fixture.a.as_path()), Some(fixture.b.as_path())] {
        let output = run(profile, &["mcp", "list"]);
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        for name in [
            "default-user",
            "profile-a-user",
            "profile-b-user",
            "profile-local",
        ] {
            assert!(stdout.contains(name), "{name} missing from Claude MCP list");
        }
    }

    let removed = run(
        Some(&fixture.a),
        &["mcp", "remove", "--scope", "user", "profile-a-user"],
    );
    assert!(removed.status.success());
    fixture.converge(&fixture.b).unwrap();
    for source in ["default", "a", "b"] {
        assert!(
            fixture.read(source)["mcpServers"]
                .get("profile-a-user")
                .is_none()
        );
    }

    // Two Claudes add servers while Dure launches agents.
    let adding = std::sync::atomic::AtomicUsize::new(2);
    std::thread::scope(|scope| {
        for (profile, prefix) in [(&fixture.a, "a"), (&fixture.b, "b")] {
            let (run, adding) = (&run, &adding);
            scope.spawn(move || {
                let refused: Vec<_> = (0..40)
                    .filter_map(|number| {
                        let name = format!("{prefix}{number}");
                        let add = ["mcp", "add", "--scope", "user", &name, "--", "true"];
                        let said = run(Some(profile), &add);
                        (!said.status.success()).then_some((name, said))
                    })
                    .collect();
                adding.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                assert!(refused.is_empty(), "{refused:?}");
            });
        }
        while adding.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            for profile in [&fixture.a, &fixture.b] {
                fixture.converge(profile).unwrap();
            }
        }
    });
    fixture.converge(&fixture.a).unwrap();
    for source in ["default", "a", "b"] {
        let servers = servers(&fixture, source);
        let lost: Vec<_> = ["a", "b"]
            .iter()
            .flat_map(|prefix| (0..40).map(move |number| format!("{prefix}{number}")))
            .filter(|name| !servers.contains(name))
            .collect();
        assert_eq!(lost, [""; 0], "lost in {source}");
    }
}
