//! A native provider's own question to the person: what it asks, as its hook
//! reports it, the name its program gives the dialog that asks it, how that
//! dialog draws it, the key that picks each option there, and how the hook
//! hands the program a person's answers.
//!
//! A chat or phone surface shows the question while that exact dialog is open
//! in the terminal, so the Host must know which dialog is this question's. An
//! option picked there is typed into the dialog, so the Host must also know
//! how the dialog draws it. Every Claude spelling of it lives here.

use hmux_session_protocol::{
    AgentApprovalDialog, AgentQuestion, AgentQuestionAnswer, AgentQuestionDialogDrawing,
    AgentQuestionOption, AgentQuestionRequest, is_program_status_format_char,
};
use serde_json::{Map, Value};

use crate::native_approval::{is_drawn_as_written, one_line};

/// The tool Claude asks the person with.
pub const CLAUDE_QUESTION_TOOL: &str = "AskUserQuestion";
/// The hook event Claude asks what to do with a tool, and the only one whose
/// output can answer a question.
const CLAUDE_PERMISSION_EVENT: &str = "PermissionRequest";
/// The fields of Claude's `AskUserQuestion` input a card shows, or that say
/// nothing to the person (`metadata`). A question that uses any other, such
/// as an option's preview or a question that is not a plain choice, asks more
/// than a card says, and is answered in the terminal.
const CLAUDE_INPUT_FIELDS: &[&str] = &["questions", "metadata"];
const CLAUDE_QUESTION_FIELDS: &[&str] = &["question", "header", "options", "multiSelect", "kind"];
const CLAUDE_OPTION_FIELDS: &[&str] = &["label", "description"];
/// The only kind of question a card shows: one that offers options.
const CLAUDE_CHOICE_KIND: &str = "choice";
/// The keys (W3C key and code) that pick the options of a Claude question,
/// in their order: each its number. Claude numbers at most
/// `AGENT_QUESTION_REQUEST_MAX_OPTIONS` options and the answer in the
/// person's own words after them.
const CLAUDE_OPTION_KEYS: &[(&str, &str)] = &[
    ("1", "Digit1"),
    ("2", "Digit2"),
    ("3", "Digit3"),
    ("4", "Digit4"),
    ("5", "Digit5"),
    ("6", "Digit6"),
    ("7", "Digit7"),
    ("8", "Digit8"),
];

/// What one Claude `AskUserQuestion` hook event asks, when a card can say all
/// of it: plain choice questions, each with its options and the answer in the
/// person's own words that Claude always offers. An event a reporter slimmed
/// may have lost some of it, and asks nothing a card shows.
#[must_use]
pub fn claude_question_request(event: &Map<String, Value>) -> Option<AgentQuestionRequest> {
    if event.get("tool_input_slimmed").is_some() {
        return None;
    }
    let input = event.get("tool_input")?.as_object()?;
    if !only(input, CLAUDE_INPUT_FIELDS) {
        return None;
    }
    let questions = input
        .get("questions")?
        .as_array()?
        .iter()
        .map(claude_question)
        .collect::<Option<Vec<_>>>()?;
    let dialog = AgentApprovalDialog {
        name: claude_dialog_name(questions.first()?),
        drawing: None,
        terminal_only: false,
    };
    let dialog = dialog.is_valid().then_some(dialog);
    let drawing = match &questions[..] {
        [question] if dialog.is_some() => claude_dialog_drawing(question).map(Box::new),
        _ => None,
    };
    let request = AgentQuestionRequest {
        questions,
        dialog,
        drawing,
        dialog_name: None,
        takes_answers: false,
    };
    request.is_valid().then_some(request)
}

/// What the hook that Claude runs with `event` can wait for answers to: a
/// question of Claude's own that a card can say whole, and nothing else.
#[must_use]
pub fn claude_answerable_question(event: &Map<String, Value>) -> Option<AgentQuestionRequest> {
    let is = |field: &str, value: &str| event.get(field).and_then(Value::as_str) == Some(value);
    if is("hook_event_name", CLAUDE_PERMISSION_EVENT) && is("tool_name", CLAUDE_QUESTION_TOOL) {
        claude_question_request(event)
    } else {
        None
    }
}

