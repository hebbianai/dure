//! The rules for a notice's text (`dure notify`), and the one set of
//! characters that nobody sees or that reorder text. The app admits a notice
//! by them (`src-tauri/src/agent_notice.rs`), and the phone leaves the same
//! characters out of every line an alert shows (`mobile/src-tauri/src/alert_line.rs`).
//! The CLI checks a copy so a mistake is reported at once; it and these rules
//! pass one table, `testdata/notice-text-v1.json`.

use crate::frame::{self, FrameError};
use crate::push::PushId;
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The longest notice, in Unicode code points.
pub const MAX_NOTICE_CODE_POINTS: usize = 280;

/// The longest name a notice's server is shown by, in Unicode code points.
pub const MAX_SERVER_CODE_POINTS: usize = 64;

/// A phone hub advertising this feature accepts a relayed group count.
pub const LIMIT_COUNT_FEATURE: &str = "phone_hub.notify.limit_count.v1";

/// A Work-list tap. The remaining 32 hex digits are random, as on any notice.
pub const WORK_NOTICE_PREFIX: &str = "w.";

/// The shared English introduction stays in the notice for older phones.
#[must_use]
pub fn stopped_agents(count: u16) -> String {
    format!("{count} agents stopped")
}

/// The rest of a group notice, only when its words match its private count.
#[must_use]
pub fn group_detail(text: &str, count: u16) -> Option<&str> {
    if count < 2 {
        return None;
    }
    text.strip_prefix(&stopped_agents(count))?
        .strip_prefix(". ")
        .filter(|rest| !rest.trim().is_empty())
}

/// The longest id of a notice, in bytes.
const MAX_NOTICE_ID_BYTES: usize = 64;

/// Whether `id` may name a notice, the app that answers for it or the key
/// the phones list its sender under: a short push id. A kept notice's id is
/// its place, `<conversation>:<seq>`. The backend that takes such an id and
/// the app that sends one read it by this one rule.
#[must_use]
pub fn is_notice_id(id: &str) -> bool {
    id.len() <= MAX_NOTICE_ID_BYTES && PushId::try_from(id.to_string()).is_ok()
}

/// The version of [`HubNoticeAnswer`] this build speaks.
pub const HUB_NOTICE_VERSION: u16 = 1;

/// The largest [`HubNoticeAnswer`] frame: a notice of 280 code points and a
/// server's name fit with room to spare.
pub const MAX_NOTICE_ANSWER_BYTES: usize = 2 * 1024;

/// Why a notice's text was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeTextRefusal {
    Empty,
    TooLong,
    ControlCharacter,
    FormatCharacter,
}

/// A character nobody sees or one that reorders text: Unicode's default
/// ignorable ones, the line and paragraph separators, the annotation marks and
/// the letters drawn as blanks. The variation selectors U+FE00 to U+FE0F and
/// U+E0100 to U+E01EF stay, since the look of an emoji or a kanji depends on
/// them.
#[must_use]
pub fn is_unseen_character(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E00FF}'
            | '\u{E01F0}'..='\u{E0FFF}'
    )
}

/// The text rules: 1 to [`MAX_NOTICE_CODE_POINTS`] code points with something
/// besides whitespace, no control character other than a line feed, and no
/// character that nobody sees or that reorders text.
pub fn check_notice_text(text: &str) -> Result<(), NoticeTextRefusal> {
    if text.trim().is_empty() {
        return Err(NoticeTextRefusal::Empty);
    }
    if text.chars().count() > MAX_NOTICE_CODE_POINTS {
        return Err(NoticeTextRefusal::TooLong);
    }
    check_notice_characters(text)
}

/// The text rules for an agent's notice that is kept as a message (#2651):
/// those of [`check_notice_text`], up to `most_bytes` long. Its alert shows
/// its beginning.
pub fn check_kept_notice_text(text: &str, most_bytes: usize) -> Result<(), NoticeTextRefusal> {
    if text.trim().is_empty() {
        return Err(NoticeTextRefusal::Empty);
    }
    if text.len() > most_bytes {
        return Err(NoticeTextRefusal::TooLong);
    }
    check_notice_characters(text)
}

fn check_notice_characters(text: &str) -> Result<(), NoticeTextRefusal> {
    if text
        .chars()
        .any(|character| character.is_control() && character != '\n')
    {
        return Err(NoticeTextRefusal::ControlCharacter);
    }
    if text.chars().any(is_unseen_character) {
        return Err(NoticeTextRefusal::FormatCharacter);
    }
    Ok(())
}

