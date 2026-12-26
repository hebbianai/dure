//! The alert of an answer to what the person typed, from a provider's own
//! transcript to the desktop's feed. No phone is paired here;
//! `watch_chat_tests.rs` covers the phones and the agents on chat.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

use dure_app::{
    AgentExecutionProfileV1, DomainStore as _, RuntimeKindIdV1, WorkflowPromptDeliverer,
    WorkflowPromptDeliveryFailureV1, WorkflowPromptDeliveryFutureV1,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use dure_provider_profile::transcript::inbox_wake::InboxWake;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::{On, Watch};
use super::*;
use crate::agent_final_response::turn::Input;
use crate::host_pass::tests::{FakeHosts, resting};
use crate::phone_hub::notice_record::RecordedPrompts;
use crate::phone_hub::notices::{self, FeedEvent, Notices};
use crate::provider_credential_profile::{
    NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
    RegisterProviderCredentialProfileBodyV1,
};

const PROVIDERS: [&str; 4] = ["claude", "codex", "pi", "antigravity"];
const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;

/// The terminal agent `a` of one provider, with a desktop that listens and no
/// phone. Its transcript is the provider's own file.
struct Terminal {
    state: Arc<ServiceState>,
    _root: tempfile::TempDir,
    provider: &'static str,
    home: PathBuf,
    watch: Watch,
    subscriber: String,
    events: mpsc::Receiver<FeedEvent>,
    /// What the desktop answers to each notice.
    desktop: Value,
    clock: Arc<AtomicU64>,
    transcript: Vec<Value>,
    turns: u64,
}

impl Terminal {
    /// Past the watch's first pass: a turn that ends from now on is news.
    async fn new(provider: &'static str) -> Self {
        let mut terminal = Self::before_the_first_pass(provider).await;
        assert_eq!(terminal.pass().await, [""; 0]);
        terminal.later(SECOND);
        terminal
    }

    async fn before_the_first_pass(provider: &'static str) -> Self {
        let mut hosts = FakeHosts::new().await;
        let database = &hosts.state.descriptor.database_path;
        let home = database.parent().unwrap().to_path_buf();
        hosts.state.credential_profiles =
            Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
                home.clone(),
                Arc::clone(&hosts.state.store),
                Arc::new(NativeProviderCredentialProfileLaunchPreparer::new(
                    home.clone(),
                    Some(home.clone()),
                )),
            ));
        let account = home.join("accounts").join(format!("{provider}-account-a"));
        fs::create_dir_all(&account).unwrap();
        for directory in [account.parent().unwrap(), &account] {
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let login = hosts
            .state
            .credential_profiles
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: provider.into(),
                reference_id: "account-a".into(),
                profile_directory_name: format!("{provider}-account-a"),
            })
            .await
            .unwrap();
        let login = AgentExecutionProfileV1::CredentialReference {
            reference_id: login.reference_id,
            credential_generation: Some(login.credential_generation),
        };
        hosts.add_on("a", provider, login, None).await;
        hosts.inspect("a", provider, &resting(3));
        hosts.state.phone_hub.notices = Notices::new(&home, true);
        hosts.state.phone_hub.host(Weak::new()).await.unwrap();
        let (state, root) = hosts.share();
        let clock = Arc::new(AtomicU64::new(crate::now_ms().unwrap() as u64));
        let (watch, subscriber, events) = listening(&state, &clock);
        let transcript = match provider {
            "codex" => vec![json!({"type":"session_meta","payload":{"id":"a-conversation"}})],
            "pi" => vec![json!({"type":"session","id":"a-conversation"})],
            _ => Vec::new(),
        };
        Self {
            state,
            _root: root,
            provider,
            home,
            watch,
            subscriber,
            events,
            desktop: json!({ "status": "shown" }),
            clock,
            transcript,
            turns: 0,
        }
    }

    fn now(&self) -> u64 {
        self.clock.load(Ordering::SeqCst)
    }

    fn later(&self, ms: u64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    /// The provider took `prompts` in one turn a second ago and ended it now
    /// with `answer`.
    fn turn(&mut self, prompts: &[&str], answer: &str) {
        self.begins(prompts);
        self.ends(answer);
    }

    fn begins(&mut self, prompts: &[&str]) {
        self.turns += 1;
        let (turn, at) = (self.turns, stamp(self.now()));
        if self.provider == "codex" {
            self.transcript.extend([
                json!({"type":"event_msg","timestamp":at,
                    "payload":{"type":"task_started","turn_id":format!("turn-{turn}")}}),
                json!({"type":"response_item","timestamp":at,"payload":{"type":"message",
                    "role":"user","content":[{"type":"input_text",
                    "text":"<environment_context>\n</environment_context>"}]}}),
            ]);
        }
        for (index, prompt) in prompts.iter().enumerate() {
            let id = format!("prompt-{turn}-{index}");
            self.transcript.extend(match self.provider {
                "claude" => vec![json!({"type":"user","uuid":id,"timestamp":at,
                    "message":{"role":"user","content":prompt}})],
                // Codex writes each prompt twice.
                "codex" => vec![
                    json!({"type":"response_item","timestamp":at,"payload":{"type":"message",
                        "role":"user","content":[{"type":"input_text","text":prompt}]}}),
                    json!({"type":"event_msg","timestamp":at,
                        "payload":{"type":"user_message","message":prompt}}),
                ],
                "pi" => vec![self.pi_entry(
                    &id,
                    &json!({"role":"user","content":[{"type":"text","text":prompt}]}),
                )],
                _ => vec![
                    json!({"step_index":self.transcript.len(),"source":"USER_EXPLICIT",
                    "type":"USER_INPUT","status":"DONE","created_at":at,
                    "content":format!("<USER_REQUEST>\n{prompt}\n</USER_REQUEST>")}),
                ],
            });
        }
        self.later(SECOND);
    }

    fn ends(&mut self, answer: &str) {
        let (turn, at) = (self.turns, stamp(self.now()));
        let ended = match self.provider {
            "claude" => json!({"type":"assistant","uuid":format!("answer-{turn}"),"timestamp":at,
                "message":{"role":"assistant","content":[{"type":"text","text":answer}],
                "stop_reason":"end_turn"}}),
            "codex" => json!({"type":"event_msg","timestamp":at,"payload":{"type":"task_complete",
                "turn_id":format!("turn-{turn}"),"last_agent_message":answer}}),
            "pi" => self.pi_entry(
                &format!("answer-{turn}"),
                &json!({"role":"assistant","content":[{"type":"text","text":answer}],
                    "stopReason":"stop"}),
            ),
            _ => json!({"step_index":self.transcript.len(),"source":"MODEL",
                "type":"PLANNER_RESPONSE","status":"DONE","created_at":at,"content":answer}),
        };
        self.transcript.push(ended);
        self.write();
    }

    fn pi_entry(&self, id: &str, message: &Value) -> Value {
        let parent = self.transcript.last().filter(|_| self.transcript.len() > 1);
        json!({"type":"message","id":id,"parentId":parent.map(|entry| entry["id"].clone()),
            "timestamp":stamp(self.now()),"message":message})
    }

    fn write(&self) {
        let account = self
            .home
            .join(format!("accounts/{}-account-a", self.provider));
        let path = account.join(match self.provider {
            "claude" => "projects/project/a-conversation.jsonl",
            "codex" => "sessions/rollout-a-conversation.jsonl",
            "pi" => "agent/sessions/project/1_a-conversation.jsonl",
            _ => ".gemini/antigravity-cli/brain/a-conversation/.system_generated/logs/transcript_full.jsonl",
        });
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: Vec<_> = self.transcript.iter().map(Value::to_string).collect();
        fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    /// The Host shows the turns that ended so far. The words of the alerts
    /// the desktop was told of the answers.
    async fn pass(&mut self) -> Vec<String> {
        self.shows().await;
        self.told().await
    }

    /// What the watch's own task does with the Host's reading.
    async fn shows(&mut self) {
        let mut runtime = resting(3);
        runtime["terminal_epoch"] = "a-terminal".into();
        runtime["turn_completed_count"] = self.turns.to_string().into();
        let shown = Shown {
            key: "a-session".into(),
            agent_id: agent(),
            on: On::Terminal,
            reading: serde_json::from_value(runtime).unwrap(),
            failure: None,
            answer: None,
        };
        self.watch.look(&shown).await;
    }

    /// What the desktop is told until no look for an answer is left.
    async fn told(&mut self) -> Vec<String> {
        let mut told = Vec::new();
        loop {
            let event = tokio::select! {
                biased;
                event = self.events.recv() => event.unwrap(),
                look = self.watch.answers.looks.join_next() => match look {
                    Some(look) => {
                        look.unwrap();
                        continue;
                    }
                    None => return told,
                },
            };
            if event.kept.is_none() {
                let receipt = json!({ "schemaVersion": 1, "notice": event.id,
                    "subscriber": self.subscriber, "desktop": self.desktop });
                notices::dispatch(&self.state, notices::RECEIPT, &receipt)
                    .await
                    .unwrap();
                assert!(event.id.starts_with("t.") && event.id.len() <= 64);
                assert!(event.limit.is_none() && event.summary_count.is_none());
                assert_eq!(event.sender.unwrap().agent_id, agent());
                told.push(event.text);
            }
        }
    }

    /// The agent's own next `dure notify` would go out now.
    fn may_notify(&self) -> bool {
        let notices = &self.state.phone_hub.notices;
        notices.sender_wait("a", Instant::now()).is_zero()
    }

    /// The backend starts again on the same home.
    async fn restart(&mut self) {
        self.state.phone_hub.notices.leave(&self.subscriber);
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        let watch = Watch::new(&self.state, Arc::new(|| 0), Arc::default());
        drop(std::mem::replace(&mut self.watch, watch));
        let state = Arc::get_mut(&mut self.state).expect("no alert is still being raised");
        state.phone_hub.notices = Notices::new(&self.home, true);
        let (watch, subscriber, events) = listening(&self.state, &self.clock);
        (self.watch, self.subscriber, self.events) = (watch, subscriber, events);
    }

    /// Dure types `text` into the agent's terminal, with `outcome`.
    async fn dure_types(&self, text: &str, outcome: Result<(), bool>) {
        let authority = self
            .state
            .store
            .agent_checkpoint_binding_authority(&agent())
            .await
            .unwrap()
            .unwrap();
        let provider = dure_app::ProviderIdV1::new(self.provider).unwrap();
        let deliverer = RecordedPrompts::new(
            Arc::new(Types(Mutex::new(Some(outcome)))),
            Arc::clone(&self.state.phone_hub.notices.record),
        );
        let _ = deliverer
            .deliver(WorkflowPromptDeliveryRequestV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                delivery_idempotency_key: "typed".into(),
                session: WorkflowSessionGenerationV1::from_checkpoint_authority(
                    &authority, &provider,
                ),
                intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
                handoff: text.into(),
                start_wait: None,
            })
            .await;
    }
}

