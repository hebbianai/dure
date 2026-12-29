//! Suggested replies in ordinary text. Only the last few blocks can matter,
//! but a fence anywhere earlier can still hide them.

use crate::conversation::{Message, check_line, is_unseen};
use crate::fence::{Part, parts};
use crate::id::PrincipalId;

const QUESTIONS: [char; 3] = ['?', '？', '؟'];
const MAX_CHOICES: usize = 6;
const MAX_LABEL: usize = 60;

/// Suggested words for the newest message in a direct conversation.
/// The caller knows which conversation it is and whom the agent addressed.
pub fn for_message(message: &Message, person: &PrincipalId) -> Vec<String> {
    if &message.author == person
        || message.thread_root.is_some()
        || message.deleted_at_ms.is_some()
        || message.ask.is_some()
        || message.replaced_by.is_some()
    {
        return Vec::new();
    }
    read(&message.body)
}

#[derive(Default)]
struct Paragraph {
    characters: usize,
    questions: usize,
    has_words: bool,
    ends_in_question: bool,
    other_sentence: bool,
}

impl Paragraph {
    fn add(&mut self, line: &str) {
        self.characters += usize::from(self.characters != 0) + line.chars().count();
        self.questions += line.matches(QUESTIONS).count();
        self.has_words |= line.contains(char::is_alphanumeric);
        self.ends_in_question = line
            .trim_end_matches(|c: char| "*_\"'”’»)]}）】」』".contains(c))
            .ends_with(QUESTIONS);
        self.other_sentence |= line.contains(['!', '！', '。'])
            || line.split_whitespace().any(|word| word.ends_with('.'));
    }

    fn asks(&self) -> bool {
        self.has_words && self.questions == 1 && self.ends_in_question
    }
}

struct Item<'a> {
    indent: usize,
    marker: &'a str,
    words: &'a str,
}

fn item(line: &str) -> Option<Item<'_>> {
    let shown = line.trim_start_matches(' ');
    let (marker, words) = shown.split_once(char::is_whitespace).unwrap_or((shown, ""));
    if !matches!(marker, "-" | "*" | "+") {
        let count = marker.strip_suffix(['.', ')'])?;
        if !(count.len() == 1 && count.as_bytes()[0].is_ascii_alphabetic()
            || !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
    }
    Some(Item {
        indent: line.len() - shown.len(),
        marker,
        words: words.trim(),
    })
}

fn labels(items: &[Item<'_>]) -> Option<Vec<String>> {
    if !(2..=MAX_CHOICES).contains(&items.len()) {
        return None;
    }
    let first = &items[0];
    let mut labels = Vec::new();
    for (index, entry) in items.iter().enumerate() {
        let follows = match first.marker.as_bytes() {
            [_] => entry.marker == first.marker,
            [start @ (b'1' | b'a' | b'A'), end] => {
                entry.marker.as_bytes() == [start + index as u8, *end]
            }
            _ => false,
        };
        if !follows || first.indent != entry.indent {
            return None;
        }
        let label = plain(entry.words)?;
        if labels.contains(&label) {
            return None;
        }
        labels.push(label);
    }
    Some(labels)
}

/// Remove paired marks around words, preserving literal text in code and
/// underscores within names. Leave doubtful markup without a button.
fn plain(words: &str) -> Option<String> {
    check_line(words, MAX_LABEL * 4).ok()?;
    let lower = words.to_ascii_lowercase();
    if words.chars().count() > MAX_LABEL
        || words.chars().any(is_unseen)
        || words.contains(QUESTIONS)
        || words.contains(['[', ']', '<', '>', '|'])
        || words.contains("://")
        || lower.contains("www.")
        || lower.contains("mailto:")
        || words.starts_with("#") && words.trim_start_matches('#').starts_with(' ')
        || item(words).is_some()
    {
        return None;
    }
    let mut label = String::new();
    let mut open = Vec::new();
    let mut rest = words;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        if !matches!(c, '*' | '_' | '`')
            || c == '_'
                && label.ends_with(char::is_alphanumeric)
                && after.starts_with(char::is_alphanumeric)
        {
            label.push(c);
            rest = after;
            continue;
        }
        let next = rest.trim_start_matches(c);
        let marks = &rest[..rest.len() - next.len()];
        if c == '`' {
            let (code, tail) = next.split_once(marks)?;
            label.push_str(code);
            rest = tail;
            continue;
        }
        if open.last() == Some(&marks) {
            open.pop();
        } else {
            open.push(marks);
        }
        rest = next;
    }
    (open.is_empty() && !label.trim().is_empty()).then(|| label.trim().to_owned())
}

