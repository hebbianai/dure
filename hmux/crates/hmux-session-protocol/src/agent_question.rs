//! What a provider asks the person with a question of its own: a few
//! questions, each with the options it offers, as its adapter read them from
//! the provider's own event. It is never inferred from terminal output. The
//! Host keeps it with the question it arrived with, interprets only its
//! `dialog`, and projects it beside `input_required` while the program shows
//! that dialog.
use crate::AgentApprovalDialog;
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
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionRequest {
    pub questions: Vec<AgentQuestion>,
    /// The dialog that asks them in the provider's terminal, from a reporter
    /// whose adapter knows it. The Host keeps it and never projects it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<AgentApprovalDialog>,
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
    /// distinct options or an answer of the person's own.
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
            .finish()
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
            dialog: None,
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
    fn diagnostics_leave_the_texts_out() {
        let shown = format!("{:?}", request(vec![question("Which secret?")]));
        assert!(
            !shown.contains("secret") && !shown.contains("PostgreSQL"),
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
    }
}
