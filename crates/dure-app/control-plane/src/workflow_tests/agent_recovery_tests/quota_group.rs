//! An agy Chat whose turn its model's quota group ran out on (#1925). agy
//! names the limit but no reset, and the app reads the account's quotas only
//! every 15 min: recovery waits for the reading that shows the group used up,
//! then for the reset that reading gives.

use super::*;
use crate::agent_recovery::{AgentRecoveryHoldV1, advance};
use dure_app::AgentFailureObservationV1;

const AGY: &str = "antigravity";
const MINUTE_MS: i64 = 60 * 1000;

struct AgyChat {
    _root: TempDir,
    state: Arc<ServiceState>,
    runtime: Arc<RecoveryRuntime>,
    agent_id: AgentIdV1,
    home: std::path::PathBuf,
}

/// A Chat on `model`, on Dure account A or on the person's own login, whose
/// turn stopped at its quota at `failed_at_ms`, with continuing after a reset
/// on.
async fn agy_chat(model: &str, own_login: bool, failed_at_ms: i64) -> AgyChat {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.agent_providers = Arc::new(provider_extension::test_structured_agent_provider_registry(
        AGY,
    ));
    let home = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .to_path_buf();
    logins_signed_in(&mut state, &home);
    let mut logins = Vec::new();
    for account in ["account-a", "account-b"] {
        let folder = home.join(format!("accounts/antigravity-{account}"));
        fs::create_dir_all(&folder).unwrap();
        for directory in [folder.parent().unwrap(), &folder] {
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
        }
        logins.push(
            state
                .credential_profiles
                .register(
                    provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                        schema_version: 1,
                        provider_id: AGY.into(),
                        reference_id: account.into(),
                        profile_directory_name: format!("antigravity-{account}"),
                    },
                )
                .await
                .unwrap(),
        );
    }
    let other = logins.pop().unwrap();
    let login = logins.pop().unwrap();
    let agent_id = AgentIdV1::new("agy-chat").unwrap();
    let provider_id = ProviderIdV1::new(AGY).unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "agy".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_on_account(
        &state,
        agent_id.clone(),
        provider_id.clone(),
        Some("conversation-retained"),
        Some(model),
        if own_login {
            AgentExecutionProfileV1::ProviderDefault
        } else {
            AgentExecutionProfileV1::CredentialReference {
                reference_id: login.reference_id,
                credential_generation: Some(login.credential_generation),
            }
        },
    )
    .await;
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                expected_revision: 0,
                idempotency_key: "enable-recovery".into(),
                enabled: false,
                accounts: vec![ProviderRecoveryAccountV1 {
                    name: "Account B".into(),
                    profile: other,
                }],
                continue_after_reset: true,
                groups: Vec::new(),
            },
            failed_at_ms - 1,
        )
        .await
        .unwrap();
    let runtime = run_chat(&mut state, provider_id, &binding, false);
    fail_chat(&state, binding, None, failed_at_ms).await;
    AgyChat {
        _root: root,
        state: Arc::new(state),
        runtime,
        agent_id,
        home,
    }
}

impl AgyChat {
    /// The app read account A's Gemini group just now.
    fn read_usage(&self, used_percent: f64, resets_at_ms: i64) {
        let read_at_s = now_ms().unwrap() / 1000;
        fs::write(
            self.home.join("antigravity-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": [{"credentialId": "account-a",
                "capturedAt": read_at_s, "attemptedAt": read_at_s, "error": null,
                "buckets": [{"id": "gemini-5h", "name": "Quota", "group": "Gemini Models",
                    "window": "5h", "usedPercent": used_percent,
                    "resetsAt": resets_at_ms / 1000}]}]})
            .to_string(),
        )
        .unwrap();
    }

    async fn attempts(&self) -> Vec<AgentRecoveryRecordV1> {
        self.state
            .store
            .agent_recovery_attempts(&self.agent_id)
            .await
            .unwrap()
            .into_iter()
            .map(|attempt| attempt.into_conversation().unwrap())
            .collect()
    }

    fn sent(&self) -> Vec<String> {
        let inputs = self.runtime.commands.inputs.lock().unwrap();
        inputs.iter().map(|sent| sent.input.clone()).collect()
    }
}

