//! What an agent's message asks its person, and which question a message of
//! the person's answers (#2651). The options and answers are the shape
//! Dure's Decisions already use, with two more kinds: a few labelled fields,
//! and a secret the agent never reads (#2843).
//!
//! A choice is the person's word, not a permission: nothing here grants
//! anything. Each question stands alone, and the host keeps whether it is
//! open, so every client shows the same.

use serde::{Deserialize, Serialize};

use crate::conversation::{beginning, check_line, check_text, is_unseen};
use crate::decision::check_project;
use crate::redact::{holds_known_key, redact};

/// How many options a choice has, and how many fields a form.
const OPTIONS: std::ops::RangeInclusive<usize> = 2..=6;
const FIELDS: std::ops::RangeInclusive<usize> = 1..=4;
/// The most characters of a label, and of the line of explanation under one.
const MAX_LABEL: usize = 80;
const MAX_EXPLANATION: usize = 280;
/// The furthest ahead a question's time may be: what waits longer is asked
/// again when it matters.
pub const MAX_BY_AHEAD_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The most bytes of a field's value, of a secret's command and of a folder.
const MAX_VALUE_BYTES: usize = 1024;
/// The most bytes of the id of an option or a field, and of a secret's name.
const MAX_ID_BYTES: usize = 64;

/// The most characters of the message a reply answers that the agent the
/// reply goes to is told.
pub const MAX_QUOTED: usize = 200;

/// What a field is not for: an answer is words, kept and sent to the agent.
/// It helps an agent to the right way and guards nothing, so it names only
/// what is never meant otherwise ("token" alone also counts words), and
/// only where a label asks for it ([`asks_for_secret`]).
const SECRET_LABELS: &[&str] = &[
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "api key",
    "access key",
    "secret key",
    "private key",
    "access token",
    "api token",
    "auth token",
    "verification code",
    "one-time code",
];

/// What an agent asks with a message.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    /// What the person can answer with. None when the message asks in
    /// plain words, which only the person's own words answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<AskResponse>,
    /// What the agent goes on with when no answer came by `by_ms`: its own
    /// decision, never the person's word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_ms: Option<i64>,
    /// It asks leave: to spend money, delete, publish, give access or sign
    /// in. The person gives it each time: nothing the person decided for the
    /// project answers it, so it is never kept as a decision (#2846).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub permission: bool,
    /// The project it is asked for, which a decision the person keeps from
    /// its answer holds for ([`crate::decision`]): only the agent's backend
    /// names it, from where the agent runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// A question an agent's message asks, and where it stands.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    #[serde(flatten)]
    pub question: Question,
    pub state: AskState,
    /// The person's message that answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<u64>,
    /// When it was answered, withdrawn or passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<i64>,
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
    /// A state this build does not know. It is not open to an answer.
    #[serde(other)]
    Unknown,
}

/// The complete request a desktop saw on a server. The server compares it
/// with its own card before admitting a value into the holder.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerCard {
    pub conversation: crate::id::ResourceId,
    pub seq: u64,
    pub message: crate::id::ResourceId,
    pub agent: crate::id::AgentRef,
    pub label: String,
    pub name: String,
    pub command: String,
    pub folder: String,
}

/// Only the value has different owners at the two ends of the connection.
/// An inspection and a take-back cannot carry a value.
#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ServerAction<T> {
    Inspect {},
    Give {
        submission_id: crate::id::ClientId,
        latest_start_ms: i64,
        value: T,
    },
    TakeBack {},
}

/// What the person can answer a question with: one or several of a few
/// choices, a few fields to fill in, or a secret. Never two of them.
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
    /// A password, key or code for one command, given once. Neither the
    /// question nor its answer ever holds the value (#2843).
    Secret {
        label: String,
        /// The environment variable the command gets it as.
        name: String,
        /// The command as a shell would read it, and where it runs.
        command: String,
        folder: String,
    },
    /// A kind this build does not know. The message's words still show.
    #[serde(other)]
    Unknown,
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
    /// Whether the person gave the secret or declined. That they gave it is
    /// said by the backend that holds it, never by a client.
    Secret {
        given: bool,
    },
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FieldValue {
    pub id: String,
    pub value: String,
}

