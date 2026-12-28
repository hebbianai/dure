//! The text an agent is given when Dure gives it again the messages of a turn
//! its runtime's replacement cut off (#3633): Dure's words, with each message
//! whole between them. The control plane's `continuation/cut_turn.rs` gives
//! it, under the second ID of the first message it holds: the one that began
//! the turn, unless its sender deleted that one meanwhile.
//!
//! The words are for the agent, so nothing shows them to a person: there the
//! message stands alone, as its person wrote it, and the messages of a turn
//! that held more than one stand in the order sent, a blank line between two.
//! Views take the words away with `splitPromptAttachments` in
//! `cli/lib/contracts/prompt-attachments.mjs`. The backend takes them away
//! here where it hands a person the text itself: a queued input's preview,
//! and what a phone is sent.
//!
//! Both readers take away only what Dure writes, word for word, so no text
//! can say something to the agent that its person does not see. A change of
//! the wording keeps the words written before, for the conversations that
//! hold them. Both readers are held to `testdata/input-shown-once-v1.json`.

use std::borrow::Cow;

use crate::work_message_preview;

const BEFORE: &str = "Your last turn was cut off before it finished: Dure restarted this \
                      conversation's runtime. Nothing shows that you began on this message, so \
                      here it is again:\n\n";
/// The words before one message until #4937, which conversations hold. They
/// named the message that started the turn, and the one message left of a
/// turn may have joined it.
const BEFORE_STARTED: &str = "Your last turn was cut off before it finished: Dure restarted \
                              this conversation's runtime. Nothing shows that you began on the \
                              message that started it, so here it is again:\n\n";
const AFTER: &str = "\n\nIf you had begun on it, check what already happened before you repeat a \
                     step that changes something.";

/// The words around the messages of a turn that held more than one: only
/// the first started it.
const BEFORE_MESSAGES: &str = "Your last turn was cut off before it finished: Dure restarted \
                               this conversation's runtime. Nothing shows that you began on the \
                               messages of that turn, so here they are again:\n\n";
/// Dure's line between two of them. A blank line alone would make two
/// messages read as one of two paragraphs.
const NEXT_MESSAGE: &str = "\n\nThe message sent after it:\n\n";
const AFTER_MESSAGES: &str = "\n\nIf you had begun on them, check what already happened before \
                              you repeat a step that changes something.";

/// The notice of a cut turn that gives `messages` again: the turn's, in the
/// order sent, the one that began it first.
#[must_use]
pub fn cut_notice_with_messages<S: AsRef<str>>(messages: &[S]) -> String {
    match messages {
        [message] => format!("{BEFORE}{}{AFTER}", message.as_ref()),
        _ => {
            let messages: Vec<&str> = messages.iter().map(AsRef::as_ref).collect();
            format!(
                "{BEFORE_MESSAGES}{}{AFTER_MESSAGES}",
                messages.join(NEXT_MESSAGE)
            )
        }
    }
}

/// The messages `text` gives again, each as it was first given and in the
/// order sent, where `text` is the notice of a cut turn, and `text` alone
/// otherwise. A preview's source may be cut anywhere after the words before
/// the first message.
///
/// Messages that one notice gave were sent apart, each with what Dure wrote
/// around it: what sends a failed turn's message again sends a notice's one
/// message, and never several as one.
#[must_use]
pub fn cut_notice_messages(text: &str) -> Vec<&str> {
    let one = [BEFORE, BEFORE_STARTED];
    if let Some(message) = one.iter().find_map(|before| text.strip_prefix(*before)) {
        return vec![message.strip_suffix(AFTER).unwrap_or(message)];
    }
    let Some(messages) = text.strip_prefix(BEFORE_MESSAGES) else {
        return vec![text];
    };
    messages
        .strip_suffix(AFTER_MESSAGES)
        .unwrap_or(messages)
        .split(NEXT_MESSAGE)
        .collect()
}