/// The rules for the name a relayed notice's server is shown by: the
/// notice's rules, on one line of at most [`MAX_SERVER_CODE_POINTS`].
pub fn check_server_name(name: &str) -> Result<(), NoticeTextRefusal> {
    if name.contains('\n') {
        return Err(NoticeTextRefusal::ControlCharacter);
    }
    if name.chars().count() > MAX_SERVER_CODE_POINTS {
        return Err(NoticeTextRefusal::TooLong);
    }
    check_notice_text(name)
}

/// What a computer answers a phone's `NoticeV1`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubNoticeAnswer {
    pub hub_notice_version: u16,
    /// A Work summary. Older phones show the English text in `status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_count: Option<u32>,
    /// Agents stopped together. Only a paired phone reads the count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_count: Option<u16>,
    #[serde(flatten)]
    pub status: NoticeStatus,
}

/// The notice, or that it is gone. One answer for every miss: expired,
/// unknown, or from before the computer last started.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum NoticeStatus {
    Found {
        text: String,
        /// The server a relayed notice came from, by the name the person's
        /// app gives it: "via …" beside an agent's notice, and what the
        /// words of a command's notice, which names no sender, are shown
        /// under.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        /// The key the phones list the notice's sender under: the agent its
        /// alert named. A phone shows the words only under that agent, so an
        /// alert cannot put one agent's words under another's name. None for
        /// a command's notice relayed from a server, which nobody sent: its
        /// words are shown only together with that server's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    Gone,
}

/// Its `Debug` names the status only: a notice's text stays out of logs.
impl std::fmt::Debug for HubNoticeAnswer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let status = match self.status {
            NoticeStatus::Found { .. } => "found",
            NoticeStatus::Gone => "gone",
        };
        formatter
            .debug_struct("HubNoticeAnswer")
            .field("status", &status)
            .finish()
    }
}

impl HubNoticeAnswer {
    /// The notice from the sender `key`: its text, and the server a relayed
    /// one came from.
    #[must_use]
    pub fn found(text: String, server: Option<String>, key: String) -> Self {
        Self {
            hub_notice_version: HUB_NOTICE_VERSION,
            summary_count: None,
            limit_count: None,
            status: NoticeStatus::Found {
                text,
                server,
                key: Some(key),
            },
        }
    }

    /// A command's notice relayed from `server`. It names no sender, so it
    /// is never built without the server it is shown with.
    #[must_use]
    pub fn from_server_command(text: String, server: String) -> Self {
        Self {
            hub_notice_version: HUB_NOTICE_VERSION,
            summary_count: None,
            limit_count: None,
            status: NoticeStatus::Found {
                text,
                server: Some(server),
                key: None,
            },
        }
    }

    #[must_use]
    pub fn gone() -> Self {
        Self {
            hub_notice_version: HUB_NOTICE_VERSION,
            summary_count: None,
            limit_count: None,
            status: NoticeStatus::Gone,
        }
    }
}

/// Hub side: the answer as one frame.
///
/// # Errors
/// When the answer exceeds [`MAX_NOTICE_ANSWER_BYTES`].
pub fn encode(answer: &HubNoticeAnswer) -> Result<Vec<u8>, FrameError> {
    frame::encode(answer, MAX_NOTICE_ANSWER_BYTES)
}

