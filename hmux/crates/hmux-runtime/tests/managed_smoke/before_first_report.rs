//! A message to an agent started again on its conversation whose provider
//! reports nothing until its first turn, as agy does (#4104). The Host knows
//! the conversation from the launch alone and takes the prompt once the
//! program itself says that it rests. An older Host refuses it, and the sender
//! then writes it draft-guarded where the same holds. While the program says
//! nothing, or that it waits at its sign-in, or the person has unsent text,
//! nothing is written.

use super::*;
use hmux_client::{TerminalAgentPromptError, TerminalAgentPromptReceipt};

const CONVERSATION: &str = "conversation-resumed";
const IDLE: &str = "\x1b]7501;state=idle:app=antigravity\x07";
/// "Approve plan", as agy reports an artifact review left open on resume.
const REVIEW: &str = "\x1b]7501;state=blocked:kind=permission:app=antigravity:title=R2FyZGVuIE5vdGVz:msg=QXBwcm92ZSBwbGFu\x07";
/// "Sign in required", as agy reports it.
const SIGN_IN: &str =
    "\x1b]7501;state=blocked:kind=auth:app=antigravity:msg=U2lnbiBpbiByZXF1aXJlZA==\x07";

/// Shows what the test writes to `agy.shows` and repeats each line it reads.
#[test]
#[ignore = "launched as the provider by the tests below"]
fn silent_agy_fixture_provider() {
    let program = std::path::PathBuf::from(std::env::args_os().next().unwrap());
    if program.file_name().is_none_or(|name| name != "agy") {
        return;
    }
    thread::spawn(|| {
        for line in std::io::stdin().lines() {
            println!("RECEIVED:{}", line.unwrap());
        }
    });
    if program.with_extension("probed").exists() {
        println!("STARTED");
    } else {
        println!("\x1b]7501;?\x07STARTED");
    }
    let mut shown = String::new();
    loop {
        let shows = fs::read_to_string(program.with_extension("shows")).unwrap_or_default();
        if shows != shown {
            println!("{shows}");
            shown = shows;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

struct Resumed {
    _programs: tempfile::TempDir,
    program: std::path::PathBuf,
    fixture: UnixAgentPromptFixture,
}

impl Resumed {
    fn start(label: &str) -> Self {
        Self::launch(label, false)
    }

    fn launch(label: &str, early_idle: bool) -> Self {
        let programs = tempfile::tempdir().unwrap();
        // The Host sees an agent by its program's name.
        let program = programs.path().join("agy");
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &program).unwrap();
        // The stand-in draws its first screen before process inspection
        // can identify it. Read the nine-byte probe reply in raw mode, then
        // hold the shell until an inspection has passed that screen.
        let probed = program.with_extension("probed");
        let start = if early_idle {
            format!(
                "stty raw -echo; printf '\\033]7501;?\\007'; \
                 dd bs=1 count=9 >/dev/null 2>&1; stty sane -echo; \
                 printf '{IDLE}EARLY_IDLE\\n'; \
                 while [ ! -f '{}' ]; do sleep 0.05; done; ",
                probed.display()
            )
        } else {
            String::new()
        };
        let fixture = UnixAgentPromptFixture::with_launch(
            label,
            &format!(
                "{start}exec '{}' --ignored --exact before_first_report::silent_agy_fixture_provider --nocapture",
                program.display()
            ),
            std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
            "antigravity",
            |request| {
                request
                    .with_conversation_identity(conversation(CONVERSATION))
                    .unwrap()
                    .with_required_managed_stop_request_version(
                        hmux_client::MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
                    )
                    .unwrap()
            },
        );
        if early_idle {
            wait_for_screen_text(fixture.created.session(), &["EARLY_IDLE"]);
            let deadline = Instant::now() + STATE_WAIT;
            loop {
                let observer = fixture.writer();
                let through = observer
                    .initial_agent_identity()
                    .unwrap()
                    .observed_through_output_seq
                    .parse::<u64>()
                    .unwrap();
                let drawn = observer.current_frame().through_output_seq();
                observer.detach().unwrap();
                if through >= drawn {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "no inspection after the idle report"
                );
                thread::sleep(Duration::from_millis(50));
            }
            fs::write(probed, b"").unwrap();
        }
        wait_for_screen_text(fixture.created.session(), &["STARTED"]);
        Self {
            _programs: programs,
            program,
            fixture,
        }
    }

    fn runtime(&self) -> Option<hmux_client::AgentRuntimeStateDescriptor> {
        let observer = self.fixture.writer();
        let runtime = observer.initial_agent_runtime_state().cloned();
        observer.detach().unwrap();
        runtime
    }

    /// Waits until the Host sees the agent run, with the program's status as
    /// `status` writes it.
    fn shows(&self, status: &str) {
        let staged = self.program.with_extension("staged");
        fs::write(&staged, status).unwrap();
        fs::rename(&staged, self.program.with_extension("shows")).unwrap();
        let expected = status
            .contains("state=")
            .then(|| if status == IDLE { "Idle" } else { "Blocked" }.to_string());
        let deadline = Instant::now() + STATE_WAIT;
        loop {
            let runtime = self.runtime();
            if let Some(runtime) = runtime.as_ref().filter(|runtime| {
                runtime.lifecycle == hmux_client::AgentRuntimeLifecycle::Running
                    && runtime
                        .program_status
                        .as_ref()
                        .map(|program| format!("{:?}", program.state))
                        == expected
            }) {
                assert_ne!(
                    runtime.source,
                    hmux_client::AgentRuntimeStateSource::ProviderEvent
                );
                return;
            }
            assert!(Instant::now() < deadline, "{expected:?}: {runtime:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The Host's own answer to the prompt.
    fn asks_the_host(
        &self,
        prompt: &str,
        on: &str,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let mut surface = self.fixture.surface();
        let sent = surface.send_existing_agent_prompt_confirmed(
            prompt.into(),
            &conversation(on),
            true,
            Duration::from_secs(5),
        );
        surface.detach().unwrap();
        sent
    }

    /// Sends as Work does.
    fn sends(&self, prompt: &str, on: &str) -> Result<(), (String, &'static str)> {
        self.asks_the_host(prompt, on)
            .or_else(|refused| {
                TerminalSurfaceAttachment::send_local_agent_prompt_before_first_report(
                    &LocalSessionCatalog::new(&self.fixture.discovery_root),
                    &self.fixture.expected_fence,
                    &conversation(on),
                    prompt,
                    refused,
                    Duration::from_secs(5),
                )
            })
            .map(drop)
            .map_err(|error| (error.code().to_string(), error.delivery_state()))
    }

    fn screen(&self) -> String {
        let observer = self.fixture.writer();
        let text = observer.current_frame().text().to_owned();
        observer.detach().unwrap();
        text
    }
}

fn conversation(id: &str) -> ProviderConversationIdentitySeed {
    ProviderConversationIdentitySeed::new("antigravity", id).unwrap()
}

fn refused(code: &str) -> Result<(), (String, &'static str)> {
    Err((code.to_string(), "not_written"))
}

#[test]
fn three_waiting_work_messages_reach_the_resumed_shell_agent_after_one_idle() {
    let label = "work-resume-early-idle";
    let resumed = Resumed::launch(label, true);
    let deadline = Instant::now() + STATE_WAIT;
    while resumed.runtime().is_none() {
        assert!(Instant::now() < deadline, "the agent was never seen");
        thread::sleep(Duration::from_millis(50));
    }
    let runtime = resumed.runtime().unwrap();
    assert_eq!(
        runtime.source,
        hmux_client::AgentRuntimeStateSource::ProcessLifecycle
    );
    assert_eq!(
        runtime.program_status.as_ref().map(|status| status.state),
        Some(hmux_host::local_protocol::ProgramStatusState::Idle),
        "the one idle was lost"
    );
    let waiting = ["work-one", "work-two", "work-three"];
    for word in waiting {
        let mut surface = resumed.fixture.surface();
        surface
            .send_existing_agent_message_confirmed(
                word.into(),
                &conversation(CONVERSATION),
                true,
                None,
                None,
                Duration::from_secs(5),
            )
            .unwrap_or_else(|error| panic!("{word}: {error:?}"));
        surface.detach().unwrap();
        wait_for_screen_text(
            resumed.fixture.created.session(),
            &[&format!("RECEIVED:{word}")],
        );
        // The provider first names the conversation after reading input.
        // Re-arm with a waiting hook as in the existing prompt smoke.
        let mut report = resumed.fixture.waiting_report(Some(CONVERSATION));
        report.conversation_identity.as_mut().unwrap().provider_id = "antigravity".into();
        assert_eq!(
            resumed.fixture.report(report),
            AgentStateReportOutcome::Applied
        );
    }
    let screen = resumed.screen();
    let received: Vec<_> = screen
        .lines()
        .filter_map(|line| line.trim().strip_prefix("RECEIVED:"))
        .collect();
    assert_eq!(received, waiting);
    resumed.fixture.stop(label);
}

#[test]
fn a_message_goes_in_once_the_program_says_it_rests() {
    let label = "before-first-report";
    let resumed = Resumed::start(label);
    let changed = refused("hmux_agent_prompt_runtime_changed");
    resumed.shows("SOMETHING_THE_PROGRAM_DOES_NOT_NAME");
    assert_eq!(resumed.sends("while silent", CONVERSATION), changed);
    resumed.shows(SIGN_IN);
    assert_eq!(resumed.sends("at the sign-in", CONVERSATION), changed);
    resumed.shows(IDLE);
    assert_eq!(resumed.sends("to another", "conversation-other"), changed);

    resumed.asks_the_host("the message", CONVERSATION).unwrap();
    wait_for_screen_text(resumed.fixture.created.session(), &["RECEIVED:the message"]);
    assert_eq!(resumed.screen().matches("RECEIVED:").count(), 1);
    resumed.fixture.stop(label);
}

/// The wake to the agent's inbox, as a backend writes it.
#[test]
fn an_inbox_wake_goes_in_once_the_program_says_it_rests() {
    let label = "before-first-report-wake";
    let resumed = Resumed::start(label);
    let wakes = |wake: &str| {
        let mut surface = resumed.fixture.surface();
        let sent = surface.send_existing_agent_message_confirmed(
            wake.into(),
            &conversation(CONVERSATION),
            false,
            None,
            None,
            Duration::from_secs(5),
        );
        surface.detach().unwrap();
        sent.map(drop)
            .map_err(|error| (error.code().to_string(), error.delivery_state()))
    };
    let changed = refused("hmux_agent_prompt_runtime_changed");
    resumed.shows("SOMETHING_THE_PROGRAM_DOES_NOT_NAME");
    assert_eq!(wakes("while silent"), changed);
    resumed.shows(SIGN_IN);
    assert_eq!(wakes("at the sign-in"), changed);
    resumed.shows(IDLE);
    assert_eq!(wakes("the wake"), Ok(()));
    wait_for_screen_text(resumed.fixture.created.session(), &["RECEIVED:the wake"]);
    assert_eq!(resumed.screen().matches("RECEIVED:").count(), 1);
    resumed.fixture.stop(label);
}

/// The sender's own step, for a Host that refuses whatever the program says.
#[test]
fn a_message_an_older_host_refuses_goes_in_draft_guarded() {
    let label = "before-first-report-older-host";
    let resumed = Resumed::start(label);
    resumed.shows(SIGN_IN);
    let refusal = || {
        resumed
            .asks_the_host("the message", CONVERSATION)
            .unwrap_err()
    };
    let (at_the_sign_in, at_rest) = (refusal(), refusal());
    let writes = |refused| {
        TerminalSurfaceAttachment::send_local_agent_prompt_before_first_report(
            &LocalSessionCatalog::new(&resumed.fixture.discovery_root),
            &resumed.fixture.expected_fence,
            &conversation(CONVERSATION),
            "the message",
            refused,
            Duration::from_secs(5),
        )
    };
    assert_eq!(
        writes(at_the_sign_in).unwrap_err().code(),
        "hmux_agent_prompt_runtime_changed"
    );
    resumed.shows(IDLE);
    writes(at_rest).unwrap();
    wait_for_screen_text(resumed.fixture.created.session(), &["RECEIVED:the message"]);
    assert_eq!(resumed.screen().matches("RECEIVED:").count(), 1);
    resumed.fixture.stop(label);
}

/// The person answers the sign-in with Enter. The Host takes that Enter for a
/// turn's start until its lease ends, as this provider reports no turns, and
/// takes the message after that, still with no report. An Enter at the prompt
/// ends the launch's word instead, and so does any Enter for the sender's own
/// step, which can't tell the two apart.
#[test]
fn a_message_goes_in_after_the_person_answered_a_startup_question() {
    let label = "before-first-report-enter";
    let resumed = Resumed::start(label);
    resumed.shows(SIGN_IN);
    let mut person = resumed.fixture.writer();
    person
        .send_key_confirmed(
            "Enter".into(),
            "Enter".into(),
            0,
            false,
            Duration::from_secs(5),
        )
        .unwrap();
    person.detach().unwrap();
    resumed.shows(IDLE);
    assert_eq!(
        resumed.sends("too early", CONVERSATION),
        refused("hmux_agent_prompt_runtime_changed")
    );
    let deadline = Instant::now() + STATE_WAIT;
    while resumed.runtime().unwrap().activity != hmux_client::AgentRuntimeActivity::Waiting {
        assert!(Instant::now() < deadline, "{:?}", resumed.runtime());
        thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(resumed.sends("the message", CONVERSATION), Ok(()));
    wait_for_screen_text(resumed.fixture.created.session(), &["RECEIVED:the message"]);
    assert!(!resumed.screen().contains("too early"));
    resumed.fixture.stop(label);
}

#[test]
fn a_message_never_joins_the_persons_unsent_text() {
    let label = "before-first-report-draft";
    let resumed = Resumed::start(label);
    resumed.shows(IDLE);
    let mut person = resumed.fixture.writer();
    person
        .send_text_confirmed("half a thought".into(), Duration::from_secs(5))
        .unwrap();
    person.detach().unwrap();
    assert_eq!(
        resumed.sends("must not merge", CONVERSATION),
        refused("hmux_input_draft_pending")
    );
    assert!(!resumed.screen().contains("must not merge"));
    resumed.fixture.stop(label);
}

/// Moving this agent to Chat stops it here (#1925), at the state just seen.
#[test]
fn it_may_be_stopped_once_the_program_says_that_it_is_idle() {
    let label = "before-first-report-stop";
    let resumed = Resumed::start(label);
    let stops = |attempt: &str| {
        let observer = LocalSessionObserver::connect(
            &LocalSessionCatalog::new(&resumed.fixture.discovery_root),
            &SessionSelector::new(
                &resumed.fixture.expected_fence.session_id,
                Some(resumed.fixture.expected_fence.workspace_id.clone()),
            ),
            ObserverAttachOptions::default(),
        )
        .unwrap();
        let snapshot = &observer.attachment().initial_snapshot;
        let runtime = snapshot.agent_runtime_state.as_ref().unwrap();
        let seen = ManagedStopQuiescenceFence::new(
            runtime.terminal_epoch.clone(),
            runtime.revision.parse().unwrap(),
            snapshot.sequence_through.parse().unwrap(),
        )
        .unwrap();
        observer.detach().unwrap();
        ManagedSessionStopper::new(&resumed.fixture.runtime, &resumed.fixture.cwd)
            .with_discovery_root(&resumed.fixture.discovery_root)
            .stop(
                exact_managed_stop_request(
                    format!("{label}-{attempt}"),
                    resumed.fixture.created.session().descriptor(),
                )
                .with_expected_quiescence(seen)
                .unwrap(),
            )
            .map(|stopped| stopped.outcome())
            .map_err(|error| error.code().to_string())
    };
    let refused = Err("hmux_managed_stop_refused".to_string());
    resumed.shows("SOMETHING_THE_PROGRAM_DOES_NOT_NAME");
    assert_eq!(stops("silent"), refused);
    resumed.shows(SIGN_IN);
    assert_eq!(stops("sign-in"), refused);
    resumed.shows(IDLE);
    assert!(
        matches!(
            stops("idle"),
            Ok(ManagedStopOutcome::Stopped | ManagedStopOutcome::AlreadyExited)
        ),
        "the Host kept an idle agent"
    );
}

/// A resumed Antigravity agent whose previous turn left an artifact note
/// (`Approve plan`) stays protected until the resumed-turn report frees it,
/// and then admits a quiescence-fenced stop too.
#[test]
fn it_may_be_stopped_once_a_resumed_open_review_is_freed() {
    let label = "before-first-report-resumed-review-stop";
    let resumed = Resumed::start(label);
    let stops = |attempt: &str| {
        let observer = LocalSessionObserver::connect(
            &LocalSessionCatalog::new(&resumed.fixture.discovery_root),
            &SessionSelector::new(
                &resumed.fixture.expected_fence.session_id,
                Some(resumed.fixture.expected_fence.workspace_id.clone()),
            ),
            ObserverAttachOptions::default(),
        )
        .unwrap();
        let snapshot = &observer.attachment().initial_snapshot;
        let runtime = snapshot.agent_runtime_state.as_ref().unwrap();
        let seen = ManagedStopQuiescenceFence::new(
            runtime.terminal_epoch.clone(),
            runtime.revision.parse().unwrap(),
            snapshot.sequence_through.parse().unwrap(),
        )
        .unwrap();
        observer.detach().unwrap();
        ManagedSessionStopper::new(&resumed.fixture.runtime, &resumed.fixture.cwd)
            .with_discovery_root(&resumed.fixture.discovery_root)
            .stop(
                exact_managed_stop_request(
                    format!("{label}-{attempt}"),
                    resumed.fixture.created.session().descriptor(),
                )
                .with_expected_quiescence(seen)
                .unwrap(),
            )
            .map(|stopped| stopped.outcome())
            .map_err(|error| error.code().to_string())
    };
    resumed.shows(REVIEW);
    assert_eq!(
        stops("blocked-review"),
        Err("hmux_managed_stop_refused".to_string()),
        "an unfreed Approve plan review must stay protected"
    );

    let request = serde_json::json!({
        "schema": "hmux-managed-agent-state-report-v1",
        "schemaVersion": 1,
        "expectedFence": resumed.fixture.expected_fence,
        "report": {
            "request_id": "resumed-note-turn",
            "identity_only": false,
            "activity": "waiting",
            "attention": "none",
            "turn_completed": false,
            "turn_completion_id": "turn-before-resume",
        },
    });
    let mut broker = std::process::Command::new(&resumed.fixture.runtime)
        .args(["--no-autostart", "internal-hmux-managed-agent-state-report"])
        .env("HMUX_DISCOVERY_ROOT", &resumed.fixture.discovery_root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    hmux_runtime_contract::write_json_frame(&mut broker.stdin.take().unwrap(), &request).unwrap();
    let output = broker.wait_with_output().unwrap();
    assert!(
        output.status.success() && output.stdout.len() >= 4,
        "resumed-turn broker report failed (status={:?}, stderr={})",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout[4..]).unwrap()["state"],
        "completed"
    );

    let deadline = Instant::now() + STATE_WAIT;
    loop {
        let runtime = resumed.runtime().unwrap();
        if runtime.program_status.as_ref().is_some_and(|status| {
            status.state == hmux_host::local_protocol::ProgramStatusState::Done
        }) {
            assert_eq!(
                runtime.source,
                hmux_client::AgentRuntimeStateSource::ProcessLifecycle
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "resumed review was not freed: {runtime:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    assert!(
        matches!(
            stops("freed-review"),
            Ok(ManagedStopOutcome::Stopped | ManagedStopOutcome::AlreadyExited)
        ),
        "the Host kept an agent whose resumed open review was freed"
    );
}

/// The person opened another conversation in agy, which reports it with its
/// next turn there, in no order. Only the Host's own agy moves the Host.
#[test]
fn the_host_follows_its_own_agy_into_the_conversation_opened_there() {
    let label = "before-first-report-moved";
    let resumed = Resumed::start(label);
    resumed.shows(IDLE);
    let reports = |announced_by: Option<u32>, id: &str| {
        let mut request = serde_json::json!({
            "schema": "hmux-managed-agent-state-report-v1",
            "schemaVersion": 1,
            "expectedFence": resumed.fixture.expected_fence,
            "report": {
                "request_id": "moved", "identity_only": false, "activity": "waiting",
                "attention": "none", "turn_completed": false,
                "conversation_identity": { "provider_id": "antigravity", "conversation_id": id },
            },
        });
        if let Some(process) = announced_by {
            request["announcedByProcess"] = process.into();
        }
        let mut broker = std::process::Command::new(&resumed.fixture.runtime)
            .args(["--no-autostart", "internal-hmux-managed-agent-state-report"])
            .env("HMUX_DISCOVERY_ROOT", &resumed.fixture.discovery_root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        hmux_runtime_contract::write_json_frame(&mut broker.stdin.take().unwrap(), &request)
            .unwrap();
        let output = broker.wait_with_output().unwrap().stdout;
        serde_json::from_slice::<serde_json::Value>(&output[4..]).unwrap()["state"].clone()
    };
    let agy = resumed
        .fixture
        .created
        .session()
        .descriptor()
        .provider_process
        .process_id;
    assert_eq!(reports(None, "conversation-opened"), "refused");
    assert_eq!(
        reports(Some(std::process::id()), "conversation-opened"),
        "refused",
        "another process moves no Host"
    );
    assert_eq!(reports(Some(agy), "conversation-opened"), "completed");
    // The turn's later reports announce nothing.
    assert_eq!(reports(None, "conversation-opened"), "completed");
    assert_eq!(
        reports(None, CONVERSATION),
        "refused",
        "the one left behind brings nobody back"
    );
    resumed
        .asks_the_host("the message", "conversation-opened")
        .unwrap();
    wait_for_screen_text(resumed.fixture.created.session(), &["RECEIVED:the message"]);
    resumed.fixture.stop(label);
}
