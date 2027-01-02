use super::*;

/// A disposable tree whose ancestors pass the same checks as a real
/// made folder. The system temp directory can be shared or group-owned.
pub(super) struct TrustRoot(PathBuf);

impl TrustRoot {
    pub(super) fn new() -> Result<Self, String> {
        let profile = platform::profile_root().ok_or("no Windows profile")?;
        dure_private_files::create_unique_directory(&profile, ".dure-trust-test-").map(Self)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TrustRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Gives everyone these rights to `path` and to what is made in it, or takes
/// them back.
pub(super) fn others(path: &Path, rights: Option<&str>) {
    let mut icacls = std::process::Command::new("icacls");
    icacls.arg(path);
    match rights {
        Some(rights) if path.is_dir() => {
            icacls.args(["/grant", &format!("*S-1-1-0:(OI)(CI){rights}")])
        }
        Some(rights) => icacls.args(["/grant", &format!("*S-1-1-0:{rights}")]),
        None => icacls.args(["/remove:g", "*S-1-1-0"]),
    };
    assert!(icacls.output().unwrap().status.success());
}

#[test]
fn a_folder_others_can_change_gives_no_trust_to_what_lies_in_it() {
    let root = TrustRoot::new().unwrap();
    let shared = root.path().join("shared");
    let own = shared.join("own");
    for folder in [&shared, &own] {
        dure_private_files::create_private_directory(folder).unwrap();
    }
    let allowed = |path: &Path| antigravity_trust::require_only_the_user_can_replace(path);
    assert_eq!(allowed(&own.join("task")), Ok(()));
    others(&shared, Some("F"));
    let refused = allowed(&shared.join("task")).unwrap_err();
    assert!(refused.contains(shared.to_str().unwrap()), "{refused}");
    // Whoever can write to a folder above can swap the closed one in it.
    assert!(allowed(&own.join("task")).is_err());
    others(&shared, None);
    assert_eq!(allowed(&own.join("task")), Ok(()));
    // A repository's worktree often stands beside it in the profile itself,
    // which Windows owns.
    let profile = platform::profile_root().unwrap();
    assert_eq!(allowed(&profile.join("repo-task")), Ok(()));
}

#[test]
fn a_lock_file_others_can_open_or_with_a_second_name_is_refused() {
    let root = TrustRoot::new().unwrap();
    let lock = root.path().join("lock");
    drop(platform::open_lock(&lock).unwrap());
    drop(platform::open_lock(&lock).unwrap());
    others(&lock, Some("R"));
    assert!(platform::open_lock(&lock).is_err());
    others(&lock, None);
    let second = root.path().join("second");
    std::fs::hard_link(&lock, &second).unwrap();
    assert!(platform::open_lock(&lock).is_err());
    std::fs::remove_file(&second).unwrap();
    drop(platform::open_lock(&lock).unwrap());
}

#[test]
fn nothing_is_written_through_a_link() {
    let root = TrustRoot::new().unwrap();
    let target = root.path().join("target.json");
    std::fs::write(&target, "{}").unwrap();
    let linked = root.path().join("linked.json");
    std::os::windows::fs::symlink_file(&target, &linked).unwrap();
    assert!(platform::new_private_file(&linked).is_err());
    let folder = root.path().to_str().unwrap();
    assert!(claude_shared_state::trust_folder(&linked, folder).is_err());
    assert!(codex_trust::trust_folder(&linked, folder).is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "{}");
}

/// Codex reads the lower-case entry first and then any case, so an answer the
/// person gave there counts, and is never contradicted by a second entry.
#[test]
fn codexs_own_answer_counts_in_any_case() {
    let root = tempfile::tempdir().unwrap();
    let project = dunce::canonicalize(root.path()).unwrap().join("Project");
    std::fs::create_dir(&project).unwrap();
    let folder = project.to_str().unwrap();
    let config = root.path().join("config.toml");
    let entry =
        |name: &str, level: &str| format!("[projects.'{name}']\ntrust_level = \"{level}\"\n");
    for name in [folder.to_ascii_lowercase(), folder.to_ascii_uppercase()] {
        let no = entry(&name, "untrusted");
        std::fs::write(&config, &no).unwrap();
        assert!(codex_trust::trust_folder(&config, folder).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), no);
        std::fs::write(&config, entry(&name, "trusted")).unwrap();
        assert_eq!(codex_trust::trust_folder(&config, folder), Ok(false));
        assert_eq!(codex_trust::untrust_folder(&config, folder), Ok(true));
        assert_eq!(codex_trust::workspace_trusted(&config, &project), Ok(false));
    }
    let both = entry(folder, "trusted") + "\n" + &entry(&folder.to_ascii_lowercase(), "untrusted");
    std::fs::write(&config, both).unwrap();
    assert!(codex_trust::workspace_trusted(&config, &project).is_err());
}

/// Claude finds no entry with backslashes, so one neither counts nor is made.
#[test]
fn claude_keeps_a_folder_with_forward_slashes() {
    let root = tempfile::tempdir().unwrap();
    let project = dunce::canonicalize(root.path()).unwrap().join("Project");
    std::fs::create_dir(&project).unwrap();
    let folder = project.to_str().unwrap();
    let state = root.path().join(".claude.json");
    let trusted = serde_json::json!({"projects": {folder: {"hasTrustDialogAccepted": true}}});
    std::fs::write(&state, trusted.to_string()).unwrap();
    assert_eq!(
        claude_shared_state::workspace_trusted(&state, &project),
        Ok(false)
    );
    assert_eq!(claude_shared_state::trust_folder(&state, folder), Ok(true));
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    let name = folder.replace('\\', "/");
    assert_eq!(written["projects"][name]["hasTrustDialogAccepted"], true);
    assert!(trust_file::is_canonical(&project));
    assert!(!trust_file::is_canonical(Path::new(
        &folder.replace('\\', "/")
    )));
    assert!(!trust_file::is_canonical(Path::new(&format!(
        "c{}",
        &folder[1..]
    ))));
}

#[test]
fn a_default_login_needs_no_account_folder_and_a_second_one_is_refused_before_creation() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_str().unwrap();
    let app = root.path().join(".dure");
    let refused = "credential_multiple_accounts_unsupported: Only Codex and Claude can have several accounts on Windows yet.";
    for provider in ["antigravity", "kimi"] {
        prepare_managed_provider_profile(provider, home, None, None).unwrap();
        assert_eq!(
            create_account_profile_directory(provider, home, "second").unwrap_err(),
            refused
        );
        assert_eq!(
            create_account_profile_directory_at_app_root(provider, &app, root.path(), "second")
                .unwrap_err(),
            refused
        );
        assert_eq!(
            prepare_managed_provider_profile(provider, home, Some("second"), Some("missing"))
                .err()
                .unwrap(),
            refused
        );
        assert_eq!(
            conversation_sharing::share_conversations(provider, root.path(), &app).unwrap_err(),
            refused
        );
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn an_existing_profile_is_readable_and_refusing_to_change_it_leaves_it_intact() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let app = home.join(".dure");
    let account = app.join("accounts/antigravity-work");
    std::fs::create_dir_all(&account).unwrap();
    let login = account.join("login.json");
    std::fs::write(&login, "unchanged").unwrap();
    let directory = account.to_str().unwrap();
    assert_eq!(
        resolve_account_profile_directory("antigravity", home.to_str().unwrap(), "work", directory),
        Ok(dunce::canonicalize(&account).unwrap())
    );
    let refused = platform::multiple_accounts_of("antigravity").unwrap_err();
    assert_eq!(
        prepare_provider_profile_launch("antigravity", &app, home, &account, None).err(),
        Some(refused.clone())
    );
    assert_eq!(
        check_provider_profile_links("antigravity", home, &account),
        Err(refused.clone())
    );
    assert_eq!(
        read_profile_credential("antigravity", home.to_str().unwrap(), directory),
        Err(refused.clone())
    );
    assert_eq!(
        remove_account_profile_directory_at_app_root("antigravity", &app, "antigravity-work"),
        Err(refused.clone())
    );
    assert_eq!(
        conversation_sharing::check_shareable("antigravity", home, &[&account], None)
            .unwrap_err()
            .check,
        refused
    );
    assert_eq!(std::fs::read_to_string(login).unwrap(), "unchanged");
    for folder in [home, &app, &app.join("accounts"), &account] {
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    }
}

#[test]
fn a_providers_drive_path_and_its_verbatim_spelling_identify_the_same_workspace() {
    let root = tempfile::tempdir().unwrap();
    let workspace = dunce::canonicalize(root.path()).unwrap().join("my project");
    std::fs::create_dir(&workspace).unwrap();
    let canonical = workspace.canonicalize().unwrap();
    let folder = workspace.to_str().unwrap();
    let claude = root.path().join(".claude.json");
    std::fs::write(&claude, "{}").unwrap();
    assert_eq!(claude_shared_state::trust_folder(&claude, folder), Ok(true));
    assert_eq!(
        claude_shared_state::workspace_trusted(&claude, &canonical),
        Ok(true)
    );
    let codex = root.path().join("config.toml");
    std::fs::write(&codex, "").unwrap();
    assert_eq!(codex_trust::trust_folder(&codex, folder), Ok(true));
    assert_eq!(codex_trust::workspace_trusted(&codex, &canonical), Ok(true));
}

/// A home, and an account of Claude's in it that has a server of its own.
fn claude_account() -> (TrustRoot, PathBuf, PathBuf) {
    let root = TrustRoot::new().unwrap();
    let home = root.path().to_path_buf();
    let account = home.join(".dure/accounts/claude-work");
    std::fs::create_dir_all(&account).unwrap();
    for (folder, server) in [(&home, "own"), (&account, "work")] {
        let state = serde_json::json!({"mcpServers": {server: {"command": server}}});
        std::fs::write(folder.join(".claude.json"), state.to_string()).unwrap();
    }
    (root, home, account)
}

/// The servers in the `.claude.json` of `folder`.
fn servers(folder: &Path) -> Vec<String> {
    let state = std::fs::read(folder.join(".claude.json")).unwrap();
    let state: serde_json::Value = serde_json::from_slice(&state).unwrap();
    state["mcpServers"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn start_on_the_own_login(home: &Path) {
    prepare_managed_provider_profile("claude", home.to_str().unwrap(), None, None).unwrap();
}

/// Others could read this account's folder. Nobody can after a start that
/// shares its servers.
#[test]
fn a_claude_launch_on_the_own_login_shares_servers_with_an_account_and_closes_it() {
    let (_root, home, account) = claude_account();
    others(&home.join(".dure/accounts"), Some("R"));
    assert!(!owner_only(&account));
    start_on_the_own_login(&home);
    for folder in [&home, &account] {
        assert_eq!(servers(folder), ["own", "work"]);
    }
    for path in [
        account.parent().unwrap(),
        &account,
        &account.join(".claude.json"),
        &home.join(".claude.json"),
    ] {
        assert!(owner_only(path), "{}", path.display());
    }
}

/// Claude Code would start the servers and hooks that stand in these files.
#[test]
fn a_claude_account_starts_only_on_what_others_can_t_change() {
    let (_root, home, account) = claude_account();
    std::fs::create_dir(home.join(".claude")).unwrap();
    std::fs::write(home.join(".claude/settings.json"), "{}").unwrap();
    let sign_in = account.join(".credentials.json");
    std::fs::write(&sign_in, "sign-in").unwrap();
    let start = || prepare_claude_overlay(&home, &account, None).map(drop);
    others(&sign_in, Some("RX"));
    start().unwrap();
    assert!(owner_only(&sign_in) && owner_only(&account));
    for (path, named) in [
        (account.clone(), "claude-work in accounts"),
        (sign_in, ".credentials.json in claude-work"),
        (account.join(".claude.json"), ".claude.json in claude-work"),
        (
            account.join("settings.json"),
            "settings.json in claude-work",
        ),
        (home.join(".claude"), "your user folder's .claude"),
        (
            home.join(".claude/settings.json"),
            "settings.json in .claude",
        ),
    ] {
        others(&path, Some("M"));
        says_which_folder_and_what_to_do(&start().unwrap_err(), named);
        others(&path, None);
    }
    start().unwrap();
}

/// Opens `path` to a change by others and nothing that lies in it: that keeps
/// the list of its own it gets here.
fn open_alone(path: &Path, inside: &[&Path]) {
    for path in inside {
        platform::restrict_mode(path, 0o700).unwrap();
    }
    others(path, Some("M"));
    for path in inside {
        assert!(owner_only(path), "{}", path.display());
    }
}

/// A server starts a program, so none comes from a place that somebody else
/// may have written, and the other accounts go on sharing.
#[test]
fn a_claude_account_others_may_change_shares_no_server() {
    let (_root, home, account) = claude_account();
    let state = account.join(".claude.json");
    let third = account.with_file_name("claude-third");
    dure_private_files::create_private_directory(&third).unwrap();
    std::fs::write(third.join(".claude.json"), "{}").unwrap();
    // The folder alone, then the file alone.
    for (opened, inside) in [(&account, &[state.as_path()][..]), (&state, &[])] {
        open_alone(opened, inside);
        start_on_the_own_login(&home);
        assert_eq!(servers(&home), ["own"], "{}", opened.display());
        assert_eq!(servers(&third), ["own"]);
        assert_eq!(servers(&account), ["work"]);
        others(opened, None);
    }
    start_on_the_own_login(&home);
    for folder in [&home, &third, &account] {
        assert_eq!(servers(folder), ["own", "work"]);
    }
}

/// Closing the account's folder doesn't hide that others may change a file which
/// was moved in from elsewhere.
#[test]
fn a_claude_file_moved_in_from_a_shared_folder_shares_no_server() {
    let (root, home, account) = claude_account();
    let state = account.join(".claude.json");
    let shared = root.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    others(&shared, Some("M"));
    std::fs::copy(&state, shared.join("state")).unwrap();
    std::fs::remove_file(&state).unwrap();
    std::fs::rename(shared.join("state"), &state).unwrap();
    for _ in 0..2 {
        start_on_the_own_login(&home);
        assert_eq!(servers(&home), ["own"]);
        assert!(Entry::at(&state).unwrap().others_may_write());
    }
    // Made anew by the person, it takes its access from the account's folder.
    let servers_there = std::fs::read(&state).unwrap();
    std::fs::remove_file(&state).unwrap();
    std::fs::write(&state, servers_there).unwrap();
    start_on_the_own_login(&home);
    assert_eq!(servers(&home), ["own", "work"]);
}

/// The same holds for the folders all accounts lie in and for the person's own
/// file.
#[test]
fn claudes_servers_stay_where_they_are_beside_a_place_others_may_change() {
    let (_root, home, account) = claude_account();
    let accounts = home.join(".dure/accounts");
    let state = account.join(".claude.json");
    for (opened, inside) in [
        (
            home.join(".dure"),
            &[accounts.as_path(), &account, &state][..],
        ),
        (accounts.clone(), &[&account, &state]),
        (home.join(".claude.json"), &[]),
    ] {
        open_alone(&opened, inside);
        start_on_the_own_login(&home);
        assert_eq!(servers(&home), ["own"], "{}", opened.display());
        assert_eq!(servers(&account), ["work"]);
        others(&opened, None);
    }
    start_on_the_own_login(&home);
    assert_eq!(servers(&home), ["own", "work"]);
}

/// An answer writes a new, private file. It would make what others wrote there
/// pass for the person's own.
#[test]
fn an_answer_is_not_written_into_a_claude_file_others_may_change() {
    let (_root, home, account) = claude_account();
    let state = home.join(".claude.json");
    let project = home.join("project");
    std::fs::create_dir(&project).unwrap();
    let project = project.to_str().unwrap();
    let before = std::fs::read(&state).unwrap();
    others(&state, Some("M"));
    let refused = claude_shared_state::trust_folder(&state, project).unwrap_err();
    assert!(refused.starts_with(CHANGEABLE_BY_OTHERS), "{refused}");
    assert_eq!(std::fs::read(&state).unwrap(), before);
    start_on_the_own_login(&home);
    assert_eq!(servers(&account), ["work"]);
    others(&state, None);
    assert_eq!(claude_shared_state::trust_folder(&state, project), Ok(true));
    let before = std::fs::read(&state).unwrap();
    others(&state, Some("M"));
    let refused = claude_shared_state::untrust_folder(&state, project).unwrap_err();
    assert!(refused.starts_with(CHANGEABLE_BY_OTHERS), "{refused}");
    assert_eq!(std::fs::read(&state).unwrap(), before);
}

/// Codex's answer writes a new file too, which an account would start on.
#[test]
fn an_answer_is_not_written_into_codex_settings_others_may_change() {
    let (_root, home, account) = codex_account();
    let config = home.join(".codex/config.toml");
    let project = home.join("project");
    std::fs::create_dir(&project).unwrap();
    let project = dunce::canonicalize(&project).unwrap();
    let project = project.to_str().unwrap();
    for (answer, rights) in [
        (codex_trust::trust_folder as fn(&Path, &str) -> _, "M"),
        (codex_trust::untrust_folder, "W"),
    ] {
        let before = std::fs::read(&config).unwrap();
        others(&config, Some(rights));
        for _ in 0..2 {
            let refused: String = answer(&config, project).unwrap_err();
            assert!(refused.starts_with(CHANGEABLE_BY_OTHERS), "{refused}");
            assert!(refused.contains(" config.toml in .codex. "), "{refused}");
            assert_eq!(std::fs::read(&config).unwrap(), before);
            let start = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();
            assert!(start.starts_with(CHANGEABLE_BY_OTHERS), "{start}");
        }
        others(&config, None);
        assert_eq!(answer(&config, project), Ok(true));
    }
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
}

#[test]
fn a_registered_environment_is_refused_even_when_the_profile_is_readable() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_str().unwrap();
    let account = root.path().join(".dure/accounts/antigravity-work");
    std::fs::create_dir_all(&account).unwrap();
    let directory = account.to_str().unwrap();
    assert!(resolve_account_profile_directory("antigravity", home, "work", directory).is_ok());
    assert_eq!(
        managed_provider_state_environment("antigravity", home, Some("work"), Some(directory))
            .unwrap_err(),
        platform::multiple_accounts_of("antigravity").unwrap_err()
    );
    assert_eq!(std::fs::read_dir(account).unwrap().count(), 0);
}

/// The person's trust in a project counts for their own login although a folder
/// lies there of an account that can't start yet. That one stays as it is.
#[test]
fn trusting_a_project_leaves_an_account_that_cannot_start_as_it_is() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let app = home.join(".dure");
    let account = app.join("accounts/antigravity-work");
    std::fs::create_dir_all(app.join("accounts/codex-work")).unwrap();
    let folder = home.join("workspace");
    std::fs::create_dir(&folder).unwrap();
    let settings = |root: &Path| root.join(".gemini/antigravity-cli/settings.json");
    for root in [home, &account] {
        std::fs::create_dir_all(settings(root).parent().unwrap()).unwrap();
        std::fs::write(settings(root), "{}").unwrap();
    }
    assert_eq!(trust_project(&app, home, &folder), Ok(()));
    let own: serde_json::Value =
        serde_json::from_slice(&std::fs::read(settings(home)).unwrap()).unwrap();
    assert_eq!(own["trustedWorkspaces"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(settings(&account)).unwrap(), b"{}");
    for (folder, left) in [(&account, 1), (&app.join("accounts/codex-work"), 0)] {
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), left);
    }
}

