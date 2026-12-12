//! The prompt Dure types into an agent's terminal when its inbox has mail.
//!
//! The provider records that prompt as a user message like any other, so its
//! transcript alone can't say that Dure wrote it. The control plane writes
//! every wake with this module and the transcript reader knows it again with
//! it, so a view receives a typed origin and never matches the words.

/// Every wake starts with this and the reference of the delivery it names.
const PREFIX: &str = "Dure inbox message: ";
/// The rest of a wake that names one message.
const ONE_MESSAGE: &str = "Read and acknowledge it with the installed dure-orchestration tools.";
/// The second line of a digest, the one wake an unread backlog gets.
const STANDS_FOR: &str = "This wake stands for ";
const UNREAD_SINCE: &str = " unread messages since ";
const NOTHING_LOST: &str = ". Nothing was dropped or marked read.";
/// More than any reference Dure has written: `delivery-` and a SHA-256.
const MAX_REFERENCE_BYTES: usize = 160;

/// What a wake says of the messages it stands for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InboxWake {
    /// The delivery it names, as it names it: the first characters of the
    /// receipt's digest, or the whole receipt ID in wakes from older builds.
    pub reference: String,
    /// How many messages it stands for: one, or a digest's whole backlog.
    pub messages: u64,
}

impl InboxWake {
    /// The wake for one message.
    #[must_use]
    pub fn for_message(reference: &str) -> String {
        format!("{PREFIX}{reference}\n{ONE_MESSAGE}")
    }

    /// The lines every digest starts with; what follows them is the writer's.
    #[must_use]
    pub fn digest_heading(reference: &str, messages: usize, since: &str) -> String {
        format!("{PREFIX}{reference}\n{STANDS_FOR}{messages}{UNREAD_SINCE}{since}{NOTHING_LOST}")
    }

    /// The wake `text` is, when Dure wrote it. Any other text, a person's
    /// that quotes a wake included, is none.
    #[must_use]
    pub fn read(text: &str) -> Option<Self> {
        let (first, rest) = text.split_once('\n')?;
        let reference = first.strip_prefix(PREFIX).filter(|value| named(value))?;
        let messages = if rest == ONE_MESSAGE {
            1
        } else {
            digest_messages(rest)?
        };
        Some(Self {
            reference: reference.to_owned(),
            messages,
        })
    }
}

fn named(reference: &str) -> bool {
    !reference.is_empty()
        && reference.len() <= MAX_REFERENCE_BYTES
        && reference
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

/// How many messages a digest's text after its named reference counts.
fn digest_messages(rest: &str) -> Option<u64> {
    let (count, since) = rest
        .lines()
        .next()?
        .strip_prefix(STANDS_FOR)?
        .strip_suffix(NOTHING_LOST)?
        .split_once(UNREAD_SINCE)?;
    if since.is_empty() || !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    count.parse().ok().filter(|messages| *messages > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_reads_back_as_it_was_written() {
        let whole = format!("delivery-{}", "0a".repeat(32));
        for reference in ["abcdef012345", whole.as_str()] {
            assert_eq!(
                InboxWake::read(&InboxWake::for_message(reference)),
                Some(InboxWake {
                    reference: reference.into(),
                    messages: 1
                })
            );
        }
        let heading = InboxWake::digest_heading("abcdef012345", 624, "2026-11-30 10:02 UTC");
        for digest in [
            heading.clone(),
            format!("{heading}\nFrom: unknown sender 624."),
        ] {
            assert_eq!(
                InboxWake::read(&digest),
                Some(InboxWake {
                    reference: "abcdef012345".into(),
                    messages: 624
                }),
                "{digest}"
            );
        }
    }

    #[test]
    fn a_persons_text_is_no_wake() {
        for text in [
            "Dure inbox message: abcdef012345",
            "Dure inbox message: abcdef012345\nPlease look at this.",
            "Dure inbox message: abcdef012345\nRead and acknowledge it with the installed dure-orchestration tools. Why did I get this?",
            "Dure inbox message: \nRead and acknowledge it with the installed dure-orchestration tools.",
            "Dure inbox message: the one above\nRead and acknowledge it with the installed dure-orchestration tools.",
            "Dure inbox message: abcdef012345\nThis wake stands for many unread messages since 2026-11-30 10:02 UTC. Nothing was dropped or marked read.",
            "Dure inbox message: abcdef012345\nThis wake stands for 0 unread messages since 2026-11-30 10:02 UTC. Nothing was dropped or marked read.",
            "Dure inbox message: abcdef012345\nThis wake stands for 5 unread messages since 2026-11-30 10:02 UTC.",
            "Please read Dure inbox message: abcdef012345\nRead and acknowledge it with the installed dure-orchestration tools.",
        ] {
            assert_eq!(InboxWake::read(text), None, "{text}");
        }
    }
}
