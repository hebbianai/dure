//! A terminal Agent whose turn a passing fault cut off goes on by
//! itself in the same terminal (#4529): after a short wait, only while the
//! provider answers, a few times in a row, and never over a person.

use dure_app::{AgentNativeRecoveryContinuationV1, AgentRecoveryStopV1, AgentRecoveryStore};
use serde_json::{Value, json};

use super::native_limit_dialog_tests::{CLAUDE, Claude, claude};
use super::*;
use crate::agent_recovery::AgentRecoveryHoldV1;
use crate::agent_recovery::passing_fault::{FaultCallV1, PROVIDER, calls_person, is_repaired};
use crate::host_pass::tests::resting;

const MINUTE_MS: i64 = 60_000;

/// What Claude writes where an API error ended its turn `ago_ms` ago.
fn api_error(error: &str, status: Option<u16>, ago_ms: i64) -> Value {
    let at = chrono::DateTime::from_timestamp_millis(now_ms().unwrap() - ago_ms).unwrap();
    json!({"type": "assistant", "uuid": "error-1", "timestamp": at.to_rfc3339(),
        "isApiErrorMessage": true, "error": error, "apiErrorStatus": status,
        "isSidechain": false, "message": {"role": "assistant", "model": "<synthetic>",
            "content": [{"type": "text", "text": "API Error: Connection lost mid-response. \
                The response above may be incomplete."}]}})
}

/// The Host of a turn that settled on a provider error, as `attention`.
fn provider_error(attention: &str) -> Value {
    let mut state = resting(3);
    state["attention"] = "error".into();
    state["attention_id"] = attention.into();
    state["turn_failure"] = "provider_error".into();
    state
}

/// The computer is on a network over which nothing reaches the provider.
pub(super) fn network_is_gone() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    PROVIDER.set(Some(format!("http://{}", listener.local_addr().unwrap())));
}

/// The computer is on a new network, over which the provider answers at an
/// address of its own, though only with a refusal, since nobody logs in.
pub(super) async fn new_network() -> tokio::net::TcpListener {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    PROVIDER.set(Some(format!("http://{}", listener.local_addr().unwrap())));
    listener
}

pub(super) async fn answer_each(listener: tokio::net::TcpListener) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]).to_lowercase();
        assert!(!request.contains("authorization"), "{request}");
        stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    }
}

/// A Claude Agent with no recovery policy whose connection was just lost.
async fn cut_off() -> Claude {
    tokio::spawn(answer_each(new_network().await));
    let mut claude = claude().await;
    claude.prompts = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed; 6]);
    claude.hosts.state.workflow_prompt_deliverer = Arc::new(claude.prompts.clone());
    claude.record(&[api_error("server_error", None, 1_000)]);
    claude.show(provider_error("cut-1"));
    claude
}

/// The Agent's error as `agent_recovery.waits` lists one that is over.
fn over(claude: &Claude, attention: &str, outcome: &str) -> Value {
    json!({"agentId": claude.agent_id, "terminalEpoch": "g-terminal",
        "attentionId": attention, "outcome": outcome})
}

impl Claude {
    /// Whether the error `attention`, seen for `age_ms`, calls the person's phone.
    async fn calls(&self, attention: &str, age_ms: u64) -> FaultCallV1 {
        self.calls_after(attention, age_ms, 0).await
    }

    /// The same, asked `later_ms` from now.
    async fn calls_after(&self, attention: &str, age_ms: u64, later_ms: i64) -> FaultCallV1 {
        calls_person(
            self.state(),
            &self.agent_id,
            "g-terminal",
            attention,
            age_ms,
            now_ms().unwrap() + later_ms,
        )
        .await
        .unwrap()
    }

    /// The wait of the Agent's open attempts is over.
    async fn wait_is_over(&self) {
        self.wait_was_over(1).await;
    }

