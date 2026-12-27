//! What an agent's final response hands its person besides words (#4479): one
//! fenced block marked `dure`, which goes as the card `dure notify --option`
//! asks with and the files `dure notify --file` sends.
//!
//! ````text
//! ```dure
//! file: sales-by-month.png
//! question: Which version goes in the report?
//! - This chart
//! - Only a table
//! ```
//! ````
//!
//! Only this block counts, and only as the last thing in the response: a
//! numbered list is never taken for a question. A block with anything in it
//! that is not known here stays in the text as it was written, so nothing an
//! agent said is lost and no half of a question is asked. What a question may
//! hold is the host's to decide, as for any other ([`dure_team::ask`]), and
//! which files may be read is [`super::answer_files`]'s.

use dure_team::ask::{AskField, AskOption, AskResponse, Question};
use dure_team::file::MAX_ATTACHMENTS;

/// The most bytes a question takes of a message's text. A longer one can't
/// stand whole above its choices.
const MAX_ASKED_BYTES: usize = 8 * 1024;
/// The word that marks the block.
const MARK: &str = "dure";

/// A response that ends with a block.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Block<'a> {
    /// What the response says before its block.
    pub(super) words: &'a str,
    /// The paths of its files, as they were written.
    pub(super) files: Vec<&'a str>,
    /// The question in words, and what the person can answer it with.
    pub(super) asks: Option<(&'a str, Question)>,
}

impl Block<'_> {
    /// The message's text, at most `most` bytes: the words, what became of
    /// files that were `not_sent`, then the question right above its choices.
    /// Words that are too long give way to the rest.
    pub(super) fn body(&self, not_sent: &[String], most: usize) -> String {
        let asked = self.asks.iter().map(|(asked, _)| (*asked).to_owned());
        let not_sent = (!not_sent.is_empty()).then(|| not_sent.join("\n"));
        let rest: Vec<String> = not_sent.into_iter().chain(asked).collect();
        let rest = rest.join("\n\n");
        let room = most.saturating_sub(rest.len() + 2);
        let words = crate::agent_final_response::cut(self.words, room).0;
        let parts = [words.trim_end(), &rest];
        let parts = parts.into_iter().filter(|part| !part.is_empty());
        parts.collect::<Vec<_>>().join("\n\n")
    }
}

/// The block `response` ends with. None when it ends with none, or with one
/// that can't be read whole.
pub(super) fn read(response: &str) -> Option<Block<'_>> {
    let (words, block) = last_block(response)?;
    let mut files = Vec::new();
    let mut asked = None;
    let mut many = None;
    let mut options = Vec::new();
    let mut fields = Vec::new();
    for line in block.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(label) = line.strip_prefix("- ") {
            options.push(AskOption {
                id: (options.len() + 1).to_string(),
                label: label.trim().to_owned(),
                description_markdown: None,
            });
            continue;
        }
        let (name, value) = line.split_once(':')?;
        let value = value.trim();
        match name {
            "file" if files.len() < MAX_ATTACHMENTS && !value.is_empty() => files.push(value),
            "question"
                if asked.is_none() && !value.is_empty() && value.len() <= MAX_ASKED_BYTES =>
            {
                asked = Some(value);
            }
            "many" if many.is_none() => {
                many = Some(match value {
                    "yes" => true,
                    "no" => false,
                    _ => return None,
                });
            }
            "field" => {
                // `Day =` fills in nothing, as `Day` does.
                let (label, given) = value.split_once('=').unwrap_or((value, ""));
                let given = given.trim();
                fields.push(AskField {
                    id: (fields.len() + 1).to_string(),
                    label: label.trim().to_owned(),
                    value: (!given.is_empty()).then(|| given.to_owned()),
                });
            }
            _ => return None,
        }
    }
    let response = match (options.len(), fields.len()) {
        (1.., 0) => AskResponse::Select {
            min_selections: 1,
            max_selections: if many == Some(true) {
                u8::try_from(options.len()).ok()?
            } else {
                1
            },
            options,
        },
        (0, 1..) if many.is_none() => AskResponse::Fields { fields },
        // Files alone ask nothing.
        (0, 0) if many.is_none() && asked.is_none() && !files.is_empty() => {
            return Some(Block {
                words,
                files,
                asks: None,
            });
        }
        _ => return None,
    };
    let question = Question {
        response: Some(response),
        ..Question::default()
    };
    Some(Block {
        words,
        files,
        asks: Some((asked?, question)),
    })
}

/// The marked block `text` ends with, and what stands before it. Blocks are
/// followed from the start, so one shown inside another is not taken.
fn last_block(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_end();
    let mut open: Option<Fence<'_>> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let next = at + line.len();
        match (&open, Fence::of(line, at, next)) {
            (None, found) => open = found,
            (Some(opened), Some(found)) if found.closes(opened) => {
                if next == text.len() {
                    let block = (opened.info == MARK).then(|| &text[opened.next..at]);
                    return block.map(|block| (text[..opened.at].trim(), block));
                }
                open = None;
            }
            _ => {}
        }
        at = next;
    }
    None
}

