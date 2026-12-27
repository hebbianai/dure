use super::*;

/// Whether a request with `fields` beside its fence is valid for
/// `operation`.
fn valid(operation: Operation, fields: Value) -> bool {
    let mut body = serde_json::json!({
        "schemaVersion": 1,
        "agentId": "agent-1",
        "expectedSelectionRevision": 1,
        "expectedTerminalEpoch": "epoch-1",
    });
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    is_valid_request(operation, &serde_json::from_value(body).unwrap())
}

fn answer(choice: &str, always_rule: Option<&str>) -> bool {
    valid(
        Operation::AnswerApproval,
        serde_json::json!({
            "attentionId": "attention-1",
            "choice": choice,
            "alwaysRule": always_rule,
        }),
    )
}

#[test]
fn always_allow_names_the_rule_it_saves_and_no_other_answer_does() {
    assert!(answer("approve", None));
    assert!(answer("deny", None));
    assert!(answer("approve_always", Some("Bash(npm run *)")));
    assert!(!answer("approve_always", None));
    assert!(!answer("approve_always", Some("")));
    assert!(!answer("approve", Some("Bash(npm run *)")));
    assert!(!answer("maybe", None));
    let long = "x".repeat(hmux_session_protocol::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES + 1);
    assert!(!answer("approve_always", Some(&long)));
}

#[test]
fn a_question_is_answered_with_its_text_and_one_option_and_nothing_else() {
    let pick = |fields: Value| valid(Operation::AnswerQuestion, fields);
    let picked = serde_json::json!({
        "attentionId": "attention-1",
        "question": "Which database?",
        "option": "SQLite",
    });
    assert!(pick(picked.clone()));
    let with = |field: &str, value: Value| {
        let mut fields = picked.clone();
        fields[field] = value;
        fields
    };
    let long = "x".repeat(hmux_session_protocol::AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES + 1);
    for fields in [
        with("option", Value::Null),
        with("option", " ".into()),
        with("question", "".into()),
        with("question", long.into()),
        with("attentionId", Value::Null),
        with("attentionId", "attention 1".into()),
        with("choice", "approve".into()),
        with("text", "SQLite".into()),
    ] {
        assert!(!pick(fields.clone()), "{fields}");
    }
    // Each operation takes its own fields alone.
    let approval = serde_json::json!({ "attentionId": "attention-1", "choice": "approve" });
    assert!(valid(Operation::AnswerApproval, approval.clone()));
    let mut both = approval;
    both["option"] = "SQLite".into();
    assert!(!valid(Operation::AnswerApproval, both));
    assert!(valid(Operation::Read, serde_json::json!({})));
    assert!(!valid(
        Operation::Read,
        serde_json::json!({ "question": "Which?" })
    ));
    assert!(valid(Operation::Input, serde_json::json!({ "text": "hi" })));
    assert!(!valid(
        Operation::Input,
        serde_json::json!({ "text": "hi", "option": "SQLite" })
    ));
}