    /// The wait of the Agent's open attempts was over `ago_ms` ago.
    async fn wait_was_over(&self, ago_ms: i64) {
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(self.state().store.database_path()),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE agent_recoveries \
             SET record_json = json_set(record_json, '$.resumeAtMs', ?1) \
             WHERE json_extract(record_json, '$.continuation.state') = 'not_started'",
        )
        .bind(now_ms().unwrap() - ago_ms)
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
    }

    /// What the hub's rows read of recovery now, for this Agent: when it goes
    /// on, why it was cut off while it waits, and whether it was just told to.
    async fn on_a_row(&self) -> (Option<u64>, Option<Option<String>>, Option<bool>) {
        let now = u64::try_from(now_ms().unwrap()).unwrap();
        let read = crate::phone_hub::recovery::recovery(self.state(), now).await;
        let over = read.faults_over.expect("recovery was read");
        let id = self.agent_id.as_str();
        assert_eq!(read.continues_at_ms.get(id), None, "no usage limit");
        let wait = read.fault_waits.get(id);
        (
            wait.and_then(|wait| wait.continues_at_ms),
            wait.map(|wait| wait.fault.cause.clone()),
            over.get(id).map(|over| over.went_on),
        )
    }

    /// The person presses "Go on now" (`go_on`) or "Leave it stopped" on what
    /// `listed` shows; whether that still applied.
    async fn settle(&self, listed: &Value, go_on: bool) -> bool {
        let fault = &listed["faults"][0];
        let body = json!({"schemaVersion": 1, "agentId": fault["agentId"],
            "attemptId": fault["attemptId"], "goOn": go_on});
        let answer = crate::provider_recovery_api::invoke(
            self.state(),
            "agent_recovery.fault.settle",
            &body,
        );
        answer.await.unwrap()["settled"].as_bool().unwrap()
    }

    /// Whether the agent that started this one hears nothing of its error,
    /// first seen `ago_ms` ago.
    async fn is_no_news(&self, ago_ms: i64) -> bool {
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
        let now = now_ms().unwrap();
        is_repaired(self.state(), &self.agent_id, &host, now - ago_ms, now)
            .await
            .unwrap()
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_cut_off_turn_goes_on_once_after_a_short_wait() {
    let claude = cut_off().await;
    let before = now_ms().unwrap();
    let Ok(AgentRecoveryHoldV1::WaitsUntil(at)) = claude.advance().await else {
        panic!("the attempt waits");
    };
    let after = now_ms().unwrap();
    assert!((before + 15_000..=after + 25_000).contains(&at));
    // Another look, as after a restart of the backend, keeps the same wait.
    assert_eq!(
        claude.advance().await,
        Ok(AgentRecoveryHoldV1::WaitsUntil(at))
    );
    assert!(claude.prompts.requests().is_empty());
    assert!(claude.is_no_news(MINUTE_MS).await);
    // A client shows when it goes on, and why it was cut off.
    let listed = claude.waits().await;
    assert_eq!(listed["waits"][0]["resumeAtMs"], at);
    assert_eq!(
        listed["faults"],
        json!([{"agentId": claude.agent_id, "attemptId": listed["waits"][0]["attemptId"],
            "cause": "connection_lost", "unreached": false}])
    );
    let lost = Some(Some("connection_lost".to_owned()));
    assert_eq!(
        claude.on_a_row().await,
        (u64::try_from(at).ok(), lost.clone(), None)
    );

    claude.wait_is_over().await;
    // A row never carries a time that has passed.
    assert_eq!(claude.on_a_row().await, (None, lost, None));
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    let typed = claude.prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session.terminal_epoch, "g-terminal");
    assert_eq!(
        typed[0].handoff,
        "Your last answer was cut off by a lost connection or a fault at the provider. Continue \
         where you left off; before you run a command again that you had started, check what it \
         has done."
    );
    // The Host still shows the error until the prompt starts its turn, which
    // is no news for a minute.
    let lists = claude.waits().await;
    assert_eq!(lists["waits"], json!([]));
    assert_eq!(lists["faults"], json!([]));
    assert_eq!(
        lists["faultsOver"],
        json!([over(&claude, "cut-1", "went_on")])
    );
    assert_eq!(claude.on_a_row().await, (None, None, Some(true)));
    assert_eq!(
        claude.calls_after("cut-1", 90_000, 0).await,
        FaultCallV1::NotYet
    );
    assert_eq!(
        claude.calls_after("cut-1", 90_000, 61_000).await,
        FaultCallV1::Now
    );
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(claude.prompts.requests().len(), 1);
}