/// A line that opens or closes a block.
struct Fence<'a> {
    mark: char,
    length: usize,
    info: &'a str,
    /// Where its line starts, and where the next one does.
    at: usize,
    next: usize,
}

impl<'a> Fence<'a> {
    fn of(line: &'a str, at: usize, next: usize) -> Option<Self> {
        let shown = line.trim_start_matches(' ');
        // Four spaces make it an indented block's own text.
        if line.len() - shown.len() > 3 {
            return None;
        }
        let mark = shown.chars().next().filter(|it| matches!(it, '`' | '~'))?;
        let info = shown.trim_start_matches(mark);
        let length = shown.len() - info.len();
        let info = info.trim();
        let opens = length >= 3 && !(mark == '`' && info.contains('`'));
        opens.then_some(Self {
            mark,
            length,
            info,
            at,
            next,
        })
    }

    fn closes(&self, opened: &Fence<'_>) -> bool {
        self.mark == opened.mark && self.length >= opened.length && self.info.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(block: &Block<'_>) -> Vec<String> {
        match block.asks.as_ref().unwrap().1.response.as_ref().unwrap() {
            AskResponse::Select { options, .. } => {
                options.iter().map(|it| it.label.clone()).collect()
            }
            AskResponse::Fields { fields } => fields
                .iter()
                .map(|it| format!("{}={}", it.label, it.value.as_deref().unwrap_or("")))
                .collect(),
            _ => panic!("neither choices nor fields"),
        }
    }

    #[test]
    fn a_response_that_ends_with_the_block_asks_its_question() {
        let response = "Online passed the shop.\n\n```dure\nquestion: Which one: chart or table?\n\
                        - The chart\n- Only a table\n```\n";
        let asking = read(response).unwrap();
        assert_eq!(asking.words, "Online passed the shop.");
        assert_eq!(
            asking.asks.as_ref().unwrap().0,
            "Which one: chart or table?"
        );
        assert_eq!(labels(&asking), ["The chart", "Only a table"]);
        assert!(!asking.asks.as_ref().unwrap().1.permission);
        assert_eq!(
            asking.body(&[], 1000),
            "Online passed the shop.\n\nWhich one: chart or table?"
        );
        // Words that are too long give way, the question never does.
        assert_eq!(asking.body(&[], 32), "Onli\n\nWhich one: chart or table?");
    }

    #[test]
    fn many_and_fields_are_read_as_the_command_reads_them() {
        let many = read("```dure\nquestion: Which?\nmany: yes\n- A\n- B\n- C\n```").unwrap();
        assert_eq!(many.words, "");
        assert_eq!(many.body(&[], 100), "Which?");
        assert!(matches!(
            many.asks.unwrap().1.response,
            Some(AskResponse::Select {
                min_selections: 1,
                max_selections: 3,
                ..
            })
        ));
        let form =
            read("~~~ dure\r\nquestion: When?\r\nfield: Day = Friday\r\nfield: Time =\r\n~~~");
        assert_eq!(labels(&form.unwrap()), ["Day=Friday", "Time="]);
    }

    #[test]
    fn files_go_with_a_question_or_alone() {
        let alone = read("It is ready.\n```dure\nfile: out/a b.png\nfile: c.pdf\n```").unwrap();
        assert_eq!(alone.files, ["out/a b.png", "c.pdf"]);
        assert_eq!(alone.asks, None);
        assert_eq!(alone.body(&[], 100), "It is ready.");
        let both = read("Done.\n```dure\nfile: a.png\nquestion: Which?\n- A\n- B\n```").unwrap();
        assert_eq!(both.files, ["a.png"]);
        let not_sent = ["File not sent: a.png (it is empty).".to_owned()];
        assert_eq!(
            both.body(&not_sent, 100),
            "Done.\n\nFile not sent: a.png (it is empty).\n\nWhich?"
        );
    }

    #[test]
    fn anything_else_stays_text() {
        let block = "```dure\nquestion: Which?\n- A\n- B\n```";
        for text in [
            "Which?\n1. A\n2. B".to_owned(),
            // Not the last thing, not closed, not marked, or shown in another.
            format!("{block}\nTell me."),
            "```dure\nquestion: Which?\n- A\n- B".to_owned(),
            block.replace("dure", "text"),
            format!("````md\n{block}\n````"),
            format!("    {}", block.replace('\n', "\n    ")),
            // What it does not know, or can't make a question of.
            block.replace("- B", "permission: yes\n- B"),
            block.replace("- B", "file:\n- B"),
            block.replace("- B", &format!("{}- B", "file: a.png\n".repeat(11))),
            block.replace("- B", "and B"),
            block.replace("- B", "field: C"),
            block.replace("- B", "many: maybe\n- B"),
            block.replace("question: Which?", "question:"),
            block.replace("Which?", &"x".repeat(MAX_ASKED_BYTES + 1)),
            block.replace("- A", "question: Or?\n- A"),
            "```dure\nquestion: Which?\n```".to_owned(),
        ] {
            assert_eq!(read(&text), None, "{text}");
        }
    }
}