/// The answers reach the Host as the person gave them: the texts, spaces
/// and commas of a label included, in their order, with the own words
/// beside the labels. What fits the question is for the Host to say.
#[test]
fn a_questions_answers_are_a_list_that_is_passed_on_as_it_is() {
    let list =
        |answers: Value| serde_json::json!({ "attentionId": "attention-1", "answers": answers });
    let answers = |fields: Value| valid(Operation::AnswerQuestions, fields);
    let given = serde_json::json!([
        { "question": "어떤 검사?", "labels": ["Types", "린트, 빠르게"], "ownWords": " 문서도 " },
        { "question": " Which database?", "labels": ["SQLite"] },
        { "question": "", "labels": [] },
    ]);
    assert!(answers(list(given.clone())));
    let given: Vec<GivenAnswer> = serde_json::from_value(given).unwrap();
    let answer = |question: &str, labels: &[&str], own_words: Option<&str>| {
        hmux_session_protocol::AgentQuestionAnswer {
            question: question.into(),
            labels: labels.iter().map(ToString::to_string).collect(),
            own_words: own_words.map(str::to_owned),
        }
    };
    assert_eq!(
        handed_over(given),
        [
            answer("어떤 검사?", &["Types", "린트, 빠르게"], Some(" 문서도 ")),
            answer(" Which database?", &["SQLite"], None),
            answer("", &[], None),
        ]
    );

    let one = serde_json::json!([{ "question": "Which?", "labels": ["A"] }]);
    assert!(!answers(list(serde_json::json!([]))));
    assert!(!answers(list(Value::Null)));
    assert!(!answers(serde_json::json!({ "answers": one })));
    // Keys and answers are two ways: no request asks for both.
    for (field, value) in [
        ("option", "A"),
        ("question", "Which?"),
        ("choice", "approve"),
        ("text", "A"),
    ] {
        let mut both = list(one.clone());
        both[field] = value.into();
        assert!(!answers(both), "{field}");
    }
    for (operation, own) in [
        (Operation::Read, serde_json::json!({})),
        (Operation::Input, serde_json::json!({ "text": "hi" })),
        (
            Operation::AnswerApproval,
            serde_json::json!({ "attentionId": "attention-1", "choice": "approve" }),
        ),
        (
            Operation::AnswerQuestion,
            serde_json::json!({ "attentionId": "attention-1", "question": "Which?", "option": "A" }),
        ),
    ] {
        assert!(valid(operation, own.clone()));
        let mut both = own;
        both["answers"] = one.clone();
        assert!(!valid(operation, both));
    }
}

#[test]
fn refused_answers_say_whether_someone_answered_before() {
    for (code, named) in [
        (
            "hmux_question_already_answered",
            "agent_runtime_native_already_answered",
        ),
        (
            "hmux_attention_response_changed",
            "agent_runtime_native_answer_changed",
        ),
        (
            "hmux_question_answers_not_taken",
            "agent_runtime_native_answer_unavailable",
        ),
        (
            "hmux_attention_response_unavailable",
            "agent_runtime_native_answer_unavailable",
        ),
        (
            "hmux_attention_response_not_admitted",
            "agent_runtime_native_answer_unsupported",
        ),
        (
            "hmux_question_answer_unknown_label",
            "hmux_question_answer_unknown_label",
        ),
    ] {
        assert_eq!(answer_refusal(code), named);
    }
}

/// After a refusal the Host names no reason for, Chat names what its
/// second look found: a changed terminal or conversation as before, a
/// question or an approval waiting for the person, or neither. A window
/// that predates the two new codes shows their sentence.
#[test]
fn a_refusal_is_named_by_what_the_second_look_found() {
    let named = |code: &str, found| {
        let error = refusal_found(code, found);
        (error.code, error.message)
    };
    let changed = "hmux_agent_prompt_runtime_changed";
    assert_eq!(
        named(changed, Some(ConversationRefusal::IdentityChanged)).0,
        "agent_runtime_native_changed"
    );
    assert_eq!(
        named(
            "hmux_agent_prompt_refused",
            Some(ConversationRefusal::IdentityChanged)
        )
        .0,
        "agent_runtime_native_changed"
    );
    assert_eq!(
        named(changed, Some(ConversationRefusal::AttentionPending)),
        (
            "agent_runtime_native_attention_pending".to_string(),
            "The agent is waiting for your answer to its request. Answer it, then send again."
                .to_string()
        )
    );
    assert_eq!(
        named(changed, Some(ConversationRefusal::NotIdle)),
        (
            "agent_runtime_native_not_idle".to_string(),
            "The agent isn't taking messages right now. Send it again in a moment.".to_string()
        )
    );
    // A Host the look could not observe, or one that exited, leaves the
    // Host's own code.
    for found in [
        None,
        Some(ConversationRefusal::ProbeTimeout),
        Some(ConversationRefusal::Unavailable),
    ] {
        assert_eq!(named(changed, found).0, changed, "{found:?}");
    }
}
