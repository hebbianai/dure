//! The rules for a notice's text (`dure notify`), and the one set of
//! characters that nobody sees or that reorder text. The app admits a notice
//! by them (`src-tauri/src/agent_notice.rs`), and the phone leaves the same
//! characters out of every line an alert shows (`mobile/src-tauri/src/alert_line.rs`).
//! The CLI checks a copy so a mistake is reported at once; it and these rules
//! pass one table, `testdata/notice-text-v1.json`.

use crate::frame::{self, FrameError};
use crate::push::PushId;
use serde::{Deserialize, Deserializer, Serialize};
use std::io::Read;

/// The longest notice, in Unicode code points.
pub const MAX_NOTICE_CODE_POINTS: usize = 280;

/// The longest name a notice's server is shown by, in Unicode code points.
pub const MAX_SERVER_CODE_POINTS: usize = 64;

/// A phone hub advertising this feature accepts a relayed group count.
pub const LIMIT_COUNT_FEATURE: &str = "phone_hub.notify.limit_count.v1";

/// A phone hub advertising this feature accepts a relayed limit's facts.
pub const LIMIT_FACTS_FEATURE: &str = "phone_hub.notify.limit_facts.v1";

/// A Work-list tap. The remaining 32 hex digits are random, as on any notice.
pub const WORK_NOTICE_PREFIX: &str = "w.";

/// An alert of the answer to what the person typed at an agent (#3242). An
/// app that knows it shows none while the person looks at that agent.
pub const ANSWER_NOTICE_PREFIX: &str = "t.";

/// How the English text about one agent at a limit begins.
pub const STOPPED_AGENT: &str = "It stopped";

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

/// What the English text calls an account without a name to show.
const UNNAMED_ACCOUNT: &str = "This account";
/// What it calls a model whose name can't be shown.
const UNNAMED_MODEL: &str = "this model";
/// The last moment a date has in the clients' JavaScript.
const LAST_RESET_MS: i64 = 8_640_000_000_000_000;

/// The kind of limit an agent stopped at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LimitWindow {
    #[serde(rename = "5h")]
    FiveHours,
    #[serde(rename = "weekly")]
    Weekly,
    /// The provider did not say which.
    #[serde(rename = "usage")]
    Usage,
}

/// The model, or group of models, a limit is for.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitScope {
    /// None for a model whose name can't be shown: "this model".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// What a limit notice's English text says, as facts, so a phone can say it
/// in its own language and by its own clock. A reader takes all of them or
/// none: a fact it doesn't know could change what the rest mean. How many
/// agents stopped is the answer's `limit_count`, or one without it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitFacts {
    /// The account, by the rules of a server's name. None for one without a
    /// name to show: "This account".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub window: LimitWindow,
    /// None for a limit of every model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<LimitScope>,
    /// When the limit resets, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
    /// How many of the agents go on by themselves then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<u16>,
}

/// Its `Debug` leaves the names out, as a notice's leaves its text.
impl std::fmt::Debug for LimitFacts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LimitFacts")
            .field("window", &self.window)
            .field("resets_at_ms", &self.resets_at_ms)
            .field("waiting", &self.waiting)
            .finish_non_exhaustive()
    }
}

impl LimitFacts {
    /// The facts of a notice whose text names `account` and `scope`. A name
    /// longer than a server's may be is cut. None for an unknown kind of
    /// limit or a name the rules refuse: the text says it alone.
    #[must_use]
    pub fn new(
        account: &str,
        window: &str,
        scope: Option<&str>,
        resets_at_ms: Option<i64>,
        waiting: Option<u16>,
    ) -> Option<Self> {
        let window = match window {
            "5h" => LimitWindow::FiveHours,
            "weekly" => LimitWindow::Weekly,
            "usage" => LimitWindow::Usage,
            _ => return None,
        };
        let facts = Self {
            account: named(account, UNNAMED_ACCOUNT),
            window,
            scope: scope.map(|name| LimitScope {
                name: named(name, UNNAMED_MODEL),
            }),
            resets_at_ms,
            waiting,
        };
        facts.names_are_shown().then_some(facts)
    }

