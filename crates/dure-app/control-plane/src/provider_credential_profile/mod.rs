pub use dure_provider_runtime::provider_credential_profile::*;

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(all(test, windows))]
mod tests {
    use dure_app::ProviderIdV1;

    use super::{
        NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileLaunchPreparer,
    };

    #[test]
    fn windows_profile_preparation_reports_a_terminal_account_refusal() {
        let root = crate::fixture_files::private_root();
        let home = root.path().to_path_buf();
        let folder = home.join("accounts/codex-work");
        let preparer = NativeProviderCredentialProfileLaunchPreparer::new(home.clone(), Some(home));
        let Err(failure) = preparer.prepare(&ProviderIdV1::new("codex").unwrap(), &folder) else {
            panic!("a second account was prepared");
        };
        let refused =
            crate::agent_spawn_preview::account_refusal(failure.spawn_preparation_error());
        assert_eq!(refused.code, "credential_multiple_accounts_unsupported");
        assert_eq!(
            refused.message,
            crate::runtime_login_failures::WINDOWS_ACCOUNT_REFUSAL
        );
        assert_eq!(
            refused.disposition,
            crate::BackendFailureDispositionV1::Terminal
        );
        assert!(!folder.exists());
    }
}
