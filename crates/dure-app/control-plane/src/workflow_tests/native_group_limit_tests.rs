//! An agy terminal Agent whose turn its model's quota group ran out on (#1925).
//! agy reports such a turn as an error with no reason; the account's usage
//! reading says whether it was the group's limit and when the group runs
//! again. With recovery on, the Agent waits for that reset on its own
//! account and is continued there; with recovery off, the limit is listed
//! until the group runs again or the episode ends.

use std::collections::BTreeSet;

use dure_app::{
    AgentNativeRecoveryContinuationV1, AgentNativeRecoveryRecordV1, AgentNativeTurnFailureV1,
    AgentRecoveryAttemptV1, AgentRecoveryStore, AgentTurnFailureReasonV1,
    ProviderCredentialProfileV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryStore,
};
use serde_json::{Value, json};

use super::agent_conversation_activity_tests::{host_chat_runtime, relay_of, session_row};
use super::child_limit_stop_tests::limited_turn;
use super::child_result_delivery_tests::ChatConversation;
use super::*;
use crate::agent_recovery::{self, AgentRecoveryHoldV1};
use crate::host_pass::tests::{FakeHosts, resting};
use crate::limit_stop::{LimitRecovery, LimitStop, limit_stop};

const AGY: &str = "antigravity";

struct Agy {
    hosts: FakeHosts,
    agent_id: AgentIdV1,
    login: ProviderCredentialProfileV1,
    prompts: FakePromptDeliverer,
    home: std::path::PathBuf,
}

/// An agy terminal Agent `g` running `model` on its Dure account A, whose
/// usage the app reads into the application home.
async fn agy(model: &str) -> Agy {
    let mut hosts = FakeHosts::new().await;
    let home = hosts
        .state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .to_path_buf();
    hosts.state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            home.clone(),
            Arc::clone(&hosts.state.store),
            Arc::new(
                provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                    home.clone(),
                    Some(home.clone()),
                ),
            ),
        ),
    );
    let accounts = home.join("accounts");
    let folder = accounts.join("antigravity-account-a");
    dure_private_files::create_private_folders(&folder).unwrap();
    let login = hosts
        .state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: AGY.into(),
                reference_id: "account-a".into(),
                profile_directory_name: "antigravity-account-a".into(),
            },
        )
        .await
        .unwrap();
    let agent_id = hosts
        .add_on(
            "g",
            AGY,
            AgentExecutionProfileV1::CredentialReference {
                reference_id: login.reference_id.clone(),
                credential_generation: Some(login.credential_generation.clone()),
            },
            Some(model),
        )
        .await;
    let prompts = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    hosts.state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    Agy {
        hosts,
        agent_id,
        login,
        prompts,
        home,
    }
}

/// A turn agy ended on an error it gave no reason for, as episode
/// `attention`.
fn error_without_a_reason(attention: &str) -> Value {
    let mut state = resting(3);
    state["attention"] = "error".into();
    state["attention_id"] = attention.into();
    state
}

impl Agy {
    fn state(&self) -> &ServiceState {
        &self.hosts.state
    }

    /// The Host of `g` shows `runtime`, to the pass and to an exact look.
    fn show(&mut self, runtime: Value) {
        self.hosts.inspect("g", AGY, &runtime);
        self.hosts.show("g", runtime);
    }

    /// The app read account A's quotas at `captured_at_s`: each group window
    /// with its share used and its reset, in seconds.
    fn read_usage(&self, captured_at_s: i64, buckets: &[(&str, &str, f64, Option<i64>)]) {
        let buckets = buckets
            .iter()
            .map(|(group, window, used, resets_at)| {
                json!({"id": format!("{group}-{window}"), "name": "Quota", "group": group,
                    "window": window, "usedPercent": used, "resetsAt": resets_at})
            })
            .collect::<Vec<_>>();
        fs::write(
            self.home.join("antigravity-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": [{"credentialId": "account-a",
                "capturedAt": captured_at_s, "attemptedAt": captured_at_s, "error": null,
                "buckets": buckets}]})
            .to_string(),
        )
        .unwrap();
    }

    /// Recovery for agy, from long before any failure.
    async fn recover(&self, enabled: bool, continue_after_reset: bool) {
        let provider_id = ProviderIdV1::new(AGY).unwrap();
        let account_b = ProviderCredentialProfileV1 {
            reference_id: "account-b".into(),
            credential_generation: "account-b-generation".into(),
            ..self.login.clone()
        };
        self.state()
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id,
                    expected_revision: 0,
                    idempotency_key: "agy-policy".into(),
                    enabled,
                    accounts: [self.login.clone(), account_b]
                        .into_iter()
                        .map(|profile| ProviderRecoveryAccountV1 {
                            name: profile.reference_id.clone(),
                            profile,
                        })
                        .collect(),
                    continue_after_reset,
                    groups: Vec::new(),
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                100,
            )
            .await
            .unwrap();
    }

    /// The Agents one Host pass woke the owner for, with `sent` the
    /// episodes earlier passes sent.
    async fn scan(&self, sent: &mut BTreeSet<(AgentIdV1, String, String)>) -> Vec<String> {
        let (wake, mut woken) = tokio::sync::mpsc::unbounded_channel();
        agent_recovery::scan(self.state(), &wake, sent)
            .await
            .unwrap();
        std::iter::from_fn(|| woken.try_recv().ok())
            .map(|agent_id| agent_id.as_str().to_owned())
            .collect()
    }

    async fn advance(&self) -> Result<AgentRecoveryHoldV1, &'static str> {
        agent_recovery::advance(self.state(), &self.agent_id).await
    }

    /// What `agent_recovery.waits` serves.
    async fn waits(&self) -> Value {
        crate::provider_recovery_api::invoke(
            self.state(),
            "agent_recovery.waits",
            &json!({ "schemaVersion": 1 }),
        )
        .await
        .unwrap()
    }

    async fn attempts(&self) -> Vec<AgentNativeRecoveryRecordV1> {
        self.state()
            .store
            .agent_recovery_attempts(&self.agent_id)
            .await
            .unwrap()
            .into_iter()
            .map(|attempt| match attempt {
                AgentRecoveryAttemptV1::Native(record) => *record,
                other => panic!("expected a native attempt, got {other:?}"),
            })
            .collect()
    }
}