#[test]
fn a_registered_grant_is_refused_before_the_ledger_is_created() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let app = home.join(".dure");
    let account = app.join("accounts/antigravity-work");
    let settings = account.join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "{}").unwrap();
    let grant = FolderTrustGrant {
        provider: "antigravity".into(),
        account: Some("antigravity-work".into()),
        folder: home.to_str().unwrap().into(),
        answered_on: TrustAnsweredOn::Window,
        phone: None,
        at_ms: 7,
    };
    assert_eq!(
        grant_folder_trust(&app, home, &grant, || Ok(())),
        platform::multiple_accounts_of("antigravity").map(|()| false)
    );
    assert_eq!(std::fs::read(&settings).unwrap(), b"{}");
    assert_eq!(std::fs::read_dir(&app).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(app.join("accounts")).unwrap().count(), 1);
}

#[test]
fn a_verbatim_answer_uses_the_providers_key_and_can_be_taken_back() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let project = dunce::canonicalize(home).unwrap().join("project");
    std::fs::create_dir(&project).unwrap();
    let verbatim = project.canonicalize().unwrap();
    assert_ne!(verbatim, project);
    let app = home.join(".dure");
    std::fs::write(home.join(".claude.json"), "{}").unwrap();
    std::fs::create_dir(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), "").unwrap();
    for provider in ["claude", "codex"] {
        let grant = FolderTrustGrant {
            provider: provider.into(),
            account: None,
            folder: verbatim.to_str().unwrap().into(),
            answered_on: TrustAnsweredOn::Window,
            phone: None,
            at_ms: 7,
        };
        assert_eq!(grant_folder_trust(&app, home, &grant, || Ok(())), Ok(true));
        let listed = folder_trust_grants(&app, home).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].folder, project.to_str().unwrap());
        let key = project.to_str().unwrap();
        if provider == "claude" {
            let json: serde_json::Value =
                serde_json::from_slice(&std::fs::read(home.join(".claude.json")).unwrap()).unwrap();
            let name = key.replace('\\', "/");
            assert_eq!(json["projects"][name]["hasTrustDialogAccepted"], true);
        } else {
            let config: toml::Table = std::fs::read_to_string(home.join(".codex/config.toml"))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                config["projects"][key]["trust_level"].as_str(),
                Some("trusted")
            );
        }
        assert_eq!(workspace_trusted(provider, home, &verbatim), Some(Ok(true)));
        take_back_folder_trust(&app, home, &grant).unwrap();
        assert_eq!(workspace_trusted(provider, home, &project), Some(Ok(false)));
    }
    assert!(!home.join(".dure-trust.lock").exists());
    let agy = home.join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
    std::fs::write(&agy, "{}").unwrap();
    std::fs::create_dir_all(app.join("accounts/.overlay-locks")).unwrap();
    trust_project(&app, home, &verbatim).unwrap();
    let settings: serde_json::Value = serde_json::from_slice(&std::fs::read(agy).unwrap()).unwrap();
    assert_eq!(settings["trustedWorkspaces"], serde_json::json!([project]));
    assert!(!home.join(".dure-trust.lock").exists());
}

