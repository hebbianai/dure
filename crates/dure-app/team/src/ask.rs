//! What an agent's message asks its person, and which question a message of
//! the person's answers (#2651). The options and answers are the shape
//! Dure's Decisions already use, with one more kind: a few labelled fields.
//!
//! A choice is the person's word, not a permission: nothing here grants
//! anything. Each question stands alone, and the host keeps whether it is
//! open, so every client shows the same.

use serde::{Deserialize, Serialize};

/// A question an agent's message asks, and where it stands.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    /// What the person can answer with. None when the message asks in
    /// plain words, which only the person's own words answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<AskResponse>,
    pub state: AskState,
    /// The person's message that answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<u64>,
    /// When it was answered, withdrawn or passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<i64>,
    /// What the agent goes on with when no answer came by `by_ms`: its own
    /// decision, never the person's word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_ms: Option<i64>,
}

/// Where a question stands.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AskState {
    Open,
    /// By a choice, the fields, or the person's own words.
    Answered,
    /// By its agent, by deleting its message, by retention or by removing
    /// the agent.
    Withdrawn,
    /// Its time came with no answer, and the agent went on with what it
    /// said it would.
    Passed,
}

/// What the person can answer a question with: one or several of a few
/// choices, or a few fields to fill in. Never both.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AskResponse {
    #[serde(rename_all = "camelCase")]
    Select {
        options: Vec<AskOption>,
        min_selections: u8,
        max_selections: u8,
    },
    Fields {
        fields: Vec<AskField>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskOption {
    pub id: String,
    pub label: String,
    /// The line of explanation under the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_markdown: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskField {
    pub id: String,
    pub label: String,
    /// Filled in already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Which message of the same direct conversation a message answers, the
/// person's or an agent's: a question, which an answer settles while it is
/// open, or any other message, whose words it only says it refers to. A
/// value answers an open question alone; none when the words are the
/// answer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answers {
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<AskAnswer>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AskAnswer {
    #[serde(rename_all = "camelCase")]
    Select {
        option_ids: Vec<String>,
    },
    Fields {
        values: Vec<FieldValue>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FieldValue {
    pub id: String,
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The JSON is the shape of Decisions' options and answers, which the
    /// desktop's question card already reads.
    #[test]
    fn a_question_and_its_answer_read_as_decisions_write_them() {
        let asked = json!({
            "response": {"kind": "select", "minSelections": 1, "maxSelections": 1,
                "options": [{"id": "o1", "label": "Keep the old tokens",
                             "descriptionMarkdown": "needs a migration"},
                            {"id": "o2", "label": "Start fresh"}]},
            "state": "passed",
            "settledAtMs": 1_700_000_040_000_i64,
            "otherwise": "Start fresh",
            "byMs": 1_700_000_040_000_i64,
        });
        let ask: Ask = serde_json::from_value(asked.clone()).expect("an ask");
        assert_eq!(ask.state, AskState::Passed);
        assert_eq!(serde_json::to_value(&ask).expect("json"), asked);

        let fields = json!({"response": {"kind": "fields", "fields": [
            {"id": "f1", "label": "When should it go out?", "value": "Tomorrow, 9:00 AM"}]},
            "state": "open"});
        let ask: Ask = serde_json::from_value(fields.clone()).expect("fields");
        assert_eq!(serde_json::to_value(&ask).expect("json"), fields);

        let words = json!({"state": "open", "otherwise": "go on", "byMs": 1});
        let ask: Ask = serde_json::from_value(words).expect("plain words");
        assert_eq!(ask.response, None);

        for answered in [
            json!({"seq": 41, "value": {"kind": "select", "optionIds": ["o2"]}}),
            json!({"seq": 41, "value": {"kind": "fields",
                   "values": [{"id": "f1", "value": "Monday"}]}}),
            json!({"seq": 41}),
        ] {
            let answers: Answers = serde_json::from_value(answered.clone()).expect("answers");
            assert_eq!(serde_json::to_value(&answers).expect("json"), answered);
        }
    }
}