impl Agy {
    /// The limit `g` is stopped at, as its parent hears of it.
    async fn limit(&self) -> Option<LimitStop> {
        let runtime = crate::run_links::child_runtime(self.state(), &self.agent_id)
            .await
            .unwrap();
        let crate::run_links::ChildRuntime::Terminal(selection, authority) = runtime else {
            panic!("the agent runs in a terminal");
        };
        let host =
            crate::agent_final_response::inspect_terminal(self.state(), &selection, &authority)
                .await
                .unwrap()
                .unwrap();
        limit_stop(self.state(), &self.agent_id, Some(&host), now_ms().unwrap())
            .await
            .unwrap()
    }
}

/// What the store holds for each of the Agent's attempts, as written.
pub(super) async fn stored_records(state: &ServiceState) -> Vec<Value> {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let records = sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_recoveries WHERE agent_id = 'g'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    pool.close().await;
    records
        .iter()
        .map(|record| serde_json::from_str(record).unwrap())
        .collect()
}

/// Runs `body` while another connection holds the store's write lock, so
/// any write `body` starts waits and fails instead of passing unseen.
pub(super) async fn without_writes<T>(
    state: &ServiceState,
    body: impl std::future::Future<Output = T>,
) -> T {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *connection)
        .await
        .unwrap();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), body)
        .await
        .expect("nothing waits for the write lock");
    sqlx::query("ROLLBACK")
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);
    pool.close().await;
    outcome
}

/// Now, and an hour from now on a whole second, as agy reports resets.
fn now_and_an_hour() -> (i64, i64) {
    let now_s = now_ms().unwrap() / 1000;
    (now_s, now_s + 60 * 60)
}

pub(super) const NOBODY: [&str; 0] = [];

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn with_recovery_off_a_groups_limit_is_listed_until_its_episode_ends() {
    let mut agy = agy("gemini-4-neon").await;
    let (now_s, resets_s) = now_and_an_hour();
    agy.read_usage(
        now_s - 60,
        &[
            ("Gemini Models", "5h", 100.0, Some(resets_s)),
            ("Gemini Models", "weekly", 40.0, Some(resets_s + 3_600)),
            ("Claude and GPT models", "5h", 10.0, Some(resets_s)),
        ],
    );
    agy.show(error_without_a_reason("attention-3"));
    // The pass reads agy without any recovery policy, and the error wakes
    // the owner once.
    let mut sent = BTreeSet::new();
    assert_eq!(agy.scan(&mut sent).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(agy.hosts.inspections(), 1);
    let waits = agy.waits().await;
    assert_eq!(
        waits["limitsReached"],
        json!([{"agentId": "g", "terminalEpoch": "g-terminal", "attentionId": "attention-3",
            "models": "Gemini Models", "resetsAtMs": resets_s * 1000}])
    );
    // Shown, never acted on: nothing waits, moves or types.
    assert_eq!(waits["waits"], json!([]));
    assert!(agy.attempts().await.is_empty());
    assert!(agy.prompts.requests().is_empty());
    // Decided on the latest reading: the pass does not wake the owner
    // again, and a wake from elsewhere neither looks at the Host nor writes.
    assert_eq!(agy.scan(&mut sent).await, NOBODY);
    assert_eq!(
        without_writes(agy.state(), agy.advance()).await,
        Ok(AgentRecoveryHoldV1::Released)
    );
    assert_eq!(agy.hosts.inspections(), 0);
    // A newer reading moves the reset: the weekly window filled too.
    agy.read_usage(
        now_s - 1,
        &[
            ("Gemini Models", "5h", 100.0, Some(resets_s)),
            ("Gemini Models", "weekly", 100.0, Some(resets_s + 3_600)),
        ],
    );
    assert_eq!(agy.scan(&mut sent).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(agy.hosts.inspections(), 1);
    assert_eq!(
        agy.waits().await["limitsReached"][0]["resetsAtMs"],
        json!((resets_s + 3_600) * 1000)
    );
    assert_eq!(agy.scan(&mut sent).await, NOBODY);

    // A person continued the agent: the episode ended, and so did the fact.
    agy.show(resting(5));
    assert_eq!(agy.scan(&mut sent).await, NOBODY);
    assert_eq!(agy.waits().await["limitsReached"], json!([]));
}

/// Whoever tells of the stop reads the same usage as recovery, also before
/// recovery looked at it, and says what recovery does once it decided. An
/// error with room left in the model's group is no limit (#2672).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_groups_limit_is_told_with_its_reset_and_what_recovery_does() {
    let (now_s, resets_s) = now_and_an_hour();
    let used = |percent| [("Gemini Models", "5h", percent, Some(resets_s))];
    let stop = |recovery| {
        Some(LimitStop {
            resets_at_ms: Some(resets_s * 1000),
            recovery,
        })
    };

    let mut agy = agy("gemini-4-neon").await;
    agy.show(error_without_a_reason("attention-3"));
    agy.read_usage(now_s - 60, &used(40.0));
    assert_eq!(agy.limit().await, None);
    agy.read_usage(now_s - 30, &used(100.0));
    assert_eq!(agy.limit().await, stop(LimitRecovery::LeavesStopped));

    agy.recover(false, true).await;
    assert_eq!(agy.limit().await, stop(LimitRecovery::Undecided));
    agy.advance().await.unwrap();
    let attempts = agy.attempts().await;
    let resume_at_ms = attempts[0].resume_at_ms.unwrap();
    assert_eq!(
        agy.limit().await,
        stop(LimitRecovery::ContinuesAt(resume_at_ms))
    );
}

/// A Chat's row names the group beside the reset, by the same reading (#4621).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_row_names_the_group_whose_limit_stopped_it() {
    let (now_s, resets_s) = now_and_an_hour();
    let mut agy = agy("gemini-4-neon").await;
    agy.read_usage(
        now_s - 60,
        &[
            ("Gemini Models", "5h", 10.0, Some(resets_s)),
            ("Claude and GPT models", "5h", 100.0, Some(resets_s)),
        ],
    );
    let provider = ProviderIdV1::new(AGY).unwrap();
    let agent = AgentIdV1::new("chat").unwrap();
    agy.state()
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider.clone(),
            display_name: "chat".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_as(
        agy.state(),
        agent,
        provider,
        Some("conversation-chat"),
        Some("claude-opus-4-6"),
        AgentExecutionProfileV1::CredentialReference {
            reference_id: agy.login.reference_id.clone(),
            credential_generation: Some(agy.login.credential_generation.clone()),
        },
        "interaction-chat",
    )
    .await;
    let relay = relay_of(&binding);
    host_chat_runtime(
        &mut agy.hosts.state,
        HostingChatRuntime {
            session: relay.clone(),
            binding: binding.clone(),
            recorded_relay: None,
            activity: ProviderActivity::Unreported,
        },
    );
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    let failed = limited_turn(&chat, "1", "usage_limit", None);
    chat.commit(agy.state(), failed).await;
    let mut rows = vec![session_row(&relay, "healthy")];
    crate::session_chat_runtime::attach(agy.state(), &mut rows).await;
    let row = &rows[0]["chatRuntime"];
    assert_eq!(row["limitModels"], "Claude and GPT models", "{row}");
    assert_eq!(row["limitResetsAtMs"], json!(resets_s * 1000), "{row}");

    // A name no client can show is left out, not replaced by words.
    agy.read_usage(
        now_s - 30,
        &[("Claude/GPT models", "5h", 100.0, Some(resets_s))],
    );
    crate::session_chat_runtime::attach(agy.state(), &mut rows).await;
    let row = &rows[0]["chatRuntime"];
    assert_eq!(row.get("limitModels"), None, "{row}");
    assert_eq!(row["limitResetsAtMs"], json!(resets_s * 1000), "{row}");
}