/// What the hook that Claude ran with `event` prints to hand Claude the
/// person's `answers`: the input Claude gave it, unchanged, with `answers`
/// added. `None`, and so nothing printed, unless they answer each question of
/// exactly that input: Claude takes this output as leave to go on, and closes
/// a question that it lets pass without answers.
#[must_use]
pub fn claude_question_answer_output(
    event: &Map<String, Value>,
    answers: Vec<AgentQuestionAnswer>,
) -> Option<Value> {
    let asked = claude_answerable_question(event)?;
    let answers = asked.take_answers(answers).ok()?;
    let spelled: Map<_, _> = asked
        .questions
        .iter()
        .zip(answers)
        .map(|(question, answer)| {
            let text = claude_answer(question.multi_select, &answer);
            (answer.question, text.into())
        })
        .collect();
    let mut input = event.get("tool_input")?.as_object()?.clone();
    input.insert("answers".into(), spelled.into());
    Some(serde_json::json!({ "hookSpecificOutput": {
        "hookEventName": CLAUDE_PERMISSION_EVENT,
        "decision": { "behavior": "allow", "updatedInput": input },
    }}))
}

/// Claude takes one text for each question. Where several choices may be
/// made it joins them with a comma and a space, own words last, and quotes a
/// label that would not read as one choice there.
fn claude_answer(multi_select: bool, answer: &AgentQuestionAnswer) -> String {
    let label = |label: &String| {
        if multi_select && (label.contains('"') || label.contains(", ")) {
            Value::from(label.as_str()).to_string()
        } else {
            label.clone()
        }
    };
    let choices: Vec<_> = answer
        .labels
        .iter()
        .map(label)
        .chain(answer.own_words.clone())
        .collect();
    choices.join(", ")
}

/// How Claude draws the dialog of `question` alone, when a key picks each of
/// its options and the dialog shows each text as written, on its own rows. A
/// key toggles an option of a question that takes several; in a dialog of
/// several questions it moves on to the next.
fn claude_dialog_drawing(question: &AgentQuestion) -> Option<AgentQuestionDialogDrawing> {
    let texts = [&question.header, &question.question]
        .into_iter()
        .chain(question.options.iter().map(|option| &option.label));
    let descriptions = question
        .options
        .iter()
        .map(|option| &option.description)
        .filter(|description| !description.is_empty());
    let drawn = texts
        .chain(descriptions)
        .all(|text| is_drawn_as_written(text) && !text.contains('\n'));
    if question.multi_select || question.options.is_empty() || !drawn {
        return None;
    }
    let keys = CLAUDE_OPTION_KEYS
        .get(..question.options.len())?
        .iter()
        .map(|(key, _)| (*key).to_owned())
        .collect();
    Some(AgentQuestionDialogDrawing {
        title: format!("Ask · {}", question.header),
        other_option: question
            .other_answer
            .then(|| "Type something else".to_owned()),
        hint: "enter to select".into(),
        keys,
    })
}

/// The keys (W3C key and code) that pick the options of a question in
/// `provider_id`'s question dialog, in the options' order, or `None` when this
/// provider's dialog is not known. The Host writes one only while the dialog
/// draws that question as `AgentQuestionRequest::drawing` says.
#[must_use]
pub fn native_question_option_keys(
    provider_id: &str,
) -> Option<&'static [(&'static str, &'static str)]> {
    match provider_id {
        "claude" => Some(CLAUDE_OPTION_KEYS),
        _ => None,
    }
}