/// The beginning of the message a reply answers, as the agent the reply
/// goes to is told it, so that an agent with several messages out knows
/// which one "yes" belongs to (#2651): one line of at most [`MAX_QUOTED`]
/// characters, cut between two of them.
///
/// What looks like a secret is taken out whoever wrote it, the person too:
/// the line is Dure's, not theirs. It goes before the cut, which could
/// leave half of one that no longer looks like it, and after what nobody
/// sees, which could hide one. None when nothing of the text shows.
#[must_use]
pub fn quoted(answered: &str) -> Option<String> {
    one_line(answered).map(|line| beginning(&line, MAX_QUOTED))
}

/// `text` as one line, whole: what [`quoted`] cuts, for words that are
/// kept as they were said (#2846). None when nothing of it shows.
#[must_use]
pub fn one_line(text: &str) -> Option<String> {
    let drawn: String = text
        .chars()
        .filter(|&character| {
            character.is_whitespace() || !character.is_control() && !is_unseen(character)
        })
        .collect();
    let kept = redact(&drawn).text;
    let line = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

impl Ask {
    /// A question that waits for its first answer.
    pub(crate) fn open(question: Question) -> Self {
        Self {
            question,
            state: AskState::Open,
            settled_by: None,
            settled_at_ms: None,
        }
    }

    /// The same question, settled.
    pub(crate) fn settled(self, state: AskState, by: Option<u64>, at_ms: i64) -> Self {
        Self {
            question: self.question,
            state,
            settled_by: by,
            settled_at_ms: Some(at_ms),
        }
    }

    /// Whether the person's own words may settle it: while it waits for
    /// them, open or passed (#2843). Never a secret: what they typed would
    /// be kept and sent to the agent.
    pub(crate) fn takes_words(&self) -> bool {
        matches!(self.state, AskState::Open | AskState::Passed) && self.question.in_words()
    }
}

impl Question {
    /// Whether words can answer it.
    pub(crate) fn in_words(&self) -> bool {
        !matches!(
            self.response,
            Some(AskResponse::Secret { .. } | AskResponse::Unknown)
        )
    }

    /// Why it can't be asked.
    pub(crate) fn check(&self) -> Result<(), &'static str> {
        // Leave is the person's to give: nothing happens without it.
        if self.permission && (self.otherwise.is_some() || self.by_ms.is_some()) {
            return Err("permission_otherwise");
        }
        // What the agent goes on with and by when come together: the host
        // checks the time against its own clock ([`crate::host`]).
        match (&self.otherwise, self.by_ms) {
            (Some(otherwise), Some(_)) => check_shown(otherwise, MAX_EXPLANATION)?,
            (None, None) => {}
            _ => return Err("otherwise_by"),
        }
        if let Some(project) = &self.project {
            check_project(project)?;
        }
        match &self.response {
            None => Ok(()),
            Some(AskResponse::Select {
                options,
                min_selections,
                max_selections,
            }) => {
                if !OPTIONS.contains(&options.len()) {
                    return Err("not_2_to_6_options");
                }
                let (least, most) = (*min_selections, *max_selections);
                if least == 0 || least > most || usize::from(most) > options.len() {
                    return Err("selections");
                }
                for option in options {
                    check_shown(&option.label, MAX_LABEL)?;
                    if let Some(explanation) = &option.description_markdown {
                        check_shown(explanation, MAX_EXPLANATION)?;
                    }
                }
                let named = options.iter().map(|it| (it.id.as_str(), it.label.as_str()));
                check_told_apart(&named.collect::<Vec<_>>())
            }
            Some(AskResponse::Fields { fields }) => {
                if !FIELDS.contains(&fields.len()) {
                    return Err("not_1_to_4_fields");
                }
                for field in fields {
                    check_shown(&field.label, MAX_LABEL)?;
                    if asks_for_secret(&field.label) {
                        return Err("asks_for_secret");
                    }
                    if let Some(value) = &field.value {
                        check_text(value, MAX_VALUE_BYTES)?;
                    }
                }
                let named = fields.iter().map(|it| (it.id.as_str(), it.label.as_str()));
                check_told_apart(&named.collect::<Vec<_>>())
            }
            Some(AskResponse::Secret {
                label,
                name,
                command,
                folder,
            }) => {
                check_shown(label, MAX_LABEL)?;
                if !variable_name(name) || name.len() > MAX_ID_BYTES {
                    return Err("not_a_variable_name");
                }
                // A longer one belongs in a script, which the command runs.
                if command.len() > MAX_VALUE_BYTES {
                    return Err("command_too_long");
                }
                for line in [command, folder] {
                    check_line(line, MAX_VALUE_BYTES)?;
                    check_seen(line)?;
                }
                // Only what is surely a key: a commit hash is none (#2877).
                if holds_known_key(command) {
                    return Err("key_in_command");
                }
                Ok(())
            }
            Some(AskResponse::Unknown) => Err("unknown_kind"),
        }
    }

    /// The question with what looks like a secret taken out of every line of
    /// the agent's. A secret's command stays as it is: what the card shows is
    /// what runs, and one that holds a key is refused ([`Question::check`]).
    pub(crate) fn redacted(&self) -> Self {
        let mut question = self.clone();
        let Question {
            response,
            otherwise,
            by_ms: _,
            permission: _,
            project: _,
        } = &mut question;
        let mut lines: Vec<&mut String> = otherwise.iter_mut().collect();
        match response {
            Some(AskResponse::Select { options, .. }) => {
                for option in options {
                    lines.push(&mut option.label);
                    lines.extend(&mut option.description_markdown);
                }
            }
            Some(AskResponse::Fields { fields }) => {
                for field in fields {
                    lines.push(&mut field.label);
                    lines.extend(&mut field.value);
                }
            }
            Some(AskResponse::Secret { label, .. }) => lines.push(label),
            Some(AskResponse::Unknown) | None => {}
        }
        // A longer one is refused for its length, and nothing reads it.
        for line in lines {
            if line.len() <= MAX_EXPLANATION * 4 {
                *line = redact(line).text;
            }
        }
        question
    }

    /// The words `answer` says, once it is an answer this question can have.
    pub(crate) fn words(&self, answer: &AskAnswer) -> Result<String, &'static str> {
        match (&self.response, answer) {
            (
                Some(AskResponse::Select {
                    options,
                    min_selections,
                    max_selections,
                }),
                AskAnswer::Select { option_ids },
            ) => {
                let chosen = options.iter().filter(|it| option_ids.contains(&it.id));
                let chosen: Vec<&str> = chosen.map(|it| it.label.as_str()).collect();
                // Each one named is an option, and named once.
                if chosen.len() != option_ids.len() {
                    return Err("unknown_option");
                }
                let bounds = usize::from(*min_selections)..=usize::from(*max_selections);
                if !bounds.contains(&chosen.len()) {
                    return Err("selections");
                }
                Ok(chosen.join("\n"))
            }
            (Some(AskResponse::Fields { fields }), AskAnswer::Fields { values }) => {
                if values.len() != fields.len() {
                    return Err("unknown_field");
                }
                let mut lines = Vec::new();
                let mut filled = false;
                for field in fields {
                    let given = values.iter().find(|it| it.id == field.id);
                    let value = given.ok_or("unknown_field")?.value.trim();
                    if !value.is_empty() {
                        check_text(value, MAX_VALUE_BYTES)?;
                        filled = true;
                    }
                    lines.push(format!("{}: {value}", field.label).trim_end().to_string());
                }
                filled.then(|| lines.join("\n")).ok_or("empty")
            }
            (Some(AskResponse::Secret { label, .. }), AskAnswer::Secret { given }) => {
                let said = if *given { "given, once" } else { "not given" };
                Ok(format!("{label}: {said}"))
            }
            _ => Err("wrong_kind"),
        }
    }
}

