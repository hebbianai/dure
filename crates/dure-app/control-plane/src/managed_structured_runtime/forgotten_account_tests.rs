//! A Chat whose account the person forgot keeps running on it (#3202): its
//! runtime is found in the account's folder by the generation its binding
//! names, while a new Agent can't pick the account.

use super::left_login_tests::fixture;
use super::*;
use crate::provider_credential_profile::ProviderCredentialProfileErrorV1;

#[tokio::test]
async fn a_chat_on_a_forgotten_account_reattaches_to_its_running_provider() {
    let fixture = fixture(None, "completed").await;
    let codex = ProviderIdV1::new(CODEX_PROVIDER_ID).unwrap();
    let login = fixture.binding.execution_profile.clone();
    // The Chat's first launch marked the account's folder with its
    // generation, as every launch does.
    assert!(
        fixture
            .manager
            .credential_profiles
            .resolve(&codex, &login)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        fixture
            .manager
            .store
            .forget_provider_credential_profile_reference(&codex, "codex-a")
            .await
            .unwrap()
    );

    // After a backend restart, recovery reattaches the Chat to the provider
    // that runs on the forgotten account's folder.
    let attached = fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding)
        .await
        .unwrap_or_else(|error| panic!("{error:?}; hmux: {}", fixture.hmux_calls()));
    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());

    // A new Agent, a switch's target and recovery take only a registered
    // account.
    assert_eq!(
        fixture
            .manager
            .credential_profiles
            .prepare_for_launch(&codex, &login)
            .await
            .err(),
        Some(ProviderCredentialProfileErrorV1::Unavailable)
    );
}
