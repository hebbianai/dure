//! What a provider asks the person with a question of its own: a few
//! questions, each with the options it offers, as its adapter read them from
//! the provider's own event. It is never inferred from terminal output. The
//! Host keeps it with the question it arrived with, interprets only its
//! `dialog` and `drawing`, and projects it beside `input_required` while the
//! program shows that dialog.
use crate::AgentApprovalDialog;
use crate::terminal_frames::is_dialog_name;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// Most questions one request carries.
pub const AGENT_QUESTION_REQUEST_MAX_QUESTIONS: usize = 4;
/// Most options one question offers.
pub const AGENT_QUESTION_REQUEST_MAX_OPTIONS: usize = 8;
/// Longest single text: a question, its header, an option or its description.
pub const AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES: usize = 1024;
/// Longest the texts of one request are together.
pub const AGENT_QUESTION_REQUEST_MAX_TOTAL_BYTES: usize = 8192;

/// The questions a provider asks at once, in its order.
#[derive(Clone, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionRequest {
    pub questions: Vec<AgentQuestion>,
    /// The dialog that asks them in the provider's terminal, from a reporter
    /// whose adapter knows it. The Host keeps it and never projects it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<AgentApprovalDialog>,
    /// How the program draws that dialog, when one of its options can be
    /// picked from outside the terminal. The Host keeps it and never projects
    /// it. Hosts that predate it ignore it and take no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<Box<AgentQuestionDialogDrawing>>,
    /// On a projection, the name of that dialog, only while the program
    /// reports it open and it takes an answer. A surface offers the options
    /// only then (`answerable_question`): without it the question is answered
    /// in the terminal. Hosts that predate the field never send it, and a
    /// reporter's is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog_name: Option<String>,
    /// On a projection, that the hook which reported it waits for the
    /// person's answers to all of its questions, and no key reached the
    /// terminal since it opened. A surface sends them only then
    /// (`take_answers`). Hosts that predate the field never send it, and a
    /// reporter's is ignored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub takes_answers: bool,
}

/// How a provider's terminal draws the dialog of one question whose options
/// each answer it with one key, as its adapter knows it: a title under a
/// full-width rule, the question, its options numbered in their order with
/// their descriptions under them, the option for an answer in the person's
/// own words, and the key hints at the bottom of the screen. The question and
/// its options are the request's own, so this holds only the words the
/// program adds and the keys. An answer is a key typed into the dialog, so the
/// Host writes one only while the program reports this dialog open and the
/// live screen shows it whole, untouched and taking the keys.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionDialogDrawing {
    /// Its title, such as `Ask · Database`.
    pub title: String,
    /// The option after the question's own that takes an answer in the
    /// person's own words, such as `Type something else`. Beside
    /// `AgentQuestion::other_answer` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_option: Option<String>,
    /// One of the key hints.
    pub hint: String,
    /// The key that picks each option and answers the question with it (W3C
    /// `KeyboardEvent` `key`), in the options' order.
    pub keys: Vec<String>,
}

/// One question and the options it offers.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestion {
    /// A short label for the question, such as `Database`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    pub question: String,
    pub options: Vec<AgentQuestionOption>,
    /// The person may pick more than one option.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    /// The person may answer in their own words instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other_answer: bool,
}

