//! The question an agent waits on, as the catalog carries it (#2011): what the
//! alert about it says, and what a card on the phone shows.
//!
//! It is presentation. One a phone cannot read, or one past the Host's bounds,
//! is absent ([`readable`]): the row, and the catalog it is in, read as before,
//! and the question is answered in the agent's terminal.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// Most questions one request asks, most options one question offers, and the
/// longest one text and all of a request's texts are: the Host's bounds
/// (`agent_question.rs` in `hmux-session-protocol`, which a phone's hub client
/// does not link).
pub const MAX_QUESTIONS: usize = 4;
pub const MAX_OPTIONS: usize = 8;
pub const MAX_TEXT_BYTES: usize = 1024;
pub const MAX_TOTAL_BYTES: usize = 8192;
/// The longest name a dialog has.
pub const MAX_DIALOG_NAME_BYTES: usize = 2048;

/// A pending question as the desktop's runtime state names it: the Host's
/// attention id, and what the provider asks.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuestion {
    pub attention_id: String,
    pub request: SessionQuestionRequest,
}

// The texts are the provider's; diagnostics name only how much it asks.
impl fmt::Debug for SessionQuestion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionQuestion")
            .field("attention_id", &self.attention_id)
            .field("questions", &self.request.questions.len())
            .finish_non_exhaustive()
    }
}

/// The questions a provider asks at once, in its order.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuestionRequest {
    pub questions: Vec<SessionAskedQuestion>,
    /// The dialog that asks them, while the Host would pick one of its options
    /// for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog_name: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionAskedQuestion {
    /// A short label for the question, such as `Database`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub question: String,
    pub options: Vec<SessionQuestionOption>,
    /// The person may pick more than one option.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    /// The person may answer in their own words instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other_answer: bool,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuestionOption {
    pub label: String,
    /// What picking it means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl SessionQuestion {
    /// Within the Host's bounds, with something to read in every text, and
    /// each question and each of its options told apart, as the phone's shared
    /// reader takes it (`parseAgentQuestionRequest`).
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let questions = &self.request.questions;
        let mut asked = HashSet::new();
        !self.attention_id.is_empty()
            && (1..=MAX_QUESTIONS).contains(&questions.len())
            && questions
                .iter()
                .all(|each| each.is_valid() && asked.insert(each.question.as_str()))
            && questions
                .iter()
                .flat_map(SessionAskedQuestion::texts)
                .map(str::len)
                .sum::<usize>()
                <= MAX_TOTAL_BYTES
            && self
                .request
                .dialog_name
                .as_deref()
                .is_none_or(|name| is_text(name, false, MAX_DIALOG_NAME_BYTES))
    }

    /// How many bytes its texts are, which a catalog budgets.
    #[must_use]
    pub fn text_bytes(&self) -> usize {
        self.request
            .questions
            .iter()
            .flat_map(SessionAskedQuestion::texts)
            .chain(self.request.dialog_name.as_deref())
            .map(str::len)
            .sum()
    }
}

impl SessionAskedQuestion {
    fn is_valid(&self) -> bool {
        let mut labels = HashSet::new();
        is_text(&self.question, true, MAX_TEXT_BYTES)
            && self
                .header
                .as_deref()
                .is_none_or(|header| is_text(header, false, MAX_TEXT_BYTES))
            && self.options.len() <= MAX_OPTIONS
            && (self.other_answer || !self.options.is_empty())
            && self.options.iter().all(|option| {
                is_text(&option.label, false, MAX_TEXT_BYTES)
                    && option
                        .description
                        .as_deref()
                        .is_none_or(|said| is_text(said, true, MAX_TEXT_BYTES))
                    && labels.insert(option.label.as_str())
            })
    }

    fn texts(&self) -> impl Iterator<Item = &str> {
        self.header
            .as_deref()
            .into_iter()
            .chain([self.question.as_str()])
            .chain(self.options.iter().flat_map(|option| {
                [option.label.as_str()]
                    .into_iter()
                    .chain(option.description.as_deref())
            }))
    }
}

/// A bounded text with something to read, on one line or, where `lines`
/// allows, on several.
fn is_text(text: &str, lines: bool, limit: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= limit
        && !text
            .chars()
            .any(|each| each.is_control() && !(lines && each == '\n'))
}

/// The question a row carries, or none for one this build cannot read or one
/// past the bounds, whatever is there in its place.
pub(crate) fn readable<'de, D>(deserializer: D) -> Result<Option<SessionQuestion>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let carried = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(carried)
        .ok()
        .filter(SessionQuestion::is_valid))
}