/// A terminal's limit is listed with its reset also when the group's name
/// can't be shown, and then without a name (#4621).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_groups_limit_is_listed_without_a_name_that_cannot_be_shown() {
    let (now_s, resets_s) = now_and_an_hour();
    let mut agy = agy("gemini-4-neon").await;
    agy.read_usage(
        now_s - 60,
        &[("Gemini/Flash models", "5h", 100.0, Some(resets_s))],
    );
    agy.show(error_without_a_reason("attention-3"));
    assert_eq!(agy.scan(&mut BTreeSet::new()).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(
        agy.waits().await["limitsReached"],
        json!([{"agentId": "g", "terminalEpoch": "g-terminal", "attentionId": "attention-3",
            "resetsAtMs": resets_s * 1000}])
    );
}

/// Only a model with no family word belongs to no group for good. A model no
/// group of the reading names waits for a newer reading, like a group with
/// room.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_a_model_without_a_family_word_is_never_a_limit() {
    let (now_s, resets_s) = now_and_an_hour();
    let full = [
        ("Gemini Models", "5h", 100.0, Some(resets_s)),
        ("Claude and GPT models", "5h", 100.0, Some(resets_s)),
    ];
    for (model, decided_again) in [("o3", false), ("llama-5", true)] {
        let mut agy = agy(model).await;
        agy.read_usage(now_s - 60, &full);
        agy.recover(false, true).await;
        agy.show(error_without_a_reason("attention-3"));
        let mut sent = BTreeSet::new();
        assert_eq!(agy.scan(&mut sent).await, ["g"], "{model}");
        assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert_eq!(agy.waits().await["limitsReached"], json!([]), "{model}");
        assert!(agy.attempts().await.is_empty());
        // The same reading changes nothing: no wake, no look at the Host.
        assert_eq!(agy.scan(&mut sent).await, NOBODY, "{model}");
        agy.hosts.inspections();
        assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert_eq!(agy.hosts.inspections(), 0, "{model}");
        // A newer reading asks again only for a model with a family word,
        // and still finds no group of its own.
        agy.read_usage(now_s - 1, &full);
        let woken = agy.scan(&mut sent).await;
        assert_eq!(!woken.is_empty(), decided_again, "{model}: {woken:?}");
        assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert_eq!(agy.waits().await["limitsReached"], json!([]), "{model}");
        assert!(agy.attempts().await.is_empty());
    }
}