/// A busy computer: the Host answers too late just when recovery looks.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_host_that_answers_too_late_ends_no_wait_and_one_that_is_gone_does() {
    let mut claude = cut_off().await;
    // The Host pass reports an error once, so a first look looks again.
    claude.hosts.inspect_unanswered("g", "unprobed");
    let hold = claude.advance().await;
    assert!(
        matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(_))),
        "{hold:?}"
    );
    assert!(claude.attempts().await.is_empty());

    claude.show(provider_error("cut-1"));
    let Ok(AgentRecoveryHoldV1::WaitsUntil(at)) = claude.advance().await else {
        panic!("the attempt waits");
    };
    let late = Err("agent_recovery_host_unavailable");
    claude.hosts.inspect_unanswered("g", "unprobed");
    assert_eq!(claude.advance().await, late);
    let listed = claude.waits().await;
    assert_eq!(listed["waits"][0]["resumeAtMs"], at);
    claude.wait_is_over().await;
    assert_eq!(claude.advance().await, late);
    assert!(claude.prompts.requests().is_empty());

    claude.show(provider_error("cut-1"));
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    assert_eq!(claude.prompts.requests().len(), 1);

    claude.show(provider_error("cut-2"));
    let hold = claude.advance().await;
    assert!(
        matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(_))),
        "{hold:?}"
    );
    claude.hosts.inspect_unanswered("g", "stale_transport");
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    assert_eq!(
        claude.attempts().await.last().unwrap().stopped,
        Some(AgentRecoveryStopV1::Superseded)
    );
}

/// A laptop moved to another network: the answers of all its agents were cut,
/// and none goes on before the new network reached the provider once.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn after_a_change_of_network_every_agent_goes_on_once_the_provider_answers() {
    let mut claude = cut_off().await;
    let names = ["g", "h", "i"];
    for name in &names[1..] {
        claude
            .hosts
            .add_on(
                name,
                CLAUDE,
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: claude.login.reference_id.clone(),
                    credential_generation: Some(claude.login.credential_generation.clone()),
                },
                None,
            )
            .await;
        fs::copy(
            &claude.transcript,
            claude
                .transcript
                .with_file_name(format!("{name}-conversation.jsonl")),
        )
        .unwrap();
        claude.hosts.inspect(name, CLAUDE, &provider_error("cut-1"));
        claude.hosts.show(name, provider_error("cut-1"));
    }
    let agents = names.map(|name| AgentIdV1::new(name).unwrap());
    for agent_id in &agents {
        let hold = crate::agent_recovery::advance(claude.state(), agent_id).await;
        assert!(
            matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(_))),
            "{hold:?}"
        );
    }
    claude.wait_is_over().await;

    network_is_gone();
    for agent_id in &agents {
        let now = now_ms().unwrap();
        let hold = crate::agent_recovery::advance(claude.state(), agent_id).await;
        assert!(
            matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(at)) if at >= now + 15_000),
            "{hold:?}"
        );
    }
    assert!(claude.prompts.requests().is_empty());
    assert!(claude.is_no_news(MINUTE_MS).await);
    // A provider out of reach for long is news, though the agents still wait.
    // A computer that slept meanwhile held the error back only briefly.
    claude.wait_was_over(61 * MINUTE_MS).await;
    assert!(claude.is_no_news(MINUTE_MS).await);
    assert!(!claude.is_no_news(61 * MINUTE_MS).await);

    tokio::spawn(answer_each(new_network().await));
    for agent_id in &agents {
        assert_eq!(
            crate::agent_recovery::advance(claude.state(), agent_id).await,
            Ok(AgentRecoveryHoldV1::Owned)
        );
    }
    let told = claude
        .prompts
        .requests()
        .iter()
        .map(|request| request.session.session_id.clone())
        .collect::<Vec<_>>();
    assert_eq!(told, ["g-session", "h-session", "i-session"]);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn after_five_tries_in_a_row_the_agent_stays_stopped_and_that_is_news() {
    let mut claude = cut_off().await;
    let mut waits = Vec::new();
    for attempt in 1..=5 {
        claude.show(provider_error(&format!("cut-{attempt}")));
        let now = now_ms().unwrap();
        let Ok(AgentRecoveryHoldV1::WaitsUntil(at)) = claude.advance().await else {
            panic!("try {attempt} waits");
        };
        waits.push((at - now) / 1_000);
        claude.wait_is_over().await;
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
        assert_eq!(claude.prompts.requests().len(), attempt);
    }
    for (waited, least) in waits.iter().zip([15, 60, 300, 900, 1_800]) {
        assert!((least..=least + 11).contains(waited), "{waits:?}");
    }
    claude.show(provider_error("cut-6"));
    assert!(claude.is_no_news(0).await);
    assert!(claude.advance().await.is_err());
    assert_eq!(
        claude.attempts().await.last().unwrap().stopped,
        Some(AgentRecoveryStopV1::Exhausted)
    );
    assert!(!claude.is_no_news(0).await);
    assert_eq!(claude.prompts.requests().len(), 5);
    // The screens hear it from the attempt, also after a restart.
    assert_eq!(
        claude.waits().await["faultsOver"],
        json!([over(&claude, "cut-6", "lasts")])
    );
    assert_eq!(claude.calls("cut-6", 0).await, FaultCallV1::Now);

    // Once a turn completed, the next fault is a first one again.
    let mut later = provider_error("cut-7");
    later["turn_completed_count"] = "2".into();
    claude.show(later);
    let now = now_ms().unwrap();
    assert!(
        matches!(claude.advance().await, Ok(AgentRecoveryHoldV1::WaitsUntil(at))
            if at <= now + MINUTE_MS)
    );
}