/// What `text` says to a person: the message alone, where `text` is the
/// notice that gives it again, and `text` itself otherwise.
///
/// Where the notice gives more than one message, those messages in the order
/// sent, a blank line between two. One input is one row to every view, which
/// opens a row as one message, so each message the person wrote in Work
/// stands here as their words ([`work_message_preview`]): the instructions
/// Dure wrote before the second would otherwise show.
#[must_use]
pub fn without_cut_notice(text: &str) -> Cow<'_, str> {
    match cut_notice_messages(text).as_slice() {
        [message] => Cow::Borrowed(message),
        given => Cow::Owned(
            given
                .iter()
                .map(|message| work_message_preview(message).unwrap_or_else(|| (*message).into()))
                .collect::<Vec<_>>()
                .join("\n\n"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_is_read_back_whole() {
        for message in ["Run the tests.", "one\n\ntwo\n", " ", ""] {
            assert_eq!(
                without_cut_notice(&cut_notice_with_messages(&[message])),
                message
            );
        }
    }

    #[test]
    fn the_words_written_before_are_still_read() {
        let before = "Your last turn was cut off before it finished: Dure restarted this \
                      conversation's runtime. Nothing shows that you began on the message that \
                      started it, so here it is again:\n\nRun the tests.\n\nIf you had begun \
                      on it, check what already happened before you repeat a step that changes \
                      something.";
        assert_eq!(cut_notice_messages(before), ["Run the tests."]);
        assert_eq!(without_cut_notice(before), "Run the tests.");
        // What Dure writes now is true of a message that joined the turn too.
        assert_eq!(
            cut_notice_with_messages(&["Run the tests."]),
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on this message, so here it is again:\n\nRun \
             the tests.\n\nIf you had begun on it, check what already happened before you \
             repeat a step that changes something."
        );
    }

    #[test]
    fn the_messages_of_a_turn_are_read_back_in_order_with_a_blank_line_between_two() {
        let notice = cut_notice_with_messages(&["Run the tests.", "one\n\ntwo", "Then push."]);
        assert_eq!(
            notice,
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on the messages of that turn, so here they \
             are again:\n\nRun the tests.\n\nThe message sent after it:\n\none\n\ntwo\n\nThe \
             message sent after it:\n\nThen push.\n\nIf you had begun on them, check what \
             already happened before you repeat a step that changes something."
        );
        assert_eq!(
            without_cut_notice(&notice),
            "Run the tests.\n\none\n\ntwo\n\nThen push."
        );
    }

    #[test]
    fn a_source_cut_after_the_words_before_the_message_reads_as_far_as_it_goes() {
        let notice = cut_notice_with_messages(&["Run the tests on every platform."]);
        let cut = &notice[..BEFORE.len() + "Run the tests".len()];
        assert_eq!(without_cut_notice(cut), "Run the tests");

        let notice = cut_notice_with_messages(&["Run the tests.", "Then push to the branch."]);
        let first = &notice[..BEFORE_MESSAGES.len() + "Run the".len()];
        assert_eq!(without_cut_notice(first), "Run the");
        let second = &notice[..notice.find("Then push").unwrap() + "Then push".len()];
        assert_eq!(without_cut_notice(second), "Run the tests.\n\nThen push");
    }

    #[test]
    fn only_the_words_dure_writes_are_taken_away() {
        let notice = cut_notice_with_messages(&["Run the tests."]);
        let messages = cut_notice_with_messages(&["Run the tests.", "Then push."]);
        let line = format!("Run the tests.{NEXT_MESSAGE}Then push.");
        let others = [
            "Run the tests.".to_string(),
            // Not at the start.
            format!(" {notice}"),
            format!(" {messages}"),
            // Another word in the words before.
            notice.replacen("here it is again", "here it is once more", 1),
            messages.replacen("here they are again", "here they are once more", 1),
            // The words after alone.
            format!("Run the tests.{AFTER}"),
            format!("Run the tests.{AFTER_MESSAGES}"),
            // Dure's line between two messages, with no notice around it.
            line.clone(),
        ];
        for other in others {
            assert_eq!(without_cut_notice(&other), other);
        }
        // In the notice that gives one message, that line is the person's.
        assert_eq!(
            without_cut_notice(&cut_notice_with_messages(&[&line])),
            line
        );
        // Among the messages of a turn it reads as Dure's, and is not shown.
        assert_eq!(
            without_cut_notice(&cut_notice_with_messages(&[line.as_str(), "Then lint."])),
            "Run the tests.\n\nThen push.\n\nThen lint."
        );
    }

    #[test]
    fn a_message_written_in_work_stands_as_its_words_among_the_messages_of_a_turn() {
        #[derive(serde::Deserialize)]
        struct Vectors {
            messages: Vec<Message>,
        }
        #[derive(serde::Deserialize)]
        struct Message {
            case: String,
            prompt: String,
            preview: String,
        }
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../testdata/work-message-v1.json"))
                .expect("the vectors read");
        assert!(!vectors.messages.is_empty());
        for Message {
            case,
            prompt,
            preview,
        } in vectors.messages
        {
            let notice = cut_notice_with_messages(&["Run the tests.", &prompt, "Then push."]);
            // Each as it was first given, for what gives them to an agent.
            assert_eq!(
                cut_notice_messages(&notice),
                ["Run the tests.", prompt.as_str(), "Then push."],
                "{case}"
            );
            assert_eq!(
                without_cut_notice(&notice),
                format!("Run the tests.\n\n{preview}\n\nThen push."),
                "{case}"
            );
            // The notice that gives one message leaves it as it was given:
            // a view opens that row as the message it is.
            assert_eq!(
                without_cut_notice(&cut_notice_with_messages(&[&prompt])),
                prompt,
                "{case}"
            );
        }
    }
}
