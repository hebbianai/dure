//! A managed agent's question, answered from outside the terminal: by the key
//! of its dialog (#1730), or by answers for the hook that reported it and
//! waits for them (#2359).
use super::*;
use hmux_client::ObserverEvent;
use hmux_host::local_protocol::{AgentQuestionAnswer, AgentStateReportCausality};
use hmux_runtime_contract::{MANAGED_QUESTION_WAIT_BROKER_SUBCOMMAND, ManagedQuestionWaitRequest};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::process::Child;
use std::sync::mpsc;

#[path = "question_hook.rs"]
mod question_hook;

/// A provider whose program asks which database once `$1.open` appears, in
/// the question dialog Claude Code draws, named `QUESTION_DIALOG_NAME`, and
/// writes the first key it gets to `$1`.
const QUESTION_DIALOG_PROVIDER: &str = r#"stty raw -echo
     rule() { printf "$1%.0s" $(seq 80); }
     while [ ! -e "$1.open" ]; do sleep 0.02; done
     printf '\033[2J\033[H'; rule ─
     printf '\r\n  Ask · Database\r\n\r\n  Which database?\r\n  ❯ 1. PostgreSQL\r\n       Relational\r\n'
     printf '    2. SQLite\r\n    3. Type something else\r\n\r\n  ↑/↓ to navigate · enter to select · esc to cancel'
     printf '\033[5;3H\033]7501;state=blocked:kind=question:msg=%s\007' \
       YW5zd2VyOiBXaGljaCBkYXRhYmFzZT8gKFBvc3RncmVTUUwgwrcgU1FMaXRlKQ==
     answer=$(dd bs=1 count=1 2>/dev/null); printf '%s' "$answer" > "$1"
     printf '\033[2J\033[HQUESTION_ANSWER:%s\r\n' "$answer"; exec sleep 120"#;

/// The name of that dialog.
const QUESTION_DIALOG_NAME: &str = "answer: Which database? (PostgreSQL · SQLite)";

#[test]
fn a_resume_choice_takes_one_enter_for_the_summary() {
    resume_choice("resume-summary", hmux_client::ResumeChoice::Summary, b"\r");
}

#[test]
fn a_resume_choice_takes_one_digit_for_the_full_conversation() {
    resume_choice("resume-full", hmux_client::ResumeChoice::Full, b"2");
}

fn resume_choice(label: &str, choice: hmux_client::ResumeChoice, expected: &[u8]) {
    let script = r#"stty raw -echo
        while [ ! -e "$1.open" ]; do sleep 0.02; done
        printf '\033[2J\033[H  ❯ 1. Resume from summary (instant, recommended)\r\n'
        printf "    2. Resume full session as-is\r\n    3. Don't ask again\r\n\r\n"
        printf '  enter to confirm · esc to cancel\033]7501;state=blocked:app=claude-code\007'
        dd bs=1 count=1 2>/dev/null > "$1"
        printf '\033[2J\033[H\033]7501;state=idle:app=claude-code\007RESUMED'
        exec sleep 120"#;
    let fixture = UnixAgentPromptFixture::with_launch(
        label,
        script,
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| request,
    );
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    let deadline = Instant::now() + STATE_WAIT;
    let id = loop {
        if let Some(id) = fixture.projected_attention_id() {
            break id;
        }
        assert!(Instant::now() < deadline, "the menu never raised a wait");
        thread::sleep(Duration::from_millis(50));
    };
    let catalog = LocalSessionCatalog::new(&fixture.discovery_root);
    let pick = |admitted| {
        TerminalSurfaceAttachment::answer_local_resume(
            &catalog,
            &fixture.expected_fence,
            &id,
            choice,
            Duration::from_secs(3),
            || admitted,
        )
        .map(drop)
        .map_err(|error| error.code().to_owned())
    };
    // A provider question with the same words cannot act as a resume card.
    let ordinary = TerminalSurfaceAttachment::answer_local_question(
        &catalog,
        &fixture.expected_fence,
        &id,
        "Resume this long conversation?",
        "Resume full session as-is",
        &[("1", "Digit1"), ("2", "Digit2")],
        Duration::from_secs(3),
        || true,
    );
    assert_eq!(
        ordinary.map(drop).unwrap_err().code(),
        "hmux_attention_response_changed"
    );
    assert_eq!(
        pick(false),
        Err("hmux_attention_response_not_admitted".into())
    );
    pick(true).unwrap();
    wait_for_screen_text(fixture.created.session(), &["RESUMED"]);
    assert_eq!(fs::read(&fixture.received_prompt).unwrap(), expected);
    assert_eq!(pick(true), Err("hmux_attention_response_changed".into()));
    fixture.stop(label);
}

