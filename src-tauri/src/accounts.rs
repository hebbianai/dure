//! Thin Tauri wrappers around the shared native provider-profile adapter.

pub use dure_provider_profile::create_account_profile_directory_at_app_root;
pub(crate) use dure_provider_profile::{
    codex_overlay_wiring, provider_default_state_environment, resolve_account_profile_directory,
    reviewed_overlay_policy, CodexOverlayWiring,
};

/// A local app hint only. Neither the settings nor any login leave the host.
#[tauri::command(async)]
pub fn codex_sign_in_warning(dir: Option<String>) -> Option<&'static str> {
    use dure_provider_profile::sign_in::{codex_sign_in, CodexSignIn, CODEX_SYSTEM_DIRECTORY};
    let home = std::env::var("HOME").ok()?;
    let account = match dir {
        Some(dir) => resolve_account_profile_directory("codex", &home, "sign-in", &dir).ok()?,
        None => dure_app::effective_codex_config_root_v1(
            None,
            false,
            std::env::var_os("CODEX_HOME").map(Into::into),
            Some(home.into()),
        )
        .ok()?,
    };
    if !account.is_dir() {
        return None;
    }
    match codex_sign_in(&account, std::path::Path::new(CODEX_SYSTEM_DIRECTORY)).ok()? {
        CodexSignIn::Keyring => Some("keyring"),
        CodexSignIn::Auto => Some("auto"),
        _ => None,
    }
}

pub fn prepare_managed_provider_profile(
    provider: &str,
    home: &str,
    credential_id: Option<&str>,
    credential_directory: Option<&str>,
) -> Result<hmux_client::ProviderStateEnvironment, String> {
    dure_provider_profile::prepare_managed_provider_profile_with_codex_notify(
        provider,
        home,
        credential_id,
        credential_directory,
        crate::managed_hooks::codex_notify_command().as_deref(),
    )
}

pub(crate) fn read_profile_credential(
    provider: &str,
    home: &str,
    account_dir: &str,
) -> Result<(String, Vec<u8>), String> {
    read_profile_credential_using(
        provider,
        home,
        account_dir,
        #[cfg(target_os = "macos")]
        crate::login_identity::read_claude_keychain_credential,
    )
}

fn read_profile_credential_using(
    provider: &str,
    home: &str,
    account_dir: &str,
    #[cfg(target_os = "macos")] read_keychain: impl FnOnce(&str) -> Result<Option<Vec<u8>>, String>,
) -> Result<(String, Vec<u8>), String> {
    #[cfg(target_os = "macos")]
    if provider == "claude" {
        let directory = resolve_account_profile_directory(
            provider,
            home,
            "remote-credential-transfer",
            account_dir,
        )?;
        let config_root = directory.to_str().ok_or_else(|| {
            "credential_directory_untrusted: profile path must be UTF-8".to_string()
        })?;
        if let Some(bytes) = read_keychain(config_root)? {
            return Ok((
                reviewed_overlay_policy(provider)?
                    .credential_file_name
                    .to_string(),
                bytes,
            ));
        }
    }
    dure_provider_profile::read_profile_credential_with_codex_notify(
        provider,
        home,
        account_dir,
        crate::managed_hooks::codex_notify_command().as_deref(),
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::Path;

    /// The transfer asks the Keychain reader for the selected profile's
    /// login alone. The reader here is a map of Claude Code's logins by
    /// Keychain service, so the test checks our calls and never reads or
    /// changes the host's keychains. `login_identity`'s tests read the real
    /// reader from a private keychain.
    #[test]
    fn transfers_only_the_selected_claude_keychain_profile_without_a_credential_file() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path().canonicalize().unwrap();
        let profile = |name: &str| {
            let directory = home.join(".dure/accounts").join(name);
            std::fs::create_dir_all(&directory).unwrap();
            directory.into_os_string().into_string().unwrap()
        };
        let selected = profile("claude-transfer-test");
        let other = profile("claude-other");
        let sibling = profile("claude-sibling");
        let service = |root: &str| crate::login_identity::claude_keychain_service(Some(root));
        let logins = HashMap::from([
            (
                service(&selected),
                r#"{"claudeAiOauth":{"accessToken":"selected-transfer-fixture"}}"#,
            ),
            (
                service(&other),
                r#"{"claudeAiOauth":{"accessToken":"other-transfer-fixture"}}"#,
            ),
        ]);
        let asked = RefCell::new(Vec::new());
        let read_keychain = |root: &str| {
            asked.borrow_mut().push(root.to_owned());
            Ok(logins
                .get(&service(root))
                .map(|login| login.as_bytes().to_vec()))
        };
        let transfer = |account_dir: &str| {
            read_profile_credential_using(
                "claude",
                home.to_str().unwrap(),
                account_dir,
                read_keychain,
            )
        };

        let (name, bytes) = transfer(&selected).unwrap();
        assert_eq!(name, ".credentials.json");
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            logins[&service(&selected)]
        );
        assert!(!Path::new(&selected).join(".credentials.json").exists());
        // Without its own Keychain login or credential file a profile has
        // nothing to transfer, though another profile has a login.
        assert!(transfer(&sibling)
            .unwrap_err()
            .starts_with("credential_transfer_unavailable:"));
        assert!(transfer(home.to_str().unwrap())
            .unwrap_err()
            .starts_with("credential_directory_untrusted:"));
        // Each transfer asked for its own profile only; a refused directory
        // asked for nothing.
        assert_eq!(*asked.borrow(), [selected, sibling]);
    }
}