/// The Host counts no turn while a cron job is scheduled; Claude's records
/// say that one finished after the try, so the next fault is a first one.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_turn_that_finished_after_a_try_ends_the_row() {
    let mut claude = cut_off().await;
    claude.advance().await.unwrap();
    claude.wait_is_over().await;
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    let at = chrono::DateTime::from_timestamp_millis(now_ms().unwrap() + 1).unwrap();
    claude.record(&[
        json!({"type": "assistant", "timestamp": at.to_rfc3339_opts(
            chrono::SecondsFormat::Millis, true), "message": {
            "role": "assistant", "model": "claude-fable-5-2", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "Done"}]}}),
        api_error("server_error", None, 0),
    ]);
    claude.show(provider_error("cut-2"));
    let now = now_ms().unwrap();
    let hold = claude.advance().await;
    assert!(
        matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(at)) if at <= now + 40_000),
        "{hold:?}"
    );
}

/// The Host calls each of these a provider error too.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_error_that_does_not_pass_or_is_old_is_left_to_a_person() {
    for record in [
        api_error("invalid_request", Some(400), 1_000),
        api_error("unknown", None, 1_000),
        api_error("server_error", None, 61 * MINUTE_MS),
    ] {
        let claude = cut_off().await;
        claude.record(std::slice::from_ref(&record));
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
        assert!(claude.attempts().await.is_empty(), "{record}");
        assert!(claude.is_no_news(0).await);
        assert!(!claude.is_no_news(MINUTE_MS).await, "{record}");
        // The screens need not hold it back any longer.
        assert_eq!(
            claude.waits().await["faultsOver"],
            json!([over(&claude, "cut-1", "lasts")])
        );
        assert_eq!(claude.calls("cut-1", 0).await, FaultCallV1::Now);
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn nothing_is_typed_over_a_person() {
    // Text waits at the prompt.
    let claude = cut_off().await;
    claude.advance().await.unwrap();
    claude.wait_is_over().await;
    let shown = claude
        .state()
        .store
        .database_path()
        .parent()
        .unwrap()
        .join("show-g-session");
    let mut host: Value = serde_json::from_slice(&fs::read(&shown).unwrap()).unwrap();
    host["controllerInputPending"] = true.into();
    fs::write(&shown, host.to_string()).unwrap();
    claude.advance().await.unwrap();
    assert!(claude.prompts.requests().is_empty());

    // Their own message made the agent go on, and its turn completed.
    let mut claude = cut_off().await;
    claude.advance().await.unwrap();
    claude.wait_is_over().await;
    let mut working = resting(4);
    working["activity"] = "working".into();
    claude.show(working);
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    claude.record(&[json!({"type": "user", "message": {"content": "go on"}})]);
    claude.show(resting(5));
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
    let [attempt] = claude.attempts().await.try_into().unwrap();
    assert_eq!(attempt.provider_id.as_str(), CLAUDE);
    assert_eq!(attempt.stopped, Some(AgentRecoveryStopV1::Superseded));
    assert_eq!(
        attempt.continuation,
        AgentNativeRecoveryContinuationV1::NotStarted
    );
    assert!(claude.prompts.requests().is_empty());
}

/// "Go on now" ends the wait, though not the look whether the provider answers.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_person_makes_it_go_on_before_its_time() {
    let claude = cut_off().await;
    claude.advance().await.unwrap();
    let listed = claude.waits().await;

    network_is_gone();
    assert!(claude.settle(&listed, true).await);
    let hold = claude.advance().await;
    assert!(
        matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(_))),
        "{hold:?}"
    );
    assert!(claude.prompts.requests().is_empty());
    assert_eq!(claude.waits().await["faults"][0]["unreached"], true);
    // Its next look at the provider is no time it goes on at.
    assert_eq!(claude.on_a_row().await.0, None);

    tokio::spawn(answer_each(new_network().await));
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    assert_eq!(claude.prompts.requests().len(), 1);
    // It went on: a press on a list read before changes nothing.
    assert!(!claude.settle(&listed, true).await);
    assert!(!claude.settle(&listed, false).await);
    assert_eq!(claude.waits().await["faults"], json!([]));
}