/// Phone side: read the answer. Another version, a text the rules refuse, or
/// words that name neither their sender nor a server, is no answer.
///
/// # Errors
/// When the frame is broken, the version differs or the document breaks the
/// rules.
pub fn read<R: Read>(reader: &mut R) -> Result<HubNoticeAnswer, FrameError> {
    let payload = frame::read_bytes(reader, MAX_NOTICE_ANSWER_BYTES)?;
    let answer: HubNoticeAnswer = serde_json::from_slice(&payload)
        .map_err(|_| FrameError::Malformed("Could not read the notice"))?;
    if answer.hub_notice_version != HUB_NOTICE_VERSION {
        return Err(FrameError::Malformed("Another notice version"));
    }
    if let Some(count) = answer.limit_count
        && (count < 2 || answer.summary_count.is_some())
    {
        return Err(FrameError::Malformed("Invalid group count"));
    }
    if let NoticeStatus::Found { text, server, .. } = &answer.status
        && (check_notice_text(text).is_err()
            || server
                .as_deref()
                .is_some_and(|name| check_server_name(name).is_err()))
    {
        return Err(FrameError::Malformed("The notice breaks its rules"));
    }
    // Words are shown under an agent, or as a command's on a named server.
    // An answer that names neither has nothing to be shown under, and a
    // count of either kind, a group's or a summary's, is of agents.
    if let NoticeStatus::Found {
        server, key: None, ..
    } = &answer.status
        && (server.is_none() || answer.limit_count.is_some() || answer.summary_count.is_some())
    {
        return Err(FrameError::Malformed("The notice names nobody"));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command's relayed notice names its server and no sender, and reads
    /// back as it was sent.
    #[test]
    fn a_server_commands_notice_names_its_server_and_no_sender() {
        let answer = HubNoticeAnswer::from_server_command("Tests pass.".into(), "build box".into());
        assert_eq!(
            serde_json::to_value(&answer).unwrap(),
            serde_json::json!({
                "hub_notice_version": HUB_NOTICE_VERSION,
                "status": "found",
                "text": "Tests pass.",
                "server": "build box",
            })
        );
        let frame = encode(&answer).unwrap();
        assert_eq!(read(&mut frame.as_slice()).unwrap(), answer);
    }

    /// A phone shows words under an agent, or as a command's on a named
    /// server. Words that name neither are no answer, and neither is a count
    /// of agents, a group's or a summary's, that names no agent.
    #[test]
    fn words_that_name_neither_a_sender_nor_a_server_are_refused() {
        let unnamed = HubNoticeAnswer {
            hub_notice_version: HUB_NOTICE_VERSION,
            summary_count: None,
            limit_count: None,
            status: NoticeStatus::Found {
                text: "Tests pass.".into(),
                server: None,
                key: None,
            },
        };
        let mut group = HubNoticeAnswer::from_server_command(
            "2 agents stopped. Studio is at its usage limit.".into(),
            "build box".into(),
        );
        group.limit_count = Some(2);
        let mut summary = HubNoticeAnswer::from_server_command(
            "2 new messages in Work".into(),
            "build box".into(),
        );
        summary.summary_count = Some(2);
        for refused in [unnamed, group, summary] {
            let frame = encode(&refused).unwrap();
            assert!(read(&mut frame.as_slice()).is_err());
        }
        // The same counts beside a sender's key are an agent's, and read.
        let mut agents = HubNoticeAnswer::found(
            "2 new messages in Work".into(),
            Some("build box".into()),
            "managed_1".into(),
        );
        agents.summary_count = Some(2);
        let frame = encode(&agents).unwrap();
        assert_eq!(read(&mut frame.as_slice()).unwrap(), agents);
    }

    #[test]
    fn a_notice_is_named_by_a_short_push_id_a_kept_ones_place_included() {
        let kept = format!("cnv-{}:{}", "a".repeat(32), 1_234_567);
        for id in ["n.1", "s.0f", "agent-1", kept.as_str()] {
            assert!(is_notice_id(id), "{id}");
        }
        let long = "n".repeat(MAX_NOTICE_ID_BYTES + 1);
        for id in ["", "n 1", "n\n1", "n/1", long.as_str()] {
            assert!(!is_notice_id(id), "{id:?}");
        }
    }

    #[test]
    fn a_kept_notice_may_be_long_and_keeps_the_character_rules() {
        let long = "a".repeat(5_000);
        assert_eq!(check_notice_text(&long), Err(NoticeTextRefusal::TooLong));
        assert_eq!(check_kept_notice_text(&long, 16 * 1024), Ok(()));
        assert_eq!(
            check_kept_notice_text(&"a".repeat(16 * 1024 + 1), 16 * 1024),
            Err(NoticeTextRefusal::TooLong)
        );
        assert_eq!(
            check_kept_notice_text("a\u{200B}b", 16 * 1024),
            Err(NoticeTextRefusal::FormatCharacter)
        );
        assert_eq!(
            check_kept_notice_text("  ", 16 * 1024),
            Err(NoticeTextRefusal::Empty)
        );
    }

    /// The table `scripts/dure-cli-notify.test.mjs` reads too.
    #[derive(Deserialize)]
    struct Table {
        refused: Vec<(String, String)>,
        kept: Vec<String>,
        cases: Vec<(String, Option<NoticeTextRefusal>)>,
    }

    fn table() -> Table {
        serde_json::from_str(include_str!("../testdata/notice-text-v1.json")).unwrap()
    }

    #[test]
    fn each_text_of_the_table_is_judged_as_the_cli_judges_it() {
        let table = table();
        assert!(!table.cases.is_empty());
        for (text, refusal) in table.cases {
            assert_eq!(check_notice_text(&text).err(), refusal, "{text:?}");
        }
        for text in table.kept {
            assert_eq!(check_notice_text(&text), Ok(()), "{text:?}");
        }
    }

    #[test]
    fn a_notice_is_one_to_two_hundred_and_eighty_code_points() {
        assert_eq!(check_notice_text(&"한".repeat(280)), Ok(()));
        assert_eq!(
            check_notice_text(&"한".repeat(281)),
            Err(NoticeTextRefusal::TooLong)
        );
        assert_eq!(check_notice_text(""), Err(NoticeTextRefusal::Empty));
    }

    #[test]
    fn a_character_nobody_sees_is_refused_and_no_other() {
        let code = |hex: &String| u32::from_str_radix(hex, 16).unwrap();
        let refused: Vec<(u32, u32)> = table()
            .refused
            .iter()
            .map(|(first, last)| (code(first), code(last)))
            .collect();
        for character in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
            let listed = refused
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&u32::from(character)));
            assert_eq!(is_unseen_character(character), listed, "{character:?}");
        }
    }

    #[test]
    fn a_refusal_is_named_as_the_app_and_the_cli_name_it() {
        assert_eq!(
            serde_json::to_value(NoticeTextRefusal::FormatCharacter).unwrap(),
            serde_json::json!("format_character")
        );
    }

    #[test]
    fn a_server_is_named_on_one_line_by_the_notice_rules() {
        assert_eq!(check_server_name("build box"), Ok(()));
        assert_eq!(check_server_name(&"서".repeat(64)), Ok(()));
        assert_eq!(
            check_server_name(&"서".repeat(65)),
            Err(NoticeTextRefusal::TooLong)
        );
        assert_eq!(
            check_server_name("build\nbox"),
            Err(NoticeTextRefusal::ControlCharacter)
        );
        assert_eq!(
            check_server_name("box\u{202E}moc"),
            Err(NoticeTextRefusal::FormatCharacter)
        );
        assert_eq!(check_server_name(" "), Err(NoticeTextRefusal::Empty));
    }

    #[test]
    fn a_phone_from_before_summaries_reads_the_english_text() {
        // The original v1 reader flattens NoticeStatus into this envelope.
        #[derive(Deserialize)]
        struct OriginalAnswer {
            hub_notice_version: u16,
            #[serde(flatten)]
            status: NoticeStatus,
        }

        let mut answer = HubNoticeAnswer::found("2 new messages in Work".into(), None, "a1".into());
        answer.summary_count = Some(2);
        let mut group = HubNoticeAnswer::found(
            "2 agents stopped. Studio is at its usage limit.".into(),
            None,
            "a1".into(),
        );
        group.limit_count = Some(2);
        for answer in [answer, group] {
            let frame = encode(&answer).unwrap();
            let bytes = frame::read_bytes(&mut frame.as_slice(), MAX_NOTICE_ANSWER_BYTES).unwrap();
            let old: OriginalAnswer = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(old.hub_notice_version, 1);
            assert!(old.status == answer.status);
        }
    }

    #[test]
    fn group_counts_are_optional_and_only_describe_groups() {
        let mut answer = HubNoticeAnswer::found(
            "2 agents stopped. Studio is at its usage limit.".into(),
            None,
            "agent-1".into(),
        );
        assert!(
            serde_json::to_value(&answer)
                .unwrap()
                .get("limit_count")
                .is_none()
        );
        for count in [0, 1, 2, u16::MAX] {
            answer.limit_count = Some(count);
            let parsed = read(&mut encode(&answer).unwrap().as_slice());
            if count >= 2 {
                assert_eq!(parsed.unwrap(), answer);
            } else {
                assert!(parsed.is_err());
            }
        }
        answer.summary_count = Some(2);
        assert!(read(&mut encode(&answer).unwrap().as_slice()).is_err());
    }

    #[test]
    fn a_notice_answer_round_trips_and_one_that_breaks_the_rules_is_refused() {
        let canary = "canary-7c4d";
        let mut summary = HubNoticeAnswer::found(canary.into(), None, "agent-1".into());
        summary.summary_count = Some(3);
        for answer in [
            summary,
            HubNoticeAnswer::found(canary.into(), Some("build box".into()), "managed_1".into()),
            HubNoticeAnswer::found(canary.into(), None, "agent-1".into()),
            HubNoticeAnswer::gone(),
        ] {
            let bytes = encode(&answer).unwrap();
            assert_eq!(read(&mut bytes.as_slice()).unwrap(), answer);
            assert!(!format!("{answer:?}").contains(canary));
        }
        let longest =
            HubNoticeAnswer::found("한".repeat(280), Some("서".repeat(64)), "k".repeat(64));
        assert!(encode(&longest).is_ok());
        for broken in [
            HubNoticeAnswer::found("a\u{200B}b".into(), None, "agent-1".into()),
            HubNoticeAnswer::found("ok".into(), Some("two\nlines".into()), "agent-1".into()),
        ] {
            let bytes = encode(&broken).unwrap();
            assert!(read(&mut bytes.as_slice()).is_err());
        }
        let other_version = br#"{"hub_notice_version":2,"status":"gone"}"#;
        let framed = frame::encode(
            &serde_json::from_slice::<serde_json::Value>(other_version).unwrap(),
            MAX_NOTICE_ANSWER_BYTES,
        )
        .unwrap();
        assert!(read(&mut framed.as_slice()).is_err());
    }
}