/// An episode no reading decided is decided again once a newer reading
/// arrives: the pass wakes the owner only after the app wrote its readings,
/// and the owner looks at the Host only when the account's reading is newer.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_newer_usage_reading_decides_an_open_error_again() {
    let mut agy = agy("gemini-4-neon").await;
    let (now_s, resets_s) = now_and_an_hour();
    agy.read_usage(
        now_s - 900,
        &[("Gemini Models", "5h", 30.0, Some(resets_s))],
    );
    agy.show(error_without_a_reason("attention-3"));
    let mut sent = BTreeSet::new();
    assert_eq!(agy.scan(&mut sent).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(agy.hosts.inspections(), 1);
    assert_eq!(agy.waits().await["limitsReached"], json!([]));
    // The same reading neither wakes the owner, nor, woken from elsewhere,
    // makes it look at the Host or write to the store.
    for _ in 0..2 {
        assert_eq!(agy.scan(&mut sent).await, NOBODY);
        assert_eq!(
            without_writes(agy.state(), agy.advance()).await,
            Ok(AgentRecoveryHoldV1::Released)
        );
        assert_eq!(agy.hosts.inspections(), 0);
    }
    // The app's next reading finds the group used up: the error was its
    // limit, though that reading came after it.
    agy.read_usage(now_s - 1, &[("Gemini Models", "5h", 100.0, Some(resets_s))]);
    assert_eq!(agy.scan(&mut sent).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(agy.hosts.inspections(), 1);
    assert_eq!(
        agy.waits().await["limitsReached"][0]["resetsAtMs"],
        json!(resets_s * 1000)
    );
    assert_eq!(agy.scan(&mut sent).await, NOBODY);
}

/// A reading taken before the error may no longer show the model's group at
/// all: its only window reset since. That is no answer, so the next reading
/// decides it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_group_a_stale_reading_no_longer_shows_is_decided_by_a_newer_one() {
    let mut agy = agy("gemini-4-neon").await;
    let (now_s, resets_s) = now_and_an_hour();
    agy.read_usage(
        now_s - 5 * 60 * 60,
        &[
            ("Gemini Models", "5h", 100.0, Some(now_s - 60)),
            ("Claude and GPT models", "weekly", 20.0, Some(resets_s)),
        ],
    );
    agy.show(error_without_a_reason("attention-3"));
    let mut sent = BTreeSet::new();
    assert_eq!(agy.scan(&mut sent).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(agy.waits().await["limitsReached"], json!([]));
    assert_eq!(agy.scan(&mut sent).await, NOBODY);
    agy.read_usage(
        now_s - 1,
        &[
            ("Gemini Models", "5h", 100.0, Some(resets_s)),
            ("Claude and GPT models", "weekly", 20.0, Some(resets_s)),
        ],
    );
    assert_eq!(agy.scan(&mut sent).await, ["g"]);
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(
        agy.waits().await["limitsReached"][0]["resetsAtMs"],
        json!(resets_s * 1000)
    );
}

/// The conversation cannot move to another account, so with recovery on a
/// group's limit waits for its reset on the same account, even when the
/// policy lists another account to switch to.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn with_recovery_on_a_groups_limit_waits_on_its_own_account() {
    let mut agy = agy("gemini-4-neon").await;
    let (now_s, resets_s) = now_and_an_hour();
    agy.read_usage(
        now_s - 60,
        &[("Gemini Models", "weekly", 100.0, Some(resets_s))],
    );
    agy.recover(true, true).await;
    agy.show(error_without_a_reason("attention-3"));
    let hold = agy.advance().await.unwrap();
    let AgentRecoveryHoldV1::WaitsUntil(resume_at_ms) = hold else {
        panic!("expected a wait for the group's reset: {hold:?}");
    };
    let resets_at_ms = resets_s * 1000;
    assert!(
        (resets_at_ms + 60_000..=resets_at_ms + 180_000).contains(&resume_at_ms),
        "{resume_at_ms} vs {resets_at_ms}"
    );
    let [attempt] = agy.attempts().await.try_into().unwrap();
    assert_eq!(attempt.target, None);
    assert_eq!(attempt.stopped, None);
    assert_eq!(attempt.resume_at_ms, Some(resume_at_ms));
    assert_eq!(
        attempt.native_failure.reason,
        AgentTurnFailureReasonV1::UsageLimit
    );
    assert_eq!(
        attempt.native_failure.limit_resets_at_ms,
        Some(resets_at_ms)
    );
    // Stored in the shape a typed limit has, which an older backend reads.
    let [stored] = stored_records(agy.state()).await.try_into().unwrap();
    assert_eq!(stored["nativeFailure"]["reason"], "usage_limit");
    assert!(
        stored["nativeFailure"].get("limitGroup").is_none(),
        "{stored}"
    );
    // No runtime change was ever started for it.
    let operation_id = AgentRecoveryAttemptV1::Native(Box::new(attempt.clone()))
        .runtime_operation_id()
        .unwrap();
    assert!(
        agy.state()
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .is_none()
    );
    // Clients read it as a wait, not as a limit nothing continues.
    let waits = agy.waits().await;
    assert_eq!(waits["waits"][0]["resumeAtMs"], json!(resume_at_ms));
    assert_eq!(waits["limitsReached"], json!([]));
    // And at which stop, so a newer error is never taken for it (#4621).
    assert_eq!(
        waits["waitedLimits"],
        json!([{"agentId": "g", "terminalEpoch": "g-terminal",
            "attentionId": "attention-3", "resetsAtMs": resets_at_ms}])
    );
    assert_eq!(
        agy.advance().await,
        Ok(AgentRecoveryHoldV1::WaitsUntil(resume_at_ms))
    );
    assert!(agy.prompts.requests().is_empty());
}