/// A phone's press counts as the desktop's does (#4529): only for the attempt
/// that waits, only while the phone is paired, and once.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_settles_only_the_attempt_that_waits() {
    use dure_hub_protocol::fault_choice::{FaultChoiceOutcome, HubFaultChoiceResult};
    use dure_hub_protocol::hello::HubRequest;
    use dure_phone_hub::fault_choice::FaultChoices as _;

    let claude = cut_off().await;
    claude.advance().await.unwrap();
    let Claude {
        hosts,
        prompts,
        agent_id,
        ..
    } = claude;
    let (state, phone) = super::phone_hub_chat_tests::hosted(hosts.state).await;
    let waits = async || state.store.agent_recovery_waits().await.unwrap();
    let before = waits().await;
    let attempt_id = before[0].attempt_id.clone();
    // The agent's row names that attempt, and once it is over none.
    let named = async || {
        let choices = crate::phone_hub::fault_choices::of(&state);
        let named = tokio::task::spawn_blocking(move || {
            choices.waiting(dure_phone_hub::fault_choice::WAITING_BUDGET)
        });
        named.await.unwrap()
    };
    let agent = agent_id.as_str().to_owned();
    assert_eq!(named().await, [(agent, attempt_id.clone())].into());
    let press = async |attempt_id: &str, go_on| {
        let answer: HubFaultChoiceResult = phone
            .ask(HubRequest::SettleFaultV1 {
                attempt_id: attempt_id.into(),
                go_on,
            })
            .await;
        answer.outcome
    };

    // The phone may do nothing any more, or was removed after the press.
    state.phone_hub.permit_nothing(true).await;
    for go_on in [true, false] {
        assert_eq!(
            press(&attempt_id, go_on).await,
            FaultChoiceOutcome::Unavailable
        );
    }
    state.phone_hub.permit_nothing(false).await;
    // Nor does a press for another wait change this one.
    assert_eq!(press("attempt-0", false).await, FaultChoiceOutcome::Over);
    assert_eq!(waits().await, before);

    for _ in 0..2 {
        assert_eq!(press(&attempt_id, true).await, FaultChoiceOutcome::Settled);
        let after = waits().await;
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].attempt_id, attempt_id);
        assert!(after[0].resume_at_ms <= now_ms().unwrap());
    }

    assert_eq!(press(&attempt_id, false).await, FaultChoiceOutcome::Settled);
    // It is over: neither the same press again nor the other one counts.
    for go_on in [false, true] {
        assert_eq!(press(&attempt_id, go_on).await, FaultChoiceOutcome::Over);
        assert_eq!(waits().await, []);
    }
    assert!(named().await.is_empty());
    assert!(prompts.requests().is_empty());
}

/// "Leave it stopped" holds for this error, however often the Host shows it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_person_leaves_it_stopped() {
    let claude = cut_off().await;
    claude.advance().await.unwrap();
    let listed = claude.waits().await;
    assert!(claude.settle(&listed, false).await);
    for ago_ms in [1_000, 61 * MINUTE_MS] {
        claude.record(&[api_error("server_error", None, ago_ms)]);
        assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Released));
        let lists = claude.waits().await;
        assert_eq!(lists["waits"], json!([]));
        assert_eq!(lists["faultsOver"], json!([over(&claude, "cut-1", "left")]));
        assert_eq!(claude.calls("cut-1", 0).await, FaultCallV1::Never);
        // A Host pass, or a restart, forgets what is only in memory.
        claude
            .state()
            .native_limits
            .retain_open(&std::collections::BTreeSet::new());
        assert_eq!(claude.calls("cut-1", 0).await, FaultCallV1::Never);
    }
    assert!(claude.prompts.requests().is_empty());
    assert!(!claude.settle(&listed, true).await);
}

