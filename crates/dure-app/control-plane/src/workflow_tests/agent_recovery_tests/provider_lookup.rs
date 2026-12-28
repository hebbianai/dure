use super::*;
use crate::provider_credential_profile::{
    ProviderCredentialLaunchFailureV1, ProviderCredentialProfileLaunchPreparer,
    ProviderCredentialProfileRegistry,
};
use crate::provider_login_observation::ProviderLoginObservationV1;
use dure_provider_profile::login_usage::{UsageCheckV1, UsageSourceV1, UsageWindowV1};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[derive(Default)]
struct SlowLogins {
    probes: AtomicUsize,
    signed_out: AtomicBool,
    failed_usage: AtomicBool,
}

impl ProviderCredentialProfileLaunchPreparer for SlowLogins {
    fn prepare(
        &self,
        _: &ProviderIdV1,
        _: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    > {
        panic!("a suggestion cannot prepare a launch")
    }

    fn observe_login(
        &self,
        _: &ProviderIdV1,
        _: Option<&Path>,
        references: &[String],
        now: i64,
    ) -> ProviderLoginObservationV1 {
        let id = references.first().unwrap();
        let mut login = ProviderLoginObservationV1 {
            account: Some(id.clone()),
            signed_in: (id == "east" && self.signed_out.load(Ordering::SeqCst)).then_some(false),
            ..Default::default()
        };
        login.usage.captured_at_ms = Some(now);
        login.usage.source = Some(UsageSourceV1::Check);
        login.usage.last_check = Some(UsageCheckV1 {
            checked_at_ms: now,
            error: self
                .failed_usage
                .load(Ordering::SeqCst)
                .then(|| "fixture_timeout".into()),
        });
        login.usage.weekly = Some(UsageWindowV1 {
            captured_at_ms: now,
            used_percent: if id == "east" { 10.0 } else { 60.0 },
            resets_at_ms: Some(now + 86_400_000),
        });
        login
    }

    fn login_signed_in<'a>(
        &'a self,
        _: &'a ProviderIdV1,
        _: &'a ProviderStateEnvironment,
        _: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async move {
            self.probes.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(3)).await;
            Some(true)
        })
    }
}

#[tokio::test]
async fn provider_suggestion_four_recent_logins_need_no_slow_probe_and_sign_out_wins() {
    let (_root, mut state, _, _) =
        recovery_pool_fixture(&["east", "west", "north", "south"], &[], |_, _| false).await;
    let (logins, wire) = install(&mut state);
    let state = state.as_ref();
    // Let the marker on each fresh fixture folder predate the usage reading.
    tokio::time::sleep(Duration::from_millis(50)).await;
    for signed_out in [false, true] {
        logins.signed_out.store(signed_out, Ordering::SeqCst);
        let result = dispatch(state, &wire).await;
        assert_eq!(logins.probes.load(Ordering::SeqCst), 0);
        let answer = result.unwrap();
        assert_eq!(
            answer["executionProfile"]["reference_id"] == "east",
            !signed_out
        );
        assert_eq!(answer["providerNotice"]["reason"], "room");
        assert!(answer["providerNotice"].get("leftOut").is_none());
    }
}

fn install(state: &mut Arc<ServiceState>) -> (Arc<SlowLogins>, BackendRequest) {
    let state = Arc::get_mut(state).unwrap();
    let logins = Arc::new(SlowLogins::default());
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        state.descriptor.database_path.parent().unwrap().into(),
        state.store.clone(),
        logins.clone(),
    ));
    let mut wire = orchestration_backend_request(state, "start", "", json!({"schemaVersion":1}));
    wire.operation = "agent_spawn.suggest_provider".into();
    wire.body = json!({"schemaVersion":1});
    wire.expected.required_capabilities = vec!["agent_spawn.suggest_provider.v1".into()];
    (logins, wire)
}

#[tokio::test]
async fn provider_suggestion_a_late_answer_only_confirms_the_login_that_stayed_signed_in() {
    let (_root, mut state, _, _) =
        recovery_pool_fixture(&["east", "west"], &[], |_, _| false).await;
    let (logins, wire) = install(&mut state);
    logins.failed_usage.store(true, Ordering::SeqCst);
    // A failed reading cannot authorize either login. Both checks are
    // longer than the suggestion; a second question shares them.
    let first = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(first.code, "agent_spawn_no_provider_room");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 2);
    logins.signed_out.store(true, Ordering::SeqCst);
    let _ = tokio::time::timeout(Duration::from_millis(350), dispatch(&state, &wire)).await;
    assert_eq!(logins.probes.load(Ordering::SeqCst), 2);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let next = dispatch(&state, &wire).await.unwrap();
    assert_eq!(next["executionProfile"]["reference_id"], "west");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 2);
    // Removing the negative observation is not new evidence. The old
    // positive answer on east must not have survived the sign-out.
    logins.signed_out.store(false, Ordering::SeqCst);
    let again = dispatch(&state, &wire).await.unwrap();
    assert_eq!(again["executionProfile"]["reference_id"], "west");
    assert_eq!(
        again["providerNotice"]["leftOut"][0]["executionProfile"]["reference_id"],
        "east"
    );
    assert_eq!(logins.probes.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn provider_suggestion_rechecks_a_replaced_generation_under_the_same_reference() {
    let (_root, mut state, _, _) =
        recovery_pool_fixture(&["east", "west"], &[], |_, _| false).await;
    let (logins, wire) = install(&mut state);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let first = dispatch(&state, &wire).await.unwrap();
    assert_eq!(first["executionProfile"]["reference_id"], "east");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 0);
    let folders = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts");
    let east = folders.join("codex-east");
    fs::rename(&east, folders.join("previous")).unwrap();
    fs::create_dir(&east).unwrap();
    fs::set_permissions(&east, fs::Permissions::from_mode(0o700)).unwrap();
    let next = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "east".into(),
                profile_directory_name: "codex-east".into(),
            },
        )
        .await
        .unwrap();
    assert_ne!(
        first["executionProfile"]["credential_generation"],
        next.credential_generation
    );
    let policy = state
        .store
        .provider_recovery_policy(&next.provider_id)
        .await
        .unwrap()
        .unwrap();
    let mut accounts = policy.accounts;
    accounts.retain(|a| a.profile.reference_id != "east");
    accounts.insert(
        0,
        ProviderRecoveryAccountV1 {
            profile: next,
            name: "Changed".into(),
        },
    );
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: policy.provider_id,
                expected_revision: policy.revision,
                idempotency_key: "changed".into(),
                enabled: true,
                continue_after_reset: false,
                accounts,
                groups: vec![],
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let next = dispatch(&state, &wire).await.unwrap();
    assert_eq!(next["executionProfile"]["reference_id"], "west");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 1);
}
