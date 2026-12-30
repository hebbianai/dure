//! A Claude terminal Agent stopped at its account's limit shows Claude's own
//! dialog, which reaches its Host as any dialog does, with no typed failure
//! (#2662). Claude's limit message since its latest turn, and the account's
//! usage reading, say it is the limit. With recovery on, the owner moves the
//! Agent to another account; the dialog holds the terminal's keys, so
//! nothing is ever typed there, and with no account to move to the person
//! answers it.

use std::collections::{BTreeSet, HashMap};

use dure_app::{
    AgentNativeRecoveryRecordV1, AgentNativeTurnFailureV1, AgentRecoveryAttemptV1,
    AgentRecoveryStopV1, AgentRecoveryStore, AgentTurnFailureReasonV1, ProviderCredentialProfileV1,
    ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore,
};
use dure_phone_hub::row_state::LimitReached;
use serde_json::{Value, json};

use super::native_group_limit_tests::{NOBODY, stored_records, without_writes};
use super::*;
use crate::agent_recovery::{self, AgentRecoveryHoldV1};
use crate::host_pass::tests::{FakeHosts, resting};

pub(super) const CLAUDE: &str = "claude";

pub(super) struct Claude {
    pub(super) hosts: FakeHosts,
    pub(super) agent_id: AgentIdV1,
    pub(super) login: ProviderCredentialProfileV1,
    pub(super) prompts: FakePromptDeliverer,
    home: std::path::PathBuf,
    /// Account A's records of the Agent's conversation.
    pub(super) transcript: std::path::PathBuf,
}

/// A Claude terminal Agent `g` on its Dure account A, which ran its turns on
/// Fable, and whose usage the app reads into the application home.
pub(super) async fn claude() -> Claude {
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
    let folder = accounts.join("claude-account-a");
    let project = folder.join("projects/project");
    dure_private_files::create_private_folders(&folder).unwrap();
    fs::create_dir_all(&project).unwrap();
    let login = hosts
        .state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: CLAUDE.into(),
                reference_id: "account-a".into(),
                profile_directory_name: "claude-account-a".into(),
            },
        )
        .await
        .unwrap();
    let agent_id = hosts
        .add_on(
            "g",
            CLAUDE,
            AgentExecutionProfileV1::CredentialReference {
                reference_id: login.reference_id.clone(),
                credential_generation: Some(login.credential_generation.clone()),
            },
            None,
        )
        .await;
    let prompts = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    hosts.state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let transcript = project.join("g-conversation.jsonl");
    let claude = Claude {
        hosts,
        agent_id,
        login,
        prompts,
        home,
        transcript,
    };
    claude.record(&[reply()]);
    claude
}

/// The dialog `g`'s Host waits on, as episode `attention`: it knows only
/// that a dialog holds the keys.
fn dialog(attention: &str) -> Value {
    let mut state = resting(3);
    state["attention"] = "input_required".into();
    state["attention_id"] = attention.into();
    state["input_reason"] = "terminal_dialog".into();
    state
}

/// The turn the dialog stood over, as `g`'s Host reads it once the dialog
/// is closed: working, with nothing open, as no hook ended it.
fn working() -> Value {
    let mut state = resting(4);
    state["activity"] = "working".into();
    state
}

/// A turn Fable ran.
fn reply() -> Value {
    json!({"type": "assistant", "requestedModel": "claude-fable-5-2",
        "message": {"role": "assistant", "model": "claude-fable-5-2",
            "content": [{"type": "text", "text": "Done"}]}})
}

/// Claude's message that a turn ran out of the window it names.
fn limit_message(name: &str) -> Value {
    json!({"type": "assistant", "uuid": format!("limit-{name}"), "isApiErrorMessage": true,
        "error": "rate_limit", "isSidechain": false,
        "message": {"role": "assistant", "model": "<synthetic>",
            "content": [{"type": "text", "text": format!(
                "You've hit your {name} limit · resets Dec 28 at 4pm (Asia/Seoul)")}]}})
}

impl Claude {
    pub(super) fn state(&self) -> &ServiceState {
        &self.hosts.state
    }

    /// The Host of `g` shows `runtime`, to the pass and to an exact look.
    pub(super) fn show(&mut self, runtime: Value) {
        self.hosts.inspect("g", CLAUDE, &runtime);
        self.hosts.show("g", runtime);
    }

