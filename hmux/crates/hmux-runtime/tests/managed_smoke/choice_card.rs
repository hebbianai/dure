//! A key typed into an empty prompt that a card above it offers as a choice
//! answers the card (#1438). It holds an inbox wake only until the Host
//! reads the line empty, and is never shown as the person's unsent text.
//! The same key typed with no card to take it is the person's text, and it
//! holds the wake.
//!
//! The program draws Claude Code 2.1.337's "Heads up" note above its input
//! box and its prompt suggestion faint on the empty line, with its own
//! cursor over the first character. It takes `1`, `2` or `0` typed into the
//! empty prompt as the note's answer, as Claude Code documents for its
//! notes. A real note needs Claude Code's server-side flag, which no
//! disposable account has.

use super::*;

/// Draws the note and the input box, 24 rows by 80 columns. `1`, `2` or
/// `0` at an empty line closes the note and writes `$1.answered`. Enter
/// writes the line to `$1`. Backspace erases, and any other byte is text.
const CARD_PROVIDER: &str = r#"stty raw -echo
rule=''
column=0
while [ "$column" -lt 80 ]; do rule="${rule}─"; column=$((column + 1)); done
note=1
line=''
draw() {
  printf '\033[H\033[2J'
  if [ "$note" = 1 ]; then
    printf '\033[19;1H  Heads up \302\267 The release checks skip the Windows build.'
    printf '\033[20;1H  \033[34m1\033[0m: Learn more   \033[34m2\033[0m: Knew this already   \033[34m0\033[0m: Dismiss'
  fi
  printf '\033[21;1H%s\033[22;1H\342\235\257\302\240' "$rule"
  if [ -z "$line" ]; then
    printf '\033[7mr\033[0m\033[2mun the release checks\033[0m'
  else
    printf '%s\033[7m \033[0m' "$line"
  fi
  printf '\033[23;1H%s\033[24;1H  ? for shortcuts\033[22;%dH' "$rule" $((3 + ${#line}))
}
draw
while :; do
  key=$(dd bs=1 count=1 2>/dev/null; printf x)
  key=${key%x}
  [ -n "$key" ] || exit 0
  case "$key" in
    1 | 2 | 0)
      if [ -z "$line" ] && [ "$note" = 1 ]; then
        note=0
        : > "$1.answered"
      else
        line="$line$key"
      fi
      ;;
    "$(printf '\r')")
      printf '%s\n' "$line" >> "$1"
      line=''
      ;;
    "$(printf '\177')" | "$(printf '\010')") line=${line%?} ;;
    *) line="$line$key" ;;
  esac
  draw
done"#;

const CONVERSATION: &str = "conversation-choice-card";

/// The person's draft the Host shows beside the messages it holds, if any.
fn held_draft(fixture: &UnixAgentPromptFixture) -> Option<String> {
    let descriptor = fixture.created.session().descriptor();
    let observer = LocalSessionObserver::connect(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &SessionSelector::new(
            descriptor.session_id.clone(),
            Some(descriptor.workspace_id.clone()),
        ),
        ObserverAttachOptions::default(),
    )
    .unwrap();
    let draft = observer
        .attachment()
        .initial_snapshot
        .agent_runtime_state
        .as_ref()
        .and_then(|state| state.held_prompts.as_ref())
        .and_then(|held| held.draft.as_ref())
        .map(|draft| draft.preview.clone());
    observer.detach().unwrap();
    draft
}

fn press(person: &mut TerminalSurfaceAttachment, key: &str, code: &str) {
    person
        .send_key_confirmed(key.into(), code.into(), 0, false, Duration::from_secs(3))
        .unwrap();
}

fn wait_for_received(fixture: &UnixAgentPromptFixture, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while fs::read_to_string(&fixture.received_prompt).unwrap_or_default() != expected {
        assert!(
            Instant::now() < deadline,
            "the program did not receive {expected:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_key_that_answers_a_card_holds_no_message() {
    let fixture = UnixAgentPromptFixture::with_provider_script("choice-card", CARD_PROVIDER);
    fixture.report_waiting(CONVERSATION);
    wait_for_screen_text(fixture.created.session(), &["Knew this already"]);
    let expected = ProviderConversationIdentitySeed::new("codex", CONVERSATION).unwrap();

    // The person answers the note with 2 in the terminal, and an inbox wake
    // arrives right after. The Backend retries it until it lands.
    let mut person = fixture.writer();
    press(&mut person, "2", "Digit2");
    wait_for_path(&fixture.marker("answered"));
    let answered_at = Instant::now();
    let mut agent = fixture.surface();
    while let Err(error) = agent.send_existing_idle_agent_prompt_confirmed(
        "inbox wake".into(),
        &expected,
        Duration::from_secs(3),
    ) {
        assert_eq!(error.code(), "hmux_input_draft_pending");
        assert_eq!(error.delivery_state(), "not_written");
        assert_eq!(held_draft(&fixture), None, "the answer is not unsent text");
        // Text the Host counted would hold it for at least five seconds.
        assert!(
            answered_at.elapsed() < Duration::from_secs(4),
            "the wake waited past the Host's read of the empty line"
        );
        thread::sleep(Duration::from_millis(100));
    }
    wait_for_received(&fixture, "inbox wake\n");

    // With no note left, the same key is the person's text, and it holds
    // the next wake until they erase it.
    fixture.report_waiting(CONVERSATION);
    press(&mut person, "2", "Digit2");
    let error = agent
        .send_existing_idle_agent_prompt_confirmed(
            "second wake".into(),
            &expected,
            Duration::from_secs(3),
        )
        .expect_err("the person's typed key holds the wake");
    assert_eq!(error.code(), "hmux_input_draft_pending");
    assert_eq!(held_draft(&fixture).as_deref(), Some("2"));
    press(&mut person, "Backspace", "Backspace");
    agent
        .send_existing_idle_agent_prompt_confirmed(
            "second wake".into(),
            &expected,
            Duration::from_secs(3),
        )
        .expect("the erased key holds nothing");
    wait_for_received(&fixture, "inbox wake\nsecond wake\n");

    agent.detach().unwrap();
    person.detach().unwrap();
    fixture.stop("choice-card");
}