/// A terminal that takes what is typed into it, or fails: whether it may
/// have been written all the same.
struct Types(Mutex<Option<Result<(), bool>>>);

impl WorkflowPromptDeliverer for Types {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let outcome = self.0.lock().unwrap().take().unwrap();
        Box::pin(async move {
            outcome
                .map(|()| {
                    dure_app::WorkflowPromptDeliveryEvidenceV1::agent_prompt(
                        request.session.terminal_epoch,
                        "4",
                        "8",
                        None,
                    )
                })
                .map_err(|written| WorkflowPromptDeliveryFailureV1::new("failed", written).unwrap())
        })
    }
}

fn agent() -> AgentIdV1 {
    AgentIdV1::new("a").unwrap()
}

fn stamp(at_ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(at_ms as i64)
        .unwrap()
        .to_rfc3339()
}

fn listening(
    state: &Arc<ServiceState>,
    clock: &Arc<AtomicU64>,
) -> (Watch, String, mpsc::Receiver<FeedEvent>) {
    let read = Arc::clone(clock);
    let mut watch = Watch::new(
        state,
        Arc::new(move || read.load(Ordering::SeqCst)),
        Arc::default(),
    );
    watch.backend = Arc::downgrade(state);
    watch.answers.waits = Waits {
        between: Duration::from_millis(20),
        ..Waits::default()
    };
    let (subscriber, events) = state.phone_hub.notices.join().unwrap();
    (watch, subscriber, events)
}

