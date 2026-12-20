//! A prompt the person sends from Chat or the phone while their own Enter in
//! the terminal settles (#2705). The Host keeps it for as long as its sender
//! may wait while that Enter's wait ends without the person, instead of
//! refusing it, and writes it once the Enter settled, in the order prompts
//! came. A prompt sent while the program asks for an approval, and an inbox
//! wake, which may not wait, are refused at once. Keys the person types
//! meanwhile go in at once and refuse the prompt, and nothing is written for
//! a sender that left. The program asks for an approval at the person's
//! prompt and works on from the answer, as Claude Code does, and takes input
//! while it works.

use super::*;
use hmux_client::{TerminalAgentPromptError, TerminalAgentPromptReceipt};
use hmux_host::local_protocol::{AgentStateReportCausality, ProgramStatusState};

const WORKING: &str = "\\033]7501;state=working:app=fixture\\007";
const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
const PERMISSION: &str = "\\033]7501;state=blocked:kind=permission:app=fixture\\007";
const CONVERSATION: &str = "conversation-own-enter";
const PERSONS_PROMPT: &str = "the person's turn";
/// Longer than a Host's look at a waiting prompt takes to see a change.
const A_WHILE: Duration = Duration::from_millis(800);
/// The time in which a provider reports a turn an answer began: the Host
/// lets the answer go once it passed since the program left its dialog.
const REPORT_DELAY: Duration = Duration::from_secs(3);