#[cfg(test)]
mod tests {
    use crate::catalog::{self, HUB_CATALOG_VERSION};
    use crate::frame;
    use serde_json::{Value, json};

    fn question() -> Value {
        json!({
            "attentionId": "attention-4",
            "request": {
                "questions": [{
                    "header": "Database",
                    "question": "Which database should the build image ship?",
                    "options": [
                        { "label": "PostgreSQL", "description": "Matches production." },
                        { "label": "SQLite" },
                    ],
                    "otherAnswer": true,
                }],
                "dialogName": "Ask: Database",
            },
        })
    }

    /// The catalog a phone reads whose first row carries `question`.
    fn read_with(question: &Value) -> catalog::HubCatalog {
        let row = |session: &str, presentation: Value| {
            json!({
                "session_id": session, "session_name": session, "presentation": presentation,
                "workspace_id": "w", "session_class": "managed", "lifecycle": "ready",
                "provider_id": "claude", "runner_principal": "me", "runner_instance": "r",
                "channel_epoch": "1", "host_instance_id": "h", "terminal_epoch": "7",
                "capabilities": [], "box_id": "b", "box_label": "Laptop",
            })
        };
        let wire = json!({
            "hub_catalog_version": HUB_CATALOG_VERSION,
            "sessions": [
                row("asking", json!({ "projectName": "dure", "displayState": "input", "question": question })),
                row("other", json!({ "projectName": "site" })),
            ],
            "unreachable": [],
        });
        let framed = frame::encode(&wire, frame::MAX_CATALOG_BYTES).unwrap();
        catalog::read(&mut framed.as_slice()).unwrap()
    }

    #[test]
    fn a_question_travels_in_the_shape_the_shared_reader_takes() {
        let read = read_with(&question());
        let presentation = read.sessions[0].presentation.as_ref().unwrap();
        assert_eq!(
            serde_json::to_value(presentation).unwrap()["question"],
            question()
        );
        // An older computer says none, and a row without one writes nothing.
        let without = read.sessions[1].presentation.as_ref().unwrap();
        assert_eq!(without.question, None);
        assert_eq!(
            serde_json::to_value(without).unwrap(),
            json!({ "projectName": "site" })
        );
    }

    /// The Dure lead's condition on #2011: a bad question costs its own field
    /// alone, never the row or the catalog.
    #[test]
    fn a_question_that_cannot_be_read_is_absent_and_the_catalog_stands() {
        let with = |change: &dyn Fn(&mut Value)| {
            let mut changed = question();
            change(&mut changed);
            changed
        };
        let ask = |text: String| json!({ "question": text, "options": [{ "label": "Yes" }] });
        let bad = [
            ("a wrong type", json!("Which database?")),
            ("nothing", Value::Null),
            ("a list", json!([question()])),
            ("no attention id", with(&|it| it["attentionId"] = json!(""))),
            (
                "a question that is a number",
                with(&|it| it["request"]["questions"][0]["question"] = json!(7)),
            ),
            (
                "no question",
                with(&|it| it["request"]["questions"] = json!([])),
            ),
            (
                "five questions",
                with(&|it| {
                    it["request"]["questions"] =
                        (0..5).map(|n| ask(format!("Question {n}?"))).collect();
                }),
            ),
            (
                "one text over 1 KiB",
                with(&|it| it["request"]["questions"][0]["question"] = json!("a".repeat(1025))),
            ),
            (
                "over 8 KiB together",
                with(&|it| {
                    it["request"]["questions"][0]["options"] = (0..8)
                        .map(
                            |n| json!({ "label": format!("{n}"), "description": "a".repeat(1024) }),
                        )
                        .collect();
                }),
            ),
            (
                "nine options",
                with(&|it| {
                    it["request"]["questions"][0]["options"] =
                        (0..9).map(|n| json!({ "label": format!("{n}") })).collect();
                }),
            ),
            (
                "the same option twice",
                with(&|it| {
                    it["request"]["questions"][0]["options"] =
                        json!([{ "label": "Yes" }, { "label": "Yes" }]);
                }),
            ),
        ];
        for (what, question) in bad {
            let read = read_with(&question);
            assert_eq!(read.sessions.len(), 2, "{what}");
            let presentation = read.sessions[0].presentation.as_ref().unwrap();
            assert_eq!(presentation.question, None, "{what}");
            assert_eq!(presentation.project_name.as_deref(), Some("dure"), "{what}");
            assert_eq!(
                presentation.display_state.as_deref(),
                Some("input"),
                "{what}"
            );
        }
    }
}