/// An hour from now on a whole second, as agy reports resets.
fn in_an_hour() -> i64 {
    (now_ms().unwrap() / 1000 + 60 * 60) * 1000
}

#[tokio::test]
async fn a_chat_stopped_at_its_quota_waits_for_the_reset_a_later_reading_gives() {
    let failed_at_ms = now_ms().unwrap();
    let chat = agy_chat("gemini-4-neon", false, failed_at_ms).await;
    let resets_at_ms = in_an_hour();

    // The last reading is from before the quota ran out: nothing is decided,
    // and the turn stays recovery's until the app reads again.
    chat.read_usage(97.0, resets_at_ms);
    let hold = advance(&chat.state, &chat.agent_id).await.unwrap();
    let AgentRecoveryHoldV1::WaitsUntil(looks_again_at_ms) = hold else {
        panic!("expected another look: {hold:?}");
    };
    assert!((1..=2 * MINUTE_MS).contains(&(looks_again_at_ms - failed_at_ms)));
    assert_eq!(chat.attempts().await, []);

    chat.read_usage(100.0, resets_at_ms);
    let hold = advance(&chat.state, &chat.agent_id).await.unwrap();
    let AgentRecoveryHoldV1::WaitsUntil(resume_at_ms) = hold else {
        panic!("expected a wait for the reset: {hold:?}");
    };
    assert!(
        (resets_at_ms + MINUTE_MS..=resets_at_ms + 3 * MINUTE_MS).contains(&resume_at_ms),
        "{resume_at_ms} vs {resets_at_ms}"
    );
    let attempts = chat.attempts().await;
    let [attempt] = attempts.as_slice() else {
        panic!("{attempts:?}");
    };
    assert_eq!(attempt.resume_at_ms, Some(resume_at_ms));
    assert_eq!((&attempt.stopped, &attempt.target), (&None, &None));
    assert_eq!(chat.sent(), Vec::<String>::new());
}

#[tokio::test]
async fn a_chats_passed_quota_reset_sends_its_turn_again_once_on_the_same_account() {
    let now = now_ms().unwrap();
    let chat = agy_chat("gemini-4-neon", false, now - 10 * MINUTE_MS).await;
    chat.state
        .store
        .prepare_agent_recovery(
            &chat.agent_id,
            now,
            Some(AgentFailureObservationV1::QuotaReset(now - 5 * MINUTE_MS)),
        )
        .await
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        advance(&chat.state, &chat.agent_id).await.unwrap();
    }
    assert_eq!(chat.sent(), ["Create the requested marketing draft"]);
    assert_eq!(chat.runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(chat.runtime.stops.load(Ordering::SeqCst), 0);
}

/// Without a reading that can decide the stop, recovery ends its attempt, so
/// the person is told and nothing is held for good.
#[tokio::test]
async fn a_quota_no_reading_can_show_used_up_is_not_waited_for() {
    let now = now_ms().unwrap();
    for (case, model, own_login, failed_at_ms) in [
        (
            "no reading in an hour",
            "gemini-4-neon",
            false,
            now - 61 * MINUTE_MS,
        ),
        ("a model of no group", "neon", false, now),
        ("the person's own login", "gemini-4-neon", true, now),
    ] {
        let chat = agy_chat(model, own_login, failed_at_ms).await;
        chat.read_usage(40.0, in_an_hour());
        assert_eq!(
            advance(&chat.state, &chat.agent_id).await,
            Err("agent_recovery_accounts_exhausted"),
            "{case}"
        );
        let attempts = chat.attempts().await;
        assert_eq!(attempts.len(), 1, "{case}");
        assert_eq!(
            attempts[0].stopped,
            Some(AgentRecoveryStopV1::Exhausted),
            "{case}"
        );
    }
}

/// A person who moves the Chat to another account has its turn go on there:
/// recovery holds nothing for the account it left.
#[tokio::test]
async fn a_chat_moved_off_its_used_up_account_is_not_held_for_a_reading() {
    let chat = agy_chat("gemini-4-neon", false, now_ms().unwrap()).await;
    switch_to_first_account(&chat.state, &chat.agent_id, "a-person-switches").await;
    assert_eq!(
        advance(&chat.state, &chat.agent_id).await,
        Ok(AgentRecoveryHoldV1::Released)
    );
    assert_eq!(chat.attempts().await, []);
}
