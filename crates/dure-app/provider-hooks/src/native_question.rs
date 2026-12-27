//! A native provider's own question to the person: what it asks, as its hook
//! reports it, the name its program gives the dialog that asks it, how that
//! dialog draws it, and the key that picks each option there.
//!
//! A chat or phone surface shows the question while that exact dialog is open
//! in the terminal, so the Host must know which dialog is this question's. An
//! option picked there is typed into the dialog, so the Host must also know
//! how the dialog draws it. Every Claude spelling of it lives here.

use hmux_session_protocol::{
    AgentApprovalDialog, AgentQuestion, AgentQuestionDialogDrawing, AgentQuestionOption,
    AgentQuestionRequest, is_program_status_format_char,
};
use serde_json::{Map, Value};

use crate::native_approval::{is_drawn_as_written, one_line};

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
}
