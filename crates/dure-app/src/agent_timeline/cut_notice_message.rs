//! The text an agent is given when Dure gives it again the message that began
//! a turn its runtime's replacement cut off (#3633): Dure's words, with the
//! message whole between them. The control plane's `continuation/cut_turn.rs`
//! gives it, under the message's second ID.
//!
//! The words are for the agent, so nothing shows them to a person: there the
//! message stands alone, as its person wrote it. Views take the words away
//! with `splitPromptAttachments` in `cli/lib/contracts/prompt-attachments.mjs`.
//! The backend takes them away here where it hands a person the text itself:
//! a queued input's preview, and what a phone is sent.
//!
//! Both readers take away only what Dure writes, word for word, so no text
//! can say something to the agent that its person does not see. A change of
//! the wording keeps the words written before, for the conversations that
//! hold them. Both readers are held to `testdata/input-shown-once-v1.json`.

const BEFORE: &str = "Your last turn was cut off before it finished: Dure restarted this \
                      conversation's runtime. Nothing shows that you began on the message that \
                      started it, so here it is again:\n\n";
const AFTER: &str = "\n\nIf you had begun on it, check what already happened before you repeat a \
                     step that changes something.";

/// The notice of a cut turn that gives `message` again.
#[must_use]
pub fn cut_notice_with_message(message: &str) -> String {
    format!("{BEFORE}{message}{AFTER}")
}

/// What `text` says to a person: the message alone, where `text` is the
/// notice that gives it again, and `text` itself otherwise. A preview's
/// source may be cut anywhere after the words before the message.
#[must_use]
pub fn without_cut_notice(text: &str) -> &str {
    let Some(message) = text.strip_prefix(BEFORE) else {
        return text;
    };
    message.strip_suffix(AFTER).unwrap_or(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_is_read_back_whole() {
        for message in ["Run the tests.", "one\n\ntwo\n", " ", ""] {
            assert_eq!(
                without_cut_notice(&cut_notice_with_message(message)),
                message
            );
        }
    }

    #[test]
    fn a_source_cut_after_the_words_before_the_message_reads_as_far_as_it_goes() {
        let notice = cut_notice_with_message("Run the tests on every platform.");
        let cut = &notice[..BEFORE.len() + "Run the tests".len()];
        assert_eq!(without_cut_notice(cut), "Run the tests");
    }

    #[test]
    fn only_the_words_dure_writes_are_taken_away() {
        let notice = cut_notice_with_message("Run the tests.");
        let others = [
            "Run the tests.".to_string(),
            // Not at the start.
            format!(" {notice}"),
            // Another word in the words before.
            notice.replacen("here it is again", "here it is once more", 1),
            // The words after alone.
            format!("Run the tests.{AFTER}"),
        ];
        for other in others {
            assert_eq!(without_cut_notice(&other), other);
        }
    }
}