fn record_of(home: &Path) -> String {
    fs::read_to_string(home.join("answer-alerts.json")).unwrap()
}

#[tokio::test]
async fn a_typed_prompt_alerts_once_with_its_answers_first_line_for_each_provider() {
    for provider in PROVIDERS {
        let mut terminal = Terminal::new(provider).await;
        terminal.turn(
            &["Fix the build"],
            "\nThe build is fixed.\nThe cause was a path.",
        );
        assert_eq!(terminal.pass().await, ["The build is fixed."], "{provider}");
        terminal.later(SECOND);
        assert_eq!(terminal.pass().await, [""; 0], "{provider}");
        terminal.later(MINUTE);
        terminal.turn(&["And the tests?", "Only the fast ones"], "They pass.");
        assert_eq!(terminal.pass().await, ["They pass."], "{provider}");
    }
}

#[tokio::test]
async fn a_restart_alerts_no_turn_again_and_still_tells_one_that_ended_meanwhile() {
    for provider in PROVIDERS {
        let mut terminal = Terminal::new(provider).await;
        terminal.turn(&["Fix the build"], "Fixed.");
        assert_eq!(terminal.pass().await, ["Fixed."], "{provider}");
        terminal.restart().await;
        assert_eq!(terminal.pass().await, [""; 0], "{provider}");
        terminal.later(MINUTE);
        terminal.turn(&["And the tests?"], "They pass.");
        terminal.restart().await;
        assert_eq!(terminal.pass().await, ["They pass."], "{provider}");
    }
}