// Exercise the same settings refresh and serialization without asking the
// account launcher to link the fixtures into the provider's home.
pub(super) fn refresh(
    home: &Path,
    account: &Path,
    policy: &OverlayPolicy,
    mut fault: FaultInjection,
    notify: Option<&str>,
) -> Result<Option<Unrefreshed>, String> {
    let account = dunce::canonicalize(account).unwrap();
    let _lock = lock_profile(
        account.parent().unwrap(),
        account.file_name().unwrap().to_str().unwrap(),
    )?;
    refresh_settings(
        home,
        &home.join(policy.canonical_directory_name),
        &account,
        policy,
        notify,
        &mut fault,
    )
}

pub(super) fn codex(
    home: &Path,
    account: &Path,
    fail_after: Option<usize>,
    notify: Option<&str>,
) -> Result<Option<Unrefreshed>, String> {
    refresh(
        home,
        account,
        &CODEX_OVERLAY_POLICY,
        FaultInjection::after(fail_after),
        notify,
    )
}

/// A home with a Codex folder and an account's own folder, by its real path.
fn codex_account() -> (TrustRoot, PathBuf, PathBuf) {
    let root = TrustRoot::new().unwrap();
    let home = root.path().to_path_buf();
    std::fs::create_dir(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), "model = \"own\"\n").unwrap();
    let account = home.join(".dure/accounts/codex-work");
    std::fs::create_dir_all(&account).unwrap();
    (root, home, account)
}

