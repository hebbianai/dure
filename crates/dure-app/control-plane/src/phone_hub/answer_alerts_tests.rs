//! The alert of an answer to what the person typed, from a provider's own
//! transcript to the desktop's feed. No phone is paired here;
//! `watch_chat_tests.rs` covers the phones and the agents on chat.

use std::fs;
use std::path::PathBuf;
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dure_app::AgentExecutionProfileV1;
use dure_provider_profile::transcript::inbox_wake::InboxWake;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::{On, Watch};
use super::*;
use crate::agent_final_response::turn::Input;
use crate::host_pass::tests::{FakeHosts, resting};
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
        assert_eq!(terminal.pass(false).await, [""; 0]);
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
        dure_private_files::create_private_folders(&account).unwrap();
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
    async fn pass(&mut self, last_turn_by_person: bool) -> Vec<String> {
        self.shows(last_turn_by_person).await;
        self.told().await
    }

    /// What the watch's own task does with the Host's reading.
    async fn shows(&mut self, last_turn_by_person: bool) {
        self.shows_activity("waiting", last_turn_by_person).await;
    }

    async fn shows_activity(&mut self, activity: &str, last_turn_by_person: bool) {
        let mut runtime = resting(3);
        runtime["terminal_epoch"] = "a-terminal".into();
        runtime["activity"] = activity.into();
        runtime["turn_completed_count"] = self.turns.to_string().into();
        runtime["last_turn_by_person"] = json!(last_turn_by_person);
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
        self.told_events()
            .await
            .into_iter()
            .map(|event| event.text)
            .collect()
    }

    async fn told_events(&mut self) -> Vec<FeedEvent> {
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
                assert_eq!(event.sender.as_ref().unwrap().agent_id, agent());
                told.push(event);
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

#[tokio::test]
async fn every_provider_alerts_once_with_the_first_line_when_host_marks_person_turn() {
    for provider in PROVIDERS {
        let mut terminal = Terminal::new(provider).await;
        terminal.turn(
            &["Fix the build"],
            "\nThe build is fixed.\nThe cause was a path.",
        );
        assert_eq!(
            terminal.pass(true).await,
            ["The build is fixed."],
            "{provider}"
        );
        assert!(terminal.may_notify(), "{provider}");
        terminal.later(SECOND);
        assert_eq!(terminal.pass(true).await, [""; 0], "{provider}");
        terminal.later(MINUTE);
        terminal.turn(&["And the tests?", "Only the fast ones"], "They pass.");
        assert_eq!(terminal.pass(true).await, ["They pass."], "{provider}");
    }
}

#[tokio::test]
async fn a_restart_alerts_no_turn_again_and_still_tells_one_that_ended_meanwhile() {
    for provider in PROVIDERS {
        let mut terminal = Terminal::new(provider).await;
        terminal.turn(&["Fix the build"], "Fixed.");
        assert_eq!(terminal.pass(true).await, ["Fixed."], "{provider}");
        terminal.restart().await;
        assert_eq!(terminal.pass(true).await, [""; 0], "{provider}");
        terminal.later(MINUTE);
        terminal.turn(&["And the tests?"], "They pass.");
        terminal.restart().await;
        assert_eq!(terminal.pass(true).await, ["They pass."], "{provider}");
    }
}

#[tokio::test]
async fn a_turn_from_before_this_version_first_ran_or_long_ago_is_no_news() {
    let mut terminal = Terminal::before_the_first_pass("claude").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    terminal.later(SECOND);
    assert_eq!(terminal.pass(true).await, [""; 0]);
    terminal.restart().await;
    assert_eq!(terminal.pass(true).await, [""; 0]);
    // One that ended while nobody listened for longer than it is news.
    terminal.turn(&["And the tests?"], "They pass.");
    terminal.later(11 * MINUTE);
    terminal.restart().await;
    assert_eq!(terminal.pass(true).await, [""; 0]);
}

#[tokio::test]
async fn host_marking_non_person_turn_stays_silent_without_reading_transcript() {
    for provider in PROVIDERS {
        let mut terminal = Terminal::new(provider).await;
        // Even if the prompt text looks plain (a launch prompt, a scheduled
        // wakeup, or `hmux send-keys`), the Host's `last_turn_by_person == false`
        // keeps the alert silent.
        terminal.turn(&["Run the nightly check"], "All checks passed.");
        assert_eq!(terminal.pass(false).await, [""; 0], "{provider}");
    }
}

#[tokio::test]
async fn dure_send_and_work_wake_stay_silent_even_if_host_flagged_turn() {
    const SEND: &str = "[dure send · from lead · reply with dure send]\nRun the tests";
    let wake = InboxWake::for_message("abcdef012345");
    for provider in PROVIDERS {
        for prompts in [
            vec![SEND],
            vec![wake.as_str()],
            vec!["Fix the build", SEND],
            vec!["Fix the build", &wake],
        ] {
            let mut terminal = Terminal::new(provider).await;
            terminal.turn(&prompts, "Done.");
            assert_eq!(
                terminal.pass(true).await,
                [""; 0],
                "{provider}: {prompts:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_turn_only_its_provider_started_stays_silent() {
    let mut terminal = Terminal::new("claude").await;
    terminal.begins(&["A scheduled task woke up"]);
    terminal.transcript.last_mut().unwrap()["isMeta"] = json!(true);
    terminal.ends("Task done.");
    assert_eq!(terminal.pass(true).await, [""; 0]);
}

#[tokio::test]
async fn an_agent_that_ran_dure_notify_during_the_turn_is_not_told_again() {
    let mut terminal = Terminal::new("claude").await;
    terminal
        .state
        .phone_hub
        .notices
        .cap_response_budget(Duration::ZERO);
    // The message has wall time: its turn began before that.
    terminal.clock.fetch_sub(MINUTE, Ordering::SeqCst);
    terminal.begins(&["Fix the build"]);
    let notify = json!({ "schemaVersion": 1, "text": "It is fixed", "sender": { "agentId": "a" } });
    let answer = notices::dispatch(&terminal.state, notices::NOTIFY, &notify).await;
    assert_eq!(answer.unwrap()["agent"]["id"], "a");
    terminal.later(2 * MINUTE);
    terminal.ends("Fixed, as I said.");
    assert_eq!(terminal.pass(true).await, [""; 0]);
    // The next turn wrote nothing.
    terminal.later(SECOND);
    terminal.turn(&["Thanks. The tests?"], "They pass.");
    assert_eq!(terminal.pass(true).await, ["They pass."]);
}

#[tokio::test]
async fn a_turn_written_a_moment_late_is_told_whatever_else_is_heard_meanwhile() {
    let mut terminal = Terminal::new("codex").await;
    terminal.turn(&["Fix the build"], "Fixed.");
    assert_eq!(terminal.pass(true).await, ["Fixed."]);
    // The Host counted the turn before its provider wrote the end.
    terminal.later(SECOND);
    terminal.begins(&["And the tests?"]);
    terminal.write();
    for _ in 0..20 {
        terminal.shows(true).await;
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
    terminal.shows(true).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    terminal.ends("They pass.");
    assert_eq!(terminal.told().await, ["They pass."]);
}

#[tokio::test]
async fn slow_stop_hook_while_working_does_not_skip_a_fresh_turn() {
    let mut terminal = Terminal::new("claude").await;
    // The person submits a prompt, the agent writes its answer, and the Stop
    // hook arrives 12 seconds later while the Host kept reporting `working`.
    terminal.begins(&["Fix the build"]);
    terminal.ends("Fixed after slow hook.");
    let finished = terminal.turns;
    terminal.turns -= 1;
    terminal.later(12 * SECOND);
    terminal.shows_activity("working", false).await;
    terminal.turns = finished;
    assert_eq!(terminal.pass(true).await, ["Fixed after slow hook."]);
}

#[tokio::test]
async fn superseded_turn_aborts_stale_retry_when_automated_turn_follows() {
    let mut terminal = Terminal::new("claude").await;
    // Host counts person turn 1 before its transcript is flushed.
    terminal.turns = 1;
    terminal.shows(true).await;
    // Before retry completes, automated turn 2 finishes and flushes instead.
    terminal.turn(&["Automated task"], "Automated answer.");
    terminal.shows(false).await;
    assert_eq!(terminal.told().await, [""; 0]);
}

#[tokio::test]
async fn non_person_turn_followed_by_delayed_flush_person_turn_alerts_only_the_person_answer() {
    let mut terminal = Terminal::new("claude").await;
    // Turn 1: automated plain-text prompt (e.g. `hmux send-keys`), Host marks false.
    terminal.turn(&["Run the nightly check"], "Automated check passed.");
    assert_eq!(terminal.pass(false).await, [""; 0]);
    // Person starts Turn 2 (Watch observes `working`, which baselines Turn 1's key).
    terminal.shows_activity("working", false).await;
    assert_eq!(terminal.told().await, [""; 0]);
    // Host counts Turn 2 as person-typed before Turn 2's JSONL flushes.
    terminal.begins(&["Fix the build"]);
    terminal.write();
    terminal.shows(true).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    terminal.ends("Person answer.");
    assert_eq!(terminal.told().await, ["Person answer."]);
}

#[tokio::test]
async fn dure_send_turn_followed_by_delayed_flush_person_turn_retries_and_alerts_person_answer() {
    let mut terminal = Terminal::new("claude").await;
    // Turn 1: `dure send`, Host marks false; no intermediate `working` poll.
    terminal.turn(
        &["[dure send · from lead · reply with dure send]\nCheck status"],
        "Status ok.",
    );
    assert_eq!(terminal.pass(false).await, [""; 0]);
    // Turn 2: person prompt, Host reports Turn 2 before flush.
    terminal.begins(&["Fix the build"]);
    terminal.write();
    terminal.shows(true).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    terminal.ends("Person answer.");
    assert_eq!(terminal.told().await, ["Person answer."]);
}

#[tokio::test]
async fn damaged_answer_alerts_record_starts_fresh_without_panicking() {
    let mut terminal = Terminal::new("claude").await;
    fs::write(terminal.home.join("answer-alerts.json"), "{not json").unwrap();
    terminal.restart().await;
    assert_eq!(terminal.pass(false).await, [""; 0]);
    terminal.later(SECOND);
    terminal.turn(&["After damage"], "Recovered.");
    assert_eq!(terminal.pass(true).await, ["Recovered."]);
}

#[test]
fn first_line_picks_first_visible_line_and_redacts_secrets() {
    assert_eq!(
        first_line("\n  \n  All tests passed.\nSecond line"),
        Some("All tests passed.".to_string())
    );
    assert_eq!(first_line("   \n\t\n"), None);
    let shown = first_line("token sk-ant-api03-abcdefghijklmnopqrstuvwxyz1234567890").unwrap();
    assert!(!shown.contains("abcdefghijklmnopqrstuvwxyz"));
}

#[test]
fn typed_by_the_person_ignores_provider_inputs_and_requires_all_taken_prompts() {
    let make = |inputs: Vec<Input>| Completed {
        key: "k".into(),
        started_at_ms: Some(1),
        finished_at_ms: Some(2),
        inputs,
        inputs_complete: true,
        earlier: Vec::new(),
        response: Some("ok".into()),
        chat_turn_id: None,
        initial_prompt_digest: None,
    };
    let input = |origin, taken, by_person| Input {
        client_message_id: None,
        origin,
        taken,
        by_person,
    };
    assert!(typed_by_the_person(&make(vec![
        input(InputOrigin::Provider, true, false),
        input(InputOrigin::Unattributed, true, true),
    ])));
    assert!(!typed_by_the_person(&make(vec![input(
        InputOrigin::Provider,
        true,
        false
    )])));
    assert!(!typed_by_the_person(&make(vec![
        input(InputOrigin::Unattributed, true, true),
        input(InputOrigin::AgentMessage, true, false),
    ])));
}

#[tokio::test]
async fn terminal_answer_alerts_carry_their_own_turn_count() {
    let mut terminal = Terminal::new("claude").await;
    terminal.turn(&["First question"], "First answer.");
    terminal.shows(true).await;
    let first = terminal.told_events().await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].text, "First answer.");
    assert_eq!(
        first[0].turn,
        Some(NoticeTurn {
            terminal_epoch: "a-terminal".into(),
            turns: 1,
        })
    );

    // A second turn written slightly after the Host counts it still carries
    // the exact count captured when the turn was looked for.
    terminal.later(SECOND);
    terminal.begins(&["Second question"]);
    terminal.write();
    terminal.shows(true).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    terminal.ends("Second answer.");
    let second = terminal.told_events().await;
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].text, "Second answer.");
    assert_eq!(
        second[0].turn,
        Some(NoticeTurn {
            terminal_epoch: "a-terminal".into(),
            turns: 2,
        })
    );
}