#[tokio::test]
async fn a_turn_from_before_this_version_first_ran_or_long_ago_is_no_news() {
    let mut terminal = Terminal::before_the_first_pass("claude").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    terminal.later(SECOND);
    assert_eq!(terminal.pass().await, [""; 0]);
    terminal.restart().await;
    assert_eq!(terminal.pass().await, [""; 0]);
    // One that ended while nobody listened for longer than it is news.
    terminal.turn(&["And the tests?"], "They pass.");
    terminal.later(11 * MINUTE);
    terminal.restart().await;
    assert_eq!(terminal.pass().await, [""; 0]);
}

#[tokio::test]
async fn a_turn_agents_or_dures_schedules_started_or_steered_stays_silent() {
    const SEND: &str = "[dure send · from lead · reply with dure send]\nRun the tests";
    const SCHEDULE: &str = "Scheduled prompts were stopped.\n\n  Schedule them again.";
    const UPDATE: &str = "This message comes from Dure, not from a person. Dure restarted you.";
    for provider in PROVIDERS {
        let wake = InboxWake::for_message("abcdef012345");
        for prompts in [
            vec![SEND],
            vec![SCHEDULE],
            vec![UPDATE],
            vec!["/review"],
            vec![wake.as_str()],
            vec!["Fix the build", SEND],
            vec!["Fix the build", SCHEDULE],
            vec!["Fix the build", UPDATE],
            vec!["Fix the build", &wake],
        ] {
            let mut terminal = Terminal::new(provider).await;
            terminal.dure_types(SCHEDULE, Ok(())).await;
            // The record of what Dure typed outlives the backend.
            terminal.restart().await;
            terminal.turn(&prompts, "Done.");
            assert_eq!(terminal.pass().await, [""; 0], "{provider}: {prompts:?}");
        }
    }
}

#[tokio::test]
async fn a_prompt_dure_could_not_type_is_the_persons_when_they_type_it() {
    for (outcome, told) in [(Err(false), vec!["Done."]), (Err(true), vec![])] {
        let mut terminal = Terminal::new("claude").await;
        terminal.dure_types("Run the tests", outcome).await;
        terminal.turn(&["Run the tests"], "Done.");
        assert_eq!(terminal.pass().await, told, "{outcome:?}");
    }
}

#[tokio::test]
async fn a_turn_only_its_provider_started_stays_silent() {
    let mut terminal = Terminal::new("claude").await;
    terminal.begins(&["A scheduled task woke up"]);
    terminal.transcript.last_mut().unwrap()["isMeta"] = json!(true);
    terminal.ends("Task done.");
    assert_eq!(terminal.pass().await, [""; 0]);
}

#[tokio::test]
async fn an_agent_that_ran_dure_notify_during_the_turn_is_not_told_again() {
    let mut terminal = Terminal::new("claude").await;
    terminal
        .state
        .phone_hub
        .notices
        .cap_response_budget(std::time::Duration::ZERO);
    // The message has wall time: its turn began before that.
    terminal.clock.fetch_sub(MINUTE, Ordering::SeqCst);
    terminal.begins(&["Fix the build"]);
    let notify = json!({ "schemaVersion": 1, "text": "It is fixed", "sender": { "agentId": "a" } });
    let answer = notices::dispatch(&terminal.state, notices::NOTIFY, &notify).await;
    assert_eq!(answer.unwrap()["agent"]["id"], "a");
    terminal.later(2 * MINUTE);
    terminal.ends("Fixed, as I said.");
    assert_eq!(terminal.pass().await, [""; 0]);
    // The next turn wrote nothing.
    terminal.later(SECOND);
    terminal.turn(&["Thanks. The tests?"], "They pass.");
    assert_eq!(terminal.pass().await, ["They pass."]);
}

