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
/// The digest's third line names its senders.
const FROM: &str = "From: ";
/// How a digest tells tools that read only in order to read the backlog.
const OLDEST_FIRST: &str = "Read them oldest first with orchestration_events_read, up to 128 at a time, and acknowledge each page once you have handled it.";
/// How it tells tools that read newest first or by sender.
const NEWEST_FIRST: &str = r#"Newest first: orchestration_events_read {"order":"newest_first","includeInteractions":true}"#;
const ONE_SENDER: &str = r#"One sender: orchestration_events_read {"sender":"#;
const ONE_SENDER_END: &str = r#","includeInteractions":true}"#;
const SELECTED_READS: &str = "Selected reads don't acknowledge; acknowledge with an ordinary in-order read once you've handled the backlog.";
/// More than any reference Dure has written: `delivery-` and a SHA-256.
const MAX_REFERENCE_BYTES: usize = 160;
const PERSON: &str = "\n\nThe person is waiting for an answer:\n";
const PERSON_END: &str =
    "Read the full messages and acknowledge them with the installed dure-orchestration tools.";

/// How a digest tells the worker to read its backlog.
#[derive(Clone, Copy, Debug)]
pub enum DigestReads<'a> {
    /// The worker's tools read only in order.
    OldestFirst,
    /// They read newest first or by sender: the read of one sender names
    /// the sender of the most messages, as JSON.
    Selected { top_sender_json: &'a str },
}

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
    /// A resumed program can keep queued messages invisible until its next
    /// input. This line asks it to continue without naming any delivery.
    pub const RESUME: &str = "Dure: go on with the messages that waited while you were stopped. If there are none, wait.";

    /// Existing clients show one unnamed wake as an inbox message. Its
    /// non-hex name cannot match a delivery, and the instruction itself
    /// supplies no evidence of a Work message.
    pub(crate) fn for_transcript(text: &str) -> Option<Self> {
        if text == Self::RESUME {
            return Some(Self {
                reference: "resume".into(),
                messages: 1,
            });
        }
        Self::read(text)
    }

    /// Adds the person's bounded words, quoted as data, to a single wake or
    /// digest. Paths of files they sent are included by the caller.
    #[must_use]
    pub fn with_person_messages(wake: &str, preview: &str) -> String {
        let quoted = preview
            .lines()
            .map(|line| format!("> {line}\n"))
            .collect::<String>();
        format!("{wake}{PERSON}{quoted}{PERSON_END}")
    }

    /// The wake for one message.
    #[must_use]
    pub fn for_message(reference: &str) -> String {
        format!("{PREFIX}{reference}\n{ONE_MESSAGE}")
    }

    /// The one wake a backlog of `messages` gets: since when they wait
    /// (`since`), from whom (`from`, the writer's list of senders) and how
    /// to read them.
    #[must_use]
    pub fn digest(
        reference: &str,
        messages: usize,
        since: &str,
        from: &str,
        reads: DigestReads<'_>,
    ) -> String {
        let mut lines = vec![
            format!("{PREFIX}{reference}"),
            format!("{STANDS_FOR}{messages}{UNREAD_SINCE}{since}{NOTHING_LOST}"),
            format!("{FROM}{from}."),
        ];
        match reads {
            DigestReads::OldestFirst => lines.push(OLDEST_FIRST.to_owned()),
            DigestReads::Selected { top_sender_json } => lines.extend([
                NEWEST_FIRST.to_owned(),
                format!("{ONE_SENDER}{top_sender_json}{ONE_SENDER_END}"),
                SELECTED_READS.to_owned(),
            ]),
        }
        lines.join("\n")
    }

    /// A provider may put consecutive submissions, including a person's
    /// own lines, in one input. Only complete wakes count. Quoted lines
    /// in a preview begin with `> ` and never delimit another wake.
    pub(crate) fn joined(text: &str) -> Vec<Self> {
        let mut wakes = Vec::new();
        let mut start = None;
        let mut at = 0;
        for raw in text.split_inclusive('\n') {
            if raw.starts_with(PREFIX) {
                start = Some(at);
            }
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let end = at + line.len();
            at += raw.len();
            let Some(from) = start else { continue };
            if line == PERSON_END
                || (matches!(line, ONE_MESSAGE | OLDEST_FIRST | SELECTED_READS)
                    && !text[end..].starts_with(PERSON))
            {
                if let Some(wake) = Self::read(&text[from..end]) {
                    wakes.push(wake);
                }
                start = None;
            }
        }
        wakes
    }

    /// The wake `text` is, when Dure wrote it. Any other text, a person's
    /// that quotes a wake included, is none.
    #[must_use]
    pub fn read(text: &str) -> Option<Self> {
        let text = if let Some((wake, preview)) = text.split_once(PERSON) {
            let quoted = preview.strip_suffix(PERSON_END)?;
            if quoted.is_empty() || !quoted.lines().all(|line| line.starts_with("> ")) {
                return None;
            }
            wake
        } else {
            text
        };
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

/// How many messages a digest's text after its named reference counts. A
/// digest is read whole, so text a person added to one is no wake.
fn digest_messages(rest: &str) -> Option<u64> {
    let lines: Vec<&str> = rest.split('\n').collect();
    let [stands_for, from, reads @ ..] = lines.as_slice() else {
        return None;
    };
    let (count, since) = stands_for
        .strip_prefix(STANDS_FOR)?
        .strip_suffix(NOTHING_LOST)?
        .split_once(UNREAD_SINCE)?;
    let senders = from.strip_prefix(FROM)?.strip_suffix('.')?;
    let reads_known = match reads {
        [only] => *only == OLDEST_FIRST,
        [newest, one_sender, selected] => {
            *newest == NEWEST_FIRST
                && *selected == SELECTED_READS
                && one_sender
                    .strip_prefix(ONE_SENDER)
                    .and_then(|line| line.strip_suffix(ONE_SENDER_END))
                    .is_some_and(|sender| !sender.is_empty())
        }
        _ => false,
    };
    if !reads_known
        || senders.is_empty()
        || since.is_empty()
        || !count.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    count.parse().ok().filter(|messages| *messages > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_inputs_keep_whole_wakes_on_either_side_of_other_text() {
        let quoted = InboxWake::for_message("000000000099");
        let wake =
            InboxWake::with_person_messages(&InboxWake::for_message("000000000001"), &quoted);
        let other = InboxWake::for_message("000000000002");
        let first = InboxWake::read(&wake).unwrap();
        for input in [
            format!(".\n{wake}"),
            format!("{}\n\n{wake}", InboxWake::RESUME),
            format!("One more thing\n{wake}"),
            format!("{wake}\nOne more thing"),
            format!("{PREFIX}unfinished\n\n{wake}"),
        ] {
            assert_eq!(InboxWake::joined(&input), std::slice::from_ref(&first));
            assert_eq!(InboxWake::read(&input), None);
        }
        assert_eq!(
            InboxWake::joined(&format!("{wake}\nA line in between\n{other}")),
            [first, InboxWake::read(&other).unwrap()]
        );
        assert!(InboxWake::joined(wake.strip_suffix(PERSON_END).unwrap()).is_empty());
    }

    #[test]
    fn a_person_preview_keeps_the_wakes_origin_and_quotes_every_line() {
        for wake in [
            InboxWake::for_message("abcdef012345"),
            InboxWake::digest(
                "abcdef012345",
                8,
                "today",
                "a channel mention",
                DigestReads::OldestFirst,
            ),
        ] {
            let preview =
                InboxWake::with_person_messages(&wake, "Which one?\n\nFile: /tmp/plan.png\n");
            assert!(preview.contains("The person is waiting for an answer:"));
            assert!(preview.contains("> Which one?\n> \n> File: /tmp/plan.png\n"));
            assert_eq!(InboxWake::read(&preview), InboxWake::read(&wake));
            assert_eq!(InboxWake::read(&format!("{preview}\nWhy?")), None);
        }
    }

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
        for reads in [
            DigestReads::OldestFirst,
            DigestReads::Selected {
                top_sender_json: r#"{"agent":"agent-lead"}"#,
            },
        ] {
            let digest = InboxWake::digest(
                "abcdef012345",
                624,
                "2026-11-30 10:02 UTC",
                "unknown sender 624",
                reads,
            );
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
        let digest = InboxWake::digest(
            "abcdef012345",
            7,
            "2026-11-30 10:02 UTC",
            "unknown sender 7",
            DigestReads::OldestFirst,
        );
        let heading = digest.lines().take(2).collect::<Vec<_>>().join("\n");
        for text in [
            format!("{heading}\nWhy haven't you read these?"),
            format!("{digest}\nWhy haven't you read these?"),
            digest.replace("From: unknown sender 7.", "From: ."),
            heading,
        ] {
            assert_eq!(InboxWake::read(&text), None, "{text}");
        }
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
