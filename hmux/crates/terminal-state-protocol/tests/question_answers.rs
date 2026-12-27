//! A person's answers to a waiting hook, beside the keys an attention response
//! has always carried.
use prost::Message;
use terminal_state_protocol::{
    AttentionResponseInputIntent, InputAnswersHandedOver, InputIntent, InputReceipt,
    InputRefusalReason, InputRefused, KeyInputIntent, QuestionAnswer, input_intent, input_receipt,
    validate_input_intent, validate_input_receipt,
};

/// The response as Hosts before `answers` read it, its keys unread.
#[derive(Clone, PartialEq, Message)]
struct ResponseBeforeAnswers {
    #[prost(string, tag = "1")]
    expected_attention_id: String,
    #[prost(bytes = "vec", repeated, tag = "2")]
    keys: Vec<Vec<u8>>,
}

fn response(keys: usize, answers: usize) -> AttentionResponseInputIntent {
    AttentionResponseInputIntent {
        expected_attention_id: "attention-4".into(),
        keys: vec![
            KeyInputIntent {
                key: "1".into(),
                code: "Digit1".into(),
                modifiers: 0,
                repeat: false,
            };
            keys
        ],
        answers: vec![
            QuestionAnswer {
                question: "Which database?".into(),
                labels: vec!["SQLite".into()],
                own_words: None,
            };
            answers
        ],
    }
}

fn is_valid(response: AttentionResponseInputIntent) -> bool {
    validate_input_intent(&InputIntent {
        intent: Some(input_intent::Intent::AttentionResponse(response)),
    })
    .is_ok()
}

#[test]
fn a_response_carries_keys_or_answers_and_the_host_judges_both_together() {
    assert!(is_valid(response(1, 0)));
    assert!(is_valid(response(0, 1)));
    assert!(
        is_valid(response(4, 1)),
        "refused by the Host with a reason"
    );
    assert!(!is_valid(response(0, 0)));
    assert!(!is_valid(response(5, 1)));
}

#[test]
fn a_response_by_keys_reads_the_same_before_and_after_answers() {
    let keys = response(1, 0);
    let older = ResponseBeforeAnswers {
        expected_attention_id: keys.expected_attention_id.clone(),
        keys: keys.keys.iter().map(Message::encode_to_vec).collect(),
    };
    assert_eq!(keys.encode_to_vec(), older.encode_to_vec());
    let read = AttentionResponseInputIntent::decode(older.encode_to_vec().as_slice()).unwrap();
    assert!(read == keys);
    // Answers alone would reach an older Host as a response without keys, so
    // a client sends them only where they were negotiated.
    let read = ResponseBeforeAnswers::decode(response(0, 1).encode_to_vec().as_slice()).unwrap();
    assert!(read.keys.is_empty());
}

#[test]
fn a_receipt_says_that_answers_were_handed_over_or_why_not() {
    let receipt = |outcome| InputReceipt {
        in_reply_to_record_id: 7,
        outcome: Some(outcome),
    };
    let refused = |reason| {
        receipt(input_receipt::Outcome::Refused(InputRefused {
            reason,
            detail: None,
        }))
    };
    let handed_over = receipt(input_receipt::Outcome::AnswersHandedOver(
        InputAnswersHandedOver {},
    ));
    assert!(validate_input_receipt(&handed_over).is_ok());
    for reason in
        InputRefusalReason::AnswersWithKeys as i32..=InputRefusalReason::AnswerTooLarge as i32
    {
        assert!(validate_input_receipt(&refused(reason)).is_ok(), "{reason}");
    }
}