/// Recovery gives an attempt up by itself too, such as when the Host could not
/// be read for a moment. Nobody chose that, so its error is news.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_attempt_recovery_gave_up_calls_the_person() {
    let claude = cut_off().await;
    claude.advance().await.unwrap();
    let attempt_id = claude.attempts().await[0].attempt_id.clone();
    claude
        .state()
        .store
        .stop_agent_recovery(&attempt_id, &AgentRecoveryStopV1::Superseded)
        .await
        .unwrap();
    assert_eq!(
        claude.waits().await["faultsOver"],
        json!([over(&claude, "cut-1", "lasts")])
    );
    assert_eq!(claude.calls("cut-1", 0).await, FaultCallV1::Now);
}

/// The backend restarted in an outage of more than an hour, and the agent then
/// goes on: that is no news either.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agent_that_goes_on_after_a_long_outage_calls_nobody() {
    let mut claude = cut_off().await;
    claude.advance().await.unwrap();
    claude.wait_was_over(61 * MINUTE_MS).await;
    claude.record(&[api_error("server_error", None, 62 * MINUTE_MS)]);
    claude.hosts.state.native_limits = Default::default();
    network_is_gone();
    claude.advance().await.unwrap();
    assert_eq!(claude.waits().await["faults"][0]["unreached"], true);
    tokio::spawn(answer_each(new_network().await));
    assert_eq!(claude.advance().await, Ok(AgentRecoveryHoldV1::Owned));
    assert_eq!(claude.calls("cut-1", 0).await, FaultCallV1::NotYet);
}

/// No phone is called for an error recovery has yet to take up, or goes on
/// after; one it never took up calls after the time it had.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_error_calls_nobody_until_recovery_said_what_it_does() {
    let claude = cut_off().await;
    assert_eq!(claude.calls("cut-1", 44_000).await, FaultCallV1::NotYet);
    assert_eq!(claude.calls("cut-1", 45_000).await, FaultCallV1::Now);
    claude.advance().await.unwrap();
    assert_eq!(claude.calls("cut-1", 60_000).await, FaultCallV1::NotYet);
    // An outage of more than an hour changes nothing while it still waits.
    claude.record(&[api_error("server_error", None, 61 * MINUTE_MS)]);
    claude.advance().await.unwrap();
    assert_eq!(claude.calls("cut-1", 0).await, FaultCallV1::NotYet);
    let lists = claude.waits().await;
    assert_eq!(lists["faults"].as_array().unwrap().len(), 1);
    assert_eq!(lists["faultsOver"], json!([]));
}

/// Codex's driver reports a provider error only for a fault that passes, so
/// recovery needs no record to go on after it; a program whose error says
/// nothing of that stays stopped.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_codex_terminal_goes_on_too_and_other_programs_do_not() {
    let mut claude = cut_off().await;
    for name in ["codex", "qwen-code"] {
        claude.hosts.add(name, name).await;
        claude.hosts.inspect(name, name, &provider_error("cut-1"));
        claude.hosts.show(name, provider_error("cut-1"));
    }
    let [codex, qwen] = ["codex", "qwen-code"].map(|name| AgentIdV1::new(name).unwrap());
    let hold = crate::agent_recovery::advance(claude.state(), &codex).await;
    assert!(
        matches!(hold, Ok(AgentRecoveryHoldV1::WaitsUntil(_))),
        "{hold:?}"
    );
    let hold = crate::agent_recovery::advance(claude.state(), &qwen).await;
    assert_eq!(hold, Ok(AgentRecoveryHoldV1::Released));
    claude.wait_is_over().await;
    assert_eq!(
        crate::agent_recovery::advance(claude.state(), &codex).await,
        Ok(AgentRecoveryHoldV1::Owned)
    );
    let typed = claude.prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session.session_id, "codex-session");
    assert_eq!(typed[0].handoff, dure_app::CONTINUE_AFTER_FAULT_V1);
}