enum Block<'a> {
    Text(Paragraph),
    List(Vec<Item<'a>>),
    Other,
}

/// Read once, keeping at most four blocks: the question, list and possible
/// closing words, plus what came just before to rule out two adjacent lists.
fn read(text: &str) -> Vec<String> {
    use Block::{List, Other, Text};
    let mut tail = [Other, Other, Other, Other];
    let mut blank = true;
    for part in parts(text) {
        let block = match part {
            Part::Line(line) if line.trim().is_empty() => {
                blank = true;
                continue;
            }
            Part::Line(line)
                if !line.starts_with("    ")
                    && !line.starts_with('\t')
                    && !line.trim_start().starts_with(['>', '#'])
                    && !line.contains('|') =>
            {
                if let Some(entry) = item(line) {
                    if let List(items) = &mut tail[3] {
                        if items.len() <= MAX_CHOICES {
                            items.push(entry);
                        }
                        continue;
                    }
                    List(vec![entry])
                } else if line.starts_with(' ') && matches!(tail[3], List(_)) {
                    Other
                } else {
                    if !blank && let Text(p) = &mut tail[3] {
                        p.add(line.trim());
                        continue;
                    }
                    let mut p = Paragraph::default();
                    p.add(line.trim());
                    Text(p)
                }
            }
            _ => Other,
        };
        tail.rotate_left(1);
        tail[3] = block;
        blank = false;
    }
    let list = match &tail {
        [_, before, Text(q), List(list)] if q.asks() && !matches!(before, List(_)) => list,
        [before, Text(q), List(list), Text(end)]
            if q.asks()
                && !matches!(before, List(_))
                && end.questions == 0
                && end.characters <= 200 =>
        {
            list
        }
        [_, before, List(list), Text(q)]
            if q.asks() && !q.other_sentence && !matches!(before, Text(p) if p.questions > 0) =>
        {
            list
        }
        _ => return Vec::new(),
    };
    labels(list).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn one_question_and_its_choices_end_the_message() {
        for (text, expected) in [
            ("Here is what I found.\n**“Which?”**\n- A\n- B", ["A", "B"]),
            (
                "Which?\n- **Run** `test_one` now\n- Save _for later_",
                ["Run test_one now", "Save for later"],
            ),
            ("Ready. Which?\n1. A\n2. B", ["A", "B"]),
            (
                "**어느 쪽인가요?**\r\n\r\n- 왼쪽\r\n- 오른쪽\r\n",
                ["왼쪽", "오른쪽"],
            ),
            ("「どちら？」\nA. 東京\nB. 京都", ["東京", "京都"]),
            ("* نعم\n* لا\n\nهل أبدأ؟", ["نعم", "لا"]),
            (
                "(Which?)\na) **Keep** it\nb) _Start_ `from_scratch`\n\nI would take the first one.",
                ["Keep it", "Start from_scratch"],
            ),
            ("May I delete it?\n+ *Yes*\n+ __No__", ["Yes", "No"]),
            ("1) First\n2) Second\nWhich one?", ["First", "Second"]),
            (
                "1. Built\n2. Tested\n\nDone.\n\nWhich?\n- A\n- B",
                ["A", "B"],
            ),
            ("~~~~\n```\n~~~~\nWhich?\n- A\n- B", ["A", "B"]),
            ("Which?\n  - a\n  - b", ["a", "b"]),
        ] {
            assert_eq!(read(text), expected, "{text}");
        }
        assert_eq!(
            read("Which?\nA) a\nB) b\nC) c\nD) d\nE) e\nF) f"),
            ["a", "b", "c", "d", "e", "f"]
        );
    }

    #[test]
    fn ambiguous_or_rich_text_stays_just_text() {
        for text in [
            "?\n- Yes\n- No",
            "Which?\n- A\n- B\n# Another topic",
            "Which?\n- A\n- B\n\n## More",
            "- A\n- B\n\nWhich?\n\n- C\n- D\n\nOkay.",
            "Which?\n- A\n- B\n- - nested",
            "Which?\n- A\n- B\n- [ ] finish",
            "Which?\n- A\n- B\n- mailto:me@example.org",
            "Which?\n- A\n- B\n- ### More",
            "Which?\n- A\n- B\n\n> Thanks",
            "Which?\n- A\n- B\n\n| A | B |",
            "Which?\n- A\n- B\n\nA note.\nAnother question?",
            "Which?\n- A\n- B\n\n\n\nWhy?",
            "Which?\n- A\n- B\n- [C][name]",
            "Which?\n- A\n- B\n- *C",
            "",
            "Pick one.\n- A\n- B",
            "Which? Now choose.\n- A\n- B",
            "Which? Or what？\n- A\n- B",
            "Which?\n\nAlso:\n- A\n- B",
            "Which?\n- A\n- B\n\nWhy?",
            "- A\n- B\n\nDone. Which?",
            "- A\n- B\n\nWhich?\n\n- C\n- D",
            "Which?\n- A\n- B\n\nDone.\n\nThanks.",
            "Which?\n- A",
            "Which?\n- A\n- B\n- C\n- D\n- E\n- F\n- G",
            "Which?\n- A\n* B",
            "Which?\n1. A\n2) B",
            "Which?\n2. A\n3. B",
            "Which?\n1) A\n3) B",
            "Which?\na. A\nC. B",
            "Which?\nb) A\nc) B",
            "Which?\n- A\n  - B\n- C",
            "Which?\n- A\n  more\n- B",
            "Which?\n- A\n- B\n\n  more",
            "Which?\n- A\n\n  more\n\n- B",
            "Which?\n- Is it?\n- Or not?",
            "Which?\n- A\n- B؟",
            "Which?\n- **A**\n- A",
            "Which?\n- [link](url)\n- B",
            "Which?\n- ![image](x)\n- B",
            "Which?\n- https://example.org\n- B",
            "Which?\n- [x] A\n- [ ] B",
            "Which?\n- \n- B",
            "Which?\n- A\n- ** **",
            "```md\nWhich?\n- A\n- B\n```",
            "~~~\nWhich?\n- A\n- B",
            "````\n```\nWhich?\n- A\n- B",
            "    Which?\n    - A\n    - B",
            "> Which?\n> - A\n> - B",
            "> Which?\n- A\n- B",
            "Which?\n- A | B\n- C | D",
            "Which?\n- A\n- B\n\n```",
            "Which?\n- A\n- B\n  - C",
            "Which?\n- A\n- B\n- C\n  more",
        ] {
            assert!(read(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn lengths_count_characters_and_long_prefixes_keep_their_fences() {
        let label = "界".repeat(60);
        let tail = "好".repeat(200);
        let text = format!("Which?\n- {label}\n- B\n\n{tail}");
        assert_eq!(read(&text), [label.as_str(), "B"]);
        assert!(read(&format!("{text}好")).is_empty());
        assert!(read(&format!("Which?\n- {label}界\n- B")).is_empty());
        let prefix = "🙂\n".repeat(10_000);
        assert_eq!(read(&format!("{prefix}\n{text}")), [label.as_str(), "B"]);
        assert!(read(&format!("~~~\n{prefix}\n{text}")).is_empty());
    }
}