fn owner_only(path: &Path) -> bool {
    Entry::at(path).unwrap().owner_only()
}

/// Makes `owner` own `path`.
pub(super) fn give(path: &Path, owner: &str) {
    let given = std::process::Command::new("icacls")
        .arg(path)
        .args(["/setowner", owner])
        .output()
        .unwrap();
    assert!(given.status.success());
}

/// The person's own folders that an account shows stay where they are when the
/// account's folder is deleted.
#[test]
fn an_account_shows_the_shared_folders_and_goes_without_them() {
    let (_root, home, account) = codex_account();
    std::fs::create_dir(home.join(".codex/sessions")).unwrap();
    std::fs::write(home.join(".codex/sessions/said"), "before").unwrap();
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    // A second start finds everything in place.
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(account.join("sessions/said")).unwrap(),
        "before"
    );
    std::fs::write(account.join("history.jsonl"), "said").unwrap();
    assert_eq!(
        std::fs::read_to_string(home.join(".codex/history.jsonl")).unwrap(),
        "said"
    );
    assert!(owner_only(&account.join("config.toml")));
    std::fs::remove_dir_all(&account).unwrap();
    assert!(home.join(".codex/sessions/said").is_file());
    assert_eq!(
        std::fs::read_to_string(home.join(".codex/history.jsonl")).unwrap(),
        "said"
    );
}