    fn names_are_shown(&self) -> bool {
        let model = self.scope.as_ref().and_then(|scope| scope.name.as_deref());
        self.account
            .as_deref()
            .into_iter()
            .chain(model)
            .all(|name| check_server_name(name).is_ok())
    }

    /// Whether these can be the facts of `text` about `group` agents, or one:
    /// it counts the same agents, and the facts agree with each other. Only
    /// a reset has a window, a model and agents that go on.
    fn explain(&self, text: &str, group: Option<u16>) -> bool {
        let counted = match group {
            Some(count) => group_detail(text, count).is_some(),
            None => text
                .strip_prefix(STOPPED_AGENT)
                .is_some_and(|rest| rest.starts_with(". ")),
        };
        let agree = match self.resets_at_ms {
            Some(at) => {
                (1..=LAST_RESET_MS).contains(&at)
                    && self.waiting.is_none_or(|n| n <= group.unwrap_or(1))
            }
            None => {
                self.window == LimitWindow::Usage && self.scope.is_none() && self.waiting.is_none()
            }
        };
        counted && agree && self.names_are_shown()
    }
}

/// `name`, or None for the words that stand in for one, within the length of
/// a server's name.
fn named(name: &str, stand_in: &str) -> Option<String> {
    if name == stand_in {
        return None;
    }
    if name.chars().count() <= MAX_SERVER_CODE_POINTS {
        return Some(name.to_owned());
    }
    let kept: String = name.chars().take(MAX_SERVER_CODE_POINTS - 1).collect();
    Some(format!("{kept}…"))
}

/// A limit's facts, or None for any this build can't read: the text beside
/// them says the same, so they never cost the notice.
///
/// # Errors
/// When the document around them is broken.
pub fn readable_limit_facts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<LimitFacts>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(|value| serde_json::from_value(value).ok())
}

/// The identity seen when the turn finished, never inferred from a later catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeReply {
    TerminalEpoch(PushId),
    InteractionSessionId(PushId),
}

/// An unknown target costs the action alone, as with unreadable limit facts.
fn readable_reply<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<NoticeReply>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(|value| serde_json::from_value(value).ok())
}

/// The longest turn-count epoch accepted on [`NoticeTurn`], matching
/// `MAX_AGENT_READ_MARK_EPOCH_BYTES`.
const MAX_TURN_EPOCH_BYTES: usize = 512;

/// The highest turn count accepted on [`NoticeTurn`], matching
/// `MAX_AGENT_READ_THROUGH` (every client reads it as a JSON number).
const MAX_TURN_COUNT: u64 = (1 << 53) - 1;

/// The exact turn an answer alert (`t.*`) was raised for, in the same count
/// as `SessionRead` / `AgentReadMarkV1` (#5689): the Host's `terminal_epoch`
/// for a terminal, or `<interaction session>:<timeline epoch>` for a Chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoticeTurn {
    pub terminal_epoch: String,
    pub turns: u64,
}

impl NoticeTurn {
    /// Whether this turn count is well-formed and comparable against a read mark.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.terminal_epoch.trim().is_empty()
            && self.terminal_epoch.len() <= MAX_TURN_EPOCH_BYTES
            && !self
                .terminal_epoch
                .chars()
                .any(|c| c.is_control() || is_unseen_character(c))
            && (1..=MAX_TURN_COUNT).contains(&self.turns)
    }
}

/// An unreadable turn costs only this field, leaving the notice intact.
fn readable_turn<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<NoticeTurn>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(|value| {
        serde_json::from_value::<NoticeTurn>(value)
            .ok()
            .filter(NoticeTurn::is_valid)
    })
}

