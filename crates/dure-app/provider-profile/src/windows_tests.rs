use super::*;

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
        Ok(account.canonicalize().unwrap())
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
    let workspace = root.path().join("my project");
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

// Exercise the same settings refresh and serialization without asking the
// account launcher to link the fixtures into the provider's home.
pub(super) fn refresh(
    home: &Path,
    account: &Path,
    policy: &OverlayPolicy,
    mut fault: FaultInjection,
    notify: Option<&str>,
) -> Result<Option<Unrefreshed>, String> {
    let account = account.canonicalize().unwrap();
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
