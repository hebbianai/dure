//! Codex is asked who is signed in before a start, which starts it on the account.
use super::runtime::preview_environment;
use crate::workflow_tests::agent_recovery_tests::{logins_signed_in, recovery_pool_fixture};
use dure_app::{ProviderIdV1, ProviderRecoveryStore as _};
use dure_backend_client::test_support::grant_everyone;

#[tokio::test]
async fn codex_is_not_asked_on_a_sign_in_that_others_may_change() {
    let (_root, state, _, _) = recovery_pool_fixture(&["work"], &[], |state, home| {
        logins_signed_in(state, home);
        false
    })
    .await;
    let codex = ProviderIdV1::new("codex").unwrap();
    let policy = state.store.provider_recovery_policy(&codex).await;
    let account = policy.unwrap().unwrap().accounts[0].execution_profile();
    let home = state.descriptor.database_path.parent().unwrap();
    let sign_in = home.join("accounts/codex-work/auth.json");
    std::fs::write(&sign_in, "sign-in").unwrap();
    let asked = || preview_environment(&state.credential_profiles, &codex, &account);

    // One that others can only read is closed.
    grant_everyone(&sign_in, "R");
    asked().await.unwrap();
    let entry = dure_private_files::Entry::at(&sign_in).unwrap();
    assert!(entry.owner_only());

    grant_everyone(&sign_in, "M");
    let refused = asked().await.unwrap_err();
    assert_eq!(refused.code, "credential_changeable_by_others");
    let sentence = refused.detail.unwrap();
    assert!(
        sentence.contains("may change auth.json in codex-work"),
        "{sentence}"
    );
}