#[tokio::test]
async fn a_turn_written_a_moment_late_is_told_whatever_else_is_heard_meanwhile() {
    let mut terminal = Terminal::new("codex").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    assert_eq!(terminal.pass().await, ["Fixed."]);
    // The Host counted the turn before its provider wrote the end.
    terminal.later(SECOND);
    terminal.begins(&["And the tests?"]);
    terminal.write();
    for _ in 0..20 {
        terminal.shows().await;
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    terminal.ends("They pass.");
    assert_eq!(terminal.told().await, ["They pass."]);
}

#[tokio::test]
async fn an_old_turn_is_not_taken_for_one_that_is_written_late() {
    let mut terminal = Terminal::new("claude").await;
    // A conversation from before, which this terminal goes on with.
    terminal.turn(&["Fix the build"], "Fixed.");
    terminal.later(11 * MINUTE);
    terminal.begins(&["And the tests?"]);
    terminal.write();
    terminal.shows().await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    terminal.ends("They pass.");
    assert_eq!(terminal.told().await, ["They pass."]);
}

/// A Host that does not answer: `hmux session show` waits on a pipe.
fn hang(terminal: &Terminal) -> impl FnOnce() + use<> {
    let shown = terminal._root.path().join("show-a-session");
    let answer = fs::read(&shown).unwrap();
    fs::remove_file(&shown).unwrap();
    let path = std::ffi::CString::new(shown.to_str().unwrap()).unwrap();
    // SAFETY: the path is a valid C string for the whole call.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    move || {
        fs::remove_file(&shown).unwrap();
        fs::write(shown, answer).unwrap();
    }
}

#[tokio::test]
async fn no_other_alert_waits_for_the_read_of_an_answer() {
    let mut terminal = Terminal::new("claude").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    let answers = hang(&terminal);
    let asked = Instant::now();
    terminal.shows().await;
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    // It is told once its Host answers.
    answers();
    assert_eq!(terminal.told().await, ["Fixed."]);
}

#[tokio::test]
async fn a_read_ends_in_time_and_only_a_few_run_at_once() {
    let mut terminal = Terminal::new("claude").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    let answers = hang(&terminal);
    terminal.watch.answers.waits.within = Duration::from_millis(50);
    let asked = Instant::now();
    assert_eq!(terminal.pass().await, [""; 0]);
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    answers();

    // While the reads that may run at once do, the next one waits.
    terminal.later(SECOND);
    terminal.turn(&["And the tests?"], "They pass.");
    terminal.watch.answers.waits = Waits::default();
    let reads = Arc::clone(&terminal.watch.answers.reads);
    let running = reads.acquire_many(READS_AT_ONCE as u32).await.unwrap();
    terminal.shows().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(terminal.events.try_recv().is_err());
    drop(running);
    assert_eq!(terminal.told().await, ["They pass."]);
}

#[tokio::test]
async fn an_answer_spends_its_own_limit_and_only_when_it_was_shown() {
    let mut terminal = Terminal::new("claude").await;
    let mut turns = 0..;
    let mut answers = async |terminal: &mut Terminal, desktop: Value, count: usize| {
        let mut told = 0;
        terminal.desktop = desktop;
        for turn in turns.by_ref().take(count) {
            terminal.later(SECOND);
            terminal.turn(&["Fix the build"], &format!("Fixed {turn}."));
            told += terminal.pass().await.len();
        }
        told
    };
    let limit = 30;
    for hidden in [
        json!({ "status": "not_sent", "reason": "visible" }),
        json!({ "status": "not_sent", "reason": "muted" }),
        json!({ "status": "disabled" }),
    ] {
        let told = answers(&mut terminal, hidden, 12).await;
        assert_eq!(told, 12);
    }
    let shown = json!({ "status": "shown" });
    let told = answers(&mut terminal, shown, limit + 5).await;
    assert_eq!(told, limit, "a loop can't ring for ever");
    assert!(terminal.may_notify());
}

#[tokio::test]
async fn a_turn_a_full_record_cannot_keep_is_never_told() {
    let mut terminal = Terminal::new("claude").await;
    let now = terminal.now() as i64;
    let record = &terminal.state.phone_hub.notices.record;
    let mut open = record.open(now).await;
    for n in 1..2048 {
        open.insert(opaque(&n), now + 2 * ALERTED_FOR_MS);
    }
    assert!(open.save().await);
    terminal.turn(&["Fix the build"], "Fixed.");
    let mut told = terminal.pass().await;
    terminal.restart().await;
    told.extend(terminal.pass().await);
    assert_eq!(told, [""; 0]);
}

