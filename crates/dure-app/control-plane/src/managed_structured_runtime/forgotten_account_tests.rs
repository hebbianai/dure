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

/// A start that never committed is retried as a new Agent's start, so it
/// takes only a registered account, whether or not it made its
/// conversation before it stopped (#3202). The Agent whose launch committed
/// keeps the account.
#[tokio::test]
async fn a_start_that_never_committed_cannot_take_a_forgotten_account() {
    let fixture = fixture(None, "completed").await;
    let codex = ProviderIdV1::new(CODEX_PROVIDER_ID).unwrap();
    let login = fixture.binding.execution_profile.clone();
    fixture
        .manager
        .credential_profiles
        .resolve(&codex, &login)
        .await
        .unwrap();
    assert!(
        fixture
            .manager
            .store
            .forget_provider_credential_profile_reference(&codex, "codex-a")
            .await
            .unwrap()
    );
    let committed = fixture
        .manager
        .store
        .agent(&fixture.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    for (name, made_its_conversation) in [("agent-retried", true), ("agent-new", false)] {
        let agent = AgentRecordV1 {
            agent_id: AgentIdV1::new(name).unwrap(),
            ..committed.clone()
        };
        fixture.manager.store.upsert_agent(&agent).await.unwrap();
        let request = StructuredProviderOpenRequestV1 {
            agent_id: agent.agent_id.clone(),
            execution_profile: login.clone(),
            provider_conversation_ref: None,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
        };
        if made_its_conversation {
            let binding = initial_binding(&agent, &request, "generation-1").unwrap();
            fixture
                .manager
                .conversation_service
                .create(&binding)
                .await
                .unwrap();
        }

        let refused = fixture
            .manager
            .open_runtime(request.clone())
            .await
            .expect_err(name);
        assert_eq!(
            refused.kind,
            ErrorKind::CredentialUnavailable,
            "{name}: {refused:?}"
        );
        // The refusal says which account, for the person to add again.
        assert!(
            refused
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("codex-a")),
            "{name}: {refused:?}"
        );
        let (_, lookup) = fixture.manager.ensure_binding(&request).await.unwrap();
        assert_eq!(lookup, AccountLookup::Registered, "{name}");
    }
    let (_, lookup) = fixture
        .manager
        .ensure_binding(&StructuredProviderOpenRequestV1 {
            agent_id: fixture.binding.agent_id.clone(),
            execution_profile: login,
            provider_conversation_ref: fixture.binding.provider_conversation_ref.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
        })
        .await
        .unwrap();
    assert_eq!(lookup, AccountLookup::Bound);
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}
