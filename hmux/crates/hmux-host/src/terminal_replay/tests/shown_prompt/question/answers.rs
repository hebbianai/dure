//! A person's answers reach the hook that reported the question and waits
//! for them, once, and only while nothing else may have answered it (#2359).
use super::*;
use crate::local_protocol::{
    AgentQuestionAnswer, AgentQuestionWaitOutcome, AnswerRefusal, NoAnswerReason,
};
use crate::terminal_replay::{QuestionAnswers, QuestionWait};
use std::sync::mpsc::TryRecvError;

/// `labels` chosen for the question `asked()` asks.
fn chosen(labels: &[&str]) -> AgentQuestionAnswer {
    AgentQuestionAnswer {
        question: "Which database?".into(),
        labels: labels.iter().map(ToString::to_string).collect(),
        own_words: None,
    }
}

fn wait(replay: &mut TerminalReplay, sequence: u64) -> Result<QuestionWait, NoAnswerReason> {
    let (wait, _) = replay.wait_for_question_answers(sequence, Instant::now())?;
    Ok(wait)
}

fn hand_over(
    replay: &mut TerminalReplay,
    attention_id: &str,
    answers: &[AgentQuestionAnswer],
) -> Result<(), AnswerRefusal> {
    let given = QuestionAnswers {
        expected_attention_id: attention_id.into(),
        answers: answers.to_vec(),
        with_keys: false,
    };
    replay.hand_over_answers(&given, Instant::now()).map(drop)
}

fn takes_answers(replay: &TerminalReplay) -> bool {
    let state = replay.agent_runtime_state().unwrap();
    let request = state.question_request.as_deref();
    request.is_some_and(|request| request.takes_answers)
}

fn none(reason: NoAnswerReason) -> Result<AgentQuestionWaitOutcome, TryRecvError> {
    Ok(AgentQuestionWaitOutcome::NotAnswered { reason })
}

/// The question asked in event 2, with its hook waiting.
fn awaited() -> (TerminalReplay, String, QuestionWait) {
    let mut replay = offered();
    let hook = wait(&mut replay, 2).unwrap();
    let attention_id = raised(&replay);
    (replay, attention_id, hook)
}

#[test]
fn the_first_answers_reach_the_hook_and_the_question_takes_no_others() {
    let (mut replay, attention_id, hook) = awaited();
    assert!(takes_answers(&replay));
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));

    let answers = [chosen(&["SQLite"])];
    assert_eq!(hand_over(&mut replay, &attention_id, &answers), Ok(()));
    let answered = AgentQuestionWaitOutcome::Answered {
        answers: answers.to_vec(),
    };
    assert_eq!(hook.outcome.try_recv(), Ok(answered));
    assert!(!takes_answers(&replay));

    // Neither a second device, a second hook, nor a card that presses keys.
    assert_eq!(
        hand_over(&mut replay, &attention_id, &answers),
        Err(AnswerRefusal::AlreadyAnswered)
    );
    assert_eq!(
        wait(&mut replay, 2).err(),
        Some(NoAnswerReason::AlreadyAnswered)
    );
    assert!(!admits(&replay, &attention_id, "1"));
    // It is over only once the provider says so.
    assert_eq!(raised(&replay), attention_id);
}

#[test]
fn a_question_says_that_it_takes_answers_only_while_its_hook_waits() {
    let mut replay = offered();
    let attention_id = raised(&replay);
    assert!(!takes_answers(&replay));
    assert_eq!(
        hand_over(&mut replay, &attention_id, &[chosen(&["SQLite"])]),
        Err(AnswerRefusal::NotTaken)
    );

    let (hook, published) = replay.wait_for_question_answers(2, Instant::now()).unwrap();
    let published = published.expect("readers learn that it takes answers");
    assert!(published.question_request.unwrap().takes_answers);
    assert_eq!(published.attention_id.as_ref(), Some(&attention_id));

    let published = replay.stop_question_wait(hook.id, Instant::now());
    let published = published.expect("readers learn that its hook left");
    assert!(!published.question_request.unwrap().takes_answers);
    assert_eq!(
        hand_over(&mut replay, &attention_id, &[chosen(&["SQLite"])]),
        Err(AnswerRefusal::NotTaken)
    );

    // The hook that left does not end the wait of the one after it.
    let next = wait(&mut replay, 2).unwrap();
    assert_eq!(replay.stop_question_wait(hook.id, Instant::now()), None);
    assert!(takes_answers(&replay));
    assert_eq!(next.outcome.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn a_hook_that_comes_before_its_dialog_waits_for_the_question_it_reported() {
    let mut replay = in_a_turn();
    ask_question(&mut replay, 2);
    let hook = wait(&mut replay, 2).unwrap();
    assert!(!takes_answers(&replay));
    replay.ingest_output(&question_dialog()).unwrap();
    tick(&mut replay);
    assert!(takes_answers(&replay));
    let attention_id = raised(&replay);
    hand_over(&mut replay, &attention_id, &[chosen(&["PostgreSQL"])]).unwrap();
    assert!(matches!(
        hook.outcome.try_recv(),
        Ok(AgentQuestionWaitOutcome::Answered { .. })
    ));
}

/// The program may put its next dialog in the place of the last at once.
#[test]
fn a_hook_waits_on_as_its_question_takes_the_place_of_another_dialog() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    ask_question(&mut replay, 3);
    let hook = wait(&mut replay, 3).unwrap();
    assert!(!takes_answers(&replay));
    replay.ingest_output(&question_dialog()).unwrap();
    tick(&mut replay);
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));
    assert!(takes_answers(&replay));
}

