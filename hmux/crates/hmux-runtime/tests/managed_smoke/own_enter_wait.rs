//! A prompt the person sends from Chat or the phone while their own Enter in
//! the terminal waits for its report (#2705). The Host keeps it for as long
//! as its sender may wait, instead of refusing it, writes it once that Enter
//! settled, and writes prompts that wait in the order they came. Keys the
//! person types meanwhile go in at once and refuse it, and nothing is written
//! for a sender that left. The provider says it works as it reads each line
//! and rests again, as Claude Code does, and takes input while it works.

use super::*;
use hmux_host::local_protocol::ProgramStatusState;

const WORKING: &str = "\\033]7501;state=working:app=fixture\\007";
const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
const CONVERSATION: &str = "conversation-own-enter";
/// Longer than a Host's look at a waiting prompt takes to see a change.
const A_WHILE: Duration = Duration::from_millis(800);

/// Rests at first, saying so until it reads a line: the Host follows a
/// program's status only from when it found the program. It says it works as
/// it reads each line, then rests again.
fn provider() -> String {
    format!(
        "stty -echo; printf 'READY'; \
         (while :; do printf '{IDLE}'; sleep 0.2; done) & resting=$!; \
         first=1; \
         while IFS= read -r prompt; do \
         if [ -n \"$first\" ]; then kill $resting; wait $resting 2>/dev/null; first=; fi; \
         printf '{WORKING}'; \
         printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n{IDLE}' \"$prompt\"; done"
    )
}

/// The agent at rest, after the person typed their own prompt `line` and
/// pressed Enter, which the program took up but whose turn the provider has
/// not reported yet.
fn after_the_persons_prompt(label: &str, line: &str) -> UnixAgentPromptFixture {
    let fixture = UnixAgentPromptFixture::with_provider_script(label, &provider());
    wait_for_screen_text(fixture.created.session(), &["READY"]);
    fixture.report_waiting(CONVERSATION);
    let mut person = fixture.writer();
    person
        .send_text_confirmed(line.into(), Duration::from_secs(5))
        .unwrap();
    // The person's keys have the Host look at the program, whose status it
    // follows from then on.
    rests(&fixture);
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
    consumed(&fixture, line);
    fixture
}

/// Waits until the Host follows the program's status, which it does once
/// it looked at the program, and the program rests.
fn rests(fixture: &UnixAgentPromptFixture) {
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
        if state == Some(ProgramStatusState::Idle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the program never rested: {state:?}"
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

type Outcome = Result<(), (String, String)>;

/// A prompt sent as Chat sends one, on a thread of its own.
struct ChatSend(Option<thread::JoinHandle<Outcome>>);

impl ChatSend {
    fn new(mut surface: TerminalSurfaceAttachment, prompt: &'static str) -> Self {
        let expected = ProviderConversationIdentitySeed::new("codex", CONVERSATION).unwrap();
        Self(Some(thread::spawn(move || {
            let outcome = surface
                .send_existing_agent_prompt_confirmed(
                    prompt.into(),
                    &expected,
                    true,
                    Duration::from_secs(10),
                )
                .map(|_| ())
                .map_err(|error| (error.code().to_string(), error.delivery_state().to_string()));
            let _ = surface.detach();
            outcome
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

#[test]
fn a_prompt_sent_while_the_persons_enter_waits_goes_in_once_it_settled() {
    let label = "own-enter-wait";
    let fixture = after_the_persons_prompt(label, "the person's turn");
    let mut chat = ChatSend::new(fixture.surface(), "from chat");
    chat.still_waits("the prompt waits for the person's turn instead of a refusal");
    assert_eq!(received(&fixture), ["the person's turn"]);

    // The provider reports the person's turn.
    fixture.report_waiting(CONVERSATION);
    assert_eq!(chat.outcome(), Ok(()));
    consumed(&fixture, "from chat");
    assert_eq!(received(&fixture), ["the person's turn", "from chat"]);
    fixture.stop(label);
}

#[test]
fn keys_the_person_types_meanwhile_go_in_at_once_and_refuse_the_prompt() {
    let label = "own-enter-wait-keys";
    let fixture = after_the_persons_prompt(label, "the person's turn");
    let mut chat = ChatSend::new(fixture.surface(), "must not merge");
    chat.still_waits("the prompt waits for the person's turn");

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
    thread::sleep(A_WHILE);
    assert_eq!(received(&fixture), ["the person's turn"]);
    fixture.stop(label);
}

#[test]
fn prompts_that_wait_go_in_in_the_order_they_came_each_on_its_own() {
    let label = "own-enter-wait-order";
    let fixture = after_the_persons_prompt(label, "the person's turn");
    let mut first = ChatSend::new(fixture.surface(), "first");
    first.still_waits("the first waits for the person's turn");
    let mut second = ChatSend::new(fixture.surface(), "second");
    second.still_waits("the second waits behind the first");

    fixture.report_waiting(CONVERSATION);
    assert_eq!(first.outcome(), Ok(()));
    consumed(&fixture, "first");
    second.still_waits("the second waits for the first one's turn");
    fixture.report_waiting(CONVERSATION);
    assert_eq!(second.outcome(), Ok(()));
    consumed(&fixture, "second");
    assert_eq!(received(&fixture), ["the person's turn", "first", "second"]);
    fixture.stop(label);
}

#[test]
fn nothing_is_written_later_for_a_sender_that_left() {
    let label = "own-enter-wait-left";
    let fixture = after_the_persons_prompt(label, "the person's turn");
    let surface = fixture.surface();
    let leaves = surface.interrupt_handle().unwrap();
    let mut chat = ChatSend::new(surface, "after its sender left");
    chat.still_waits("the prompt waits for the person's turn");

    leaves.interrupt();
    assert!(chat.outcome().is_err());
    // Past the Host's next look at the waiting prompt.
    thread::sleep(A_WHILE);
    fixture.report_waiting(CONVERSATION);
    thread::sleep(A_WHILE);
    assert_eq!(received(&fixture), ["the person's turn"]);
    fixture.stop(label);
}