/// Once the group's reset passed, the same conversation, on the same
/// account, gets the one continuation prompt while its Host still shows the
/// error with no reason. The attempt is the shape a typed limit stores, as
/// one an older backend wrote would be.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_groups_passed_reset_continues_the_same_conversation_once() {
    let mut agy = agy("gemini-4-neon").await;
    agy.recover(false, true).await;
    agy.show(error_without_a_reason("attention-4"));
    let now = now_ms().unwrap();
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "g-terminal".into(),
        attention_id: "attention-4".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now - 30 * 60 * 1000,
        turn_completed_count: Some(1),
        limit_resets_at_ms: Some(now - 10 * 60 * 1000),
        source_credential_generation: None,
        go_on_window: None,
    };
    let Some(AgentRecoveryAttemptV1::Native(waiting)) = agy
        .state()
        .store
        .prepare_agent_recovery(
            &agy.agent_id,
            failure.observed_at_ms,
            Some((&failure).into()),
        )
        .await
        .unwrap()
    else {
        panic!("the group's limit prepares a native attempt");
    };
    assert!(waiting.resume_at_ms.is_some_and(|at| at <= now));
    assert!(agy.advance().await.unwrap().owns());
    let [attempt] = agy.attempts().await.try_into().unwrap();
    assert!(
        matches!(
            attempt.continuation,
            AgentNativeRecoveryContinuationV1::Delivered { .. }
        ),
        "{attempt:?}"
    );
    let typed = agy.prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session.session_id, "g-session");
    assert_eq!(typed[0].session.terminal_epoch, "g-terminal");
    assert_eq!(
        typed[0].intent,
        WorkflowPromptDeliveryIntentV1::ExistingConversation {
            provider_conversation_id: "g-conversation".into(),
        }
    );
    assert_eq!(
        typed[0].handoff,
        "Your previous turn stopped at a usage limit, which has now reset; continue where you \
         left off."
    );
    let operation_id = AgentRecoveryAttemptV1::Native(Box::new(attempt))
        .runtime_operation_id()
        .unwrap();
    assert!(
        agy.state()
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_failure_wakes_again_after_a_restart_ends() {
    use super::managed_rehost_sweep_tests::{reserve, start};
    use crate::managed_rehost_recovery::{
        CompletedRehosts, PendingRehostResumer, ResumeFailure, sweep,
    };
    struct Refused;
    impl PendingRehostResumer for Refused {
        fn resume(
            &self,
            _: &hmux_client::recovery_journal::PendingManagedRehostOperation,
        ) -> Result<(), ResumeFailure> {
            Err(ResumeFailure {
                code: "hmux_managed_rehost_unavailable".into(),
                message: "source gone".into(),
            })
        }
    }

    enum Outcome {
        Expired,
        Finished,
        ReadableAgain,
        LostSweep,
    }
    for outcome in [
        Outcome::Expired,
        Outcome::Finished,
        Outcome::ReadableAgain,
        Outcome::LostSweep,
    ] {
        let mut agy = agy("gemini-4-neon").await;
        let (now, reset) = now_and_an_hour();
        agy.read_usage(now - 60, &[("Gemini Models", "weekly", 100.0, Some(reset))]);
        agy.recover(true, true).await;
        agy.show(error_without_a_reason("attention-3"));
        let state = agy.state();
        let root = &state.hmux_identity.discovery_root;
        let source = ("g-session", "g-workspace");
        let mut damaged = None;
        let finish = match outcome {
            Outcome::Expired => {
                drop(reserve(root, source));
                None
            }
            Outcome::Finished | Outcome::LostSweep => Some(start(root, source, "g-replacement")),
            Outcome::ReadableAgain => {
                // A different source has one corrupt journal record.
                drop(reserve(root, ("other-session", "other-workspace")));
                let record = fs::read_dir(root.join(".recovery"))
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| path.extension().is_some_and(|ext| ext == "json"))
                    .unwrap();
                damaged = Some((record.clone(), fs::read(&record).unwrap()));
                fs::write(record, "broken").unwrap();
                None
            }
        };
        let mut sent = BTreeSet::new();
        assert_eq!(agy.scan(&mut sent).await, ["g"]);
        if let Some((path, bytes)) = damaged {
            assert!(matches!(
                agy.advance().await,
                Ok(AgentRecoveryHoldV1::WaitsUntil(_))
            ));
            assert_eq!(agy.attempts().await.len(), 1);
            fs::write(path, bytes).unwrap();
            assert!(matches!(
                agy.advance().await,
                Ok(AgentRecoveryHoldV1::WaitsUntil(_))
            ));
            assert_eq!(agy.attempts().await.len(), 1);
            continue;
        }
        assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Owned));
        assert!(agy.attempts().await.is_empty());
        assert_eq!(agy.scan(&mut sent).await, NOBODY);

        if matches!(outcome, Outcome::LostSweep) {
            // No sweep has answered since the failure. A Host pass wakes
            // only this wait, and the owner checks the journal again.
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(60)).await;
            tokio::time::resume();
            assert_eq!(agy.scan(&mut sent).await, ["g"]);
            assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Owned));
            assert!(agy.attempts().await.is_empty());
            assert_eq!(agy.scan(&mut sent).await, NOBODY);
            let done = finish.unwrap()();
            drop(reserve(root, ("other-session", "other-workspace")));
            let other = fs::read_dir(root.join(".recovery"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| {
                    path != &done
                        && path
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with("operation_")
                        && path.extension().is_some_and(|ext| ext == "json")
                })
                .unwrap();
            fs::write(other, "broken").unwrap();
            // A damaged B must not park A even before the next failed scan returns.
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(60)).await;
            tokio::time::resume();
            assert_eq!(agy.scan(&mut sent).await, ["g"]);
            for _ in 0..2 {
                assert!(
                    sweep(
                        root.clone(),
                        Arc::new(Refused),
                        state.store.as_ref(),
                        state,
                        &mut CompletedRehosts::default(),
                        Duration::ZERO
                    )
                    .await
                    .is_err()
                );
            }
            assert!(matches!(
                agy.advance().await,
                Ok(AgentRecoveryHoldV1::WaitsUntil(_))
            ));
            assert_eq!(agy.attempts().await.len(), 1);
            continue;
        }
        if let Some(finish) = finish {
            finish();
        }
        let report = sweep(
            root.clone(),
            Arc::new(Refused),
            state.store.as_ref(),
            state,
            &mut CompletedRehosts::default(),
            Duration::ZERO,
        )
        .await
        .unwrap();
        if matches!(outcome, Outcome::Expired) {
            assert_eq!(report.expired, 1);
        }
        // The failure is unchanged. No new turn or manual request wakes it.
        assert_eq!(agy.scan(&mut sent).await, ["g"]);
        assert!(matches!(
            agy.advance().await,
            Ok(AgentRecoveryHoldV1::WaitsUntil(_))
        ));
        assert_eq!(agy.attempts().await.len(), 1);
    }
}

/// A model picked inside agy counts from the next prompt on, though that turn
/// ran out of quota before a reply: the group of the picked model is judged,
/// not that of the model Dure started the agent with.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_group_of_a_model_picked_inside_the_terminal_is_judged() {
    let (now_s, resets_s) = now_and_an_hour();
    let mut agy = agy("claude-sonnet-5-6").await;
    agy.hosts.converse("g").await;
    let logs = agy
        .home
        .join("accounts/antigravity-account-a/.gemini/antigravity-cli/brain")
        .join("g-conversation/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let prompt = json!({"source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": "2026-12-28T02:01:00Z",
        "content": "<USER_REQUEST>\ngo\n</USER_REQUEST>\n<USER_SETTINGS_CHANGE>\nThe user \
            changed setting `Model Selection` from Claude Sonnet 5.6 to Gemini 4 Neon (High). \
            No need to comment on this change.\n</USER_SETTINGS_CHANGE>"});
    fs::write(logs.join("transcript_full.jsonl"), format!("{prompt}\n")).unwrap();
    let used = |gemini, other| {
        [
            ("Gemini Models", "5h", gemini, Some(resets_s)),
            ("Claude and GPT models", "5h", other, Some(resets_s)),
        ]
    };
    agy.show(error_without_a_reason("attention-3"));
    agy.recover(false, true).await;

    // Only the group Dure started the agent in is full: not its limit.
    agy.read_usage(now_s - 60, &used(40.0, 100.0));
    assert_eq!(agy.limit().await, None);
    agy.advance().await.unwrap();
    assert!(agy.attempts().await.is_empty());

    agy.read_usage(now_s - 30, &used(100.0, 40.0));
    assert_eq!(
        agy.limit().await.unwrap().resets_at_ms,
        Some(resets_s * 1000)
    );
    agy.advance().await.unwrap();
    let attempts = agy.attempts().await;
    assert_eq!(
        attempts[0].native_failure.limit_resets_at_ms,
        Some(resets_s * 1000)
    );
}

