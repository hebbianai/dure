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

#[test]
fn a_default_login_needs_no_account_folder_and_a_second_is_refused_before_creation() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_str().unwrap();
    let app = root.path().join(".dure");
    let refused = "credential_multiple_accounts_unsupported: Several accounts aren't available on Windows yet.";
    for provider in ["claude", "codex"] {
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
    let account = app.join("accounts/claude-work");
    std::fs::create_dir_all(&account).unwrap();
    let login = account.join(".credentials.json");
    std::fs::write(&login, "unchanged").unwrap();
    let directory = account.to_str().unwrap();
    assert_eq!(
        resolve_account_profile_directory("claude", home.to_str().unwrap(), "work", directory),
        Ok(dunce::canonicalize(&account).unwrap())
    );
    let refused = platform::multiple_accounts();
    assert_eq!(
        prepare_provider_profile_launch("claude", &app, home, &account, None).err(),
        Some(refused.clone())
    );
    assert_eq!(
        check_provider_profile_links("claude", home, &account),
        Err(refused.clone())
    );
    assert_eq!(
        read_profile_credential("claude", home.to_str().unwrap(), directory),
        Err(refused.clone())
    );
    assert_eq!(
        remove_account_profile_directory_at_app_root("claude", &app, "claude-work"),
        Err(refused.clone())
    );
    assert_eq!(
        conversation_sharing::check_shareable("claude", home, &[&account], None)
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

/// A leftover account must never turn a default launch into a settings
/// merge. Neither the home nor the account may gain a lock or a manifest.
#[test]
fn a_default_claude_launch_leaves_an_existing_account_alone() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let accounts = home.join(".dure/accounts");
    let account = accounts.join("claude-work");
    std::fs::create_dir_all(&account).unwrap();
    let own = home.join(".claude.json");
    let other = account.join(".claude.json");
    let source = r#"{"mcpServers":{"private":{"command":"work"}}}"#;
    std::fs::write(&own, "{}").unwrap();
    std::fs::write(&other, source).unwrap();
    let launch =
        prepare_managed_provider_profile("claude", home.to_str().unwrap(), None, None).unwrap();
    assert_eq!(
        launch,
        provider_default_state_environment("claude").unwrap()
    );
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "{}");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), source);
    assert_eq!(std::fs::read_dir(accounts).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(account).unwrap().count(), 1);
}

#[test]
fn a_registered_environment_is_refused_even_when_the_profile_is_readable() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_str().unwrap();
    let account = root.path().join(".dure/accounts/claude-work");
    std::fs::create_dir_all(&account).unwrap();
    let directory = account.to_str().unwrap();
    assert!(resolve_account_profile_directory("claude", home, "work", directory).is_ok());
    assert_eq!(
        managed_provider_state_environment("claude", home, Some("work"), Some(directory))
            .unwrap_err(),
        platform::multiple_accounts()
    );
    assert_eq!(std::fs::read_dir(account).unwrap().count(), 0);
}

#[test]
fn copying_servers_is_refused_before_opening_an_account_lock() {
    let root = tempfile::tempdir().unwrap();
    let accounts = root.path().join(".dure/accounts");
    let from = accounts.join("codex-one");
    let to = accounts.join("codex-two");
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let key = [7; 32];
    let servers = ServerAccounts::of("codex", root.path(), &key).unwrap();
    std::fs::write(
        from.join("config.toml"),
        "[mcp_servers.one]\ncommand = 'one'\n",
    )
    .unwrap();
    let shown = servers.list(&from, None).unwrap().pop().unwrap();
    let chosen = ChosenServer {
        name: shown.name,
        revision: shown.revision,
    };
    assert_eq!(
        servers.copy(&from, &to, &[chosen]).unwrap_err(),
        platform::multiple_accounts()
    );
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(accounts).unwrap().count(), 2);
}

#[test]
fn trusting_a_project_in_several_homes_is_refused_before_writing_any_of_them() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let app = home.join(".dure");
    let account = app.join("accounts/claude-work");
    std::fs::create_dir_all(&account).unwrap();
    let folder = home.join("workspace");
    std::fs::create_dir(&folder).unwrap();
    for directory in [home, &account] {
        std::fs::write(directory.join(".claude.json"), "{}").unwrap();
    }
    assert_eq!(
        trust_project(&app, home, &folder),
        Err(platform::multiple_accounts())
    );
    for directory in [home, &account] {
        assert_eq!(
            std::fs::read(directory.join(".claude.json")).unwrap(),
            b"{}"
        );
    }
    assert_eq!(std::fs::read_dir(&app).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(app.join("accounts")).unwrap().count(), 1);
}

#[test]
fn a_registered_grant_is_refused_before_the_ledger_is_created() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let app = home.join(".dure");
    let account = app.join("accounts/claude-work");
    std::fs::create_dir_all(&account).unwrap();
    let settings = account.join(".claude.json");
    std::fs::write(&settings, "{}").unwrap();
    let grant = FolderTrustGrant {
        provider: "claude".into(),
        account: Some("claude-work".into()),
        folder: home.to_str().unwrap().into(),
        answered_on: TrustAnsweredOn::Window,
        phone: None,
        at_ms: 7,
    };
    assert_eq!(
        grant_folder_trust(&app, home, &grant, || Ok(())),
        Err(platform::multiple_accounts())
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
            assert_eq!(json["projects"][key]["hasTrustDialogAccepted"], true);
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
