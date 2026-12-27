//! A question shows what it asks while the program shows its dialog, by the
//! name its adapter gives it, and is gone as that dialog closes. One of its
//! options is picked from outside the terminal only while the screen shows
//! that dialog as its adapter says it is drawn (#1730).
use super::*;
use crate::local_protocol::{
    AgentQuestion, AgentQuestionDialogDrawing, AgentQuestionOption, AgentQuestionRequest,
};

mod answers;

const NAME: &str = "answer: Which database? (PostgreSQL · SQLite)";

fn asked() -> Vec<AgentQuestion> {
    vec![AgentQuestion {
        header: "Database".into(),
        question: "Which database?".into(),
        options: ["PostgreSQL", "SQLite"]
            .map(|label| AgentQuestionOption {
                label: label.into(),
                description: format!("About {label}"),
            })
            .into(),
        multi_select: false,
        other_answer: true,
    }]
}

/// The provider asks `asked()` in event `sequence`, by a dialog named `NAME`.
pub(super) fn ask_question(replay: &mut TerminalReplay, sequence: u64) {
    ask_question_drawn_as(replay, sequence, None);
}

/// That question, by a dialog its adapter says is drawn as `drawing`.
fn ask_question_drawn_as(
    replay: &mut TerminalReplay,
    sequence: u64,
    drawing: Option<AgentQuestionDialogDrawing>,
) {
    let mut asks = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    asks.question_request = Some(AgentQuestionRequest {
        questions: asked(),
        dialog: Some(AgentApprovalDialog {
            name: NAME.into(),
            drawing: None,
            terminal_only: false,
        }),
        drawing: drawing.map(Box::new),
        ..Default::default()
    });
    replay
        .apply_agent_state_report(event(sequence, asks))
        .unwrap();
}

/// How Claude Code draws the dialog of `asked()`.
fn drawn() -> AgentQuestionDialogDrawing {
    AgentQuestionDialogDrawing {
        title: "Ask · Database".into(),
        other_option: Some("Type something else".into()),
        hint: "enter to select".into(),
        keys: vec!["1".into(), "2".into()],
    }
}

/// What the program draws to ask `asked()`, its pointer on option `pointed`
/// and the cursor on the pointer, and reports.
fn question_dialog_pointed_at(pointed: usize) -> Vec<u8> {
    let top = "─".repeat(80);
    let options = ["PostgreSQL", "SQLite", "Type something else"]
        .iter()
        .enumerate()
        .flat_map(|(index, label)| {
            let mark = if index + 1 == pointed { "❯" } else { " " };
            let about = (index < 2).then(|| format!("       About {label}"));
            [Some(format!("  {mark} {}. {label}", index + 1)), about]
        })
        .flatten()
        .collect::<Vec<_>>();
    let rows = [top.as_str(), "  Ask · Database", "", "  Which database?"]
        .into_iter()
        .chain(options.iter().map(String::as_str))
        .chain(["", "  ↑/↓ to navigate · enter to select · esc to cancel"])
        .collect::<Vec<_>>();
    let pointer = 5 + 2 * (pointed - 1);
    let drawn = format!("\x1b[2J\x1b[H{}\x1b[{pointer};3H", rows.join("\r\n"));
    [drawn.into_bytes(), dialog_of_kind("question", NAME)].concat()
}

/// The question drawn whole, its pointer on the first option.
pub(super) fn question_dialog() -> Vec<u8> {
    question_dialog_pointed_at(1)
}

/// The dialog the published question names, if any.
fn named(replay: &TerminalReplay) -> Option<String> {
    replay
        .agent_runtime_state()?
        .question_request
        .as_ref()?
        .dialog_name
        .clone()
}

/// The identity of the raised attention.
fn raised(replay: &TerminalReplay) -> String {
    replay
        .agent_runtime_state()
        .unwrap()
        .attention_id
        .clone()
        .unwrap()
}

/// The question asked over its whole dialog, its options offered.
fn offered() -> TerminalReplay {
    let mut replay = in_a_turn();
    replay.ingest_output(&question_dialog()).unwrap();
    ask_question_drawn_as(&mut replay, 2, Some(drawn()));
    assert_eq!(named(&replay).as_deref(), Some(NAME));
    replay
}

/// What the person is asked, as surfaces see it.
fn shown(replay: &TerminalReplay) -> (AgentRuntimeAttention, Option<Vec<AgentQuestion>>) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.approval_request, None);
    let request = state.question_request.as_deref();
    assert!(request.is_none_or(|request| request.dialog.is_none()));
    (
        state.attention,
        request.map(|request| request.questions.clone()),
    )
}