/// Only an answer to the person's own input uses this notice id.
#[must_use]
pub fn is_answer_notice(id: &str) -> bool {
    id.strip_prefix(ANSWER_NOTICE_PREFIX)
        .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// What a computer answers a phone's `NoticeV1`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubNoticeAnswer {
    pub hub_notice_version: u16,
    #[serde(
        default,
        deserialize_with = "readable_reply",
        skip_serializing_if = "Option::is_none"
    )]
    pub reply: Option<NoticeReply>,
    /// The exact turn an answer alert (`t.*`) was raised for, in the same
    /// count as `SessionRead` (#5689). Older phones ignore it; unreadable
    /// values cost only this field.
    #[serde(
        default,
        deserialize_with = "readable_turn",
        skip_serializing_if = "Option::is_none"
    )]
    pub turn: Option<NoticeTurn>,
    /// A Work summary. Older phones show the English text in `status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_count: Option<u32>,
    /// Agents stopped together. Only a paired phone reads the count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_count: Option<u16>,
    /// What the text of a limit notice says, for the phone's own words. A
    /// phone that can't read or word them shows the text.
    #[serde(
        default,
        deserialize_with = "readable_limit_facts",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit_facts: Option<LimitFacts>,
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
            limit_facts: None,
            reply: None,
            turn: None,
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
            limit_facts: None,
            reply: None,
            turn: None,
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
            limit_facts: None,
            reply: None,
            turn: None,
            status: NoticeStatus::Gone,
        }
    }

    /// This answer with the turn count of its agent's answer, unless the
    /// notice was relayed from another server, the turn is invalid, or no room
    /// is left in one frame: the notice itself always goes out.
    #[must_use]
    pub fn with_turn(mut self, turn: Option<NoticeTurn>) -> Self {
        self.turn = turn.filter(NoticeTurn::is_valid);
        if !self.turn_holds() || encode(&self).is_err() {
            self.turn = None;
        }
        self
    }

    /// Whether the turn, if any, belongs to this computer's own agent.
    fn turn_holds(&self) -> bool {
        let Some(turn) = &self.turn else {
            return true;
        };
        turn.is_valid()
            && matches!(
                &self.status,
                NoticeStatus::Found {
                    server: None,
                    key: Some(_),
                    ..
                }
            )
    }

    /// This answer with the facts of its limit, unless its text and count say
    /// something else, or no room is left for them in one frame: the notice
    /// itself always goes out.
    #[must_use]
    pub fn with_limit_facts(mut self, facts: Option<LimitFacts>) -> Self {
        self.limit_facts = facts;
        if !self.limit_facts_hold() || encode(&self).is_err() {
            self.limit_facts = None;
        }
        self
    }

    /// Whether the facts, if any, are of this answer's agents.
    fn limit_facts_hold(&self) -> bool {
        let Some(facts) = &self.limit_facts else {
            return true;
        };
        matches!(&self.status, NoticeStatus::Found { text, key: Some(_), .. }
            if facts.explain(text, self.limit_count))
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
    let mut answer: HubNoticeAnswer = serde_json::from_slice(&payload)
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
    // The text says the same, so facts or a turn that can't apply cost only themselves.
    if !answer.limit_facts_hold() {
        answer.limit_facts = None;
    }
    if !answer.turn_holds() {
        answer.turn = None;
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_reply_is_optional_for_both_generations_of_phone() {
        // The v1 reader before reply, including the flattened status.
        #[derive(Deserialize)]
        struct Old {
            hub_notice_version: u16,
            summary_count: Option<u32>,
            limit_count: Option<u16>,
            limit_facts: Option<LimitFacts>,
            #[serde(flatten)]
            status: NoticeStatus,
        }
        let original = HubNoticeAnswer::found("Done".into(), None, "agent".into());
        let old = serde_json::to_value(&original).unwrap();
        assert!(old.get("reply").is_none());
        for reply in [
            serde_json::json!({"terminalEpoch":"epoch-1"}),
            serde_json::json!({"interactionSessionId":"chat-1"}),
        ] {
            let mut wire = old.clone();
            wire["reply"] = reply;
            let bytes = framed(&wire);
            let current = read(&mut bytes.as_slice()).unwrap();
            assert_eq!(serde_json::to_value(&current).unwrap(), wire);
            let payload = frame::read_bytes(
                &mut encode(&current).unwrap().as_slice(),
                MAX_NOTICE_ANSWER_BYTES,
            )
            .unwrap();
            let previous: Old = serde_json::from_slice(&payload).unwrap();
            assert_eq!(previous.hub_notice_version, 1);
            assert!(
                previous.summary_count.is_none()
                    && previous.limit_count.is_none()
                    && previous.limit_facts.is_none()
            );
            assert!(
                matches!(previous.status, NoticeStatus::Found {text, key: Some(key), server: None} if text == "Done" && key == "agent")
            );
        }
        for invalid in [
            serde_json::json!({"terminalEpoch":"bad id"}),
            serde_json::json!({"terminalEpoch":"p","interactionSessionId":"c"}),
        ] {
            let mut wire = old.clone();
            wire["reply"] = invalid;
            assert_eq!(read(&mut framed(&wire).as_slice()).unwrap(), original);
        }
        assert_eq!(read(&mut framed(&old).as_slice()).unwrap(), original);
    }

    #[test]
    fn answer_turn_is_optional_for_both_generations_and_unreadable_costs_only_turn() {
        #[derive(Deserialize)]
        struct Old {
            hub_notice_version: u16,
            #[serde(default)]
            reply: Option<NoticeReply>,
            #[serde(flatten)]
            status: NoticeStatus,
        }
        let original = HubNoticeAnswer::found("Done".into(), None, "agent".into());
        let old = serde_json::to_value(&original).unwrap();
        assert!(old.get("turn").is_none());

        for turn in [
            NoticeTurn {
                terminal_epoch: "epoch-1".into(),
                turns: 2,
            },
            NoticeTurn {
                terminal_epoch: "person-chat:person-timeline".into(),
                turns: 14,
            },
        ] {
            let with_turn = original.clone().with_turn(Some(turn.clone()));
            assert_eq!(with_turn.turn, Some(turn));
            let bytes = encode(&with_turn).unwrap();
            let current = read(&mut bytes.as_slice()).unwrap();
            assert_eq!(current, with_turn);
            let payload =
                frame::read_bytes(&mut bytes.as_slice(), MAX_NOTICE_ANSWER_BYTES).unwrap();
            let previous: Old = serde_json::from_slice(&payload).unwrap();
            assert_eq!(previous.hub_notice_version, 1);
            assert_eq!(previous.reply, None);
            assert!(previous.status == original.status);
        }

        // Unreadable or invalid values drop only `turn` and keep the notice.
        for invalid in [
            serde_json::json!({"terminalEpoch": "", "turns": 1}),
            serde_json::json!({"terminalEpoch": "   ", "turns": 1}),
            serde_json::json!({"terminalEpoch": "bad\nepoch", "turns": 1}),
            serde_json::json!({"terminalEpoch": "a".repeat(513), "turns": 1}),
            serde_json::json!({"terminalEpoch": "epoch-1", "turns": 0}),
            serde_json::json!({"terminalEpoch": "epoch-1", "turns": (1_u64 << 53)}),
            serde_json::json!({"terminalEpoch": "epoch-1", "turns": 1, "extra": true}),
            serde_json::json!("not an object"),
        ] {
            let mut wire = old.clone();
            wire["turn"] = invalid;
            assert_eq!(read(&mut framed(&wire).as_slice()).unwrap(), original);
        }

        // Relayed server notices never keep a turn count.
        let relayed = HubNoticeAnswer::found("Done".into(), Some("build box".into()), "a".into());
        let mut wire = serde_json::to_value(&relayed).unwrap();
        wire["turn"] = serde_json::json!({"terminalEpoch": "epoch-1", "turns": 1});
        assert_eq!(read(&mut framed(&wire).as_slice()).unwrap(), relayed);
        assert_eq!(
            relayed.clone().with_turn(Some(NoticeTurn {
                terminal_epoch: "epoch-1".into(),
                turns: 1,
            })),
            relayed
        );

        // When adding `turn` would exceed MAX_NOTICE_ANSWER_BYTES, only `turn` is dropped.
        let mut largest = HubNoticeAnswer::found("\u{20000}".repeat(280), None, "k".repeat(64));
        largest.reply = Some(NoticeReply::InteractionSessionId(
            "r".repeat(256).try_into().unwrap(),
        ));
        assert!(encode(&largest).is_ok());
        let overflow = largest.clone().with_turn(Some(NoticeTurn {
            terminal_epoch: "e".repeat(MAX_TURN_EPOCH_BYTES),
            turns: MAX_TURN_COUNT,
        }));
        assert_eq!(overflow.turn, None);
        assert_eq!(overflow, largest);
        assert!(encode(&overflow).is_ok());
    }

    /// The answers a computer sends, as stored JSON, and what a phone reads:
    /// the English text of every one, and the facts of those it can word.
    fn stored() -> serde_json::Value {
        serde_json::from_str(include_str!("../testdata/notice-limit-facts-v1.json")).unwrap()
    }

    fn framed(answer: &serde_json::Value) -> Vec<u8> {
        frame::encode(answer, MAX_NOTICE_ANSWER_BYTES).unwrap()
    }

    fn text(answer: &HubNoticeAnswer) -> &str {
        match &answer.status {
            NoticeStatus::Found { text, .. } => text,
            NoticeStatus::Gone => panic!("the notice is gone"),
        }
    }

    #[test]
    fn a_phone_reads_a_limits_facts_and_writes_them_back_as_stored() {
        let stored = stored();
        let cases = stored["read"].as_array().unwrap();
        assert!(!cases.is_empty());
        for answer in cases {
            let read = read(&mut framed(answer).as_slice()).unwrap();
            assert!(read.limit_facts.is_some(), "{answer}");
            assert_eq!(&serde_json::to_value(&read).unwrap(), answer);
        }
    }

    /// No field, one this build can't read, an unknown kind of limit, a fact
    /// it doesn't know, or facts that don't agree with the text or with each
    /// other: the phone has the text, and no facts.
    #[test]
    fn a_phone_keeps_the_text_of_an_answer_whose_facts_it_cannot_read() {
        let stored = stored();
        let cases = stored["text_only"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let (why, answer) = (&case[0], &case[1]);
            let read = read(&mut framed(answer).as_slice()).unwrap();
            assert_eq!(read.limit_facts, None, "{why}");
            assert_eq!(answer["text"], text(&read), "{why}");
            assert_eq!(
                answer.get("limit_count").and_then(|n| n.as_u64()),
                read.limit_count.map(u64::from),
                "{why}"
            );
        }
    }

    /// The reader of the phones that are out has the count and no facts.
    #[test]
    fn a_phone_from_before_the_facts_reads_the_count_and_the_english_text() {
        #[derive(Deserialize)]
        struct CountAnswer {
            hub_notice_version: u16,
            #[serde(default)]
            summary_count: Option<u32>,
            #[serde(default)]
            limit_count: Option<u16>,
            #[serde(flatten)]
            status: NoticeStatus,
        }
        for answer in stored()["read"].as_array().unwrap() {
            let bytes = framed(answer);
            let bytes = frame::read_bytes(&mut bytes.as_slice(), MAX_NOTICE_ANSWER_BYTES).unwrap();
            let old: CountAnswer = serde_json::from_slice(&bytes).unwrap();
            let new = read(&mut framed(answer).as_slice()).unwrap();
            assert_eq!(old.hub_notice_version, 1);
            assert_eq!(old.summary_count, None);
            assert_eq!(old.limit_count, new.limit_count);
            assert!(old.status == new.status);
        }
    }

    #[test]
    fn names_the_text_stands_in_for_are_absent_and_a_long_one_is_cut() {
        let facts = |account: &str, scope| {
            LimitFacts::new(account, "weekly", scope, Some(1), Some(0)).unwrap()
        };
        let own = facts("This account", Some("this model"));
        assert_eq!(own.account, None);
        assert!(own.scope == Some(LimitScope { name: None }));
        assert!(facts("Work", None).scope.is_none());
        let long = "계".repeat(MAX_SERVER_CODE_POINTS);
        assert_eq!(facts(&long, None).account, Some(long));
        // The computer shows up to 80 code points of an account's name.
        let cut = facts(&"계".repeat(80), None).account.unwrap();
        assert_eq!(cut, format!("{}…", "계".repeat(MAX_SERVER_CODE_POINTS - 1)));
        assert_eq!(check_server_name(&cut), Ok(()));
        // An unknown kind of limit, and names the rules refuse, have no facts.
        for refused in [
            LimitFacts::new("Work", "monthly", None, Some(1), None),
            LimitFacts::new("a\u{200B}b", "weekly", None, Some(1), None),
            LimitFacts::new("two\nlines", "weekly", None, Some(1), None),
            LimitFacts::new("Work", "weekly", Some(" "), Some(1), None),
        ] {
            assert_eq!(refused, None);
        }
    }

    /// The longest names the computer can write, in the widest characters,
    /// under the longest ids, still fit beside the text that says them. Any
    /// other text that leaves the facts no room goes out without them.
    #[test]
    fn the_worst_answer_with_facts_stays_inside_todays_size() {
        let wide = |count| "\u{20000}".repeat(count);
        let facts = LimitFacts::new(
            &wide(80),
            "weekly",
            Some(&wide(64)),
            Some(LAST_RESET_MS),
            Some(u16::MAX - 1),
        )
        .unwrap();
        let said = format!(
            "{}. {} is at its weekly limit for {}. It resets in 60 minutes.",
            stopped_agents(u16::MAX),
            wide(80),
            wide(64)
        );
        let held = format!(
            " {} have messages waiting and go on then. The rest wait for work.",
            u16::MAX - 1
        );
        // The computer drops the model's name before a text outgrows a notice.
        let text = format!("{said}{held}");
        assert!(text.chars().count() > MAX_NOTICE_CODE_POINTS);
        let answer = |text: String| {
            let mut answer =
                HubNoticeAnswer::found(text, Some(wide(MAX_SERVER_CODE_POINTS)), "k".repeat(64));
            answer.limit_count = Some(u16::MAX);
            answer.with_limit_facts(Some(facts.clone()))
        };
        // Every code point a notice may have, as wide as these names leave.
        let longest = format!("{said}{}", "x".repeat(280 - said.chars().count()));
        assert!(check_notice_text(&longest).is_ok());
        let fits = answer(longest);
        assert_eq!(fits.limit_facts.as_ref(), Some(&facts));
        let frame = encode(&fits).unwrap();
        assert!(frame.len() <= MAX_NOTICE_ANSWER_BYTES);
        assert_eq!(read(&mut frame.as_slice()).unwrap(), fits);

        let lead = format!("{}. ", stopped_agents(u16::MAX));
        let widest = format!("{lead}{}", wide(280 - lead.chars().count()));
        let without = answer(widest.clone());
        assert_eq!(without.limit_facts, None);
        let read = read(&mut encode(&without).unwrap().as_slice()).unwrap();
        assert_eq!(self::text(&read), widest);
        assert_eq!(read.limit_count, Some(u16::MAX));
    }

    #[test]
    fn a_limits_names_stay_out_of_logs() {
        let facts = LimitFacts::new("canary-1", "5h", Some("canary-2"), Some(7), Some(1)).unwrap();
        let shown = format!("{facts:?}");
        assert!(!shown.contains("canary"), "{shown}");
    }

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
            limit_facts: None,
            reply: None,
            turn: None,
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