/// Why a text can't stand on a card as one line of at most `most` characters.
fn check_shown(text: &str, most: usize) -> Result<(), &'static str> {
    check_line(text, most * 4)?;
    if text.chars().count() > most {
        return Err("too_long");
    }
    check_seen(text)
}

/// Whether a field's label asks for a secret: it begins or ends with one of
/// [`SECRET_LABELS`], as "Password for staging" or "Your API key:" do, and
/// "Which password manager do you use?" does not (#2877).
fn asks_for_secret(label: &str) -> bool {
    let lower = label.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric() && c != '-');
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let spaced = format!(" {} ", words.join(" "));
    SECRET_LABELS.iter().any(|secret| {
        let secret = format!(" {secret} ");
        spaced.starts_with(&secret) || spaced.ends_with(&secret)
    })
}

/// The person decides by what the card shows, so it shows every character.
fn check_seen(text: &str) -> Result<(), &'static str> {
    if text.chars().any(is_unseen) {
        return Err("invisible_character");
    }
    Ok(())
}

/// Options and fields are told apart: by their ids for the host, by their
/// labels for the person and the agent.
fn check_told_apart(named: &[(&str, &str)]) -> Result<(), &'static str> {
    for (nth, (id, label)) in named.iter().enumerate() {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
        if id.is_empty() || id.len() > MAX_ID_BYTES || !id.bytes().all(plain) {
            return Err("invalid_id");
        }
        let before = &named[..nth];
        if before
            .iter()
            .any(|(other, says)| other == id || says == label)
        {
            return Err("repeated");
        }
    }
    Ok(())
}