#[test]
fn a_question_shows_what_it_asks_while_its_dialog_is_open() {
    for (closed, case) in [(WORKING, "answered"), (IDLE, "withdrawn")] {
        let mut replay = in_a_turn();
        replay
            .ingest_output(&dialog_of_kind("question", NAME))
            .unwrap();
        ask_question(&mut replay, 2);
        assert_eq!(
            shown(&replay),
            (AgentRuntimeAttention::InputRequired, Some(asked())),
            "{case}"
        );
        assert!(replay.has_open_provider_prompt(), "{case}");

        let ended = replay
            .ingest_output(closed)
            .unwrap()
            .agent_runtime_state
            .expect("the ended question is published");
        assert_eq!(ended.question_request, None, "{case}");
        assert_eq!(
            shown(&replay),
            (AgentRuntimeAttention::None, None),
            "{case}"
        );
    }
}

#[test]
fn a_question_reported_before_its_dialog_is_read_shows_with_it() {
    let mut replay = in_a_turn();
    ask_question(&mut replay, 2);
    assert_eq!(shown(&replay), (AgentRuntimeAttention::None, None));
    replay
        .ingest_output(&dialog_of_kind("question", NAME))
        .unwrap();
    assert_eq!(
        shown(&replay),
        (AgentRuntimeAttention::InputRequired, Some(asked()))
    );
}

/// A dialog with another name may ask something else: the person is needed,
/// and the terminal says for what.
#[test]
fn a_question_shows_nothing_over_a_dialog_with_another_name() {
    for other in ["answer: Which database? (PostgreSQL)", "answer: Which?"] {
        let mut replay = in_a_turn();
        replay
            .ingest_output(&dialog_of_kind("question", other))
            .unwrap();
        ask_question(&mut replay, 2);
        assert_eq!(
            shown(&replay),
            (AgentRuntimeAttention::InputRequired, None),
            "{other}"
        );
    }
}

#[test]
fn without_a_program_status_a_question_shows_its_report() {
    let mut replay = in_a_turn();
    replay.stop_reading_output();
    ask_question(&mut replay, 2);
    assert_eq!(
        shown(&replay),
        (AgentRuntimeAttention::InputRequired, Some(asked()))
    );
    replay
        .apply_agent_state_report(event(3, working()))
        .unwrap();
    assert_eq!(shown(&replay), (AgentRuntimeAttention::None, None));
}

#[test]
fn a_question_drawn_whole_takes_the_key_of_each_option() {
    let replay = offered();
    let attention_id = raised(&replay);
    for key in ["1", "2"] {
        assert!(admits(&replay, &attention_id, key), "{key}");
    }
    for key in ["3", "Enter", "Escape", "a"] {
        assert!(!admits(&replay, &attention_id, key), "{key}");
    }
    assert!(!admits(&replay, "attention-elsewhere", "1"));
}

/// A question asked by a reporter that does not know how its dialog is
/// drawn, or one an option's key does not answer, such as one that takes
/// several options, is answered in the terminal.
#[test]
fn a_question_without_a_drawing_takes_no_answer() {
    let mut replay = in_a_turn();
    replay.ingest_output(&question_dialog()).unwrap();
    ask_question(&mut replay, 2);
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention, AgentRuntimeAttention::InputRequired);
    assert!(state.question_request.is_some());
    assert_eq!(named(&replay), None);
    assert!(!admits(&replay, &raised(&replay), "1"));
}

#[test]
fn a_question_moved_from_its_first_option_takes_no_answer() {
    let mut replay = offered();
    let attention_id = raised(&replay);
    replay.record_controller_key_input();
    tick(&mut replay);
    assert_eq!(named(&replay), None);
    assert!(!admits(&replay, &attention_id, "1"));

    // The screen alone says it moved.
    let mut replay = offered();
    replay
        .ingest_output(&question_dialog_pointed_at(2))
        .unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay), None);
    assert!(!admits(&replay, &raised(&replay), "1"));
}

#[test]
fn a_question_drawn_after_its_status_is_offered_as_it_is_drawn() {
    let mut replay = in_a_turn();
    replay
        .ingest_output(&dialog_of_kind("question", NAME))
        .unwrap();
    ask_question_drawn_as(&mut replay, 2, Some(drawn()));
    assert_eq!(named(&replay), None);
    assert!(!admits(&replay, &raised(&replay), "1"));
    replay.ingest_output(&question_dialog()).unwrap();
    assert_eq!(named(&replay).as_deref(), Some(NAME));
}

/// Claude Code drops a key typed into a dialog it drew moments before, a
/// question's as an approval's.
#[test]
fn an_answer_to_a_question_waits_while_its_dialog_was_drawn_only_a_moment_ago() {
    let before = Instant::now();
    let replay = offered();
    let answer = AttentionResponse {
        expected_attention_id: raised(&replay),
        key: Some("1".into()),
        arrived_at: before,
    };
    let ready_at = replay.attention_response_ready_at(&answer).unwrap();
    assert!(before + APPROVAL_ANSWER_DELAY <= ready_at);
    assert!(replay.attention_response_waits(&answer, before));
}