/// While Antigravity's limit menu is open before its reset, inbox wakes stay
/// queued with `hmux_input_limit_menu`, `agent_recovery.waits` exposes the
/// exact reset time in `limitMenus` (even with no error attention), and
/// `dismiss_limit_menu` is never called. Once Dure's own reading shows the
/// limit has reset, person activity still holds the menu; once quiet, Dure
/// dismisses the menu and delivers waiting messages in order (#5049).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn antigravity_limit_menu_holds_wakes_until_reset_then_dismisses_and_delivers_in_order() {
    use std::collections::HashMap;

    let mut agy = agy("gemini-neon").await;
    let now_ms = crate::now_ms().unwrap();
    let now_s = now_ms / 1000;
    let opened_ms = (now_ms - 5 * 60_000) as u64;
    let future_reset_s = now_s + 3600;
    let future_reset_ms = future_reset_s * 1000;

    // Limit menu is open even with `attention = none` (no provider error event).
    // Publish the Host state before `run.create` validates the Session observation.
    let mut menu_open = resting(3);
    menu_open["limit_menu_since_unix_ms"] = json!(opened_ms);
    agy.show(menu_open.clone());
    agy.read_usage(
        now_s - 60,
        &[("Gemini Models", "5h", 100.0, Some(future_reset_s))],
    );

    // Bind a Dispatch to `g`'s exact session so inbox messages target it.
    let authority = agy
        .state()
        .store
        .agent_checkpoint_binding_authority(&agy.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut run_body = existing_session_run_body();
    let session_json = json!({
        "sessionId": authority.binding.session_id,
        "workspaceId": authority.runtime_workspace_id,
        "providerId": AGY,
        "runnerPrincipal": authority.runner_principal,
        "runnerInstance": authority.runner_instance,
        "channelEpoch": authority.channel_epoch,
        "hostInstanceId": authority.host_instance_id,
        "terminalEpoch": authority.terminal_epoch,
    });
    run_body["session"] = session_json.clone();
    run_body["idempotencyKey"] = json!("limit-menu-run-create");
    run_body["createdAtMs"] = json!(now_ms - 60_000);
    let created =
        invoke_orchestration(agy.state(), "limit-menu-run-create", "run.create", run_body).await;
    let context = created["receipt"]["context"].clone();

    // Send two messages while the limit is active.
    let open_msg = |id: &str, body: &str, at_ms: i64| {
        json!({
            "schemaVersion": 1,
            "session": session_json,
            "expectedEndpointRef": context["endpointFence"]["endpointRef"],
            "idempotencyKey": id,
            "interactionId": id,
            "title": id,
            "descriptionMarkdown": body,
            "openedAtMs": at_ms,
        })
    };
    let first = invoke_orchestration(
        agy.state(),
        "msg-1",
        "interaction.message.open.exact-session",
        open_msg("msg-1", "First waiting message", now_ms - 120_000),
    )
    .await;
    assert_eq!(
        first["receipt"]["deliveries"][0]["wake"]["state"],
        "queued_until_next_turn"
    );
    assert_eq!(
        first["receipt"]["deliveries"][0]["wake"]["reasonCode"],
        crate::interaction_wake::LIMIT_MENU_WAKE_REASON
    );
    let second = invoke_orchestration(
        agy.state(),
        "msg-2",
        "interaction.message.open.exact-session",
        open_msg("msg-2", "Second waiting message", now_ms - 119_000),
    )
    .await;
    assert_eq!(
        second["receipt"]["deliveries"][0]["wake"]["reasonCode"],
        crate::interaction_wake::LIMIT_MENU_WAKE_REASON
    );
    assert!(
        agy.prompts.limit_menu_dismiss_requests().is_empty(),
        "Escape must never be attempted before the limit resets"
    );
    assert!(agy.prompts.requests().is_empty());

    // `agent_recovery.waits` exposes `limitMenus` for CLI (`dure send`) even without `attention_id`.
    let waits = agy.waits().await;
    assert_eq!(
        waits["limitMenus"],
        json!([{
            "agentId": agy.agent_id,
            "terminalEpoch": authority.terminal_epoch,
            "sinceUnixMs": opened_ms,
            "resetsAtMs": future_reset_ms,
        }])
    );

    // Work personal delivery helper sees the exact future reset timestamp.
    let selection = agy
        .state()
        .store
        .agent_runtime_selection(&agy.agent_id)
        .await
        .unwrap()
        .unwrap();
    let inspected = crate::query_hmux_with_lifecycle(
        &agy.state().hmux_identity,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
        &crate::HmuxStopFence {
            runner_principal: authority.runner_principal.clone(),
            runner_instance: authority.runner_instance.clone(),
            channel_epoch: authority.channel_epoch.clone(),
            host_instance_id: authority.host_instance_id.clone(),
            terminal_epoch: authority.terminal_epoch.clone(),
        },
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::limit_menu::waiting_reset_for_agent(
            agy.state(),
            &agy.agent_id,
            &selection,
            &inspected,
            now_ms,
        )
        .await,
        Some(future_reset_ms)
    );

    // After the limit resets, if the person typed into the menu recently, Host
    // refuses Escape and no wake is written.
    let passed_reset_s = now_s - 30;
    agy.read_usage(
        now_s - 60,
        &[("Gemini Models", "5h", 100.0, Some(passed_reset_s))],
    );
    agy.prompts
        .push_limit_menu_dismiss(WorkflowLimitMenuDismissOutcomeV1::Refused {
            person_active: true,
        });
    let mut attempted = HashMap::new();
    crate::interaction_wake::retry_queued_wakes(agy.state(), now_ms + 60_000, &mut attempted).await;
    assert_eq!(agy.prompts.limit_menu_dismiss_requests().len(), 1);
    assert!(
        agy.prompts.requests().is_empty(),
        "person activity in the limit menu must keep wakes queued"
    );

    // Once quiet, dismiss closes the menu and the waiting messages go in order.
    agy.prompts
        .push_limit_menu_dismiss(WorkflowLimitMenuDismissOutcomeV1::Closed);
    crate::interaction_wake::retry_queued_wakes(agy.state(), now_ms + 180_000, &mut attempted)
        .await;
    assert_eq!(agy.prompts.limit_menu_dismiss_requests().len(), 2);
    assert_eq!(agy.prompts.requests().len(), 1);
    let read_events = invoke_orchestration(
        agy.state(),
        "limit-menu-read-events",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["participant"],
            "deliveryCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"],
            "after": 0,
            "limit": 10,
        }),
    )
    .await;
    let ids: Vec<&str> = read_events["receipt"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["kind"]["interactionId"].as_str())
        .collect();
    assert_eq!(ids, vec!["msg-1", "msg-2"]);

    // Once the Host reports the menu closed, `HostPass` clears `limitMenus`.
    agy.show(resting(3));
    let mut sent = BTreeSet::new();
    agy.scan(&mut sent).await;
    assert!(agy.waits().await.get("limitMenus").is_none());
}