/// A managed agent that waits at the dialog of its question.
fn awaiting_question(name: &str) -> (UnixAgentPromptFixture, String) {
    let fixture = UnixAgentPromptFixture::with_provider_script(name, QUESTION_DIALOG_PROVIDER);
    fixture.report_waiting(CONVERSATION);
    let working = AgentStateReport {
        activity: hmux_client::AgentRuntimeActivity::Working,
        causality: event(1),
        ..fixture.waiting_report(Some(CONVERSATION))
    };
    assert_eq!(fixture.report(working), AgentStateReportOutcome::Applied);
    fs::write(fixture.received_prompt.with_extension("open"), "").unwrap();
    wait_for_screen_text(fixture.created.session(), &["Which database?"]);
    let option = |label: &str, description: &str| hmux_client::AgentQuestionOption {
        label: label.into(),
        description: description.into(),
    };
    let attention_id = fixture.report_request(AgentStateReport {
        attention: hmux_client::AgentRuntimeAttention::InputRequired,
        question_request: Some(hmux_client::AgentQuestionRequest {
            questions: vec![hmux_client::AgentQuestion {
                header: "Database".into(),
                question: "Which database?".into(),
                options: vec![option("PostgreSQL", "Relational"), option("SQLite", "")],
                multi_select: false,
                other_answer: true,
            }],
            dialog: Some(hmux_client::AgentApprovalDialog {
                name: QUESTION_DIALOG_NAME.into(),
                drawing: None,
                terminal_only: false,
            }),
            drawing: Some(Box::new(hmux_client::AgentQuestionDialogDrawing {
                title: "Ask · Database".into(),
                other_option: Some("Type something else".into()),
                hint: "enter to select".into(),
                keys: vec!["1".into(), "2".into()],
            })),
            ..Default::default()
        }),
        causality: event(2),
        ..fixture.waiting_report(Some(CONVERSATION))
    });
    (fixture, attention_id)
}

/// A card picks an option of a managed agent's pending question through the
/// person's input authority: the provider receives that option's key once.
/// An option the question does not offer is refused with nothing written,
/// and a second answer is refused because key input has reached the PTY since
/// the question was raised (#1730).
#[test]
fn a_pending_question_is_answered_once_from_outside_the_terminal() {
    let (fixture, attention_id) = awaiting_question("question-answer");
    let pick_if = |option: &str, admitted: bool| {
        TerminalSurfaceAttachment::answer_local_question(
            &LocalSessionCatalog::new(&fixture.discovery_root),
            &fixture.expected_fence,
            &attention_id,
            "Which database?",
            option,
            &[("1", "Digit1"), ("2", "Digit2")],
            Duration::from_secs(3),
            || admitted,
        )
        .map(drop)
        .map_err(|error| error.code().to_owned())
    };
    let pick = |option: &str| pick_if(option, true);

    assert_eq!(
        pick_if("SQLite", false),
        Err("hmux_attention_response_not_admitted".into()),
        "the caller's last look turns it down"
    );
    assert_eq!(pick("MySQL"), Err("hmux_attention_response_changed".into()));
    pick("SQLite").expect("the card's answer must reach the pending question");
    wait_for_screen_text(fixture.created.session(), &["QUESTION_ANSWER:2"]);
    assert_eq!(fs::read_to_string(&fixture.received_prompt).unwrap(), "2");
    assert_eq!(
        pick("SQLite"),
        Err("hmux_attention_response_changed".into()),
        "a question is answered at most once"
    );
    fixture.stop("question-answer");
}