/// One option of a question.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionOption {
    pub label: String,
    /// What picking it means.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl AgentQuestionRequest {
    /// Bounded, printable texts, with distinct questions that each offer
    /// distinct options or an answer of the person's own. A drawing describes
    /// the dialog of one question whose options it picks with distinct keys.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let mut asked = HashSet::new();
        (1..=AGENT_QUESTION_REQUEST_MAX_QUESTIONS).contains(&self.questions.len())
            && self
                .questions
                .iter()
                .all(|question| question.is_valid() && asked.insert(question.question.as_str()))
            && self.texts().map(str::len).sum::<usize>() <= AGENT_QUESTION_REQUEST_MAX_TOTAL_BYTES
            && self
                .dialog
                .as_ref()
                .is_none_or(AgentApprovalDialog::is_valid)
            && self.drawing.as_deref().is_none_or(|drawing| {
                self.dialog.is_some()
                    && self
                        .one_choice()
                        .is_some_and(|question| drawing.draws(question))
            })
            && self.dialog_name.as_deref().is_none_or(is_dialog_name)
    }

    /// The question a surface may answer now by picking one of its options:
    /// while the request's dialog takes an answer (`dialog_name`), the one
    /// question it asks, if each of its options answers it alone.
    #[must_use]
    pub fn answerable_question(&self) -> Option<&AgentQuestion> {
        self.dialog_name.as_ref()?;
        self.one_choice()
    }

    /// Its only question, when that takes one option.
    fn one_choice(&self) -> Option<&AgentQuestion> {
        match &self.questions[..] {
            [question] if !question.multi_select && !question.options.is_empty() => Some(question),
            _ => None,
        }
    }

    fn texts(&self) -> impl Iterator<Item = &str> {
        self.questions.iter().flat_map(|question| {
            [question.header.as_str(), question.question.as_str()]
                .into_iter()
                .chain(
                    question
                        .options
                        .iter()
                        .flat_map(|option| [option.label.as_str(), option.description.as_str()]),
                )
        })
    }
}

impl AgentQuestion {
    fn is_valid(&self) -> bool {
        let mut labels = HashSet::new();
        is_text(&self.question, true)
            && (self.header.is_empty() || is_text(&self.header, false))
            && self.options.len() <= AGENT_QUESTION_REQUEST_MAX_OPTIONS
            && (self.other_answer || !self.options.is_empty())
            && self.options.iter().all(|option| {
                is_text(&option.label, false)
                    && (option.description.is_empty() || is_text(&option.description, true))
                    && labels.insert(option.label.as_str())
            })
    }
}

impl AgentQuestionDialogDrawing {
    /// The longest key name.
    const MAX_KEY_BYTES: usize = 32;

    /// Whether it can draw `question`: one-line texts, the answer in the
    /// person's own words where the question takes one, and one distinct key
    /// for each option.
    fn draws(&self, question: &AgentQuestion) -> bool {
        let mut keys = HashSet::new();
        is_text(&self.title, false)
            && is_text(&self.hint, false)
            && self
                .other_option
                .as_deref()
                .is_none_or(|other| is_text(other, false))
            && self.other_option.is_some() == question.other_answer
            && self.keys.len() == question.options.len()
            && self.keys.iter().all(|key| {
                key.len() <= Self::MAX_KEY_BYTES && is_text(key, false) && keys.insert(key)
            })
    }
}

/// A bounded text with something to read, on one line or, where `lines`
/// allows, on several.
fn is_text(text: &str, lines: bool) -> bool {
    !text.trim().is_empty()
        && text.len() <= AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES
        && !text
            .chars()
            .any(|c| c.is_control() && !(lines && c == '\n'))
}

// The texts are the provider's; diagnostics name only how much it asks.
impl fmt::Debug for AgentQuestionRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentQuestionRequest")
            .field(
                "options",
                &self
                    .questions
                    .iter()
                    .map(|question| question.options.len())
                    .collect::<Vec<_>>(),
            )
            .field("dialog", &self.dialog)
            .field("drawing", &self.drawing)
            .field("dialog_named", &self.dialog_name.is_some())
            .field("takes_answers", &self.takes_answers)
            .finish()
    }
}