/// Post-reset native account recovery (`continue_after_reset`) closes
/// Antigravity's limit menu with bare Escape only after the reset and holds
/// `Owned` while a person is active in the menu (#5049).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn antigravity_recovery_dismisses_limit_menu_only_after_reset_and_respects_person_activity() {
    let mut agy = agy("gemini-neon").await;
    let now = now_ms().unwrap();
    let now_s = now / 1000;
    let opened_ms = (now - 30 * 60_000) as u64;
    let mut menu_error = error_without_a_reason("attention-limit-menu");
    menu_error["limit_menu_since_unix_ms"] = json!(opened_ms);
    agy.show(menu_error);
    agy.recover(false, true).await;

    let passed_reset_ms = now - 10 * 60_000;
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "g-terminal".into(),
        attention_id: "attention-limit-menu".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now - 30 * 60_000,
        turn_completed_count: Some(1),
        limit_resets_at_ms: Some(passed_reset_ms),
        source_credential_generation: None,
        go_on_window: None,
    };
    let Some(AgentRecoveryAttemptV1::Native(waiting)) = agy
        .state()
        .store
        .prepare_agent_recovery(
            &agy.agent_id,
            failure.observed_at_ms,
            Some((&failure).into()),
        )
        .await
        .unwrap()
    else {
        panic!("expected a native recovery attempt");
    };
    assert!(waiting.resume_at_ms.is_some_and(|at| at <= now));
    agy.read_usage(
        now_s - 60,
        &[("Gemini Models", "5h", 100.0, Some(passed_reset_ms / 1000))],
    );

    // Person active in the menu: dismiss refuses, continuation is NOT sent.
    agy.prompts
        .push_limit_menu_dismiss(WorkflowLimitMenuDismissOutcomeV1::Refused {
            person_active: true,
        });
    assert_eq!(agy.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    assert_eq!(agy.prompts.limit_menu_dismiss_requests().len(), 1);
    assert!(agy.prompts.requests().is_empty());

    // Person quiet: dismiss closes the menu, then continuation goes out.
    agy.prompts
        .push_limit_menu_dismiss(WorkflowLimitMenuDismissOutcomeV1::Closed);
    assert!(agy.advance().await.unwrap().owns());
    assert_eq!(agy.prompts.limit_menu_dismiss_requests().len(), 2);
    assert_eq!(agy.prompts.requests().len(), 1);
    assert_eq!(
        agy.prompts.requests()[0].handoff,
        "Your previous turn stopped at a usage limit, which has now reset; continue where you \
         left off."
    );
}

