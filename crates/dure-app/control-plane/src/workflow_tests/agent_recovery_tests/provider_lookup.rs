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
    west_full: AtomicBool,
    refuse: AtomicBool,
    via_runtime: AtomicBool,
    captured: std::sync::atomic::AtomicI64,
    written: std::sync::atomic::AtomicI64,
    absent: AtomicBool,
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
        let captured = self.captured.load(Ordering::SeqCst);
        let captured = if captured == 0 { now } else { captured };
        login.usage.captured_at_ms = Some(captured);
        login.usage.source = Some(UsageSourceV1::Check);
        login.usage.last_check = Some(UsageCheckV1 {
            checked_at_ms: now,
            error: self
                .failed_usage
                .load(Ordering::SeqCst)
                .then(|| "fixture_timeout".into()),
        });
        login.usage.weekly = Some(UsageWindowV1 {
            captured_at_ms: captured,
            used_percent: if id == "east" {
                10.0
            } else if self.west_full.load(Ordering::SeqCst) {
                100.0
            } else {
                60.0
            },
            resets_at_ms: Some(now + 86_400_000),
        });
        login
    }

    fn stored_login<'a>(
        &'a self,
        _: &'a ProviderIdV1,
        _: &'a ProviderStateEnvironment,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::provider_login_observation::StoredLoginV1>
                + Send
                + 'a,
        >,
    > {
        let written = self.written.load(Ordering::SeqCst);
        let present = !self.absent.load(Ordering::SeqCst);
        Box::pin(async move {
            crate::provider_login_observation::StoredLoginV1 {
                present: Some(present),
                written_at_ms: (written > 0).then_some(written),
                covers_every_store: true,
            }
        })
    }

    fn login_signed_in<'a>(
        &'a self,
        _: &'a ProviderIdV1,
        _: &'a ProviderStateEnvironment,
        _: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async move {
            self.probes.fetch_add(1, Ordering::SeqCst);
            if self.refuse.load(Ordering::SeqCst) {
                return Some(false);
            }
            if self.via_runtime.load(Ordering::SeqCst) {
                return None;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            Some(true)
        })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn provider_choice_finished_error_keeps_the_other_logins_reset() {
    let (root, mut state, runtime, _) =
        recovery_pool_fixture(&["east", "west"], &[], |_, _| false).await;
    let _repo = super::super::child_result_delivery_tests::register_child_project(&state).await;
    let (logins, mut wire) = install(&mut state);
    logins.west_full.store(true, Ordering::SeqCst);
    logins.via_runtime.store(true, Ordering::SeqCst);
    logins.failed_usage.store(true, Ordering::SeqCst);
    // A reply naming a different home is final even when another login is full.
    let program = root.path().join("other-home");
    crate::fixture_executable::write_fixture_executable(
        &program,
        r#"#!/bin/sh
read -r init
printf '{"id":1,"result":{"codexHome":"%s/other"}}\n' "$CODEX_HOME"
"#,
    );
    *runtime.login_probe.lock().unwrap() = Some(Probe::Slow(program));
    for start in [false, true] {
        if start {
            wire.operation = crate::agent_start::OPERATION.into();
            wire.expected.required_capabilities = vec![
                crate::agent_start::CAPABILITY.into(),
                "agent_spawn.provider_choice.v1".into(),
            ];
            wire.body = json!({"schemaVersion":1, "idempotencyKey":"closed", "note":"Compare",
                "providerId":"auto","place":{"kind":"project","projectId":"child-result-project"},
                "worktree":{"kind":"project_root"},"prepareOnly":true});
        }
        let refusal = dispatch(&state, &wire).await.unwrap_err();
        assert_eq!(refusal.code, "agent_spawn_no_provider_room");
        let details = refusal.details.unwrap();
        assert_eq!(details["logins"][0]["reason"], "unconfirmed");
        assert_eq!(details["logins"][1]["reason"], "limit");
        assert!(details["nextRoomAtMs"].is_i64());
        assert_eq!(
            details["nextRoomAtMs"],
            details["logins"][1]["limit"]["resetsAtMs"]
        );
    }
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn provider_choice_takes_a_late_inconclusive_probe_once_and_preserves_the_reset() {
    let (root, mut state, runtime, _) =
        recovery_pool_fixture(&["east", "west"], &[], |_, _| false).await;
    let _repo = super::super::child_result_delivery_tests::register_child_project(&state).await;
    let (logins, mut wire) = install(&mut state);
    logins.west_full.store(true, Ordering::SeqCst);
    logins.via_runtime.store(true, Ordering::SeqCst);
    let program = root.path().join("late-close");
    crate::fixture_executable::write_fixture_executable(
        &program,
        "#!/bin/sh\nread -r init\nsleep 3\n",
    );
    *runtime.login_probe.lock().unwrap() = Some(Probe::Slow(program));
    wire.operation = crate::agent_start::OPERATION.into();
    wire.expected.required_capabilities = vec![
        crate::agent_start::CAPABILITY.into(),
        "agent_spawn.provider_choice.v1".into(),
    ];
    wire.body = json!({"schemaVersion":1, "idempotencyKey":"late-close", "note":"Compare",
        "providerId":"auto","place":{"kind":"project","projectId":"child-result-project"},
        "worktree":{"kind":"project_root"},"prepareOnly":true});

    let first = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(first.code, "agent_spawn_provider_checking");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let retry = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(logins.probes.load(Ordering::SeqCst), 1);
    assert_eq!(retry.code, "agent_spawn_no_provider_room");
    let details = retry.details.unwrap();
    assert_eq!(details["logins"][0]["reason"], "unconfirmed");
    assert_eq!(details["logins"][1]["reason"], "limit");
    assert!(details["nextRoomAtMs"].is_i64());
    assert_eq!(
        details["nextRoomAtMs"],
        details["logins"][1]["limit"]["resetsAtMs"]
    );
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn provider_choice_a_late_check_beats_a_limit_on_the_same_prepare_key() {
    let (_root, mut state, runtime, _) =
        recovery_pool_fixture(&["east", "west"], &[], |_, _| false).await;
    let _repo = super::super::child_result_delivery_tests::register_child_project(&state).await;
    let (logins, mut wire) = install(&mut state);
    logins.west_full.store(true, Ordering::SeqCst);
    wire.operation = crate::agent_start::OPERATION.into();
    wire.expected.required_capabilities = vec![
        crate::agent_start::CAPABILITY.into(),
        "agent_spawn.provider_choice.v1".into(),
    ];
    wire.body = json!({"schemaVersion":1, "idempotencyKey":"cold", "note":"Describe the changes",
        "providerId":"auto","place":{"kind":"project","projectId":"child-result-project"},
        "worktree":{"kind":"project_root"},"prepareOnly":true});

    let first = tokio::time::timeout(Duration::from_millis(2500), dispatch(&state, &wire))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(first.code, "agent_spawn_provider_checking");
    assert_eq!(json!(first.disposition), "retry_same");
    let details = first.details.unwrap();
    assert!(details.get("nextRoomAtMs").is_none());
    assert_eq!(details["logins"][0]["reason"], "unconfirmed");
    assert_eq!(details["logins"][1]["reason"], "limit");

    // Another start on that same login must not evict the first answer.
    let mut other = wire.clone();
    other.body["idempotencyKey"] = json!("also-cold");
    assert_eq!(
        dispatch(&state, &other).await.unwrap_err().code,
        "agent_spawn_provider_checking"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    let second = dispatch(&state, &wire).await.unwrap();
    assert_eq!(second["providerNotice"]["reason"], "room");
    let repeated = dispatch(&state, &wire).await.unwrap();
    assert_eq!(repeated["receipt"], second["receipt"]);
    let independent = dispatch(&state, &other).await.unwrap();
    assert_eq!(independent["providerNotice"]["reason"], "room");
    assert_ne!(
        independent["receipt"]["operationId"],
        second["receipt"]["operationId"]
    );
    assert_eq!(logins.probes.load(Ordering::SeqCst), 2);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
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

async fn hold_catalog_refresh(
    state: &ServiceState,
    provider: &str,
    listing: Option<Value>,
    age: i64,
) {
    use dure_provider_profile::login_evidence::Identity;

    let id = ProviderIdV1::new(provider).unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&id)
        .await
        .unwrap()
        .unwrap();
    let now = now_ms().unwrap();
    let earlier = now - age;
    for account in &policy.accounts {
        let login = state.credential_profiles.lookup.bind(
            Identity {
                provider: id.clone(),
                profile: account.execution_profile(),
                account: Some(account.profile.reference_id.clone()),
                model_owner: None,
                paid: false,
                written: None,
            },
            earlier,
        );
        login.confirm(earlier, earlier);
        if let Some(listing) = listing.clone() {
            login.models(earlier, false, async move { Some(listing) });
            tokio::task::yield_now().await;
        }
        // Hold a synthetic background refresh open. No program is run.
        login.models(now, false, std::future::pending());
    }
}

const ELEVEN_MINUTES: i64 = 11 * 60 * 1000;

#[tokio::test]
async fn provider_suggestion_first_named_request_after_a_pause_includes_both_logins() {
    for (provider, model) in [("claude", "default"), ("codex", "fixture")] {
        let (_root, mut state, _, _) =
            recovery_pool_fixture_on(provider, None, &["east", "west"], &[], |_, _| false, None)
                .await;
        let (logins, mut wire) = install(&mut state);
        let listing = json!({"models":[{"value":model}]});
        hold_catalog_refresh(&state, provider, Some(listing), ELEVEN_MINUTES).await;
        // One service has a fresh reading, the other has to ask its fixture runtime.
        let probe = provider == "codex";
        logins.failed_usage.store(probe, Ordering::SeqCst);
        logins.via_runtime.store(probe, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(50)).await;
        wire.body["model"] = json!(model);
        let answer = dispatch(&state, &wire).await.unwrap();
        assert_eq!(answer["providerId"], provider);
        assert_eq!(answer["model"], model);
        assert_eq!(answer["executionProfile"]["reference_id"], "east");
        assert_eq!(answer["providerNotice"]["reason"], "room");
        assert!(answer["providerNotice"].get("leftOut").is_none());
        assert_eq!(
            logins.probes.load(Ordering::SeqCst),
            if probe { 2 } else { 0 }
        );
    }
}

#[tokio::test]
async fn provider_suggestion_an_old_list_cannot_exclude_the_only_login() {
    let catalog = json!({"chatRuntimeVersion":"1.0.0","models":[
        {"value":"fixture","supportedEffortLevels":["low"]},
        {"value":"default","minimumRuntimeVersion":"2.0.0"}
    ]});
    for (listing, age) in [
        (None, 0),
        (Some(catalog.clone()), ELEVEN_MINUTES),
        (Some(catalog), 0),
    ] {
        let (_root, mut state, _, _) =
            recovery_pool_fixture_on("claude", None, &["east"], &[], |_, _| false, None).await;
        let (_, mut wire) = install(&mut state);
        let current = listing.is_some() && age == 0;
        hold_catalog_refresh(&state, "claude", listing, age).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        for (model, effort) in [
            ("new-model", None),
            ("fixture", Some("high")),
            ("default", None),
        ] {
            wire.body = json!({"schemaVersion":1, "model":model, "effort":effort});
            let answer = dispatch(&state, &wire).await;
            if current {
                assert_eq!(answer.unwrap_err().code, "agent_spawn_no_provider_room");
            } else {
                let answer = answer.unwrap();
                assert_eq!(answer["providerNotice"]["reason"], "only_login");
                assert_eq!(answer["model"], model);
            }
        }
    }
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
    assert_eq!(first.code, "agent_spawn_provider_checking");
    let details = first.details.unwrap();
    assert_eq!(details["logins"].as_array().unwrap().len(), 2);
    assert!(
        details["logins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["reason"] == "unconfirmed")
    );
    assert!(details.get("nextRoomAtMs").is_none());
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
    dure_private_files::create_private_directory(&east).unwrap();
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
                go_on_with: None,
                terminals_go_on_with: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let next = dispatch(&state, &wire).await.unwrap();
    assert_eq!(next["executionProfile"]["reference_id"], "west");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 1);
}

#[derive(Clone)]
pub(super) enum Probe {
    SignedOut,
    #[cfg(unix)]
    Slow(std::path::PathBuf),
}

impl Probe {
    pub(super) async fn confirm(
        &self,
        within: Duration,
    ) -> Result<bool, StructuredProviderRuntimeErrorV1> {
        match (self, within) {
            (Self::SignedOut, _) => Err(crate::codex_structured_connection::signed_out()),
            #[cfg(unix)]
            (Self::Slow(executable), within) => {
                let home = executable.parent().unwrap();
                let environment = ProviderStateEnvironment::new(std::collections::BTreeMap::from(
                    [("CODEX_HOME".into(), home.to_string_lossy().into_owned())],
                ))
                .unwrap();
                crate::codex_structured_connection::confirm_target_login(
                    executable,
                    &environment,
                    Some(home),
                    within,
                )
                .await
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn provider_suggestion_allows_a_late_codex_process_answer_without_extending_the_question() {
    let (root, mut state, runtime, _) = recovery_pool_fixture(&["east"], &[], |_, _| false).await;
    let (logins, wire) = install(&mut state);
    let program = root.path().join("fixture");
    crate::fixture_executable::write_fixture_executable(
        &program,
        r#"#!/bin/sh
read -r init
printf '{"id":1,"result":{"codexHome":"%s"}}\n' "$CODEX_HOME"
read -r notification
read -r account
sleep 3
echo '{"id":2,"result":{"account":{"type":"chatgpt"}}}'
"#,
    );
    *runtime.login_probe.lock().unwrap() = Some(Probe::Slow(program));
    logins.failed_usage.store(true, Ordering::SeqCst);
    logins.via_runtime.store(true, Ordering::SeqCst);
    let first = tokio::time::timeout(Duration::from_millis(2500), dispatch(&state, &wire))
        .await
        .unwrap();
    assert_eq!(first.unwrap_err().code, "agent_spawn_provider_checking");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let answer = dispatch(&state, &wire).await.unwrap();
    assert_eq!(answer["providerNotice"]["reason"], "room");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn provider_suggestion_forgets_a_positive_after_each_preparation_or_listing_reports_sign_out()
{
    for source in [
        "profile",
        "runtime",
        "runtime_catalog",
        "listed",
        "stored",
        "usage",
    ] {
        let (_root, mut state, runtime, _) =
            recovery_pool_fixture(&["east"], &[], |_, _| false).await;
        let (logins, wire) = install(&mut state);
        let _repo = super::super::child_result_delivery_tests::register_child_project(&state).await;
        let provider = ProviderIdV1::new("codex").unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        logins.captured.store(now_ms().unwrap(), Ordering::SeqCst);
        let first = dispatch(&state, &wire).await.unwrap();
        assert_eq!(first["providerNotice"]["reason"], "room");
        assert_eq!(logins.probes.load(Ordering::SeqCst), 0);
        logins.refuse.store(true, Ordering::SeqCst);
        match source {
            "listed" => {
                let profile = state
                    .store
                    .provider_recovery_policy(&provider)
                    .await
                    .unwrap()
                    .unwrap()
                    .accounts
                    .remove(0)
                    .profile;
                let list = state
                    .credential_profiles
                    .observe_registered_logins(&provider, &[profile], None, now_ms().unwrap())
                    .await;
                assert_eq!(list[0].signed_in, Some(false));
            }
            "stored" | "usage" => {
                logins.absent.store(source == "stored", Ordering::SeqCst);
                logins.signed_out.store(source == "usage", Ordering::SeqCst);
                assert_eq!(
                    dispatch(&state, &wire).await.unwrap_err().code,
                    "agent_spawn_no_provider_room"
                );
                logins.absent.store(false, Ordering::SeqCst);
                logins.signed_out.store(false, Ordering::SeqCst);
            }
            _ => {
                if source != "profile" {
                    logins.refuse.store(false, Ordering::SeqCst);
                    logins.via_runtime.store(true, Ordering::SeqCst);
                    *runtime.login_probe.lock().unwrap() = Some(Probe::SignedOut);
                }
                let mut start = orchestration_backend_request(&state, "start", "", Value::Null);
                start.operation = crate::agent_start::OPERATION.into();
                start.expected.required_capabilities = vec![
                    crate::agent_start::CAPABILITY.into(),
                    "agent_spawn.provider_choice.v1".into(),
                ];
                start.body = json!({"schemaVersion":1, "idempotencyKey":"preview", "note":"Describe the changes",
                    "providerId":"auto","place":{"kind":"project","projectId":"child-result-project"},
                    "worktree":{"kind":"project_root"},"prepareOnly":true});
                if source == "runtime_catalog" {
                    start.body["model"] = json!("fixture");
                }
                assert_eq!(
                    dispatch(&state, &start).await.unwrap_err().code,
                    "agent_spawn_no_provider_room",
                    "{source}"
                );
            }
        }
        let before = logins.probes.load(Ordering::SeqCst);
        logins.refuse.store(true, Ordering::SeqCst);
        assert_eq!(
            dispatch(&state, &wire).await.unwrap_err().code,
            "agent_spawn_no_provider_room",
            "{source}"
        );
        assert_eq!(logins.probes.load(Ordering::SeqCst), before + 1, "{source}");
    }
}

#[tokio::test]
async fn provider_suggestion_observes_a_report_until_a_newer_credential_or_usage_reading() {
    for credential in [false, true] {
        let (_root, mut state, _, _) = recovery_pool_fixture(&["east"], &[], |_, _| false).await;
        let (logins, wire) = install(&mut state);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let at = now_ms().unwrap();
        logins.captured.store(at, Ordering::SeqCst);
        let first = dispatch(&state, &wire).await.unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
        )
        .await
        .unwrap();
        sqlx::query("INSERT OR REPLACE INTO provider_recovery_usage (provider_id,reference_id,credential_generation,signed_out_at_ms) VALUES ('codex','east',?1,?2)")
            .bind(first["executionProfile"]["credential_generation"].as_str().unwrap()).bind(at)
            .execute(&pool).await.unwrap();
        pool.close().await;
        assert_eq!(
            dispatch(&state, &wire).await.unwrap_err().code,
            "agent_spawn_no_provider_room"
        );
        assert_eq!(logins.probes.load(Ordering::SeqCst), 0);
        tokio::time::sleep(Duration::from_millis(5)).await;
        if credential {
            logins.written.store(now_ms().unwrap(), Ordering::SeqCst);
            logins.via_runtime.store(true, Ordering::SeqCst);
        } else {
            logins.captured.store(now_ms().unwrap(), Ordering::SeqCst);
        }
        let answer = dispatch(&state, &wire).await.unwrap();
        assert_eq!(answer["providerNotice"]["reason"], "room");
        assert_eq!(
            logins.probes.load(Ordering::SeqCst),
            usize::from(credential)
        );
    }
}

#[tokio::test]
async fn provider_suggestion_keeps_a_known_last_hour_on_a_recently_confirmed_login() {
    let (_root, mut state, _, _) =
        recovery_pool_fixture_on("claude", None, &["east", "west"], &[], |_, _| false, None).await;
    let (logins, wire) = install(&mut state);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let first = dispatch(&state, &wire).await.unwrap();
    assert_eq!(first["executionProfile"]["reference_id"], "east");
    let provider = ProviderIdV1::new("claude").unwrap();
    let profile = serde_json::from_value(first["executionProfile"].clone()).unwrap();
    let now = now_ms().unwrap();
    let seen = state
        .credential_profiles
        .observe_profile_login(&provider, &profile, now)
        .await
        .unwrap();
    state.credential_profiles.listed_expiry(
        &provider,
        &profile,
        &seen,
        &crate::provider_credential_profile::test_support::ListedSignIn {
            confirmed: true,
            signed_in: Some(true),
            login_expires_at_ms: Some(now + 30 * 60 * 1000),
            ..Default::default()
        },
        now,
    );
    let next = dispatch(&state, &wire).await.unwrap();
    assert_eq!(next["executionProfile"]["reference_id"], "west");
    assert_eq!(logins.probes.load(Ordering::SeqCst), 0);
}