fn claude_question(value: &Value) -> Option<AgentQuestion> {
    let question = value.as_object()?;
    let kind = question.get("kind").map(Value::as_str);
    if !only(question, CLAUDE_QUESTION_FIELDS)
        || kind.is_some_and(|kind| kind != Some(CLAUDE_CHOICE_KIND))
    {
        return None;
    }
    let options = question
        .get("options")?
        .as_array()?
        .iter()
        .map(|option| {
            let option = option
                .as_object()
                .filter(|option| only(option, CLAUDE_OPTION_FIELDS))?;
            Some(AgentQuestionOption {
                label: option.get("label")?.as_str()?.into(),
                description: optional_text(option.get("description"))?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(AgentQuestion {
        header: optional_text(question.get("header"))?,
        question: question.get("question")?.as_str()?.into(),
        options,
        multi_select: match question.get("multiSelect") {
            None => false,
            Some(multi_select) => multi_select.as_bool()?,
        },
        other_answer: true,
    })
}

/// A text the provider may leave out, empty when it does.
fn optional_text(value: Option<&Value>) -> Option<String> {
    value.map_or(Some(String::new()), |text| text.as_str().map(Into::into))
}

fn only(object: &Map<String, Value>, fields: &[&str]) -> bool {
    object.keys().all(|field| fields.contains(&field.as_str()))
}

/// The name Claude gives the dialog of a question (OSC 7501 `msg`), on one
/// line: its first question and that question's options, which it keeps
/// while the person moves between the questions. The Host drops the
/// invisible characters of one.
fn claude_dialog_name(first: &AgentQuestion) -> String {
    let options: Vec<_> = first
        .options
        .iter()
        .map(|option| one_line(&option.label))
        .collect();
    format!(
        "answer: {} ({})",
        one_line(&first.question),
        options.join(" · ")
    )
    .replace(is_program_status_format_char, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(input: Value) -> Option<AgentQuestionRequest> {
        let event = serde_json::json!({ "tool_name": "AskUserQuestion", "tool_input": input });
        claude_question_request(event.as_object().unwrap())
    }

    fn asking(input: Value) -> Map<String, Value> {
        let event = serde_json::json!({
            "hook_event_name": "PermissionRequest",
            "session_id": "conversation-1",
            "tool_name": "AskUserQuestion",
            "tool_input": input,
        });
        event.as_object().unwrap().clone()
    }

    fn answer(question: &str, labels: &[&str], own_words: Option<&str>) -> AgentQuestionAnswer {
        AgentQuestionAnswer {
            question: question.into(),
            labels: labels.iter().map(|label| (*label).into()).collect(),
            own_words: own_words.map(Into::into),
        }
    }

    /// How the hook spells one answer to a question that offers `labels`.
    fn spelled(multi_select: bool, labels: &[&str], own_words: Option<&str>) -> String {
        let options: Vec<_> = ["Other", "Another"]
            .iter()
            .chain(labels)
            .map(|label| serde_json::json!({ "label": label }))
            .collect();
        let event = asking(serde_json::json!({ "questions": [{
            "question": "Which?", "options": options, "multiSelect": multi_select,
        }] }));
        let answers = vec![answer("Which?", labels, own_words)];
        let output = claude_question_answer_output(&event, answers).unwrap();
        let input = &output["hookSpecificOutput"]["decision"]["updatedInput"];
        input["answers"]["Which?"].as_str().unwrap().to_owned()
    }

    fn database() -> Value {
        serde_json::json!({
            "question": "Which database should the service use?",
            "header": "Database",
            "options": [
                { "label": "PostgreSQL", "description": "Relational, with the team's tooling" },
                { "label": "SQLite", "description": "One file, no server to run" },
            ],
            "multiSelect": false,
        })
    }

    /// The recordings of hmux-runtime's `claude_approval_dialogs` test prove
    /// the name against the real program.
    #[test]
    fn a_question_reads_as_claude_asks_it() {
        let checks = serde_json::json!({
            "question": "Which checks should run?",
            "options": [{ "label": "Lint" }, { "label": "Unit  tests" }],
            "multiSelect": true,
        });
        let request = asked(serde_json::json!({ "questions": [database(), checks] })).unwrap();
        let [first, second] = &request.questions[..] else {
            panic!("two questions");
        };
        assert_eq!(
            (
                first.header.as_str(),
                first.question.as_str(),
                first.multi_select
            ),
            ("Database", "Which database should the service use?", false)
        );
        assert_eq!(first.options[1].label, "SQLite");
        assert_eq!(first.options[1].description, "One file, no server to run");
        assert!(first.other_answer && second.other_answer);
        assert_eq!((second.header.as_str(), second.multi_select), ("", true));
        assert_eq!(second.options[1].description, "");
        assert_eq!(
            request.dialog.unwrap().name,
            "answer: Which database should the service use? (PostgreSQL · SQLite)"
        );
    }

    /// The recordings of hmux-runtime's `claude_approval_dialogs` test prove
    /// the drawing against the real program.
    #[test]
    fn a_question_alone_is_drawn_with_a_key_for_each_option() {
        let request = asked(serde_json::json!({ "questions": [database()] })).unwrap();
        let drawing = request.drawing.as_deref().unwrap();
        assert_eq!(
            (
                drawing.title.as_str(),
                drawing.other_option.as_deref(),
                drawing.hint.as_str(),
                &drawing.keys[..],
            ),
            (
                "Ask · Database",
                Some("Type something else"),
                "enter to select",
                &["1".to_owned(), "2".to_owned()][..],
            )
        );
        let keys = native_question_option_keys("claude").unwrap();
        assert_eq!(
            (keys.len(), keys[0], keys[1], keys[7]),
            (8, ("1", "Digit1"), ("2", "Digit2"), ("8", "Digit8"))
        );
        assert_eq!(native_question_option_keys("codex"), None);
    }

    /// A question's dialog name can be longer than any one text it carries;
    /// the projection that names it stays valid.
    #[test]
    fn a_long_question_is_drawn_and_named_in_full() {
        let long = "Which database should the service use? ".repeat(26);
        let mut question = database();
        question["question"] = long.trim_end().into();
        let request = asked(serde_json::json!({ "questions": [question] })).unwrap();
        let name = request.dialog.as_ref().unwrap().name.clone();
        assert!(name.len() > hmux_session_protocol::AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES);
        assert!(request.drawing.is_some());
        let projected = AgentQuestionRequest {
            dialog: None,
            drawing: None,
            dialog_name: Some(name),
            ..request
        };
        assert!(projected.is_valid());
    }

    /// A key toggles an option of a question that takes several, and moves
    /// on to the next question in a dialog of several: such a dialog, or one
    /// that does not show its texts as written, is answered in the terminal.
    #[test]
    fn a_dialog_a_key_does_not_answer_is_not_drawn() {
        let with = |field: &str, value: Value| {
            let mut question = database();
            question[field] = value;
            serde_json::json!({ "questions": [question] })
        };
        let mut described = database();
        described["options"][1]["description"] = "One file\nno server".into();
        let mut spaced = database();
        spaced["options"][0]["label"] = "PostgreSQL ".into();
        let mut second = database();
        second["question"] = "And which cache?".into();
        for input in [
            with("multiSelect", true.into()),
            serde_json::json!({ "questions": [database(), second] }),
            with("header", "".into()),
            with("question", "Which\ndatabase?".into()),
            with("question", "Which database? [REDACTED]".into()),
            serde_json::json!({ "questions": [described] }),
            serde_json::json!({ "questions": [spaced] }),
        ] {
            let request = asked(input.clone()).unwrap_or_else(|| panic!("{input}"));
            assert_eq!(request.drawing, None, "{input}");
        }
        let mut undescribed = database();
        undescribed["options"][0]
            .as_object_mut()
            .unwrap()
            .remove("description");
        let request = asked(serde_json::json!({ "questions": [undescribed] })).unwrap();
        assert!(request.drawing.is_some(), "an option without a description");
    }

    #[test]
    fn a_dialog_name_is_on_one_line_without_invisible_characters() {
        let request = asked(serde_json::json!({ "questions": [{
            "question": "Which  of\nthese\u{200b}?",
            "options": [{ "label": "One  a" }, { "label": "Two" }],
        }] }))
        .unwrap();
        assert_eq!(
            request.dialog.unwrap().name,
            "answer: Which of these? (One a · Two)"
        );
    }

    #[test]
    fn a_question_a_card_cannot_say_whole_asks_nothing() {
        let with = |field: &str, value: Value| {
            let mut question = database();
            question[field] = value;
            serde_json::json!({ "questions": [question] })
        };
        let mut preview = database();
        preview["options"][0]["preview"] = "<b>mockup</b>".into();
        for input in [
            serde_json::json!({ "questions": [] }),
            serde_json::json!({ "questions": [database()], "title": "Before I build" }),
            serde_json::json!({ "questions": [preview] }),
            with("kind", "text".into()),
            with("kind", Value::Null),
            with("helper", "One line".into()),
            with("multiSelect", "yes".into()),
            with("header", 7.into()),
            with(
                "options",
                serde_json::json!([{ "label": "Same" }, { "label": "Same" }]),
            ),
            with("options", serde_json::json!([{ "label": "Tab\there" }])),
            with("question", "x".repeat(2000).into()),
            serde_json::json!({ "questions": [database(), database()] }),
            serde_json::json!({ "questions": "Which?" }),
            serde_json::json!("Which?"),
        ] {
            assert_eq!(asked(input.clone()), None, "{input}");
        }
        assert!(asked(with("kind", "choice".into())).is_some());
        let metadata =
            serde_json::json!({ "questions": [database()], "metadata": { "source": "x" } });
        assert!(asked(metadata).is_some());
        let slimmed = serde_json::json!({
            "tool_name": "AskUserQuestion",
            "tool_input": { "questions": [database()] },
            "tool_input_slimmed": true,
        });
        assert_eq!(claude_question_request(slimmed.as_object().unwrap()), None);
    }

    /// Claude Code 2.1.347 and 2.1.358 write the same texts when the person
    /// answers in the terminal.
    #[test]
    fn an_answer_is_spelled_as_claude_reads_it() {
        for (multi_select, labels, own_words, text) in [
            (false, &["SQLite"][..], None, "SQLite"),
            (false, &["예, 진행"], None, "예, 진행"),
            (false, &["The \"fast\" one"], None, "The \"fast\" one"),
            (
                false,
                &[],
                Some("mine, \"and\" yours"),
                "mine, \"and\" yours",
            ),
            (true, &["Lint"], None, "Lint"),
            (true, &["Unit", "Lint"], None, "Unit, Lint"),
            (true, &["단위 테스트", "린트"], None, "단위 테스트, 린트"),
            (true, &["1,000 rows", "Lint"], None, "1,000 rows, Lint"),
            (true, &["예, 진행", "Lint"], None, "\"예, 진행\", Lint"),
            (true, &["Lint, fast"], None, "\"Lint, fast\""),
            (
                true,
                &["The \"빠른\" one", "a\\b", "a\\b, c"],
                None,
                "\"The \\\"빠른\\\" one\", a\\b, \"a\\\\b, c\"",
            ),
            (
                true,
                &["Lint, fast", "Unit"],
                Some("and, \"mine\""),
                "\"Lint, fast\", Unit, and, \"mine\"",
            ),
            (true, &[], Some("only, \"mine\""), "only, \"mine\""),
        ] {
            assert_eq!(spelled(multi_select, labels, own_words), text);
        }
    }

    #[test]
    fn answers_are_added_to_the_input_claude_gave() {
        let checks = serde_json::json!({
            "question": "Which checks?",
            "options": [{ "label": "Lint" }, { "label": "Unit" }],
            "multiSelect": true,
        });
        let input = serde_json::json!({
            "questions": [database(), checks],
            "metadata": { "source": "x" },
        });
        let first = "Which database should the service use?";
        let output = claude_question_answer_output(
            &asking(input.clone()),
            vec![
                answer("Which checks?", &["Unit", "Lint"], None),
                answer(first, &[], Some("MySQL")),
            ],
        );
        let mut updated = input;
        updated["answers"] = serde_json::json!({ first: "MySQL", "Which checks?": "Unit, Lint" });
        assert_eq!(
            output,
            Some(serde_json::json!({ "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "allow", "updatedInput": updated },
            }}))
        );
    }

    /// The output is leave to go on: an approval never gets it, whatever
    /// answers come with it, nor does a question without answers of its own.
    #[test]
    fn nothing_but_an_answered_question_is_allowed() {
        let first = "Which database should the service use?";
        let given = || vec![answer(first, &["SQLite"], None)];
        let asked = asking(serde_json::json!({ "questions": [database()] }));
        assert!(claude_answerable_question(&asked).is_some());
        assert!(claude_question_answer_output(&asked, given()).is_some());

        let with = |field: &str, value: Value| {
            let mut event = asked.clone();
            event.insert(field.into(), value);
            event
        };
        let mut previewed = database();
        previewed["options"][0]["preview"] = "mockup".into();
        for event in [
            with("tool_name", "Bash".into()),
            with("tool_name", "ExitPlanMode".into()),
            with("tool_name", Value::Null),
            with("hook_event_name", "PreToolUse".into()),
            with("tool_input_slimmed", true.into()),
            with(
                "tool_input",
                serde_json::json!({ "command": "rm -r build" }),
            ),
            with(
                "tool_input",
                serde_json::json!({ "questions": [previewed] }),
            ),
            Map::new(),
        ] {
            assert_eq!(claude_answerable_question(&event), None, "{event:?}");
            assert_eq!(claude_question_answer_output(&event, given()), None);
        }
        for answers in [
            vec![],
            vec![answer("Which cache?", &["SQLite"], None)],
            vec![answer(first, &["MySQL"], None)],
            vec![answer(first, &["SQLite", "PostgreSQL"], None)],
            vec![answer(first, &[], None)],
            vec![answer(first, &[], Some(" "))],
            [given(), given()].concat(),
        ] {
            assert_eq!(claude_question_answer_output(&asked, answers), None);
        }
    }
}