#[tokio::test]
async fn nothing_is_told_while_a_prompt_dure_typed_could_not_be_recorded() {
    let mut terminal = Terminal::new("claude").await;
    let now = terminal.now() as i64;
    let record = &terminal.state.phone_hub.notices.record;
    let mut open = record.open(now).await;
    for n in 1..2048 {
        open.insert(opaque(&n), now + MINUTE as i64);
    }
    assert!(open.save().await);
    terminal.dure_types("Run the tests", Ok(())).await;
    // There is room again when its turn ends.
    terminal.later(2 * MINUTE);
    terminal.turn(&["Run the tests"], "They pass.");
    assert_eq!(terminal.pass().await, [""; 0]);
}

#[tokio::test]
async fn what_cannot_be_read_or_recorded_raises_nothing() {
    let mut terminal = Terminal::new("claude").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    let turn = turn::read(&terminal.state, &agent())
        .await
        .unwrap()
        .unwrap();
    let now = terminal.now() as i64;
    let since = now - MINUTE as i64;
    assert!(
        due(&terminal.state, &agent(), &turn, since, now)
            .await
            .is_some()
    );
    let partial = Completed {
        inputs_complete: false,
        ..turn::read(&terminal.state, &agent())
            .await
            .unwrap()
            .unwrap()
    };
    assert!(
        due(&terminal.state, &agent(), &partial, since, now)
            .await
            .is_none()
    );

    // The record cannot be written: a restart would alert again.
    let record = terminal.home.join("answer-alerts.json");
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    assert_eq!(terminal.pass().await, [""; 0]);

    terminal.state.store.close().await;
    assert!(
        due(&terminal.state, &agent(), &turn, since, now)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn the_record_holds_no_words() {
    let mut terminal = Terminal::new("claude").await;
    terminal.dure_types("Secret plan", Ok(())).await;
    terminal.turn(&["Fix the build"], "Fixed.");
    assert_eq!(terminal.pass().await, ["Fixed."]);
    let record = record_of(&terminal.home);
    assert!(
        !record.contains("plan") && !record.contains("Fixed"),
        "{record}"
    );
    let ids: BTreeMap<String, i64> = serde_json::from_str(&record).unwrap();
    // An older backend drops a file with any other key.
    assert!(ids.keys().all(|id| id.len() == 64));
}

#[test]
fn every_prompt_must_be_one_the_person_typed() {
    let input = |origin, taken, by_person| Input {
        client_message_id: None,
        origin,
        taken,
        by_person,
    };
    let typed = || input(InputOrigin::Unattributed, true, true);
    let provider = || input(InputOrigin::Provider, true, false);
    let turn = |inputs| Completed {
        key: "chat:c:t".into(),
        started_at_ms: Some(1),
        finished_at_ms: Some(2),
        inputs,
        inputs_complete: true,
        response: None,
        chat_turn_id: None,
        initial_prompt_digest: None,
    };
    for (inputs, by_the_person) in [
        (vec![], false),
        (vec![provider()], false),
        (vec![typed()], true),
        (vec![provider(), typed(), typed()], true),
        (vec![input(InputOrigin::Unattributed, true, false)], false),
        (
            vec![typed(), input(InputOrigin::Unattributed, true, false)],
            false,
        ),
        (
            vec![typed(), input(InputOrigin::AgentMessage, true, false)],
            false,
        ),
        // One the provider never took started nothing.
        (vec![input(InputOrigin::Unattributed, false, true)], false),
        (
            vec![typed(), input(InputOrigin::Unattributed, false, false)],
            true,
        ),
    ] {
        assert_eq!(typed_by_the_person(&turn(inputs)), by_the_person);
    }
}

#[test]
fn the_first_line_with_words_is_shown_without_what_nobody_sees() {
    for (answer, line) in [
        ("\n \u{200b}\n  Fixed\tit. \nMore", Some("Fixed it.")),
        ("Fixed\u{202e} it.\r\nMore", Some("Fixed it.")),
        ("  \n\u{7}\n", None),
    ] {
        assert_eq!(first_line(answer).as_deref(), line, "{answer:?}");
    }
    let long = first_line(&"word ".repeat(100)).unwrap();
    assert!(long.chars().count() <= RECENT_TEXT_CHARACTERS && long.ends_with('…'));
    let secret = first_line("The key is ghp_0123456789abcdefghijABCDEFGHIJ012345").unwrap();
    assert!(!secret.contains("ghp_0123456789"), "{secret}");
}