/// Windows finds the folder by either name, and a link is compared as text.
#[test]
fn a_provider_s_folder_in_another_case_keeps_its_links() {
    let (_root, home, account) = codex_account();
    std::fs::rename(home.join(".codex"), home.join(".Codex")).unwrap();
    for _ in 0..2 {
        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
        overlay_topology::check_links("codex", &home, &account).unwrap();
    }
}

#[test]
fn a_start_that_stops_at_any_step_leaves_the_account_as_it_was() {
    let (_root, home, account) = codex_account();
    let names = || {
        let mut names = std::fs::read_dir(&account)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    std::fs::write(account.join("auth.json"), "sign-in").unwrap();
    std::fs::create_dir(account.join("sessions")).unwrap();
    let before = names();
    let mut stopped = 0;
    for step in 1.. {
        let Err(error) = prepare_codex_overlay_for_test(&home, &account, Some(step)) else {
            break;
        };
        assert!(
            error.starts_with("credential_overlay_fault_injected:"),
            "{error}"
        );
        assert_eq!(names(), before, "step {step}");
        assert_eq!(
            std::fs::read_to_string(account.join("auth.json")).unwrap(),
            "sign-in"
        );
        assert!(!Entry::at(&account.join("sessions")).unwrap().is_link());
        stopped += 1;
    }
    assert!(stopped > 6, "{stopped}");
}

/// Codex writes its sign-in as a new file beside the old one and moves it into
/// place, so it has the access of the folder around it from the first moment.
#[test]
fn a_sign_in_is_closed_when_it_is_written_and_at_the_next_start() {
    let (_root, home, account) = codex_account();
    others(&account, Some("R"));
    let sign_in = account.join("auth.json");
    std::fs::write(&sign_in, "one").unwrap();
    assert!(!owner_only(&sign_in));
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    for path in [&home.join(".dure/accounts"), &account, &sign_in] {
        assert!(owner_only(path), "{}", path.display());
    }
    let new = account.join(".auth.json.new");
    std::fs::write(&new, "two").unwrap();
    std::fs::rename(&new, &sign_in).unwrap();
    // What an elevated program writes can belong to the Administrators group,
    // which reads any file anyway. The next start makes it this account's.
    let written = Entry::at(&sign_in).unwrap();
    assert!(written.is_this_accounts() && written.kept_from_others());
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    assert!(owner_only(&sign_in));
    // Opened by itself, it is closed again.
    others(&sign_in, Some("R"));
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    assert!(owner_only(&sign_in));
    assert_eq!(std::fs::read_to_string(&sign_in).unwrap(), "two");
}

/// A Codex that once ran as administrator leaves files of that group.
#[test]
fn what_an_administrator_s_codex_left_becomes_this_account_s() {
    let (_root, home, account) = codex_account();
    // Others may read the names in Dure's own folder.
    others(&home.join(".dure"), Some("RX"));
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    let sign_in = account.join("auth.json");
    std::fs::write(&sign_in, "sign-in").unwrap();
    let accounts = home.join(".dure/accounts");
    for path in [&sign_in, &account, &accounts] {
        give(path, "*S-1-5-32-544");
        assert!(!owner_only(path));
    }
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    for path in [&sign_in, &account, &accounts] {
        assert!(owner_only(path), "{}", path.display());
    }
    assert_eq!(std::fs::read_to_string(&sign_in).unwrap(), "sign-in");
}

/// Closing the account's folder also closes the folders in it that a provider
/// made there. That is no other folder in their place.
#[test]
fn an_opened_account_with_folders_of_its_own_starts_the_first_time() {
    let (_root, home, account) = codex_account();
    others(&account, Some("RX"));
    let user = std::env::var("USERNAME").unwrap();
    let skills = account.join("skills");
    for folder in [&account.join("memories"), &skills, &skills.join(".system")] {
        std::fs::create_dir(folder).unwrap();
        // An elevated test would leave it to the Administrators group.
        give(folder, &user);
        assert!(Entry::at(folder).unwrap().others_may_open());
    }
    std::fs::write(skills.join(".system/.codex-system-skills.marker"), "1").unwrap();
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    for name in ["memories", "skills"] {
        assert!(Entry::at(&account.join(name)).unwrap().is_link(), "{name}");
    }
}

/// The history is one file with a name in both folders, so it has one access
/// list. Closing the account's folder can only take readers from it.
#[test]
fn closing_an_opened_account_keeps_the_shared_history_in_place() {
    let (_root, home, account) = codex_account();
    let shared = home.join(".codex/history.jsonl");
    others(&home.join(".codex"), Some("RX"));
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    std::fs::write(&shared, "said").unwrap();
    assert!(Entry::at(&shared).unwrap().others_may_open());
    others(&account, Some("RX"));
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    let (one, other) = (
        Entry::at(&shared).unwrap(),
        Entry::at(&account.join("history.jsonl")).unwrap(),
    );
    assert_eq!(one.id(), other.id());
    assert!(!one.others_may_open() && !one.others_may_write());
    std::fs::write(&shared, "said more").unwrap();
    assert!(Entry::at(&home.join(".codex")).unwrap().others_may_open());
}

/// Closed, it would pass for this account's own.
#[test]
fn what_others_may_have_changed_is_refused_and_stays() {
    for open_folder in [true, false] {
        let (_root, home, account) = codex_account();
        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
        let sign_in = account.join("auth.json");
        std::fs::write(&sign_in, "sign-in").unwrap();
        let (open, named) = if open_folder {
            (&account, "codex-work in accounts")
        } else {
            (&sign_in, "auth.json in codex-work")
        };
        others(open, Some("M"));
        let refused = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();
        says_which_folder_and_what_to_do(&refused, named);
        assert!(!owner_only(open));
        others(open, None);
        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    }
}

/// A list of models starts Codex on the account too, with no launch before it.
#[test]
fn an_account_is_closed_or_refused_before_anything_else_starts_on_it() {
    let (_root, home, account) = codex_account();
    let sign_in = account.join("auth.json");
    std::fs::write(&sign_in, "sign-in").unwrap();
    let environment = || {
        managed_provider_state_environment(
            "codex",
            home.to_str().unwrap(),
            Some("work"),
            account.to_str(),
        )
    };
    for path in [&account, &sign_in] {
        others(path, Some("RX"));
    }
    environment().unwrap();
    assert!(owner_only(&account) && owner_only(&sign_in));
    for (path, named) in [
        (&account, "codex-work in accounts"),
        (&sign_in, "auth.json in codex-work"),
        (&home.join(".dure"), "Dure's own folder .dure"),
        // The account's shared links lead there.
        (&home.join(".codex"), "your user folder's .codex"),
    ] {
        others(path, Some("M"));
        says_which_folder_and_what_to_do(&environment().unwrap_err(), named);
        others(path, None);
    }
    environment().unwrap();
}

/// What a settings file says can start programs. Closing its folder leaves an
/// entry that the file alone has.
#[test]
fn nothing_starts_on_settings_that_others_may_change() {
    let (_root, home, account) = codex_account();
    let start = || prepare_codex_overlay_for_test(&home, &account, None).map(drop);
    let anything_else = || {
        let dure_home = home.join(".dure");
        crate::close_account_to_others("codex", Some(&home), &dure_home, &account)
    };
    std::fs::write(home.join(".codex/hooks.json"), "{}").unwrap();
    start().unwrap();
    for (settings, named) in [
        (account.join("config.toml"), "config.toml in codex-work"),
        (account.join("hooks.json"), "hooks.json in codex-work"),
        (home.join(".codex/config.toml"), "config.toml in .codex"),
    ] {
        let before = std::fs::read(&settings).unwrap();
        others(&settings, Some("M"));
        says_which_folder_and_what_to_do(&start().unwrap_err(), named);
        says_which_folder_and_what_to_do(&anything_else().unwrap_err(), named);
        assert_eq!(std::fs::read(&settings).unwrap(), before);
        // Who may only read them doesn't matter.
        others(&settings, None);
        others(&settings, Some("RX"));
        anything_else().unwrap();
        start().unwrap();
    }
}

/// A file that is moved brings along what its old folder gave others. Closing the
/// new folder doesn't hide that.
#[test]
fn what_others_may_change_stays_refused_when_its_folder_is_closed() {
    let (root, home, account) = codex_account();
    let dure_home = home.join(".dure");
    let shared = root.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    others(&shared, Some("M"));
    for name in ["config.toml", "auth.json"] {
        std::fs::write(shared.join(name), "").unwrap();
        let moved = account.join(name);
        std::fs::rename(shared.join(name), &moved).unwrap();
        assert!(Entry::at(&moved).unwrap().others_may_write());
        let named = format!("{name} in codex-work");
        // Once more each: what was refused isn't closed meanwhile.
        for _ in 0..2 {
            let start = prepare_codex_overlay_for_test(&home, &account, None);
            let checked =
                crate::close_account_to_others("codex", Some(&home), &dure_home, &account);
            for refused in [start.map(drop).unwrap_err(), checked.unwrap_err()] {
                says_which_folder_and_what_to_do(&refused, &named);
            }
        }
        assert!(Entry::at(&moved).unwrap().others_may_write());
        std::fs::remove_file(moved).unwrap();
    }
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
}

/// Its owner can always change it again, so taking the access away doesn't help.
/// A Codex that ran as administrator leaves files that are this account's.
#[test]
fn nothing_starts_on_settings_of_another_account() {
    let (_root, home, account) = codex_account();
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    let anything_else = || {
        let dure_home = home.join(".dure");
        crate::close_account_to_others("codex", Some(&home), &dure_home, &account)
    };
    let user = std::env::var("USERNAME").unwrap();
    for (settings, named) in [
        (account.join("config.toml"), "config.toml in codex-work"),
        (home.join(".codex/config.toml"), "config.toml in .codex"),
    ] {
        give(&settings, "*S-1-5-32-544");
        anything_else().unwrap();
        give(&settings, "*S-1-5-18");
        assert!(!Entry::at(&settings).unwrap().others_may_write());
        let start = prepare_codex_overlay_for_test(&home, &account, None).map(drop);
        for refused in [anything_else(), start] {
            assert_eq!(
                refused.unwrap_err(),
                format!(
                    "credential_overlay_source_untrusted: {named}: it belongs to another account of this computer"
                )
            );
        }
        give(&settings, &user);
        anything_else().unwrap();
    }
}

/// Taking others' access away doesn't help where one of them is the owner.
#[test]
fn a_folder_of_another_account_is_refused_for_its_owner() {
    let (_root, home, account) = codex_account();
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    // The system, which may open any folder of this account's too.
    give(&account, "*S-1-5-18");
    let refused = platform::restrict_mode(&account, 0o700).unwrap_err();
    assert!(!platform::changed_by_others(&refused), "{refused}");
    assert!(
        refused.to_string().contains("belongs to another account"),
        "{refused}"
    );
}

#[test]
fn a_sign_in_with_a_second_name_is_refused_and_a_missing_one_is_not() {
    let (_root, home, account) = codex_account();
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    std::fs::write(home.join("elsewhere"), "sign-in").unwrap();
    std::fs::hard_link(home.join("elsewhere"), account.join("auth.json")).unwrap();
    let refused = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();
    assert!(
        refused.starts_with("credential_file_untrusted:"),
        "{refused}"
    );
}

/// The backend shows a refusal only as one short line without a path.
fn says_which_folder_and_what_to_do(refused: &str, folder: &str) {
    assert_eq!(refused, crate::changeable_by_others(folder));
    let message = refused
        .strip_prefix("credential_changeable_by_others: ")
        .unwrap();
    assert!(
        message.len() <= 240 && !message.contains(['/', '\\', '~', '\n']),
        "{refused}"
    );
}

/// Codex's sandbox runs commands as accounts of its own, which it lets read
/// the person's folder. Dure takes nothing of that away.
#[test]
fn who_may_read_the_person_s_own_folder_stays_as_it_is() {
    let (_root, home, account) = codex_account();
    let own = home.join(".codex");
    others(&own, Some("RX"));
    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
    for path in [&own, &own.join("sessions"), &own.join("history.jsonl")] {
        assert!(Entry::at(path).unwrap().others_may_open());
    }
    // The account's copy of the settings is its own.
    assert!(owner_only(&account.join("config.toml")));
    // `IO` is a right only to what is made in the folder from now on.
    for rights in ["M", "(IO)M"] {
        others(&own, None);
        others(&own, Some(rights));
        let refused = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();
        says_which_folder_and_what_to_do(&refused, "your user folder's .codex");
    }
}

/// Another program can let its accounts read the names in Dure's folder, and
/// some of what lies in it. An account's start leaves that alone.
#[test]
fn dure_s_own_folder_stays_readable_and_may_be_changed_by_nobody_else() {
    let (_root, home, _) = codex_account();
    let dure = home.join(".dure");
    others(&dure, Some("RX"));
    platform::own_dure_root(&dure).unwrap();
    assert!(Entry::at(&dure).unwrap().others_may_open());
    others(&dure, Some("M"));
    let refused = platform::own_dure_root(&dure).unwrap_err();
    says_which_folder_and_what_to_do(&refused, "Dure's own folder .dure");
    std::fs::remove_dir_all(&dure).unwrap();
    platform::own_dure_root(&dure).unwrap();
    assert!(owner_only(&dure));
}