/// `sequence` of the turn whose question is event 2.
fn event(sequence: u64) -> Option<AgentStateReportCausality> {
    Some(AgentStateReportCausality {
        sequence,
        work_id: Some("turn-1".into()),
    })
}

const CONVERSATION: &str = "conversation-question";

/// An agent that asked two questions in event 2, in no dialog the Host can
/// see. Its program writes what it reads to `received_prompt`.
fn asked_two_questions(name: &str) -> (UnixAgentPromptFixture, String) {
    let fixture = UnixAgentPromptFixture::new(name);
    fixture.report_waiting(CONVERSATION);
    let working = AgentStateReport {
        activity: hmux_client::AgentRuntimeActivity::Working,
        causality: event(1),
        ..fixture.waiting_report(Some(CONVERSATION))
    };
    assert_eq!(fixture.report(working), AgentStateReportOutcome::Applied);
    let question = |text: &str, labels: &[&str], multi_select| hmux_client::AgentQuestion {
        header: String::new(),
        question: text.into(),
        options: labels
            .iter()
            .map(|label| hmux_client::AgentQuestionOption {
                label: (*label).into(),
                description: String::new(),
            })
            .collect(),
        multi_select,
        other_answer: true,
    };
    let attention_id = fixture.report_request(AgentStateReport {
        attention: hmux_client::AgentRuntimeAttention::InputRequired,
        question_request: Some(hmux_client::AgentQuestionRequest {
            questions: vec![
                question("Which database?", &["PostgreSQL", "SQLite"], false),
                question("Which checks?", &["Lint", "Tests", "Types"], true),
            ],
            ..Default::default()
        }),
        causality: event(2),
        ..fixture.waiting_report(Some(CONVERSATION))
    });
    (fixture, attention_id)
}

fn answer(question: &str, labels: &[&str], own_words: Option<&str>) -> AgentQuestionAnswer {
    AgentQuestionAnswer {
        question: question.into(),
        labels: labels.iter().map(ToString::to_string).collect(),
        own_words: own_words.map(Into::into),
    }
}

/// Answers to both questions of `asked_two_questions`.
fn both_answers() -> Vec<AgentQuestionAnswer> {
    vec![
        answer("Which database?", &["SQLite"], None),
        answer("Which checks?", &["Types", "Lint"], Some("and the docs")),
    ]
}

/// The outcome of `both_answers`, as the hook reads it.
fn both_answered() -> Value {
    json!({"state": "completed", "payload": {"state": "answered", "answers": [
        {"question": "Which database?", "labels": ["SQLite"]},
        {"question": "Which checks?", "labels": ["Types", "Lint"], "own_words": "and the docs"},
    ]}})
}

fn no_answers(reason: &str) -> Value {
    json!({"state": "completed", "payload": {"state": "not_answered", "reason": reason}})
}

fn hand_over(
    fixture: &UnixAgentPromptFixture,
    attention_id: &str,
    answers: &[AgentQuestionAnswer],
) -> Result<(), String> {
    TerminalSurfaceAttachment::hand_over_local_answers(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &fixture.expected_fence,
        attention_id,
        answers,
        STATE_WAIT,
    )
    .map(drop)
    .map_err(|error| error.code().to_owned())
}

/// What a hook starts to wait for its answers, beside itself.
struct Waiting {
    broker: Child,
    response: mpsc::Receiver<Value>,
}