    /// Claude writes `records` to the conversation, after what it wrote.
    pub(super) fn record(&self, records: &[Value]) {
        use std::io::Write as _;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.transcript)
            .unwrap();
        for record in records {
            writeln!(file, "{record}").unwrap();
        }
    }

    /// The app read account A at `captured_ago_s` before now: each weekly
    /// window with the model it is for, if any, and its share used, all
    /// resetting at `resets_in_s` from now.
    fn read_usage_reset(
        &self,
        captured_ago_s: i64,
        resets_in_s: i64,
        windows: &[(Option<&str>, f64)],
    ) -> i64 {
        let now_s = now_ms().unwrap() / 1_000;
        let resets_s = now_s + resets_in_s;
        let windows = windows
            .iter()
            .map(|(model, used)| {
                let kind = if model.is_some() {
                    "modelWeekly"
                } else {
                    "weekly"
                };
                json!({"id": format!("{kind}-{model:?}"), "kind": kind, "model": model,
                    "usedPercent": used, "resetsAt": resets_s})
            })
            .collect::<Vec<_>>();
        fs::write(
            self.home.join("claude-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": [{"credentialId": "account-a",
                "capturedAt": now_s - captured_ago_s, "attemptedAt": now_s - captured_ago_s,
                "error": null, "windows": windows}]})
            .to_string(),
        )
        .unwrap();
        resets_s * 1_000
    }

    /// The app read account A at `captured_ago_s` before now: each weekly
    /// window with the model it is for, if any, and its share used, all
    /// resetting in an hour.
    fn read_usage(&self, captured_ago_s: i64, windows: &[(Option<&str>, f64)]) -> i64 {
        self.read_usage_reset(captured_ago_s, 3_600, windows)
    }

    /// Recovery for Claude over accounts A and B, from long before any limit.
    async fn recover(&self, enabled: bool, continue_after_reset: bool) {
        let expected_revision = self
            .state()
            .store
            .provider_recovery_policy(&ProviderIdV1::new(CLAUDE).unwrap())
            .await
            .unwrap()
            .map_or(0, |policy| policy.revision);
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
                    provider_id: ProviderIdV1::new(CLAUDE).unwrap(),
                    expected_revision,
                    idempotency_key: format!("claude-policy-{expected_revision}"),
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

    /// What `agent_recovery.waits` serves.
    pub(super) async fn waits(&self) -> Value {
        crate::provider_recovery_api::invoke(
            self.state(),
            "agent_recovery.waits",
            &json!({ "schemaVersion": 1 }),
        )
        .await
        .unwrap()
    }

    /// The limits the phone hub's rows read of this backend at `now_ms`.
    async fn rows_limits(&self, now_ms: i64) -> HashMap<String, LimitReached> {
        crate::phone_hub::recovery::recovery(self.state(), u64::try_from(now_ms).unwrap())
            .await
            .limits_reached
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

    pub(super) async fn advance(&self) -> Result<AgentRecoveryHoldV1, &'static str> {
        agent_recovery::advance(self.state(), &self.agent_id).await
    }

    pub(super) async fn attempts(&self) -> Vec<AgentNativeRecoveryRecordV1> {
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_typed_limit_waits_for_the_selected_models_full_week() {
    let mut claude = claude().await;
    claude.recover(false, true).await;
    let now = now_ms().unwrap() / 1000;
    let week = now + 22 * 3600;
    fs::write(
        claude.home.join("claude-usage-snapshots.json"),
        json!({"schemaVersion": 1, "snapshots": [{
            "credentialId": "account-a", "capturedAt": now - 60, "attemptedAt": now - 60,
            "windows": [
                {"id": "five_hour", "kind": "fiveHour", "usedPercent": 80, "resetsAt": now + 3600},
                {"id": "seven_day", "kind": "weekly", "usedPercent": 57, "resetsAt": week},
                {"id": "seven_day_fable", "kind": "modelWeekly", "model": "Fable", "usedPercent": 100, "resetsAt": week}
            ]
        }]})
        .to_string(),
    )
    .unwrap();
    let mut failure = crate::host_pass::tests::usage_limit("attention-3");
    failure["turn_failure"] = "rate_limit".into();
    claude.record(&[limit_message("Fable")]);
    claude.show(failure);
    let hold = claude.advance().await.unwrap();
    let AgentRecoveryHoldV1::WaitsUntil(resume) = hold else {
        panic!("expected a wait for Fable's reset: {hold:?}");
    };
    assert!(
        (week * 1000 + 60_000..=week * 1000 + 180_000).contains(&resume),
        "resumes at {resume}, Fable resets at {}",
        week * 1000
    );
}

/// Claude's limit dialog at a used-up Fable window is the limit: the owner
/// takes the dialog's episode to an attempt that moves the Agent and never
/// waits for the reset in that terminal, even where continuing after a reset
/// is on. With no account it can move to, the attempt ends and nothing is
/// typed into the dialog. The attempt is stored in the shape a typed limit
/// has, which an older backend reads.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn claudes_limit_dialog_moves_the_agent_and_is_never_typed_into() {
    let mut claude = claude().await;
    claude.recover(true, true).await;
    let resets_at_ms = claude.read_usage(60, &[(None, 30.0), (Some("Fable 5.1"), 100.0)]);
    claude.record(&[limit_message("Fable")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    let hold = claude.advance().await;
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert_eq!(attempt.native_failure.attention_id, "dialog-1");
    assert_eq!(
        attempt.native_failure.reason,
        AgentTurnFailureReasonV1::UsageLimit
    );
    assert_eq!(attempt.native_failure.limit_resets_at_ms, None);
    assert_eq!(attempt.native_failure.turn_completed_count, None);
    assert_eq!(attempt.resume_at_ms, None, "{hold:?}");
    // Account B has no login on this host, so nothing takes the Agent.
    assert_eq!(
        attempt.stopped,
        Some(AgentRecoveryStopV1::Exhausted),
        "{hold:?}"
    );
    assert!(claude.prompts.requests().is_empty());
    // Recovery left the Agent at its limit dialog, so `limitsReached` still
    // reports the episode for Work until it ends.
    assert_eq!(
        claude.waits().await["limitsReached"],
        json!([{"agentId": "g", "terminalEpoch": "g-terminal", "attentionId": "dialog-1",
            "models": "Fable 5.1", "resetsAtMs": resets_at_ms}])
    );
    let [stored] = stored_records(claude.state()).await.try_into().unwrap();
    let mut fields = stored["nativeFailure"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    fields.sort();
    assert_eq!(
        fields,
        ["attentionId", "observedAtMs", "reason", "terminalEpoch"],
        "{stored}"
    );
    // The episode is the attempt's: the pass does not wake the owner again.
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
}

/// A dialog that follows no limit message of Claude's, or one a turn ran
/// since, is not the limit, whatever the reading says. Claude writes its
/// message apart from the dialog, so each pass has the owner look again,
/// until a look 10 s after the first one still finds none: then it stays so
/// for its episode. The next dialog after Claude's message is the limit.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_a_dialog_after_claudes_limit_message_is_the_limit() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude.read_usage(60, &[(None, 100.0)]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    for _ in 0..2 {
        assert_eq!(claude.scan(&mut sent).await, ["g"]);
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert!(claude.attempts().await.is_empty());
    }
    claude
        .state()
        .native_limits
        .look_earlier(&claude.agent_id, 10_000);
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    // Decided for good: neither a pass nor a look of the owner reads it again,
    // also after a newer reading.
    claude.read_usage(1, &[(None, 100.0)]);
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    claude.hosts.inspections();
    assert_eq!(
        without_writes(claude.state(), claude.advance()).await,
        Ok(AgentRecoveryHoldV1::Released)
    );
    assert_eq!(claude.hosts.inspections(), 0);
    // A limit message a turn ran after is over too.
    claude.record(&[limit_message("weekly"), reply()]);
    claude.show(dialog("dialog-2"));
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    claude
        .state()
        .native_limits
        .look_earlier(&claude.agent_id, 10_000);
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    assert!(claude.attempts().await.is_empty());
    // Claude's message, then its dialog: the limit, over every model.
    claude.record(&[limit_message("weekly")]);
    claude.show(dialog("dialog-3"));
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    claude.advance().await.ok();
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert_eq!(attempt.native_failure.attention_id, "dialog-3");
}

/// Claude may show its dialog before its message is in the records, or the
/// records may not be readable at the first look: the owner looks again on
/// the next pass, and the Agent moves once the message is there.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_limit_message_written_after_the_dialog_still_moves_the_agent() {
    for unreadable in [false, true] {
        let mut claude = claude().await;
        claude.recover(true, false).await;
        claude.read_usage(60, &[(None, 30.0), (Some("Fable 5.1"), 100.0)]);
        let hidden = claude.transcript.with_extension("hidden");
        if unreadable {
            fs::rename(&claude.transcript, &hidden).unwrap();
        }
        claude.show(dialog("dialog-1"));
        let mut sent = BTreeSet::new();
        assert_eq!(claude.scan(&mut sent).await, ["g"]);
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert!(claude.attempts().await.is_empty(), "{unreadable}");
        if unreadable {
            fs::rename(&hidden, &claude.transcript).unwrap();
        }
        claude.record(&[limit_message("Fable")]);
        assert_eq!(claude.scan(&mut sent).await, ["g"]);
        claude.advance().await.ok();
        let [attempt] = claude.attempts().await.try_into().unwrap();
        assert_eq!(
            attempt.native_failure.attention_id, "dialog-1",
            "{unreadable}"
        );
        assert_eq!(
            attempt.stopped,
            Some(AgentRecoveryStopV1::Exhausted),
            "{unreadable}"
        );
        assert_eq!(claude.scan(&mut sent).await, NOBODY);
    }
}

/// A reading that finds the window of the model the conversation runs with
/// room says nothing yet, even where another model's is used up: the dialog
/// waits for a newer reading, which decides it. Claude's readings come from
/// more than one file, so each pass asks the owner, which answers from the
/// reading alone, without a look at the Host or a write, until one is newer.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_limit_dialog_waits_for_a_reading_that_finds_its_model_used_up() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude.read_usage(
        900,
        &[
            (None, 30.0),
            (Some("Fable 5.1"), 80.0),
            (Some("Opus 5.6"), 100.0),
        ],
    );
    claude.record(&[limit_message("Fable")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert!(claude.attempts().await.is_empty());
    claude.hosts.inspections();
    for _ in 0..2 {
        assert_eq!(claude.scan(&mut sent).await, ["g"]);
        assert_eq!(
            without_writes(claude.state(), claude.advance()).await,
            Ok(AgentRecoveryHoldV1::Released)
        );
        assert_eq!(claude.hosts.inspections(), 0);
    }
    claude.read_usage(1, &[(None, 30.0), (Some("Fable 5.1"), 100.0)]);
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    claude.advance().await.ok();
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert_eq!(attempt.native_failure.attention_id, "dialog-1");
}

/// With recovery off (either no policy or disabled), Claude's limit dialog is
/// still read and listed in `agent_recovery.waits`'s `limitsReached` until
/// the episode ends or a newer reading clears it (#4592). Nothing moves the
/// Agent or types into the dialog, and turning recovery on while it stands
/// picks it up immediately.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn with_recovery_off_a_limit_dialog_is_listed_until_its_episode_ends() {
    for disabled_policy in [false, true] {
        let mut claude = claude().await;
        if disabled_policy {
            claude.recover(false, false).await;
        }
        let resets_at_ms = claude.read_usage(60, &[(None, 30.0), (Some("Fable 5.1"), 100.0)]);
        claude.record(&[limit_message("Fable")]);
        claude.show(dialog("dialog-1"));
        let mut sent = BTreeSet::new();
        assert_eq!(claude.scan(&mut sent).await, ["g"], "{disabled_policy}");
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert!(claude.attempts().await.is_empty());
        assert!(claude.prompts.requests().is_empty());
        let waits = claude.waits().await;
        assert_eq!(
            waits["limitsReached"],
            json!([{"agentId": "g", "terminalEpoch": "g-terminal", "attentionId": "dialog-1",
                "models": "Fable 5.1", "resetsAtMs": resets_at_ms}]),
            "{disabled_policy}"
        );
        assert_eq!(waits["waits"], json!([]));
        // The phone's rows read the same episode and reset (#4708).
        assert_eq!(
            claude.rows_limits(0).await,
            [(
                "g".to_owned(),
                LimitReached {
                    terminal_epoch: "g-terminal".into(),
                    attention_id: "dialog-1".into(),
                    resets_at_ms: u64::try_from(resets_at_ms).unwrap(),
                }
            )]
            .into()
        );
        assert_eq!(
            claude.rows_limits(resets_at_ms).await,
            HashMap::new(),
            "a reset that passed"
        );
        // The same reading costs no Host look or store write.
        claude.hosts.inspections();
        assert_eq!(
            without_writes(claude.state(), claude.advance()).await,
            Ok(AgentRecoveryHoldV1::Released)
        );
        assert_eq!(claude.hosts.inspections(), 0);
        // A newer reading updates the reset.
        let later_ms =
            claude.read_usage_reset(1, 7_200, &[(None, 30.0), (Some("Fable 5.1"), 100.0)]);
        assert_eq!(claude.scan(&mut sent).await, ["g"]);
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert_eq!(
            claude.waits().await["limitsReached"][0]["resetsAtMs"],
            json!(later_ms)
        );
        // Once the episode ends, the fact ends too.
        claude.show(resting(5));
        assert_eq!(claude.scan(&mut sent).await, NOBODY);
        assert_eq!(claude.waits().await["limitsReached"], json!([]));
        assert_eq!(claude.rows_limits(0).await, HashMap::new());
    }
    // Turning recovery on while the dialog is still listed lets recovery pick
    // up the open dialog without waiting for another usage reading.
    let mut claude = claude().await;
    claude.recover(false, false).await;
    claude.read_usage(60, &[(None, 100.0)]);
    claude.record(&[limit_message("weekly")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(
        claude.waits().await["limitsReached"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    claude.recover(true, false).await;
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(
        claude.advance().await,
        Err("agent_recovery_accounts_exhausted")
    );
    assert_eq!(claude.attempts().await.len(), 1);
}

/// With recovery on for Claude, an agent pinned to its account is not moved
/// (its attempt stops `Exhausted` with `pinned: true`), and its open limit
/// dialog stays listed in `limitsReached` until the episode ends.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_pinned_claude_agent_at_its_limit_dialog_is_listed_in_limits_reached() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude
        .state()
        .store
        .put_agent_recovery_pin(&claude.agent_id, true, 100)
        .await
        .unwrap();
    let resets_at_ms = claude.read_usage(60, &[(None, 100.0)]);
    claude.record(&[limit_message("weekly")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(
        claude.advance().await,
        Err("agent_recovery_accounts_exhausted")
    );
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert!(attempt.pinned);
    assert_eq!(attempt.stopped, Some(AgentRecoveryStopV1::Exhausted));
    assert!(claude.prompts.requests().is_empty());
    assert_eq!(
        claude.waits().await["limitsReached"],
        json!([{"agentId": "g", "terminalEpoch": "g-terminal", "attentionId": "dialog-1",
            "resetsAtMs": resets_at_ms}])
    );
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    claude.show(resting(5));
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    assert_eq!(claude.waits().await["limitsReached"], json!([]));
}

/// The person closed Claude's limit dialog, and the turn it stood over reads
/// as working, with no attention: no hook ended it. While Claude's limit
/// message is still the conversation's latest word, the turn is stopped at
/// the limit, and once a reading finds its model used up the owner moves the
/// Agent, never typing there. The episode stays the dialog's: the attempt
/// keeps its attention, in the shape a typed limit has.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_turn_a_closed_limit_dialog_stood_over_moves_the_agent() {
    let mut claude = claude().await;
    claude.recover(true, true).await;
    claude.read_usage(900, &[(None, 30.0), (Some("Fable 5.1"), 80.0)]);
    claude.record(&[limit_message("Fable")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    claude.show(working());
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert!(claude.attempts().await.is_empty());
    claude.read_usage(1, &[(None, 30.0), (Some("Fable 5.1"), 100.0)]);
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    let hold = claude.advance().await;
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert_eq!(attempt.native_failure.attention_id, "dialog-1");
    assert_eq!(attempt.native_failure.limit_resets_at_ms, None);
    assert_eq!(attempt.resume_at_ms, None, "{hold:?}");
    // It may start while the message stands: account B has no login on
    // this host, so nothing takes the Agent.
    assert_eq!(
        attempt.stopped,
        Some(AgentRecoveryStopV1::Exhausted),
        "{hold:?}"
    );
    assert!(claude.prompts.requests().is_empty());
    let [stored] = stored_records(claude.state()).await.try_into().unwrap();
    let mut fields = stored["nativeFailure"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    fields.sort();
    assert_eq!(
        fields,
        ["attentionId", "observedAtMs", "reason", "terminalEpoch"],
        "{stored}"
    );
}

/// A turn that reads as working is a limit stop only where the pass saw a
/// dialog over that very turn: any other working turn is not read at all,
/// whatever its records and the reading say. Once the person writes to the
/// conversation, the message no longer stands.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_the_turn_a_dialog_stood_over_is_read_as_working_at_the_limit() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude.read_usage(60, &[(None, 100.0)]);
    claude.record(&[limit_message("weekly")]);
    claude.show(working());
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert!(claude.attempts().await.is_empty());
    // A dialog over the turn, closed after the person wrote: Claude's
    // message is no longer the latest word.
    claude.read_usage(60, &[(None, 30.0)]);
    claude.show(dialog("dialog-1"));
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    claude.record(&[json!({"type": "user", "message": {"content": "go on"}})]);
    claude.read_usage(1, &[(None, 100.0)]);
    claude.show(working());
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert!(claude.attempts().await.is_empty());
    // The turn completed: the next one is not the dialog's.
    let mut next = working();
    next["turn_completed_count"] = "2".into();
    claude.show(next);
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
}

/// A limit stop with no account to move to is one attempt, which the person
/// hears of once, whether its dialog is open or closed: the turn the dialog
/// stood over is the dialog's episode.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_limit_stop_with_nowhere_to_go_stays_one_attempt_once_its_dialog_closes() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude.read_usage(60, &[(None, 100.0)]);
    claude.record(&[limit_message("weekly")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    let exhausted = Err("agent_recovery_accounts_exhausted");
    assert_eq!(claude.advance().await, exhausted);
    let [first] = claude.attempts().await.try_into().unwrap();
    assert_eq!(first.stopped, Some(AgentRecoveryStopV1::Exhausted));
    // The same stop finds that attempt, which only answers how it ended.
    claude.show(working());
    claude.scan(&mut sent).await;
    assert_eq!(claude.advance().await, exhausted);
    assert_eq!(claude.attempts().await, [first]);
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    assert!(claude.prompts.requests().is_empty());
}

/// A provider whose turn holds only prompts it scheduled for later rests,
/// as an attempt reads it, so the turn a dialog stood over is no limit stop
/// once only those are left.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_scheduled_prompts_after_a_dialog_are_not_read_as_its_turn() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude.read_usage(60, &[(None, 30.0)]);
    claude.record(&[limit_message("weekly")]);
    claude.show(dialog("dialog-1"));
    let mut sent = BTreeSet::new();
    assert_eq!(claude.scan(&mut sent).await, ["g"]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    claude.read_usage(1, &[(None, 100.0)]);
    let mut scheduled = working();
    scheduled["background_work"] = true.into();
    scheduled["scheduled_only"] = true.into();
    claude.show(scheduled);
    assert_eq!(claude.scan(&mut sent).await, NOBODY);
    assert!(claude.attempts().await.is_empty());
}

/// An attempt held at Claude's limit, as one left before its switch was
/// stored is, starts where the Host can't show the limit only while Claude
/// stands at it: its limit message is the conversation's latest word, and
/// the reading keeps the model waiting, as the switch's admission reads it.
/// Otherwise it stays held, without a switch admission would refuse.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_held_limit_attempt_starts_only_while_claude_stands_at_its_limit() {
    let mut claude = claude().await;
    claude.recover(true, false).await;
    claude.read_usage(60, &[(None, 30.0)]);
    claude.record(&[limit_message("weekly")]);
    claude.show(working());
    let now = now_ms().unwrap();
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "g-terminal".into(),
        attention_id: "dialog-1".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now,
        turn_completed_count: None,
        limit_resets_at_ms: None,
        source_credential_generation: None,
        go_on_window: None,
    };
    claude
        .state()
        .store
        .prepare_agent_recovery(&claude.agent_id, now, Some((&failure).into()))
        .await
        .unwrap()
        .unwrap();
    let held = |attempts: Vec<AgentNativeRecoveryRecordV1>| {
        let [attempt] = attempts.try_into().unwrap();
        attempt.stopped.is_none()
    };
    // The reading has room.
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    assert!(held(claude.attempts().await));
    // The person wrote: the message no longer stands.
    claude.record(&[json!({"type": "user", "message": {"content": "go on"}})]);
    claude.read_usage(1, &[(None, 100.0)]);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    assert!(held(claude.attempts().await));
    // Claude answered with its limit message again: it starts, and account
    // B has no login on this host.
    claude.record(&[limit_message("weekly")]);
    assert_eq!(
        claude.advance().await,
        Err("agent_recovery_accounts_exhausted")
    );
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert_eq!(attempt.stopped, Some(AgentRecoveryStopV1::Exhausted));
    assert!(claude.prompts.requests().is_empty());
}