/// A passing-fault recovery retry (`ProviderError`) whose backoff expired must
/// never be treated as a usage-limit reset or press Escape on an open limit
/// menu (#5049).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn passing_fault_backoff_never_dismisses_antigravity_limit_menu() {
    let mut agy = agy("gemini-neon").await;
    let now = now_ms().unwrap();
    let opened_ms = (now - 10 * 60_000) as u64;
    let mut menu_error = error_without_a_reason("attention-fault");
    menu_error["limit_menu_since_unix_ms"] = json!(opened_ms);
    agy.show(menu_error);
    agy.recover(false, true).await;

    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "g-terminal".into(),
        attention_id: "attention-fault".into(),
        reason: AgentTurnFailureReasonV1::ProviderError,
        observed_at_ms: now - 10 * 60_000,
        turn_completed_count: Some(1),
        limit_resets_at_ms: None,
        source_credential_generation: None,
        go_on_window: None,
    };
    let Some(AgentRecoveryAttemptV1::Native(waiting)) = agy
        .state()
        .store
        .prepare_agent_recovery(
            &agy.agent_id,
            failure.observed_at_ms,
            Some(dure_app::AgentFailureObservationV1::Native(
                dure_app::AgentNativeFailureObservationV1 {
                    failure: &failure,
                    last_turn_finished_at_ms: None,
                    passes: true,
                },
            )),
        )
        .await
        .unwrap()
    else {
        panic!("expected a passing-fault native recovery attempt");
    };
    assert!(waiting.resume_at_ms.is_some_and(|at| at <= now));
    // With no usage reading proving a reset, passing-fault continuation must
    // never call `dismiss_limit_menu`.
    let _ = agy.advance().await;
    assert!(
        agy.prompts.limit_menu_dismiss_requests().is_empty(),
        "passing-fault backoff must never trigger limit-menu Escape"
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod limit_menu_reading_tests {
    use crate::limit_menu::{
        LimitMenuResetReading, MAX_FRESH_ROOM_AGE_MS, POST_OPEN_ROOM_GRACE_MS, evaluate_reading,
    };
    use crate::provider_login_observation::ProviderLoginObservationV1;
    use dure_provider_profile::login_usage::{GroupUsageWindowV1, LoginUsageV1, UsageWindowV1};

    fn agy_reading(
        captured_at_ms: i64,
        used_percent: f64,
        resets_at_ms: Option<i64>,
    ) -> ProviderLoginObservationV1 {
        ProviderLoginObservationV1 {
            usage: LoginUsageV1 {
                captured_at_ms: Some(captured_at_ms),
                quota_groups: vec!["Gemini Models".into()],
                group_windows: vec![GroupUsageWindowV1 {
                    group: "Gemini Models".into(),
                    window: "5h".into(),
                    usage: UsageWindowV1 {
                        used_percent,
                        resets_at_ms,
                        captured_at_ms,
                    },
                }],
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        }
    }

    #[test]
    fn active_limit_waits_and_past_reset_proves_reset() {
        let opened = 10_000_000;
        let reset = opened + 30 * 60_000;
        let reading = agy_reading(opened + 60_000, 100.0, Some(reset));

        assert_eq!(
            evaluate_reading(Some(&reading), Some("gemini-neon"), opened, None, reset - 1),
            LimitMenuResetReading::Waiting {
                resets_at_ms: reset
            }
        );
        assert_eq!(
            evaluate_reading(Some(&reading), Some("gemini-neon"), opened, None, reset),
            LimitMenuResetReading::Reset
        );
    }

    #[test]
    fn stale_pre_stop_snapshots_never_prove_reset() {
        let opened = 10_000_000;
        let pre_stop_room = agy_reading(opened - 5 * 60_000, 95.0, Some(opened + 60_000));
        assert_eq!(
            evaluate_reading(
                Some(&pre_stop_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + 10_000
            ),
            LimitMenuResetReading::Unknown
        );

        let lagging_room = agy_reading(opened + POST_OPEN_ROOM_GRACE_MS - 1, 95.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&lagging_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + POST_OPEN_ROOM_GRACE_MS
            ),
            LimitMenuResetReading::Unknown
        );

        let fresh_room = agy_reading(opened + POST_OPEN_ROOM_GRACE_MS, 0.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&fresh_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + POST_OPEN_ROOM_GRACE_MS + 1_000
            ),
            LimitMenuResetReading::Reset
        );

        let yesterday_full = agy_reading(opened - 60 * 60_000, 100.0, Some(opened - 1_000));
        assert_eq!(
            evaluate_reading(
                Some(&yesterday_full),
                Some("gemini-neon"),
                opened,
                None,
                opened + 5_000
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn full_window_without_reset_or_unknown_login_never_dismisses() {
        let opened = 10_000_000;
        let full_no_reset = agy_reading(opened + 1_000, 100.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&full_no_reset),
                Some("gemini-neon"),
                opened,
                Some(opened + 5_000),
                opened + 10_000
            ),
            LimitMenuResetReading::Unknown
        );
        let empty = ProviderLoginObservationV1::default();
        assert_eq!(
            evaluate_reading(
                Some(&empty),
                Some("gemini-neon"),
                opened,
                None,
                opened + 10 * 60_000
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn recorded_episode_reset_counts_when_no_newer_full_window_contradicts_it() {
        let opened = 10_000_000;
        let reset = opened + 20 * 60_000;
        assert_eq!(
            evaluate_reading(None, Some("gemini-neon"), opened, Some(reset), reset - 1),
            LimitMenuResetReading::Waiting {
                resets_at_ms: reset
            }
        );
        assert_eq!(
            evaluate_reading(None, Some("gemini-neon"), opened, Some(reset), reset),
            LimitMenuResetReading::Reset
        );
        assert_eq!(
            evaluate_reading(
                None,
                Some("gemini-neon"),
                opened,
                Some(opened - 1),
                opened + 5_000
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn stale_unknown_reset_sibling_and_old_room_snapshot_never_prove_reset() {
        let opened = 10_000_000;
        let mut aged_sibling = agy_reading(opened + 120_000, 30.0, Some(opened + 7 * 86_400_000));
        aged_sibling.usage.stale_unknown_groups = vec!["Gemini Models".into()];
        assert_eq!(
            evaluate_reading(
                Some(&aged_sibling),
                Some("gemini-neon"),
                opened,
                None,
                opened + 6 * 3_600_000
            ),
            LimitMenuResetReading::Unknown
        );

        let old_room = agy_reading(opened + 120_000, 20.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&old_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + 120_000 + MAX_FRESH_ROOM_AGE_MS + 1
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn reset_group_window_proves_reset_only_when_captured_after_menu_opened() {
        let opened = 10_000_000;
        let reset = opened + 30 * 60_000;
        let make = |captured_at_ms: i64| ProviderLoginObservationV1 {
            usage: LoginUsageV1 {
                captured_at_ms: Some(captured_at_ms),
                quota_groups: vec!["Gemini Models".into()],
                reset_group_windows: vec![GroupUsageWindowV1 {
                    group: "Gemini Models".into(),
                    window: "5h".into(),
                    usage: UsageWindowV1 {
                        used_percent: 100.0,
                        resets_at_ms: Some(reset),
                        captured_at_ms,
                    },
                }],
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        };

        let pre_open = make(opened - 5 * 60_000);
        assert_eq!(
            evaluate_reading(
                Some(&pre_open),
                Some("gemini-neon"),
                opened,
                None,
                reset + 1_000
            ),
            LimitMenuResetReading::Unknown
        );

        let post_open = make(opened + 60_000);
        assert_eq!(
            evaluate_reading(
                Some(&post_open),
                Some("gemini-neon"),
                opened,
                None,
                reset + 1_000
            ),
            LimitMenuResetReading::Reset
        );
    }
}