impl fmt::Debug for AgentQuestionDialogDrawing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentQuestionDialogDrawing")
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for AgentQuestion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentQuestion")
            .field("question_len", &self.question.len())
            .field("options", &self.options.len())
            .field("multi_select", &self.multi_select)
            .field("other_answer", &self.other_answer)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for AgentQuestionOption {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentQuestionOption")
            .field("label_len", &self.label.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(label: &str) -> AgentQuestionOption {
        AgentQuestionOption {
            label: label.into(),
            description: format!("About {label}"),
        }
    }

    fn question(text: &str) -> AgentQuestion {
        AgentQuestion {
            header: "Database".into(),
            question: text.into(),
            options: vec![option("PostgreSQL"), option("SQLite")],
            multi_select: false,
            other_answer: true,
        }
    }

    fn request(questions: Vec<AgentQuestion>) -> AgentQuestionRequest {
        AgentQuestionRequest {
            questions,
            ..AgentQuestionRequest::default()
        }
    }

    fn drawing() -> AgentQuestionDialogDrawing {
        AgentQuestionDialogDrawing {
            title: "Ask · Database".into(),
            other_option: Some("Type something else".into()),
            hint: "enter to select".into(),
            keys: vec!["1".into(), "2".into()],
        }
    }

    /// `question("Which?")` asked in a dialog that draws it as `drawing`.
    fn drawn(drawing: AgentQuestionDialogDrawing) -> AgentQuestionRequest {
        AgentQuestionRequest {
            dialog: Some(AgentApprovalDialog {
                name: "answer: Which? (PostgreSQL · SQLite)".into(),
                drawing: None,
                terminal_only: false,
            }),
            drawing: Some(Box::new(drawing)),
            ..request(vec![question("Which?")])
        }
    }

    #[test]
    fn a_request_asks_distinct_bounded_questions() {
        assert!(request(vec![question("Which database?")]).is_valid());
        assert!(request(vec![question("Which?"), question("And?")]).is_valid());
        assert!(!request(vec![]).is_valid());
        assert!(!request(vec![question("Which?"), question("Which?")]).is_valid());
        let five = (0..5).map(|n| question(&format!("Q{n}?"))).collect();
        assert!(!request(five).is_valid());
        let long = "x".repeat(AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES + 1);
        assert!(!request(vec![question(&long)]).is_valid());
        let mut large = question("Which?");
        large.options = (0..AGENT_QUESTION_REQUEST_MAX_OPTIONS)
            .map(|n| AgentQuestionOption {
                label: format!("Option {n}"),
                description: "d".repeat(AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES),
            })
            .collect();
        assert!(
            !request(vec![large]).is_valid(),
            "the texts are too long together"
        );
    }

    #[test]
    fn a_question_offers_distinct_printable_options_or_an_own_answer() {
        let valid = |edit: &dyn Fn(&mut AgentQuestion)| {
            let mut asked = question("Which?");
            edit(&mut asked);
            request(vec![asked]).is_valid()
        };
        assert!(valid(&|asked| asked.question = "Which\nof these?".into()));
        assert!(valid(&|asked| asked.header.clear()));
        assert!(valid(&|asked| asked.options[0].description.clear()));
        assert!(valid(&|asked| asked.options.clear()));
        assert!(!valid(&|asked| {
            asked.options.clear();
            asked.other_answer = false;
        }));
        assert!(!valid(&|asked| asked.options[1].label = "PostgreSQL".into()));
        assert!(!valid(
            &|asked| asked.options[0].label = "Postgre\nSQL".into()
        ));
        assert!(!valid(&|asked| asked.header = "Data\u{1b}base".into()));
        assert!(!valid(&|asked| asked.question = "  ".into()));
        assert!(!valid(&|asked| asked.question = "Which\r?".into()));
        assert!(!valid(&|asked| asked.options[0].label.clear()));
    }

    #[test]
    fn a_drawing_picks_each_option_of_one_question_with_its_own_key() {
        assert!(drawn(drawing()).is_valid());
        let valid = |edit: &dyn Fn(&mut AgentQuestionRequest)| {
            let mut asked = drawn(drawing());
            edit(&mut asked);
            asked.is_valid()
        };
        fn drawing_of(asked: &mut AgentQuestionRequest) -> &mut AgentQuestionDialogDrawing {
            asked.drawing.as_deref_mut().unwrap()
        }
        assert!(!valid(&|asked| asked.dialog = None), "it draws a dialog");
        assert!(!valid(&|asked| drawing_of(asked).keys.truncate(1)));
        assert!(!valid(&|asked| drawing_of(asked).keys[1] = "1".into()));
        assert!(!valid(&|asked| drawing_of(asked).keys[1] = String::new()));
        assert!(!valid(&|asked| drawing_of(asked).keys[1] = "x".repeat(33)));
        assert!(!valid(&|asked| drawing_of(asked).title = "Ask\n".into()));
        assert!(!valid(&|asked| drawing_of(asked).hint.clear()));
        assert!(
            !valid(&|asked| drawing_of(asked).other_option = None),
            "the question takes an answer of the person's own"
        );
        assert!(!valid(&|asked| asked.questions[0].other_answer = false));
        assert!(valid(&|asked| {
            asked.questions[0].other_answer = false;
            drawing_of(asked).other_option = None;
        }));
        assert!(
            !valid(&|asked| asked.questions[0].multi_select = true),
            "a key toggles an option of a question that takes several"
        );
        assert!(
            !valid(&|asked| asked.questions.push(question("And?"))),
            "a key moves on to the next question"
        );
    }

    #[test]
    fn a_question_is_answerable_while_its_dialog_is_named_and_takes_one_option() {
        let named = |mut asked: AgentQuestionRequest| {
            asked.dialog = None;
            asked.drawing = None;
            asked.dialog_name = Some("answer: Which? (PostgreSQL · SQLite)".into());
            assert!(asked.is_valid());
            asked
        };
        let asked = named(request(vec![question("Which?")]));
        assert_eq!(
            asked
                .answerable_question()
                .map(|question| &question.question[..]),
            Some("Which?")
        );
        assert_eq!(
            request(vec![question("Which?")]).answerable_question(),
            None
        );
        let mut several = question("Which?");
        several.multi_select = true;
        assert_eq!(named(request(vec![several])).answerable_question(), None);
        let two = named(request(vec![question("Which?"), question("And?")]));
        assert_eq!(two.answerable_question(), None);
        // A dialog's name may be longer than any one of its texts.
        let mut long = named(request(vec![question("Which?")]));
        let max = crate::AGENT_APPROVAL_REQUEST_MAX_DIALOG_NAME_BYTES;
        long.dialog_name = Some("x".repeat(AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES + 1));
        assert!(long.is_valid());
        long.dialog_name = Some("x".repeat(max));
        assert!(long.is_valid());
        long.dialog_name = Some("x".repeat(max + 1));
        assert!(!long.is_valid());
        long.dialog_name = Some("answer:\nWhich?".into());
        assert!(!long.is_valid());
    }

    #[test]
    fn diagnostics_leave_the_texts_out() {
        let mut asked = drawn(drawing());
        asked.questions[0].question = "Which secret?".into();
        asked.dialog_name = Some("answer: Which secret?".into());
        let shown = format!("{asked:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("PostgreSQL") && !shown.contains("Ask"),
            "{shown}"
        );
    }

    #[test]
    fn the_wire_names_its_fields_and_omits_what_is_empty() {
        let mut asked = question("Which?");
        asked.header.clear();
        asked.options[1].description.clear();
        asked.multi_select = true;
        asked.other_answer = false;
        let encoded = serde_json::to_value(request(vec![asked])).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({ "questions": [{
                "question": "Which?",
                "options": [
                    { "label": "PostgreSQL", "description": "About PostgreSQL" },
                    { "label": "SQLite" },
                ],
                "multi_select": true,
            }] })
        );
        let decoded: AgentQuestionRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.questions[0].options[1].description, "");

        let mut drawn = drawn(drawing());
        drawn.dialog_name = Some("answer: Which?".into());
        assert_eq!(
            serde_json::to_value(&drawn).unwrap().get("takes_answers"),
            None
        );
        drawn.takes_answers = true;
        let encoded = serde_json::to_value(&drawn).unwrap();
        assert_eq!(
            (&encoded["drawing"], &encoded["dialog_name"]),
            (
                &serde_json::json!({
                    "title": "Ask · Database",
                    "other_option": "Type something else",
                    "hint": "enter to select",
                    "keys": ["1", "2"],
                }),
                &serde_json::json!("answer: Which?"),
            )
        );
        assert_eq!(encoded["takes_answers"], true);
        let decoded: AgentQuestionRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, drawn);
    }
}
