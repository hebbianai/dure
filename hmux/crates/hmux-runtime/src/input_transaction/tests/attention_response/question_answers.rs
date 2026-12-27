//! Answers for a waiting hook take the path of an answer by keys: the
//! serialized input that orders them against every key. They write nothing.
use super::*;
use hmux_host::local_protocol::{
    AgentQuestion, AgentQuestionAnswer, AgentQuestionOption, AgentQuestionRequest,
    AgentQuestionWaitOutcome, AnswerRefusal, NoAnswerReason,
};
use hmux_host::terminal_replay::QuestionWait;
use std::sync::mpsc::TryRecvError;
use terminal_state_protocol::QuestionAnswer;

/// A provider that asked which database, and its hook, which waits.
fn awaiting_answers() -> (SessionHost, String, QuestionWait) {
    let mut host = ready_host(false);
    let report = |sequence, activity, attention, question_request| AgentStateReportObservation {
        activity,
        question_request,
        causality: Some(AgentStateReportCausality {
            sequence,
            work_id: Some("turn-1".into()),
        }),
        ..waiting_report(attention, false)
    };
    let working = report(
        1,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        None,
    );
    host.apply_agent_state_report(&fence(), working).unwrap();
    // `answer: Which database?`
    let dialog = b"\x1b]7501;state=blocked:kind=question:msg=YW5zd2VyOiBXaGljaCBkYXRhYmFzZT8=\x07";
    host.ingest_output(&fence(), dialog).unwrap();
    let asks = AgentQuestionRequest {
        questions: vec![AgentQuestion {
            header: "Database".into(),
            question: "Which database?".into(),
            options: ["PostgreSQL", "SQLite"]
                .map(|label| AgentQuestionOption {
                    label: label.into(),
                    description: String::new(),
                })
                .into(),
            multi_select: false,
            other_answer: true,
        }],
        dialog: Some(AgentApprovalDialog {
            name: "answer: Which database?".into(),
            drawing: None,
            terminal_only: false,
        }),
        ..Default::default()
    };
    let asked = report(
        2,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        Some(asks),
    );
    let fold = host.apply_agent_state_report(&fence(), asked).unwrap();
    let AgentStateReportFold::Applied(projection) = fold else {
        panic!("the question should apply, got {fold:?}");
    };
    let attention_id = projection.attention_id.expect("a question is named");
    let (hook, _) = host
        .wait_for_question_answers(&fence(), 2)
        .unwrap()
        .expect("its hook waits");
    (host, attention_id, hook)
}

fn answers(attention_id: &str, label: &str) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AttentionResponse(
            AttentionResponseInputIntent {
                expected_attention_id: attention_id.into(),
                keys: Vec::new(),
                answers: vec![QuestionAnswer {
                    question: "Which database?".into(),
                    labels: vec![label.into()],
                    own_words: None,
                }],
            },
        )),
    }
}

fn granted(intent: &InputIntent, keys: bool, answers: bool) -> Result<InputAdmission, String> {
    InputAdmission::from_validated_structured(
        intent.intent.as_ref().unwrap(),
        None,
        false,
        false,
        "claude",
        FencedInputGrants {
            attention_response: hmux_runtime_contract::AttentionResponseInput { keys, answers },
            ..FencedInputGrants::default()
        },
    )
    .map_err(|error| format!("{error:?}"))
}

fn send(
    host: &mut SessionHost,
    intent: &InputIntent,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    let effect =
        ControllerInputEffect::from_non_resize_structured(intent.intent.as_ref().unwrap()).unwrap();
    apply(
        host,
        &mut SubmitScanner::default(),
        PtyInput::Structured(intent),
        effect,
        granted(intent, true, true).unwrap(),
        writes,
    )
}

#[test]
fn answers_go_to_the_hook_and_not_to_the_terminal() {
    let (mut host, attention_id, hook) = awaiting_answers();
    let mut writes = Vec::new();
    let answer = answers(&attention_id, "SQLite");

    assert_eq!(
        send(&mut host, &answers(&attention_id, "MySQL"), &mut writes),
        InputTransactionOutcome::AnswersRefused(AnswerRefusal::LabelUnknown)
    );
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));

    assert_eq!(
        send(&mut host, &answer, &mut writes),
        InputTransactionOutcome::HandedOver
    );
    assert_eq!(
        hook.outcome.try_recv(),
        Ok(AgentQuestionWaitOutcome::Answered {
            answers: vec![AgentQuestionAnswer {
                question: "Which database?".into(),
                labels: vec!["SQLite".into()],
                own_words: None,
            }],
        })
    );
    assert_eq!(
        send(&mut host, &answer, &mut writes),
        InputTransactionOutcome::AnswersRefused(AnswerRefusal::AlreadyAnswered)
    );
    assert_eq!(
        send(&mut host, &super::answer(&attention_id, "1"), &mut writes),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AttentionChanged),
        "a card that presses keys comes too late as well"
    );
    assert_eq!(writes, Vec::<Vec<u8>>::new());
    assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
}

#[test]
fn a_key_is_written_and_no_answer_follows_it() {
    let (mut host, attention_id, hook) = awaiting_answers();
    let mut writes = Vec::new();
    assert_eq!(
        apply(
            &mut host,
            &mut SubmitScanner::default(),
            PtyInput::Bytes(b"x"),
            ControllerInputEffect::DraftCapable,
            InputAdmission::Ordinary,
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(
        hook.outcome.try_recv(),
        Ok(AgentQuestionWaitOutcome::NotAnswered {
            reason: NoAnswerReason::TerminalInput,
        })
    );
    assert_eq!(
        send(&mut host, &answers(&attention_id, "SQLite"), &mut writes),
        InputTransactionOutcome::AnswersRefused(AnswerRefusal::AttentionChanged)
    );
    assert_eq!(writes, vec![b"x".to_vec()]);
}

#[test]
fn keys_and_answers_in_one_message_do_nothing() {
    let (mut host, attention_id, hook) = awaiting_answers();
    let mut both = answers(&attention_id, "SQLite");
    let keys = super::answer(&attention_id, "1");
    let (
        Some(input_intent::Intent::AttentionResponse(both_response)),
        Some(input_intent::Intent::AttentionResponse(keys)),
    ) = (&mut both.intent, keys.intent)
    else {
        unreachable!()
    };
    both_response.keys = keys.keys;
    let mut writes = Vec::new();
    assert_eq!(
        send(&mut host, &both, &mut writes),
        InputTransactionOutcome::AnswersRefused(AnswerRefusal::WithKeys)
    );
    assert_eq!(writes, Vec::<Vec<u8>>::new());
    assert_eq!(hook.outcome.try_recv(), Err(TryRecvError::Empty));
}

/// Each kind of response takes the capability it was negotiated by, so what
/// an older client selected admits exactly what it did.
#[test]
fn answers_and_keys_are_each_admitted_by_their_own_capability() {
    let by_answers = answers("attention", "SQLite");
    let by_keys = super::answer("attention", "1");
    assert!(granted(&by_answers, true, false).is_err());
    assert!(granted(&by_answers, false, true).is_ok());
    assert!(granted(&by_keys, true, false).is_ok());
    assert!(granted(&by_keys, false, true).is_err());
}
