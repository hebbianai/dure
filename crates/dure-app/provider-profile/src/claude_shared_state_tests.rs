use super::*;

#[test]
fn unattended_workspace_trust_reads_prior_decisions_without_writing() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("project");
    let child = workspace.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let workspace = workspace.canonicalize().unwrap();
    let config = root.path().join(".claude.json");
    assert!(!workspace_trusted(&config, &child).unwrap());
    assert!(!config.exists());
    let mut document = serde_json::json!({"projects": {
        workspace.to_str().unwrap(): {"hasTrustDialogAccepted": true}
    }, "oauthAccount": "private-fixture"});
    std::fs::write(&config, serde_json::to_vec(&document).unwrap()).unwrap();
    let before = std::fs::read(&config).unwrap();
    assert!(workspace_trusted(&config, &child).unwrap());
    assert_eq!(std::fs::read(&config).unwrap(), before);
    document["projects"][child.canonicalize().unwrap().to_str().unwrap()] =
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
    let base = root.path().canonicalize().unwrap();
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
                projects[base.join(folder).to_str().unwrap()] =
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

#[test]
fn malformed_registered_source_pauses_convergence_without_advancing_the_authority() {
    let fixture = Fixture::new();
    for source in ["default", "a", "b"] {
        fixture.write(
            source,
            identity(source, json!({ "retained": server("retained") })),
        );
    }
    fixture.converge(&fixture.a).unwrap();
    let default_before = std::fs::read(fixture.path("default")).unwrap();
    let manifest = fixture.accounts.join(MANIFEST_FILE);
    let manifest_before = std::fs::read(&manifest).unwrap();

    fixture.edit("a", |document| {
        document
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .unwrap()
            .remove("retained");
    });
    std::fs::write(fixture.path("b"), b"not-json").unwrap();
    let error = fixture.converge(&fixture.a).unwrap_err();

    assert!(error.starts_with("credential_shared_state_source_invalid:"));
    assert_eq!(
        std::fs::read(fixture.path("default")).unwrap(),
        default_before
    );
    assert_eq!(std::fs::read(manifest).unwrap(), manifest_before);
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

    std::thread::scope(|scope| {
        let first = scope.spawn(|| fixture.converge(&fixture.a));
        let second = scope.spawn(|| fixture.converge(&fixture.b));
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
}