/// A command's environment variable name, before the card's size limit.
pub fn variable_name(name: &str) -> bool {
    let letter = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    name.bytes().next().is_some_and(letter)
        && name
            .bytes()
            .all(|byte| letter(byte) || byte.is_ascii_digit())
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
        assert_eq!(ask.question.response, None);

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

    /// What a newer Dure asks or answers with reads as a kind this build
    /// does not know, not as a broken message.
    #[test]
    fn a_newer_kind_reads_as_unknown() {
        let asked = json!({"response": {"kind": "map", "pins": 3}, "state": "chosen"});
        let ask: Ask = serde_json::from_value(asked).expect("an ask");
        assert_eq!(ask.question.response, Some(AskResponse::Unknown));
        assert_eq!(ask.state, AskState::Unknown);
        assert!(!ask.takes_words());
        assert_eq!(ask.question.check(), Err("unknown_kind"));
        let answered = json!({"seq": 2, "value": {"kind": "map", "pin": 1}});
        let answers: Answers = serde_json::from_value(answered).expect("answers");
        assert_eq!(answers.value, Some(AskAnswer::Unknown));
    }

    fn option(id: &str, label: &str) -> AskOption {
        AskOption {
            id: id.to_string(),
            label: label.to_string(),
            description_markdown: None,
        }
    }

    fn select(options: Vec<AskOption>, least: u8, most: u8) -> Question {
        Question {
            response: Some(AskResponse::Select {
                options,
                min_selections: least,
                max_selections: most,
            }),
            ..Question::default()
        }
    }

    fn field(id: &str, label: &str) -> AskField {
        AskField {
            id: id.to_string(),
            label: label.to_string(),
            value: None,
        }
    }

    fn form(fields: Vec<AskField>) -> Question {
        Question {
            response: Some(AskResponse::Fields { fields }),
            ..Question::default()
        }
    }

    fn secret(name: &str, command: &str) -> Question {
        Question {
            response: Some(AskResponse::Secret {
                label: "Deploy key".to_string(),
                name: name.to_string(),
                command: command.to_string(),
                folder: "/work/site".to_string(),
            }),
            ..Question::default()
        }
    }

    #[test]
    fn a_choice_has_two_to_six_options_told_apart() {
        let two = || vec![option("a", "Alpha"), option("b", "Beta")];
        assert_eq!(select(two(), 1, 1).check(), Ok(()));
        assert_eq!(select(two(), 1, 2).check(), Ok(()));
        assert_eq!(select(two(), 0, 1).check(), Err("selections"));
        assert_eq!(select(two(), 2, 1).check(), Err("selections"));
        assert_eq!(select(two(), 1, 3).check(), Err("selections"));
        let seven = (0..7).map(|n| option(&format!("o{n}"), &format!("Option {n}")));
        let seven = select(seven.collect(), 1, 1);
        assert_eq!(seven.check(), Err("not_2_to_6_options"));
        let same_id = vec![option("a", "Alpha"), option("a", "Beta")];
        assert_eq!(select(same_id, 1, 1).check(), Err("repeated"));
        let same_label = vec![option("a", "Alpha"), option("b", "Alpha")];
        assert_eq!(select(same_label, 1, 1).check(), Err("repeated"));
        let odd_id = vec![option("a b", "Alpha"), option("b", "Beta")];
        assert_eq!(select(odd_id, 1, 1).check(), Err("invalid_id"));
        let long = "x".repeat(MAX_LABEL + 1);
        let too_long = vec![option("a", &long), option("b", "Beta")];
        assert_eq!(select(too_long, 1, 1).check(), Err("too_long"));
        let unseen = vec![option("a", "Al\u{200b}pha"), option("b", "Beta")];
        assert_eq!(select(unseen, 1, 1).check(), Err("invisible_character"));
        let mut explained = two();
        explained[0].description_markdown = Some("y".repeat(MAX_EXPLANATION + 1));
        assert_eq!(select(explained, 1, 1).check(), Err("too_long"));
    }

    #[test]
    fn a_choice_answers_with_the_labels_of_what_was_chosen() {
        let options = vec![
            option("a", "Alpha"),
            option("b", "Beta"),
            option("c", "Gamma"),
        ];
        let question = select(options, 1, 3);
        let chose = |ids: &[&str]| AskAnswer::Select {
            option_ids: ids.iter().map(|id| id.to_string()).collect(),
        };
        assert_eq!(
            question.words(&chose(&["c", "a"])),
            Ok("Alpha\nGamma".into())
        );
        assert_eq!(question.words(&chose(&[])), Err("selections"));
        assert_eq!(question.words(&chose(&["a", "a"])), Err("unknown_option"));
        assert_eq!(question.words(&chose(&["d"])), Err("unknown_option"));
        let given = AskAnswer::Secret { given: true };
        assert_eq!(question.words(&given), Err("wrong_kind"));
    }

    #[test]
    fn a_field_is_not_for_a_password() {
        assert_eq!(form(vec![field("when", "When?")]).check(), Ok(()));
        assert_eq!(form(Vec::new()).check(), Err("not_1_to_4_fields"));
        for label in [
            "Your PASSWORD",
            "API key for staging",
            "One-time code:",
            "Database password?",
        ] {
            let asked = form(vec![field("x", label)]);
            assert_eq!(asked.check(), Err("asks_for_secret"), "{label}");
        }
        // Words that also mean something else are let through (#2877).
        for label in ["Token count", "Which password manager do you use?"] {
            assert_eq!(form(vec![field("t", label)]).check(), Ok(()), "{label}");
        }
        let mut filled = field("when", "When?");
        filled.value = Some("x".repeat(MAX_VALUE_BYTES + 1));
        assert_eq!(form(vec![filled]).check(), Err("too_long"));
    }

    #[test]
    fn a_reply_quotes_the_beginning_of_what_it_answers_on_one_line() {
        let said = "The release can go out **tomorrow at 9:00 AM**\n\n  or wait until Monday.";
        assert_eq!(
            quoted(said).as_deref(),
            Some("The release can go out **tomorrow at 9:00 AM** or wait until Monday.")
        );
        assert_eq!(quoted(" \n\t"), None);
        assert_eq!(quoted("\u{200b}\u{202e}"), None);

        // Cut between two characters, whatever their width in bytes.
        for letter in ["a", "é", "가", "🙂"] {
            let long = quoted(&letter.repeat(MAX_QUOTED + 50)).expect("it shows");
            assert_eq!(long.chars().count(), MAX_QUOTED, "{letter}");
            assert!(long.ends_with('…'), "{letter}");
        }
        let whole = "가".repeat(MAX_QUOTED);
        assert_eq!(quoted(&whole), Some(whole.clone()));
    }

    #[test]
    fn a_reply_quotes_no_secret_and_no_half_of_one() {
        const KEY: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
        let shown = |text: &str| quoted(text).expect("it shows");
        assert_eq!(shown(&format!("Use {KEY} for it")), "Use [redacted] for it");
        // One that nobody sees a part of is one all the same.
        let split = KEY.replace("ghp_", "ghp_\u{200b}");
        assert_eq!(shown(&format!("Use {split}")), "Use [redacted]");
        // One the cut would go through goes whole, before the cut.
        for before in MAX_QUOTED - KEY.len()..=MAX_QUOTED {
            let text = format!("{} {KEY} and more", "a".repeat(before));
            let line = shown(&text);
            assert!(!line.contains("ghp_"), "{before}: {line}");
            assert!(line.chars().count() <= MAX_QUOTED, "{before}: {line}");
        }
        let block = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBg\n-----END PRIVATE KEY-----";
        assert_eq!(shown(&format!("Mine:\n{block}")), "Mine: [redacted]");
    }

    #[test]
    fn the_fields_answer_with_one_line_each() {
        let question = form(vec![field("when", "When?"), field("who", "Who?")]);
        let values = |when: &str, who: &str| AskAnswer::Fields {
            values: vec![
                FieldValue {
                    id: "who".to_string(),
                    value: who.to_string(),
                },
                FieldValue {
                    id: "when".to_string(),
                    value: when.to_string(),
                },
            ],
        };
        assert_eq!(
            question.words(&values(" Monday ", "")),
            Ok("When?: Monday\nWho?:".into())
        );
        assert_eq!(question.words(&values(" ", "")), Err("empty"));
        let one = AskAnswer::Fields {
            values: vec![FieldValue {
                id: "when".to_string(),
                value: "Monday".to_string(),
            }],
        };
        assert_eq!(question.words(&one), Err("unknown_field"));
    }

    #[test]
    fn a_secret_s_command_names_it_and_holds_no_key() {
        let command = "./deploy.sh --key \"$DEPLOY_KEY\"";
        assert_eq!(secret("DEPLOY_KEY", command).check(), Ok(()));
        for name in ["", "1KEY", "DEPLOY-KEY", "KEY NAME"] {
            let asked = secret(name, command);
            assert_eq!(asked.check(), Err("not_a_variable_name"), "{name:?}");
        }
        let long = secret("K", &format!("./run {}", "a".repeat(MAX_VALUE_BYTES)));
        assert_eq!(long.check(), Err("command_too_long"));
        let two_lines = secret("K", "./one\n./two");
        assert_eq!(two_lines.check(), Err("not_one_line"));
        let key = secret(
            "K",
            "./deploy --token ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        );
        assert_eq!(key.check(), Err("key_in_command"));
        // A commit hash looks random and is no key.
        let hash = secret("K", "git checkout 3f2a9c1b7e4d5a6f8091a2b3c4d5e6f708192a3b");
        assert_eq!(hash.check(), Ok(()));
        let given = AskAnswer::Secret { given: true };
        assert_eq!(
            secret("K", command).words(&given),
            Ok("Deploy key: given, once".into())
        );
        assert!(!secret("K", command).in_words());
    }

    #[test]
    fn what_an_agent_asks_shows_no_secret_and_its_command_stays_as_it_runs() {
        let leaked = "Use sk-abcdefghijklmnopqrstuvwxyz012345";
        let mut asked = select(vec![option("a", leaked), option("b", "Beta")], 1, 1);
        asked.otherwise = Some(leaked.to_string());
        let shown = asked.redacted();
        let Some(AskResponse::Select { options, .. }) = &shown.response else {
            panic!("a choice");
        };
        assert!(!options[0].label.contains("sk-abc"), "{}", options[0].label);
        assert!(!shown.otherwise.as_deref().unwrap_or("").contains("sk-abc"));
        let command = "./deploy.sh --key \"$DEPLOY_KEY\"";
        assert_eq!(secret("K", command).redacted(), secret("K", command));
    }

    #[test]
    fn what_happens_without_an_answer_comes_with_its_time() {
        let later = |otherwise: Option<&str>, by_ms: Option<i64>| Question {
            otherwise: otherwise.map(str::to_string),
            by_ms,
            ..Question::default()
        };
        assert_eq!(later(Some("go on"), Some(1)).check(), Ok(()));
        assert_eq!(later(Some("go on"), None).check(), Err("otherwise_by"));
        assert_eq!(later(None, Some(1)).check(), Err("otherwise_by"));
        let long = "x".repeat(MAX_EXPLANATION + 1);
        assert_eq!(later(Some(&long), Some(1)).check(), Err("too_long"));
        assert_eq!(
            later(Some("one\ntwo"), Some(1)).check(),
            Err("not_one_line")
        );
        assert_eq!(Question::default().check(), Ok(()));
    }

    #[test]
    fn leave_never_says_what_happens_without_it() {
        let asked = Question {
            permission: true,
            otherwise: Some("publish anyway".to_string()),
            ..Question::default()
        };
        assert_eq!(asked.check(), Err("permission_otherwise"));
        let plain = Question {
            permission: true,
            ..Question::default()
        };
        assert_eq!(plain.check(), Ok(()));
        let at = |project: &str| Question {
            project: Some(project.to_string()),
            ..Question::default()
        };
        assert_eq!(at("/work/dure/.git").check(), Ok(()));
        assert_eq!(at("two\nlines").check(), Err("project"));
    }
}