/// Rests at its prompt, drawn between two rules as Claude Code draws it, and
/// says so until it reads a line: the Host follows a program's status only
/// from when it found the program. An empty line is an Enter at that prompt,
/// which starts nothing. Any other line asks for an approval, and the program
/// works from its answer on, taking each line it reads while it works.
fn provider() -> String {
    format!(
        "stty -echo; rule=$(printf '%*s' \"$(stty size | cut -d' ' -f2)\" '' | tr ' ' -); \
         prompt() {{ printf '\\033[H\\033[2J%s\\r\\n> \\r\\n%s\\033[2;3H' \"$rule\" \"$rule\"; }}; prompt; \
         (while :; do printf '{IDLE}'; sleep 0.2; done) & resting=$!; \
         IFS= read -r first; kill $resting; wait $resting 2>/dev/null; \
         if [ -z \"$first\" ]; then prompt; printf '{IDLE}'; else \
         printf '{WORKING}'; printf '%s\\n' \"$first\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\nDo you want to proceed?\\r\\n{PERMISSION}' \"$first\"; \
         IFS= read -r answer; printf '{WORKING}APPROVED\\r\\n'; fi; \
         while IFS= read -r prompt; do \
         printf '{WORKING}'; printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

/// The agent resting at its prompt, its program's status followed.
fn resting(label: &str) -> UnixAgentPromptFixture {
    let fixture = UnixAgentPromptFixture::with_provider_script(label, &provider());
    wait_for_screen_text(fixture.created.session(), &[">"]);
    fixture.report_waiting(CONVERSATION);
    shows(&fixture, ProgramStatusState::Idle);
    fixture
}

/// The program asks for an approval at the person's prompt, whose turn the
/// provider reported.
fn at_the_approval(label: &str) -> UnixAgentPromptFixture {
    let fixture = resting(label);
    let mut person = fixture.writer();
    person
        .send_text_confirmed(PERSONS_PROMPT.into(), Duration::from_secs(5))
        .unwrap();
    person.detach().unwrap();
    presses_enter(&fixture);
    consumed(&fixture, PERSONS_PROMPT);
    report_working(&fixture, 1);
    shows(&fixture, ProgramStatusState::Blocked);
    fixture
}

/// The person answers the approval, and the program works from the answer.
fn after_the_answer(label: &str) -> UnixAgentPromptFixture {
    let fixture = at_the_approval(label);
    presses_enter(&fixture);
    wait_for_screen_text(fixture.created.session(), &["APPROVED"]);
    fixture
}

fn presses_enter(fixture: &UnixAgentPromptFixture) {
    let mut person = fixture.writer();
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
}

/// The provider reports a turn that works, as Claude Code's hooks do for the
/// prompt that began it.
fn report_working(fixture: &UnixAgentPromptFixture, sequence: u64) {
    let working = AgentStateReport {
        activity: hmux_client::AgentRuntimeActivity::Working,
        causality: Some(AgentStateReportCausality {
            sequence,
            work_id: Some(format!("turn-{sequence}")),
        }),
        ..fixture.waiting_report(Some(CONVERSATION))
    };
    assert_eq!(fixture.report(working), AgentStateReportOutcome::Applied);
}

/// Waits until the Host sees the program's status in `expected`.
fn shows(fixture: &UnixAgentPromptFixture, expected: ProgramStatusState) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let connection = fixture
            .created
            .session()
            .connect_with_options(TerminalSurfaceAttachment::connection_options(
                TerminalSurfaceAccess::ReadOnly,
                None,
            ))
            .unwrap();
        let observer = TerminalSurfaceAttachment::from_connection(connection).unwrap();
        let state = observer
            .initial_agent_runtime_state()
            .and_then(|runtime| runtime.program_status.as_ref())
            .map(|status| status.state);
        observer.detach().unwrap();
        if state == Some(expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the program never showed {expected:?}: {state:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn consumed(fixture: &UnixAgentPromptFixture, line: &str) {
    let marker = format!("AGENT_PROMPT_CONSUMED:{line}");
    wait_for_screen_text(fixture.created.session(), &[marker.as_str()]);
}

fn received(fixture: &UnixAgentPromptFixture) -> Vec<String> {
    fs::read_to_string(&fixture.received_prompt)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn conversation() -> ProviderConversationIdentitySeed {
    ProviderConversationIdentitySeed::new("codex", CONVERSATION).unwrap()
}

type Outcome = Result<(), (String, String)>;

fn outcome(sent: Result<TerminalAgentPromptReceipt, TerminalAgentPromptError>) -> Outcome {
    sent.map(|_| ())
        .map_err(|error| (error.code().to_string(), error.delivery_state().to_string()))
}

/// A prompt sent as Chat sends one, on a thread of its own.
struct ChatSend(Option<thread::JoinHandle<Outcome>>);

impl ChatSend {
    fn new(mut surface: TerminalSurfaceAttachment, prompt: &'static str) -> Self {
        Self(Some(thread::spawn(move || {
            let sent = outcome(surface.send_existing_agent_prompt_confirmed(
                prompt.into(),
                &conversation(),
                true,
                Duration::from_secs(10),
            ));
            let _ = surface.detach();
            sent
        })))
    }

    fn still_waits(&mut self, case: &str) {
        thread::sleep(A_WHILE);
        if self.0.as_ref().is_some_and(thread::JoinHandle::is_finished) {
            panic!("{case}: the send returned {:?}", self.outcome());
        }
    }

    fn outcome(&mut self) -> Outcome {
        self.0.take().expect("one outcome").join().unwrap()
    }
}

/// Refused at once, with nothing written.
fn assert_refused_at_once(sent: Instant, outcome: &Outcome, case: &str) {
    assert!(
        sent.elapsed() < Duration::from_secs(1),
        "{case}: refused only after {:?}",
        sent.elapsed()
    );
    assert!(
        matches!(outcome, Err((_, delivery)) if delivery == "not_written"),
        "{case}: {outcome:?}"
    );
}

#[test]
fn a_prompt_sent_after_the_persons_answer_goes_in_once_it_settled() {
    let label = "own-enter-wait";
    let fixture = at_the_approval(label);
    let sent = Instant::now();
    let refused = ChatSend::new(fixture.surface(), "at the approval").outcome();
    assert_refused_at_once(sent, &refused, "a prompt while the approval stands");

    presses_enter(&fixture);
    wait_for_screen_text(fixture.created.session(), &["APPROVED"]);
    let answered = Instant::now();
    thread::sleep(Duration::from_secs(1));
    let mut wake = fixture.surface();
    let sent = Instant::now();
    let refused = outcome(wake.send_existing_agent_message_confirmed(
        "an inbox wake".into(),
        &conversation(),
        true,
        None,
        None,
        Duration::from_secs(10),
    ));
    wake.detach().unwrap();
    assert_refused_at_once(sent, &refused, "an inbox wake, which may not wait");

    let mut chat = ChatSend::new(fixture.surface(), "from chat");
    chat.still_waits("the prompt waits for the answer instead of a refusal");
    assert_eq!(chat.outcome(), Ok(()));
    assert!(
        answered.elapsed() > REPORT_DELAY - Duration::from_millis(500),
        "it went in before a turn the answer began was due to be reported"
    );
    consumed(&fixture, "from chat");
    assert_eq!(received(&fixture), [PERSONS_PROMPT, "from chat"]);
    fixture.stop(label);
}

#[test]
fn keys_the_person_types_meanwhile_go_in_at_once_and_refuse_the_prompt() {
    let label = "own-enter-wait-keys";
    let fixture = after_the_answer(label);
    let mut chat = ChatSend::new(fixture.surface(), "must not merge");
    chat.still_waits("the prompt waits for the answer");

    let mut person = fixture.writer();
    let typed = Instant::now();
    person
        .send_text_confirmed("half a thought".into(), Duration::from_secs(5))
        .unwrap();
    assert!(
        typed.elapsed() < Duration::from_secs(1),
        "the person's keys waited behind the prompt"
    );
    person.detach().unwrap();
    assert_eq!(
        chat.outcome(),
        Err(("hmux_input_draft_pending".into(), "not_written".into()))
    );
    thread::sleep(REPORT_DELAY);
    assert_eq!(received(&fixture), [PERSONS_PROMPT]);
    fixture.stop(label);
}

/// The person's Enter at the empty prompt starts nothing: both prompts wait
/// for it to settle. The first goes in then, and the second waits for the
/// report of the turn the first began.
#[test]
fn prompts_that_wait_go_in_in_the_order_they_came_each_on_its_own() {
    let label = "own-enter-wait-order";
    let fixture = resting(label);
    presses_enter(&fixture);
    let mut first = ChatSend::new(fixture.surface(), "first");
    first.still_waits("the first waits for the person's Enter");
    let mut second = ChatSend::new(fixture.surface(), "second");
    second.still_waits("the second waits behind the first");

    assert_eq!(first.outcome(), Ok(()));
    consumed(&fixture, "first");
    second.still_waits("the second waits for the first one's turn");
    report_working(&fixture, 1);
    assert_eq!(second.outcome(), Ok(()));
    consumed(&fixture, "second");
    assert_eq!(received(&fixture), ["first", "second"]);
    fixture.stop(label);
}

#[test]
fn nothing_is_written_later_for_a_sender_that_left() {
    let label = "own-enter-wait-left";
    let fixture = after_the_answer(label);
    let surface = fixture.surface();
    let leaves = surface.interrupt_handle().unwrap();
    let mut chat = ChatSend::new(surface, "after its sender left");
    chat.still_waits("the prompt waits for the answer");

    leaves.interrupt();
    assert!(chat.outcome().is_err());
    // Past the time the answer settles.
    thread::sleep(REPORT_DELAY + A_WHILE);
    assert_eq!(received(&fixture), [PERSONS_PROMPT]);
    fixture.stop(label);
}