/// Where the program reports no status and the adapter names no dialog, the
/// question is raised as it is reported.
#[test]
fn the_hook_of_a_question_without_a_dialog_waits_too() {
    let (mut replay, _) = provider_at_its_prompt();
    replay
        .apply_agent_state_report(event(1, working()))
        .unwrap();
    let mut asks = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    asks.question_request = Some(AgentQuestionRequest {
        questions: asked(),
        ..Default::default()
    });
    replay.apply_agent_state_report(event(2, asks)).unwrap();
    let hook = wait(&mut replay, 2).unwrap();
    assert!(takes_answers(&replay));
    let attention_id = raised(&replay);
    // The provider's own notice of that question says nothing of what it asks.
    let notice = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    replay.apply_agent_state_report(event(3, notice)).unwrap();
    assert_eq!(raised(&replay), attention_id);
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));
    assert!(takes_answers(&replay));
    assert_eq!(
        wait(&mut replay, 3).err(),
        Some(NoAnswerReason::QuestionNotOpen)
    );
    hand_over(&mut replay, &attention_id, &[chosen(&["SQLite"])]).unwrap();
    assert!(hook.outcome.try_recv().is_ok());
}

#[test]
fn only_the_hook_of_the_open_question_waits_and_only_one() {
    let (mut replay, _, hook) = awaited();
    assert_eq!(
        wait(&mut replay, 2).err(),
        Some(NoAnswerReason::AlreadyWaiting)
    );
    for sequence in [1, 3] {
        assert_eq!(
            wait(&mut replay, sequence).err(),
            Some(NoAnswerReason::QuestionNotOpen),
            "event {sequence}"
        );
    }
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));
    assert!(takes_answers(&replay));

    replay.ingest_output(WORKING).unwrap();
    assert_eq!(
        wait(&mut replay, 2).err(),
        Some(NoAnswerReason::QuestionNotOpen),
        "a closed question"
    );

    let mut approval = in_a_turn();
    approval.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut approval, 2);
    assert_eq!(
        approval.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::ApprovalRequired
    );
    assert_eq!(
        wait(&mut approval, 2).err(),
        Some(NoAnswerReason::QuestionNotOpen),
        "an approval"
    );
}

#[test]
fn the_first_key_releases_the_hook_and_no_answer_follows_it() {
    let (mut replay, attention_id, hook) = awaited();
    replay.record_controller_key_input();
    assert_eq!(
        hook.outcome.try_recv(),
        none(NoAnswerReason::TerminalInput),
        "at once, not when something is published next"
    );
    assert_eq!(
        hand_over(&mut replay, &attention_id, &[chosen(&["SQLite"])]),
        Err(AnswerRefusal::AttentionChanged)
    );
    tick(&mut replay);
    assert!(!takes_answers(&replay));
    assert_eq!(
        wait(&mut replay, 2).err(),
        Some(NoAnswerReason::TerminalInput)
    );
}

#[test]
fn the_questions_end_releases_the_hook() {
    for (closed, case) in [(WORKING, "answered"), (IDLE, "withdrawn")] {
        let (mut replay, attention_id, hook) = awaited();
        replay.ingest_output(closed).unwrap();
        assert_eq!(
            hook.outcome.try_recv(),
            none(NoAnswerReason::QuestionClosed),
            "{case}"
        );
        assert_eq!(
            hand_over(&mut replay, &attention_id, &[chosen(&["SQLite"])]),
            Err(AnswerRefusal::AttentionChanged),
            "{case}"
        );
    }
}

#[test]
fn another_attention_releases_the_hook() {
    let (mut replay, attention_id, hook) = awaited();
    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(&question_dialog()).unwrap();
    ask_question_drawn_as(&mut replay, 3, Some(drawn()));
    assert_ne!(raised(&replay), attention_id);
    assert_eq!(
        hook.outcome.try_recv(),
        none(NoAnswerReason::QuestionClosed)
    );
    assert!(!takes_answers(&replay));
    assert_eq!(
        hand_over(&mut replay, &attention_id, &[chosen(&["SQLite"])]),
        Err(AnswerRefusal::AttentionChanged)
    );
}

#[test]
fn the_sessions_end_releases_the_hook() {
    let (replay, _, hook) = awaited();
    drop(replay);
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Disconnected));
}

/// Every mismatch is refused as what it is, and the hook waits on for answers
/// that match.
#[test]
fn answers_that_do_not_match_never_reach_the_hook() {
    let (mut replay, attention_id, hook) = awaited();
    let reworded = AgentQuestionAnswer {
        question: "Which database ?".into(),
        ..chosen(&["SQLite"])
    };
    for (answers, refusal) in [
        (vec![reworded], AnswerRefusal::QuestionUnknown),
        (vec![], AnswerRefusal::QuestionMissing),
        (vec![chosen(&["MySQL"])], AnswerRefusal::LabelUnknown),
        (
            vec![chosen(&["SQLite", "PostgreSQL"])],
            AnswerRefusal::TooManyChoices,
        ),
        (vec![chosen(&[])], AnswerRefusal::Empty),
    ] {
        assert_eq!(
            hand_over(&mut replay, &attention_id, &answers),
            Err(refusal)
        );
    }
    let answers = [chosen(&["SQLite"])];
    assert_eq!(
        hand_over(&mut replay, "attention-other", &answers),
        Err(AnswerRefusal::AttentionChanged)
    );
    let with_keys = QuestionAnswers {
        expected_attention_id: attention_id.clone(),
        answers: answers.to_vec(),
        with_keys: true,
    };
    assert_eq!(
        replay.hand_over_answers(&with_keys, Instant::now()).err(),
        Some(AnswerRefusal::WithKeys)
    );
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));
    assert!(takes_answers(&replay));
    assert_eq!(hand_over(&mut replay, &attention_id, &answers), Ok(()));
}