impl Waiting {
    fn start(fixture: &UnixAgentPromptFixture, sequence: u64) -> Self {
        let mut broker = isolated_managed_runtime_command()
            .arg(MANAGED_QUESTION_WAIT_BROKER_SUBCOMMAND)
            .env(hmux_client::DISCOVERY_ROOT_ENV, &fixture.discovery_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let request =
            ManagedQuestionWaitRequest::new(fixture.expected_fence.clone(), sequence).unwrap();
        write_json_frame(&mut broker.stdin.take().unwrap(), &request).unwrap();
        let mut stdout = broker.stdout.take().unwrap();
        let (sender, response) = mpsc::channel();
        thread::spawn(move || {
            if let Ok(read) = read_json_frame(&mut stdout) {
                let _ = sender.send(read);
            }
        });
        Self { broker, response }
    }

    /// The one result it prints, after which it ends.
    fn result(mut self) -> Value {
        let result = self.response.recv_timeout(STATE_WAIT).unwrap();
        assert!(self.broker.wait().unwrap().success());
        result
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = self.broker.kill();
        let _ = self.broker.wait();
    }
}

/// A reader of the attention that was there before, as a phone's list is.
fn reader(fixture: &UnixAgentPromptFixture) -> LocalSessionObserver {
    let descriptor = fixture.created.session().descriptor();
    LocalSessionObserver::connect(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &SessionSelector::new(
            &descriptor.session_id,
            Some(descriptor.workspace_id.clone()),
        ),
        ObserverAttachOptions::default(),
    )
    .unwrap()
}

fn takes_answers(state: &hmux_client::AgentRuntimeStateDescriptor) -> bool {
    let request = state.question_request.as_deref();
    request.is_some_and(|request| request.takes_answers)
}

/// Why the wait never got the Host's word, if it did not.
fn refused(result: &Value) -> Option<&str> {
    (result["state"] == "refused").then(|| result["payload"]["code"].as_str().unwrap())
}

/// Waits until readers of the attention see whether its question takes
/// answers.
fn wait_until_takes_answers(fixture: &UnixAgentPromptFixture, expected: bool) {
    let deadline = Instant::now() + STATE_WAIT;
    loop {
        let reader = reader(fixture);
        let state = reader
            .attachment()
            .initial_snapshot
            .agent_runtime_state
            .clone();
        reader.detach().unwrap();
        if takes_answers(&state.unwrap()) == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "takes_answers did not become {expected}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

/// A hook that waits for the question of event 2.
fn waiting_hook(fixture: &UnixAgentPromptFixture) -> Waiting {
    let hook = Waiting::start(fixture, 2);
    wait_until_takes_answers(fixture, true);
    hook
}

fn received(fixture: &UnixAgentPromptFixture) -> String {
    fs::read_to_string(&fixture.received_prompt).unwrap_or_default()
}

fn press(fixture: &UnixAgentPromptFixture, key: &str, code: &str) {
    let mut person = fixture.writer();
    person
        .send_key_confirmed(key.into(), code.into(), 0, false, STATE_WAIT)
        .unwrap();
    person.detach().unwrap();
}

#[test]
fn a_persons_answers_reach_the_waiting_hook_once() {
    let (fixture, attention_id) = asked_two_questions("answers-handed-over");
    assert_eq!(
        hand_over(&fixture, &attention_id, &both_answers()),
        Err("hmux_question_answers_not_taken".into()),
        "before a hook waits"
    );
    let mut reader = reader(&fixture);
    let mut next = || loop {
        // The next change of what it takes, and of nothing else.
        let event = reader.read_event().unwrap().expect("the Host runs");
        if let ObserverEvent::AgentRuntimeState(state) = event {
            assert_eq!(state.attention_id.as_ref(), Some(&attention_id));
            return takes_answers(&state);
        }
    };
    let hook = Waiting::start(&fixture, 2);
    assert!(next(), "a reader learns that a hook waits");

    hand_over(&fixture, &attention_id, &both_answers()).unwrap();
    assert_eq!(hook.result(), both_answered());
    assert!(!next(), "and that its answers were handed over");

    assert_eq!(
        hand_over(&fixture, &attention_id, &both_answers()),
        Err("hmux_question_already_answered".into())
    );
    assert_eq!(
        Waiting::start(&fixture, 2).result(),
        no_answers("already_answered")
    );
    assert_eq!(received(&fixture), "", "the terminal got no key");
    fixture.stop("answers-handed-over");
}

#[test]
fn answers_that_do_not_match_the_question_never_reach_its_hook() {
    let (fixture, attention_id) = asked_two_questions("answers-mismatch");
    let hook = waiting_hook(&fixture);
    let with_first = |first| vec![first, both_answers().remove(1)];
    for (answers, code) in [
        (
            with_first(answer("Which database should it use?", &["SQLite"], None)),
            "hmux_question_answer_unknown_question",
        ),
        (
            with_first(answer("Which database?", &["MySQL"], None)),
            "hmux_question_answer_unknown_label",
        ),
        (
            with_first(answer("Which database?", &["SQLite", "PostgreSQL"], None)),
            "hmux_question_answer_too_many_choices",
        ),
        (
            with_first(answer("Which database?", &[], Some(" "))),
            "hmux_question_answer_empty",
        ),
        (
            vec![both_answers().remove(0)],
            "hmux_question_answer_missing_question",
        ),
    ] {
        assert_eq!(
            hand_over(&fixture, &attention_id, &answers),
            Err(code.into())
        );
    }
    assert_eq!(
        hand_over(&fixture, "another-attention", &both_answers()),
        Err("hmux_attention_response_changed".into())
    );
    assert!(
        hook.response.try_recv().is_err(),
        "nothing reached the hook"
    );
    hand_over(&fixture, &attention_id, &both_answers()).unwrap();
    assert_eq!(hook.result(), both_answered());
    fixture.stop("answers-mismatch");
}

#[test]
fn the_first_key_releases_the_waiting_hook_and_reaches_the_terminal() {
    let (fixture, attention_id) = asked_two_questions("answers-key");
    let hook = waiting_hook(&fixture);
    press(&fixture, "y", "KeyY");
    assert_eq!(hook.result(), no_answers("terminal_input"));
    assert_eq!(
        hand_over(&fixture, &attention_id, &both_answers()),
        Err("hmux_attention_response_changed".into())
    );
    assert_eq!(
        Waiting::start(&fixture, 2).result(),
        no_answers("terminal_input"),
        "a hook that comes after the key"
    );
    wait_until_takes_answers(&fixture, false);
    press(&fixture, "Enter", "Enter");
    let deadline = Instant::now() + STATE_WAIT;
    while received(&fixture) != "y\n" {
        assert!(Instant::now() < deadline, "{:?}", received(&fixture));
        thread::sleep(Duration::from_millis(20));
    }
    fixture.stop("answers-key");
}

#[test]
fn only_the_hook_of_the_open_question_waits_and_only_one() {
    let (fixture, attention_id) = asked_two_questions("answers-two-hooks");
    let hook = waiting_hook(&fixture);
    assert_eq!(
        Waiting::start(&fixture, 2).result(),
        no_answers("already_waiting")
    );
    assert_eq!(
        Waiting::start(&fixture, 1).result(),
        no_answers("question_not_open"),
        "another event's"
    );
    hand_over(&fixture, &attention_id, &both_answers()).unwrap();
    assert_eq!(hook.result(), both_answered());
    fixture.stop("answers-two-hooks");

    let (fixture, _) = awaiting_approval("answers-approval");
    assert_eq!(
        Waiting::start(&fixture, 2).result(),
        no_answers("question_not_open"),
        "an approval's"
    );
    fixture.stop("answers-approval");
}

#[test]
fn a_question_that_closes_releases_its_hook() {
    let (fixture, attention_id) = asked_two_questions("answers-closed");
    let hook = waiting_hook(&fixture);
    let working = AgentStateReport {
        activity: hmux_client::AgentRuntimeActivity::Working,
        causality: event(3),
        ..fixture.waiting_report(Some(CONVERSATION))
    };
    assert_eq!(fixture.report(working), AgentStateReportOutcome::Applied);
    assert_eq!(hook.result(), no_answers("question_closed"));
    assert_eq!(
        hand_over(&fixture, &attention_id, &both_answers()),
        Err("hmux_attention_response_changed".into())
    );
    assert_eq!(
        Waiting::start(&fixture, 2).result(),
        no_answers("question_not_open")
    );
    fixture.stop("answers-closed");
}

#[test]
fn a_hook_of_another_generation_is_refused() {
    let (mut fixture, _) = asked_two_questions("answers-stale");
    let current = fixture.expected_fence.clone();
    fixture.expected_fence.terminal_epoch = "terminal-stale".into();
    let result = Waiting::start(&fixture, 2).result();
    assert_eq!(
        refused(&result),
        Some("hmux_agent_state_report_source_mismatch")
    );
    fixture.expected_fence = current;
    fixture.stop("answers-stale");
}

/// An ordinary end of the session, and a Host that is killed.
#[test]
fn a_waiting_hook_ends_with_its_host() {
    let (fixture, _) = asked_two_questions("answers-stopped");
    let hook = waiting_hook(&fixture);
    fixture.stop("answers-stopped");
    // Its last word, unless the Host was gone before that was read.
    let result = hook.result();
    assert!(
        result == no_answers("question_closed")
            || refused(&result) == Some("hmux_question_wait_host_gone"),
        "{result}"
    );

    let (fixture, _) = asked_two_questions("answers-killed");
    let hook = waiting_hook(&fixture);
    let host = &fixture.created.session().descriptor().host_process;
    assert_eq!(
        probe_local_process_generation(host).unwrap(),
        LocalProcessGenerationStatus::Live
    );
    let host_pid = libc::pid_t::try_from(host.process_id).unwrap();
    // SAFETY: the Host this test started, live as its exact generation.
    assert_eq!(unsafe { libc::kill(host_pid, libc::SIGKILL) }, 0);
    let result = hook.result();
    assert!(refused(&result).is_some(), "{result}");
}

/// A hook killed at its time limit can not stop what it started. That ends
/// by itself, and the question takes no answers any more.
#[test]
fn a_wait_ends_with_the_process_that_started_it() {
    let (fixture, attention_id) = asked_two_questions("answers-parent");
    let request = fixture.marker("request");
    let response = fixture.marker("response");
    let mut written = fs::File::create(&request).unwrap();
    let wait = ManagedQuestionWaitRequest::new(fixture.expected_fence.clone(), 2).unwrap();
    write_json_frame(&mut written, &wait).unwrap();
    let mut hook = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#""$1" "$2" < "$3" > "$4" & echo started; read -r _"#)
        .arg("--")
        .arg(env!("CARGO_BIN_EXE_hmux-runtime"))
        .arg(MANAGED_QUESTION_WAIT_BROKER_SUBCOMMAND)
        .args([&request, &response])
        .env_remove(MANAGED_REHOST_SOURCE_DISCOVERY_ROOT_ENV)
        .env(hmux_client::DISCOVERY_ROOT_ENV, &fixture.discovery_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut started = String::new();
    BufReader::new(hook.stdout.take().unwrap())
        .read_line(&mut started)
        .unwrap();
    assert_eq!(started, "started\n");
    wait_until_takes_answers(&fixture, true);

    drop(hook.stdin.take());
    hook.wait().unwrap();
    wait_until_takes_answers(&fixture, false);
    assert_eq!(
        hand_over(&fixture, &attention_id, &both_answers()),
        Err("hmux_question_answers_not_taken".into())
    );
    assert_eq!(fs::read(&response).unwrap(), b"", "it ends without a word");
    // The question is still open, for the terminal or another hook.
    let next = waiting_hook(&fixture);
    hand_over(&fixture, &attention_id, &both_answers()).unwrap();
    assert_eq!(next.result(), both_answered());
    fixture.stop("answers-parent");
}

/// A client that knows only keys answers as before while a hook waits, and
/// its key releases the hook.
#[test]
fn an_older_clients_key_still_answers_while_a_hook_waits() {
    let (fixture, attention_id) = awaiting_question("answers-older-client");
    let hook = waiting_hook(&fixture);
    TerminalSurfaceAttachment::answer_local_question(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &fixture.expected_fence,
        &attention_id,
        "Which database?",
        "SQLite",
        &[("1", "Digit1"), ("2", "Digit2")],
        STATE_WAIT,
        || true,
    )
    .expect("the key must reach the pending question");
    wait_for_screen_text(fixture.created.session(), &["QUESTION_ANSWER:2"]);
    assert_eq!(received(&fixture), "2");
    assert_eq!(hook.result(), no_answers("terminal_input"));
    fixture.stop("answers-older-client");
}
