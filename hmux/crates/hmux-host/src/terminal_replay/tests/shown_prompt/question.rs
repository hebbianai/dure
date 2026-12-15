//! A question shows what it asks while the program shows its dialog, by the
//! name its adapter gives it, and is gone as that dialog closes (#1730).
use super::*;
use crate::local_protocol::{AgentQuestion, AgentQuestionOption, AgentQuestionRequest};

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
fn ask_question(replay: &mut TerminalReplay, sequence: u64) {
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
    });
    replay
        .apply_agent_state_report(event(sequence, asks))
        .unwrap();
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
