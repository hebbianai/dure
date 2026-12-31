//! What goes to the personal workspace of a server and comes back (#2825),
//! for the one command the windows ask it with
//! ([`hub_personal`](super::personal::hub_personal)). Each
//! backend keeps what its own agents say to the person, so an agent on a
//! server is read and answered on that server, over the connection the app
//! has to it.
//!
//! This computer's own backend comes with this app, and its answers are
//! passed on as they are ([`personal`](super::personal)). A server's may be
//! of any release, and a window is never handed what it says unread:
//!
//! - **Out:** only what reading and answering needs goes ([`sent`]), told by
//!   what the request says and not by its operation's name. Each request is
//!   written again from what was read of it, so nothing goes that this list
//!   does not know.
//! - **In:** an answer is read as the core's types ([`heard`]) and made fit
//!   to show ([`Foreign`]). Of a status and a refusal only names are left,
//!   for which a window has this app's words. A message, or a row of the
//!   list, that this build cannot read costs a window that one alone
//!   ([`page_said`]).

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

use dure_phone_hub::host::LOCAL_PROFILE;
use dure_team::ask::AskAnswer;
use dure_team::conversation::{ConversationKind, Message, Range};
use dure_team::file::{check_file, Attachment, Received, MAX_PART_BYTES};
use dure_team::foreign::{is_file, Foreign};
use dure_team::frame::Cursor;
use dure_team::home::HomeRefusal;
use dure_team::host::feature::MESSAGES_REPLACE;
use dure_team::host::{Answer, Command, Event, Query, Recent, Refusal, Reply, MAX_PAGE_ITEMS};
use dure_team::id::{AgentRef, AttachmentId, ClientId, OrgId, PrincipalId, ResourceId};

use super::backend_hub::{ask, PhoneHubRequests, ProfileBackend};
use super::personal::{failed, PersonalOperation};
use crate::dure_backend_transport::{knows_profile, now_ms};
use crate::team::commands::{is_name, shown, strictly, TeamError};

/// The backend a window asks: its profile, and who the person is in a
/// server's workspace, once its status said so.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Backend {
    profile: String,
    #[serde(default)]
    person: Option<PrincipalId>,
}

impl Backend {
    /// The server's that `profile` reaches, where the person is `person` once
    /// its status said so.
    pub(super) fn server(profile: &str, person: Option<PrincipalId>) -> Self {
        Self {
            profile: profile.to_owned(),
            person,
        }
    }

    /// Whether it is this computer's, by the one name that one has.
    pub(super) fn is_this_computer(&self) -> bool {
        self.profile == LOCAL_PROFILE
    }

    /// Refuses what a window may not ask of this server, as asking it would
    /// before anything is sent.
    pub(super) fn check(
        &self,
        operation: PersonalOperation,
        body: &Value,
    ) -> Result<(), TeamError> {
        self.profile(knows_profile)?;
        sent(operation, body).map(drop)
    }

    /// What a window asks of this backend, as one key: windows that ask the
    /// same backend, as the same person, for the same are given one answer.
    pub(super) fn asking(&self, body: &Value) -> String {
        json!([self.profile, self.person, body]).to_string()
    }

    /// Sends `body` to the `operation` of a server's backend, over the
    /// connection the app has to it, and gives back what a window may be
    /// shown of the answer.
    pub(super) async fn ask_server(
        &self,
        app: &AppHandle,
        operation: PersonalOperation,
        body: &Value,
    ) -> Result<Value, TeamError> {
        let profile = self.profile(knows_profile)?;
        let backend = ProfileBackend::new(app, profile);
        let now_ms = || now_ms().map_err(|_| TeamError::unreachable());
        self.ask_for(&backend, operation, body, now_ms, true).await
    }

    /// The profile to ask, one of those the app has (`known`). Without a name
    /// the transport would take the default one, and this computer's is asked
    /// as itself.
    pub(super) fn profile(&self, known: impl Fn(&str) -> bool) -> Result<&str, TeamError> {
        match self.profile.as_str() {
            "" | LOCAL_PROFILE => Err(TeamError::not_allowed()),
            profile if known(profile) => Ok(profile),
            _ => Err(TeamError::not_allowed()),
        }
    }

    /// Asks its backend, which `requests` reaches. What may not go there is
    /// refused before anything is sent. `now_ms` is read once the answer is
    /// there: a watch is held for seconds, and what came meanwhile is not
    /// from the future.
    pub(super) async fn ask(
        &self,
        requests: &impl PhoneHubRequests,
        operation: PersonalOperation,
        body: &Value,
        now_ms: impl FnOnce() -> Result<i64, TeamError>,
    ) -> Result<Value, TeamError> {
        self.ask_for(requests, operation, body, now_ms, false).await
    }

    async fn ask_for(
        &self,
        requests: &impl PhoneHubRequests,
        operation: PersonalOperation,
        body: &Value,
        now_ms: impl FnOnce() -> Result<i64, TeamError>,
        desktop_work: bool,
    ) -> Result<Value, TeamError> {
        let body = sent_for(operation, body, desktop_work)?;
        let answer = ask(requests, operation.name(), body)
            .await
            .map_err(|error| server_failed(operation, error.wire_code()))?;
        let reader = Foreign {
            desktop_work,
            person: self.person.as_ref(),
            now_ms: now_ms()?,
        };
        heard(operation, &answer, &reader)
    }
}

/// Why a server did not answer, as a window says it: its own storage, release
/// or agent, never this computer's. A code that is no answer to `operation`
/// says nothing: whether what was sent arrived is then not known.
fn server_failed(operation: PersonalOperation, code: &str) -> TeamError {
    match failed(code).because {
        Some("storage") => TeamError::hosting("server_storage"),
        Some("update") => TeamError::hosting("server_update"),
        Some("agent_unknown") => TeamError::hosting("server_agent_unknown"),
        Some(because)
            if operation == PersonalOperation::Upload && because.starts_with("upload_") =>
        {
            TeamError::hosting(because)
        }
        _ => TeamError::unreachable(),
    }
}

/// Whether `data` is a part of a file: base64, of no more than a part holds.
fn is_part(data: &str) -> bool {
    STANDARD
        .decode(data)
        .is_ok_and(|bytes| bytes.len() <= MAX_PART_BYTES)
}

/// The body to send for what a window asked of a server. A field beyond
/// this is refused, never dropped.
fn sent(operation: PersonalOperation, body: &Value) -> Result<Value, TeamError> {
    sent_for(operation, body, false)
}

fn sent_for(
    operation: PersonalOperation,
    body: &Value,
    desktop_work: bool,
) -> Result<Value, TeamError> {
    match operation {
        PersonalOperation::Status if body.as_object().is_some_and(serde_json::Map::is_empty) => {
            Ok(json!({}))
        }
        PersonalOperation::Query => {
            let mut asked: QueryAsked = strictly(body.clone())?;
            knows_features(&asked.reads)?;
            asked.query = reading(asked.query)?;
            Ok(json!(asked))
        }
        PersonalOperation::Command => {
            let command: Command = strictly(only(body, "command")?.clone())?;
            answers(&command, desktop_work)
                .then(|| json!({ "command": command }))
                .ok_or_else(TeamError::not_allowed)
        }
        PersonalOperation::Watch => {
            let mut asked: WatchAsked = strictly(body.clone())?;
            knows_features(&asked.reads)?;
            asked.limit = asked.limit.min(MAX_PAGE_ITEMS);
            Ok(json!(asked))
        }
        PersonalOperation::Open => {
            let agent: AgentRef = strictly(only(body, "agentId")?.clone())?;
            Ok(json!({ "agentId": agent }))
        }
        PersonalOperation::Upload => {
            let step: UploadStep = strictly(body.clone())?;
            match &step {
                UploadStep::Begin {
                    name,
                    bytes,
                    sha256,
                    ..
                } => {
                    let received = Received {
                        // The backend finds out from its bytes what it is.
                        media_type: "application/octet-stream".to_owned(),
                        bytes: *bytes,
                        sha256: sha256.clone(),
                    };
                    check_file(name, &received)
                        .map_err(|why| TeamError::refused(&Refusal::InvalidFile(why.into())))?;
                }
                UploadStep::Part { data, .. } if !is_part(data) => {
                    return Err(TeamError::not_allowed());
                }
                UploadStep::Part { .. } | UploadStep::End { .. } => {}
            }
            Ok(json!(step))
        }
        PersonalOperation::File => {
            let mut asked: FileAsked = strictly(body.clone())?;
            asked.limit = asked.limit.min(MAX_PART_BYTES);
            Ok(json!(asked))
        }
        // A value never goes on this shared path.
        PersonalOperation::Status | PersonalOperation::Secret => Err(TeamError::not_allowed()),
    }
}

#[derive(Deserialize, Serialize)]
struct QueryAsked {
    query: Query,
    /// What the window reads of a message beyond what every backend sends.
    /// It names only what that server's status lists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reads: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct WatchAsked {
    limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<Cursor>,
    /// As [`QueryAsked::reads`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reads: Vec<String>,
}

/// The features of messages this build checks in what comes back.
pub(super) const MESSAGE_FEATURES: [&str; 1] = [MESSAGES_REPLACE];

/// Refuses a feature of messages that is not one of them.
fn knows_features(reads: &[String]) -> Result<(), TeamError> {
    reads
        .iter()
        .all(|feature| MESSAGE_FEATURES.contains(&feature.as_str()))
        .then_some(())
        .ok_or_else(TeamError::not_allowed)
}

/// A step of sending a file of the person's. Its beginning names the
/// conversation: the backend takes one without for an agent's.
#[derive(Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum UploadStep {
    Begin {
        conversation: ResourceId,
        name: String,
        client_id: ClientId,
        bytes: u64,
        sha256: String,
    },
    Part {
        upload: ResourceId,
        offset: u64,
        data: String,
    },
    End {
        upload: ResourceId,
    },
}

/// A part of a file, through the message that carries it.
#[derive(Deserialize, Serialize)]
struct FileAsked {
    conversation: ResourceId,
    seq: u64,
    attachment: AttachmentId,
    offset: u64,
    limit: usize,
}

/// The one thing `body` says, under `name`.
fn only<'a>(body: &'a Value, name: &str) -> Result<&'a Value, TeamError> {
    body.as_object()
        .filter(|said| said.len() == 1)
        .and_then(|said| said.get(name))
        .ok_or_else(TeamError::not_allowed)
}

/// `query` when it reads the person's conversations with agents, the
/// messages of one, or the newest messages in them that match a text, for a
/// page no longer than [`shown_page`] takes. The messages also tell whether
/// an answer arrived, by its client id.
fn reading(mut query: Query) -> Result<Query, TeamError> {
    let limit = match &mut query {
        Query::Timeline {
            conversation: _,
            range,
            limit,
        } if !matches!(range, Range::Unknown) => limit,
        Query::DirectWith { agent_id: _ } => return Ok(query),
        Query::Recent {
            kinds,
            after: _,
            limit,
        } if kinds.as_slice() == [ConversationKind::Dm] => limit,
        Query::Search {
            text: _,
            kinds,
            conversation: None,
            before: None,
            limit,
        } if kinds.as_slice() == [ConversationKind::Dm] => limit,
        _ => return Err(TeamError::not_allowed()),
    };
    *limit = (*limit).min(MAX_PAGE_ITEMS);
    Ok(query)
}

/// Whether `command` is one that answering takes: words and files of the
/// person's in one conversation, and how far they read there. A post's fields
/// are all named, so that one the core adds is decided here. It asks nothing,
/// and answers a question of that conversation with a choice, fields or its
/// words alone: a secret is given to the backend that holds it, never said
/// given by a client (#2825).
fn answers(command: &Command, desktop_work: bool) -> bool {
    match command {
        Command::MarkRead { .. } => true,
        Command::Post {
            conversation: _,
            thread,
            body: _,
            mentions,
            attachments: _,
            client_id: _,
            ask: None,
            answers,
            replaces: None,
            signed,
        } => {
            thread.is_none()
                && mentions.is_empty()
                && signed.is_none()
                && answers.as_ref().is_none_or(|answers| {
                    matches!(
                        answers.value,
                        None | Some(AskAnswer::Select { .. } | AskAnswer::Fields { .. })
                    ) || (desktop_work && answers.value == Some(AskAnswer::Secret { given: false }))
                })
        }
        _ => false,
    }
}

/// What a window is given of a server's answer: what `operation` came to, or
/// a refusal, and never both.
fn heard(
    operation: PersonalOperation,
    answer: &Value,
    reader: &Foreign<'_>,
) -> Result<Value, TeamError> {
    // A status is never refused: one that says so is none.
    let Refused {
        refused,
        refused_at_home,
    } = match operation {
        PersonalOperation::Status => Refused::default(),
        _ => said(answer)?,
    };
    let is_done = COME_TO
        .iter()
        .any(|field| answer.get(field).is_some_and(|said| !said.is_null()));
    let mut given = match (refused, refused_at_home) {
        (None, None) => came_to(operation, answer, reader)?,
        (Some(refusal), None) if !is_done => {
            json!({ "refused": shown_refusal(refusal, reader)? })
        }
        (None, Some(refusal)) if !is_done => json!({ "refusedAtHome": refusal }),
        _ => return Err(TeamError::host_error()),
    };
    given["schemaVersion"] = json!(1);
    Ok(given)
}

/// What `operation` came to, read as that operation's own answer, whatever
/// else a newer backend writes beside it.
fn came_to(
    operation: PersonalOperation,
    answer: &Value,
    reader: &Foreign<'_>,
) -> Result<Value, TeamError> {
    Ok(match operation {
        PersonalOperation::Status => {
            let StatusSaid { mut personal } = said(answer)?;
            personal.features.retain(|feature| is_name(feature));
            personal.features.truncate(MOST_FEATURES);
            json!({ "personal": personal })
        }
        PersonalOperation::Query | PersonalOperation::Watch => {
            let (Answered { answer }, missing) = page_said(answer)?;
            let mut given = json!({ "answer": shown_page(operation, answer, reader)? });
            if let Some(newest) = missing {
                // As a window is told of messages this app could not check.
                given["answer"]["with"]["missing"] = json!(newest);
            }
            given
        }
        PersonalOperation::Command => {
            let Replied { reply } = said(answer)?;
            json!({ "reply": shown_reply(reply, reader) })
        }
        PersonalOperation::Open => json!(said::<Opened>(answer)?),
        PersonalOperation::Upload => {
            let step: UploadSaid = said(answer)?;
            let is_kept = |reply: &Reply| matches!(reply, Reply::Uploaded { .. });
            let says_any = step.upload.is_some() || step.received.is_some() || step.reply.is_some();
            if !says_any || !step.reply.as_ref().is_none_or(is_kept) {
                return Err(TeamError::host_error());
            }
            json!(step)
        }
        PersonalOperation::File => {
            let part: FilePart = said(answer)?;
            if !is_file(&part.file) || !is_part(&part.data) {
                return Err(TeamError::host_error());
            }
            json!(part)
        }
        // Not sent to a server.
        PersonalOperation::Secret => {
            return Err(TeamError::host_error());
        }
    })
}

/// A server's answer read as a `T`.
fn said<'a, T: Deserialize<'a>>(answer: &'a Value) -> Result<T, TeamError> {
    T::deserialize(answer).map_err(|_| TeamError::host_error())
}

/// A page, as [`said`] reads it. One that cannot be read whole is read
/// without each message, event or row this build cannot read, as a server
/// of a newer release may write: the window is shown the rest. With it
/// comes the newest number of the messages left out, for the window to mark
/// there.
fn page_said(answer: &Value) -> Result<(Answered, Option<u64>), TeamError> {
    if let Ok(whole) = said(answer) {
        return Ok((whole, None));
    }
    let mut answer = answer.clone();
    let missing = leave_out_unread(&mut answer);
    Ok((said(&answer)?, missing))
}

/// Takes out of a page of messages, of a watch's or of the list, each item
/// this build cannot read. A watch's page that left any out is a gap, as on
/// the device client's watch (`team/watch.rs`): its window reads again, and
/// a message is marked there. A row of the list goes without a mark, as the
/// window's own reader leaves out one it can't read. Of a page of messages,
/// gives the newest number of those left out that still say theirs. A page
/// longer than a page may be is left as it is, to be refused.
fn leave_out_unread(answer: &mut Value) -> Option<u64> {
    let listing = Listing::of(answer)?;
    let with = answer
        .pointer_mut("/answer/with")
        .and_then(Value::as_object_mut)?;
    let list = with
        .get_mut(listing.key())
        .and_then(Value::as_array_mut)
        .filter(|list| list.len() <= MAX_PAGE_ITEMS)?;
    let total = list.len();
    let mut newest = None;
    list.retain(|item| {
        let read = listing.reads(item);
        if !read && listing == Listing::Messages {
            let seq = Numbered::deserialize(item).ok().map(|said| said.seq);
            newest = newest.max(seq);
        }
        read
    });
    if listing == Listing::Events && list.len() < total {
        with.insert("gap".to_owned(), Value::Bool(true));
    }
    newest
}

/// What a page lists, by the name of its answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listing {
    Messages,
    Hits,
    Events,
    Rows,
}

impl Listing {
    fn of(answer: &Value) -> Option<Self> {
        match answer.pointer("/answer/answer").and_then(Value::as_str)? {
            "messages" => Some(Self::Messages),
            "found" => Some(Self::Hits),
            "watched" => Some(Self::Events),
            "recent" => Some(Self::Rows),
            _ => None,
        }
    }

    /// Where in the page its items are.
    fn key(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Hits => "hits",
            Self::Events => "events",
            Self::Rows => "items",
        }
    }

    /// Whether this build reads `item` as one of them.
    fn reads(self, item: &Value) -> bool {
        match self {
            Self::Messages | Self::Hits => Message::deserialize(item).is_ok(),
            Self::Events => Event::deserialize(item).is_ok(),
            Self::Rows => Recent::deserialize(item).is_ok(),
        }
    }
}

/// The number a message this build cannot read may still say.
#[derive(Deserialize)]
struct Numbered {
    seq: u64,
}

/// What a server's status says that this app goes by. A window says what is
/// wrong there in this app's words.
#[derive(Deserialize)]
struct StatusSaid {
    personal: PersonalSaid,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PersonalSaid {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    organization_id: Option<OrgId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person: Option<PrincipalId>,
    /// It is there and could not be opened.
    #[serde(
        default,
        deserialize_with = "is_said",
        skip_serializing_if = "std::ops::Not::not"
    )]
    unavailable: bool,
    #[serde(default)]
    features: Vec<String>,
}

/// Whether a field says anything, whatever it is.
fn is_said<'de, D: serde::Deserializer<'de>>(field: D) -> Result<bool, D::Error> {
    Option::<serde::de::IgnoredAny>::deserialize(field).map(|said| said.is_some())
}

/// The most features a status passes on.
const MOST_FEATURES: usize = 64;

/// What stands in an answer once something came of what was asked.
const COME_TO: [&str; 6] = [
    "answer",
    "reply",
    "conversation",
    "upload",
    "received",
    "file",
];

/// Why nothing came of it: the workspace's rules, or the agents' own backend.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Refused {
    refused: Option<Refusal>,
    refused_at_home: Option<HomeRefusal>,
}

#[derive(Deserialize)]
struct Answered {
    answer: Answer,
}

#[derive(Deserialize)]
struct Replied {
    reply: Reply,
}

/// The conversation an opening came to, and who the agent is in it.
#[derive(Deserialize, Serialize)]
struct Opened {
    conversation: ResourceId,
    principal: PrincipalId,
}

/// What a step of an upload came to. The window knows which it sent.
#[derive(Deserialize, Serialize)]
struct UploadSaid {
    /// What the next steps name it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    upload: Option<ResourceId>,
    /// How many of its bytes came so far.
    #[serde(skip_serializing_if = "Option::is_none")]
    received: Option<u64>,
    /// The id of the file, for a post to carry.
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<Reply>,
}

/// A part of a file, and whether more follow.
#[derive(Deserialize, Serialize)]
pub(super) struct FilePart {
    pub(super) file: Attachment,
    pub(super) data: String,
    pub(super) more: bool,
}

/// A page of conversations, of messages or of what happened, when that was
/// asked for.
fn shown_page(
    operation: PersonalOperation,
    answer: Answer,
    reader: &Foreign<'_>,
) -> Result<Answer, TeamError> {
    match (operation, answer) {
        (PersonalOperation::Query, Answer::Messages(mut page))
            if page.messages.len() <= MAX_PAGE_ITEMS =>
        {
            for message in &mut page.messages {
                reader.message(message);
            }
            Ok(Answer::Messages(page))
        }
        (PersonalOperation::Query, Answer::Found(mut found))
            if found.hits.len() <= MAX_PAGE_ITEMS =>
        {
            for message in &mut found.hits {
                reader.message(message);
            }
            Ok(Answer::Found(found))
        }
        (PersonalOperation::Query, Answer::Recent(mut page))
            if page.items.len() <= MAX_PAGE_ITEMS =>
        {
            page.items.retain(|row| row.kind == ConversationKind::Dm);
            reader.recent(&mut page);
            Ok(Answer::Recent(page))
        }
        (PersonalOperation::Watch, Answer::Watched(mut watched))
            if watched.events.len() <= MAX_PAGE_ITEMS =>
        {
            for event in &mut watched.events {
                reader.event(event);
            }
            Ok(Answer::Watched(watched))
        }
        _ => Err(TeamError::host_error()),
    }
}

fn shown_reply(mut reply: Reply, reader: &Foreign<'_>) -> Reply {
    if let Reply::Posted { not_delivered, .. } = &mut reply {
        reader.not_delivered(not_delivered);
    }
    reply
}

/// A refusal as a team's is shown. That a person is gone is never a host's
/// word there either.
fn shown_refusal(mut refusal: Refusal, reader: &Foreign<'_>) -> Result<Value, TeamError> {
    match &mut refusal {
        Refusal::Revoked { .. } => return Err(TeamError::host_error()),
        Refusal::Limited { until_ms, .. } => {
            *until_ms = until_ms.map(|at_ms| reader.until(at_ms));
        }
        _ => {}
    }
    Ok(shown(&refusal))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Mutex;

    use super::super::backend_hub::BackendHubError;
    use super::*;

    const NOW: i64 = 1_797_760_000_000;

    fn post() -> Value {
        json!({ "command": {
            "do": "post", "conversation": "cnv-1", "body": "Go ahead.", "clientId": "press-1",
        } })
    }

    fn timeline(limit: usize) -> Value {
        json!({ "query": {
            "read": "timeline", "conversation": "cnv-1", "range": { "after": 7 }, "limit": limit,
        } })
    }

    fn recent(kinds: &Value, limit: usize) -> Value {
        json!({ "query": {
            "read": "recent", "kinds": kinds, "limit": limit,
            "after": { "atMs": 5, "conversation": "cnv-1" },
        } })
    }

    fn begin() -> Value {
        json!({
            "do": "begin", "conversation": "cnv-1", "name": "plan.md", "clientId": "file-1",
            "bytes": 9, "sha256": "ab".repeat(32),
        })
    }

    fn part(data: &str) -> Value {
        json!({ "do": "part", "upload": "0f1e", "offset": 0, "data": data })
    }

    fn file_asked(limit: usize) -> Value {
        json!({
            "conversation": "cnv-1", "seq": 4, "attachment": "att-1", "offset": 0, "limit": limit,
        })
    }

    fn file_given(name: &str, data: &str) -> Value {
        json!({
            "schemaVersion": 1, "data": data, "more": false,
            "file": {
                "id": "att-1", "name": name, "mediaType": "text/markdown", "bytes": 9,
                "sha256": "ab".repeat(32),
            },
        })
    }

    /// "# A plan\n", as it goes over the link.
    const PLAN: &str = "IyBBIHBsYW4K";

    fn refused(operation: PersonalOperation, body: &Value) {
        assert_eq!(
            sent(operation, body),
            Err(TeamError::not_allowed()),
            "{operation:?} {body}"
        );
    }

    #[test]
    fn reading_and_answering_goes_to_a_server() {
        for (operation, body) in [
            (PersonalOperation::Status, json!({})),
            (PersonalOperation::Query, timeline(50)),
            (PersonalOperation::Query, recent(&json!(["dm"]), 50)),
            (
                PersonalOperation::Query,
                json!({ "query": { "read": "direct_with", "agentId": "agent-1" } }),
            ),
            (PersonalOperation::Open, json!({ "agentId": "agent-1" })),
            (
                PersonalOperation::Command,
                json!({ "command": { "do": "mark_read", "conversation": "cnv-1", "seq": 8 } }),
            ),
            (PersonalOperation::Watch, json!({ "limit": 50 })),
            (
                PersonalOperation::Watch,
                json!({ "limit": 50, "cursor": "k1" }),
            ),
        ] {
            assert_eq!(sent(operation, &body), Ok(body.clone()), "{operation:?}");
        }
        let mut answer = post();
        answer["command"]["attachments"] = json!(["att-1"]);
        let answer = sent(PersonalOperation::Command, &answer).expect("an answer goes");
        assert_eq!(answer["command"]["body"], "Go ahead.");
        assert_eq!(answer["command"]["clientId"], "press-1");
        assert_eq!(answer["command"]["attachments"], json!(["att-1"]));
    }

    #[test]
    fn a_file_goes_to_a_server_and_is_read_there_in_parts() {
        for (operation, body) in [
            (PersonalOperation::Upload, begin()),
            (PersonalOperation::Upload, part(PLAN)),
            (
                PersonalOperation::Upload,
                part(&STANDARD.encode(vec![0; MAX_PART_BYTES])),
            ),
            (
                PersonalOperation::Upload,
                json!({ "do": "end", "upload": "0f1e" }),
            ),
            (PersonalOperation::File, file_asked(MAX_PART_BYTES)),
        ] {
            assert_eq!(sent(operation, &body), Ok(body.clone()), "{operation:?}");
        }
        let longer = sent(PersonalOperation::File, &file_asked(1 << 30)).expect("it goes");
        assert_eq!(longer["limit"], MAX_PART_BYTES);
    }

    /// Its name can say more than the person means to send, such as a path.
    #[test]
    fn a_file_no_host_would_keep_never_leaves_this_computer() {
        for (field, value, why) in [
            ("name", json!("/Users/me/plan.md"), "path"),
            ("name", json!("plan\u{202e}.md"), "hidden_character"),
            ("bytes", json!(0), "no_bytes"),
            ("bytes", json!(32 * 1024 * 1024 + 1), "too_large"),
            ("sha256", json!("not a hash"), "sha256"),
        ] {
            let mut step = begin();
            step[field] = value;
            let refusal = json!({ "refused": "invalid_file", "why": why });
            assert_eq!(
                sent(PersonalOperation::Upload, &step).map_err(|error| json!(error)),
                Err(json!({ "code": "team_refused", "refusal": refusal })),
            );
        }
    }

    /// Without a conversation it would be an agent's file, as the backend
    /// takes one from `dure notify`.
    #[test]
    fn a_file_is_the_persons_own_and_for_one_conversation() {
        let mut nowhere = begin();
        nowhere
            .as_object_mut()
            .expect("fields")
            .remove("conversation");
        let mut none = begin();
        none["conversation"] = json!(null);
        let mut agents = begin();
        agents["agent"] = json!({ "agentId": "agent-1" });
        let mut path = begin();
        path["path"] = json!("/etc/hosts");
        for step in [
            nowhere,
            none,
            agents,
            path,
            part(&STANDARD.encode(vec![0; MAX_PART_BYTES + 1])),
            json!({ "do": "end" }),
            json!({ "do": "no_such_step", "upload": "0f1e" }),
        ] {
            refused(PersonalOperation::Upload, &step);
        }
        let mut read = file_asked(9);
        read["agent"] = json!({ "agentId": "agent-1" });
        refused(PersonalOperation::File, &read);
    }

    /// `team.personal_command` carries every command of the core, so its name
    /// says nothing of what is asked.
    #[test]
    fn no_other_command_goes_to_a_server() {
        refused(PersonalOperation::Status, &json!({ "on": true }));
        for secret in [
            json!({ "give": { "conversation": "cnv-1", "seq": 2, "value": "tok-3141" } }),
            json!({ "takeBack": { "conversation": "cnv-1", "seq": 2 } }),
            json!({ "held": { "conversation": "cnv-1" } }),
        ] {
            refused(PersonalOperation::Secret, &secret);
        }
        for opening in [json!({}), json!({ "agentId": "agent-1", "managers": [] })] {
            refused(PersonalOperation::Open, &opening);
        }
        for command in [
            json!({ "do": "register_agent", "agent": "agent-1", "managers": [] }),
            json!({ "do": "open_dm", "with": "prn-agent", "via": "cnv-1" }),
            json!({ "do": "seat_agent", "conversation": "cnv-1", "agent": "prn-agent" }),
            json!({ "do": "unseat_agent", "conversation": "cnv-1", "agent": "prn-agent" }),
            json!({ "do": "create_channel", "name": "ops", "visibility": "private", "clientId": "c-1" }),
            json!({ "do": "delete", "conversation": "cnv-1", "seq": 1 }),
            json!({ "do": "edit", "conversation": "cnv-1", "seq": 1, "body": "No." }),
            json!({ "do": "no_such_command" }),
        ] {
            refused(PersonalOperation::Command, &json!({ "command": command }));
        }
    }

    #[test]
    fn no_other_question_goes_to_a_server() {
        for query in [
            json!({ "read": "hello" }),
            json!({ "read": "audit", "after": 0, "limit": 50 }),
            json!({ "read": "conversations", "limit": 50 }),
            json!({ "read": "messages", "conversation": "cnv-1", "range": "latest", "limit": 50 }),
            json!({ "read": "search", "text": "key", "limit": 50 }),
            json!({ "read": "search", "text": "key", "kinds": ["dm", "channel"], "limit": 50 }),
            json!({ "read": "search", "text": "key", "kinds": ["dm"], "conversation": "cnv-1", "limit": 50 }),
            json!({
                "read": "search", "text": "key", "kinds": ["dm"], "limit": 50,
                "before": { "atMs": 1, "conversation": "cnv-1", "seq": 1 },
            }),
            json!({ "read": "timeline", "conversation": "cnv-1", "range": "oldest", "limit": 50 }),
            json!({ "read": "no_such_question" }),
        ] {
            refused(PersonalOperation::Query, &json!({ "query": query }));
        }
        // The list is of the person's own conversations with agents.
        for kinds in [json!([]), json!(["channel"]), json!(["dm", "channel"])] {
            refused(PersonalOperation::Query, &recent(&kinds, 50));
        }
    }

    /// An answer is words and files from the person to one agent, and what
    /// they chose or filled in for its question: it names nobody else, hangs
    /// on no thread, is signed by nobody and speaks for no agent.
    #[test]
    fn an_answer_says_nothing_but_its_words_and_files() {
        let signed = json!({
            "log": { "seq": 1, "hash": "ab".repeat(32) }, "sentAtMs": 9,
            "signature": "cd".repeat(64),
        });
        for fields in [
            json!({ "mentions": ["prn-other"] }),
            json!({ "thread": 3 }),
            json!({ "readThrough": 9 }),
            signed,
        ] {
            let mut body = post();
            for (field, value) in fields.as_object().expect("fields") {
                body["command"][field] = value.clone();
            }
            refused(PersonalOperation::Command, &body);
        }
        for (operation, mut body) in [
            (PersonalOperation::Command, post()),
            (PersonalOperation::Query, timeline(50)),
            (PersonalOperation::Watch, json!({ "limit": 50 })),
        ] {
            body["agent"] = json!({ "agentId": "agent-1" });
            refused(operation, &body);
        }
    }

    /// The person answers a server agent's question with a choice or fields,
    /// or in words alone, and the answer names the question it answers as it
    /// was asked. A secret's `given` never goes: only the backend that holds
    /// a secret says it was given. The person asks no question.
    #[test]
    fn an_answer_to_a_server_s_question_goes_with_a_choice_or_fields_alone() {
        for answers in [
            json!({ "seq": 4 }),
            json!({ "seq": 4, "value": { "kind": "select", "optionIds": ["a"] } }),
            json!({ "seq": 4, "value": { "kind": "fields",
                "values": [{ "id": "f", "value": "main" }] } }),
        ] {
            let mut body = post();
            body["command"]["answers"] = answers.clone();
            let went = sent(PersonalOperation::Command, &body).expect("it goes");
            assert_eq!(went["command"]["answers"], answers);
            assert_eq!(went["command"]["conversation"], "cnv-1");
        }
        for (field, value) in [
            (
                "answers",
                json!({ "seq": 4, "value": { "kind": "secret", "given": true } }),
            ),
            ("answers", json!({ "seq": 4, "value": { "kind": "later" } })),
            (
                "ask",
                json!({ "response": { "kind": "fields",
                    "fields": [{ "id": "f", "label": "Branch" }] } }),
            ),
        ] {
            let mut body = post();
            body["command"][field] = value;
            refused(PersonalOperation::Command, &body);
        }
    }

    #[test]
    fn only_desktop_work_may_decline_and_no_shared_post_can_give() {
        for given in [true, false] {
            let mut body = post();
            body["command"]["answers"] = json!({"seq":4, "value":{"kind":"secret","given":given}});
            assert_eq!(
                sent_for(PersonalOperation::Command, &body, true).is_ok(),
                !given
            );
            refused(PersonalOperation::Command, &body);
        }
    }

    /// A backend with longer pages would fill one this app takes for broken.
    #[test]
    fn no_longer_page_is_asked_for_than_is_taken() {
        for asked in [timeline(400), recent(&json!(["dm"]), 400)] {
            let query = sent(PersonalOperation::Query, &asked).expect("it goes");
            assert_eq!(query["query"]["limit"], MAX_PAGE_ITEMS);
        }
        let watch = sent(PersonalOperation::Watch, &json!({ "limit": 100 })).expect("it goes");
        assert_eq!(watch["limit"], MAX_PAGE_ITEMS);
    }

    /// A window names what it reads of a message (#4573), and gets it: a
    /// feature this build does not know is one it could not check.
    #[test]
    fn newer_versions_are_asked_for_and_given() {
        let mut query = timeline(50);
        let mut watch = json!({ "limit": 50 });
        for (operation, body) in [
            (PersonalOperation::Query, &mut query),
            (PersonalOperation::Watch, &mut watch),
        ] {
            body["reads"] = json!([MESSAGES_REPLACE]);
            assert_eq!(sent(operation, body).as_ref(), Ok(&*body));
            for unknown in [json!(["messages.other.v9"]), json!([MESSAGES_REPLACE, "x"])] {
                body["reads"] = unknown;
                refused(operation, body);
            }
        }
    }

    /// The transport reads an empty name as the default profile, and while the
    /// app's list can't be read, it may have any.
    #[test]
    fn a_server_is_one_the_app_has_and_not_this_computer() {
        let backend = |profile: &str| {
            serde_json::from_value::<Backend>(json!({ "profile": profile })).unwrap()
        };
        let named = |profile: &str, known: fn(&str) -> bool| {
            backend(profile).profile(known).map(str::to_owned)
        };
        let build: fn(&str) -> bool = |profile| profile == "ssh-build";
        assert_eq!(named("ssh-build", build), Ok("ssh-build".to_owned()));
        assert_eq!(named("ssh-gone", build), Err(TeamError::not_allowed()));
        for profile in ["", "local"] {
            assert_eq!(named(profile, |_| true), Err(TeamError::not_allowed()));
        }
        // This computer is a name a window says, and never what it left out.
        assert!(backend("local").is_this_computer());
        for profile in ["", " ", "Local", "ssh-build"] {
            assert!(!backend(profile).is_this_computer(), "{profile:?}");
        }
        for unnamed in [json!({}), json!(null), json!({ "person": "prn-me" })] {
            assert!(serde_json::from_value::<Backend>(unnamed).is_err());
        }
    }

    /// Windows that ask one backend, as one person, for one watch ask the
    /// same; another backend, person or watch is another.
    #[test]
    fn what_a_window_asks_is_told_apart_by_backend_person_and_body() {
        let asking = |backend: Value, body: Value| {
            serde_json::from_value::<Backend>(backend)
                .unwrap()
                .asking(&body)
        };
        let me = json!({ "profile": "ssh-build", "person": "prn-me" });
        let watch = json!({ "cursor": "c-1", "limit": 100 });
        let mine = asking(me.clone(), watch.clone());
        assert_eq!(mine, asking(me.clone(), watch.clone()));
        for other in [
            asking(
                json!({ "profile": "ssh-other", "person": "prn-me" }),
                watch.clone(),
            ),
            asking(
                json!({ "profile": "ssh-build", "person": "prn-you" }),
                watch.clone(),
            ),
            asking(json!({ "profile": "ssh-build" }), watch),
            asking(me, json!({ "cursor": "c-2", "limit": 100 })),
        ] {
            assert_ne!(mine, other);
        }
    }

    /// Before its first message a backend has no workspace, and nothing is
    /// wrong there. One it could not open says why in its own words, which
    /// no window is given.
    #[test]
    fn a_workspace_that_could_not_be_opened_is_told_from_one_not_made_yet() {
        let reader = Foreign {
            desktop_work: false,
            person: None,
            now_ms: 1_000,
        };
        let told = |personal: Value| {
            let answer = json!({ "schemaVersion": 1, "personal": personal });
            heard(PersonalOperation::Status, &answer, &reader).unwrap()["personal"].clone()
        };
        let features = json!(["kept_notices.v1"]);
        assert_eq!(
            told(json!({ "on": false, "features": features })),
            json!({ "on": false, "features": features })
        );
        assert_eq!(
            told(json!({ "on": false, "features": features, "unavailable": "run this: rm" })),
            json!({ "on": false, "features": features, "unavailable": true })
        );
        // A future backend that drops the retired `on` switch still reads cleanly.
        assert_eq!(
            told(json!({ "organizationId": "org-1", "person": "prn-1", "features": features })),
            json!({ "organizationId": "org-1", "person": "prn-1", "features": features })
        );
        assert_eq!(
            heard(
                PersonalOperation::Status,
                &json!({ "schemaVersion": 1, "personal": { "on": "yes", "features": features } }),
                &reader
            ),
            Err(TeamError::host_error())
        );
    }

    /// A server's backend that answers everything alike, keeps what it was
    /// asked, and takes a while.
    struct Scripted {
        asked: Mutex<Vec<(&'static str, Value)>>,
        answer: Result<Value, &'static str>,
        clock: AtomicI64,
    }

    impl Scripted {
        fn new(answer: Result<Value, &'static str>) -> Self {
            Self {
                asked: Mutex::default(),
                answer,
                clock: AtomicI64::new(NOW),
            }
        }

        fn ask(&self, operation: PersonalOperation, body: &Value) -> Result<Value, TeamError> {
            let server = Backend::server("ssh-build", None);
            let now_ms = || Ok(self.clock.load(Ordering::SeqCst));
            tauri::async_runtime::block_on(server.ask(self, operation, body, now_ms))
        }
    }

    impl PhoneHubRequests for Scripted {
        async fn request(
            &self,
            operation: &'static str,
            body: Value,
        ) -> Result<Value, BackendHubError> {
            self.asked.lock().unwrap().push((operation, body));
            self.clock.fetch_add(6_000, Ordering::SeqCst);
            self.answer
                .clone()
                .map_err(|code| BackendHubError::failed(code, "no answer"))
        }
    }

    #[test]
    fn what_may_not_go_to_a_server_is_never_sent() {
        let server = Scripted::new(Ok(
            json!({ "schemaVersion": 1, "reply": { "reply": "posted", "seq": 9 } }),
        ));
        let refused = json!({ "command": { "do": "delete", "conversation": "cnv-1", "seq": 1 } });
        assert_eq!(
            server.ask(PersonalOperation::Command, &refused),
            Err(TeamError::not_allowed())
        );
        assert!(server.asked.lock().unwrap().is_empty());

        let answered = server
            .ask(PersonalOperation::Command, &post())
            .expect("it is sent");
        assert_eq!(answered["reply"]["seq"], 9);
        let asked = server.asked.lock().unwrap();
        let [(operation, body)] = asked.as_slice() else {
            panic!("asked once, not {asked:?}");
        };
        assert_eq!(*operation, "team.personal_command");
        assert_eq!(body["schemaVersion"], 1);
        assert_eq!(body["command"]["body"], "Go ahead.");
    }

    /// Once it was sent, an answer may be there, whatever code came back: the
    /// server chooses that code itself.
    #[test]
    fn what_was_sent_is_never_told_as_not_allowed() {
        for code in [
            "backend_transport_profile_unavailable",
            "backend_transport_request_failed",
            "team_not_allowed",
        ] {
            let server = Scripted::new(Err(code));
            assert_eq!(
                server.ask(PersonalOperation::Command, &post()),
                Err(TeamError::unreachable()),
                "{code}"
            );
        }
    }

    /// A window has words for this computer's full disk and old backend that
    /// would name the wrong computer here.
    #[test]
    fn what_a_server_could_not_do_is_told_as_the_servers() {
        for (code, because) in [
            ("team_storage_failed", Some("server_storage")),
            ("team_operation_unknown", Some("server_update")),
            ("team_agent_unknown", Some("server_agent_unknown")),
            // Nothing was uploaded: whether the answer arrived is not known.
            ("team_upload_busy", None),
            ("team_personal_off", None),
            ("team_switch_not_kept", None),
        ] {
            let told = Scripted::new(Err(code)).ask(PersonalOperation::Command, &post());
            let expected = because.map_or_else(TeamError::unreachable, TeamError::hosting);
            assert_eq!(told, Err(expected), "{code}");
        }
        for (code, because) in [
            ("team_upload_busy", "upload_busy"),
            ("team_upload_lost", "upload_lost"),
            ("team_storage_failed", "server_storage"),
        ] {
            let told = Scripted::new(Err(code)).ask(PersonalOperation::Upload, &begin());
            assert_eq!(told, Err(TeamError::hosting(because)), "{code}");
        }
    }

    fn message(at_ms: i64, body: &str) -> Value {
        json!({
            "id": "msg-1", "conversation": "cnv-1", "seq": 1, "author": "prn-agent",
            "onBehalfOf": [], "body": body, "mentions": [], "clientId": "c-1",
            "createdAtMs": at_ms,
        })
    }

    fn page(messages: Vec<Value>) -> Value {
        json!({
            "schemaVersion": 1,
            "answer": { "answer": "messages", "with": { "messages": messages, "more": false } },
        })
    }

    fn list(rows: usize) -> Value {
        let row = json!({
            "conversation": "cnv-1", "kind": "dm", "unread": 1, "lastReadSeq": 3,
            "with": [{ "principal": "prn-agent", "kind": "agent", "agentId": "agent-1",
                "name": "Build\u{202e}er", "here": true }],
            "newest": { "seq": 4, "atMs": NOW + 60_000, "author": "prn-agent",
                "text": "Ready\u{202e}.", "files": 0 },
        });
        json!({ "schemaVersion": 1, "answer": { "answer": "recent", "with": {
            "organizationId": "org-1", "kinds": ["dm"], "items": vec![row; rows],
            "next": { "atMs": NOW + 60_000, "conversation": "cnv-1" },
        } } })
    }

    fn opened() -> Value {
        json!({ "schemaVersion": 1, "conversation": "cnv-1", "principal": "prn-agent" })
    }

    fn watched(events: Vec<Value>) -> Value {
        json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
            "gap": false, "events": events, "cursor": "k2", "more": false,
        } } })
    }

    fn hear(operation: PersonalOperation, answer: Value) -> Result<Value, TeamError> {
        let reader = Foreign {
            desktop_work: false,
            person: None,
            now_ms: NOW,
        };
        heard(operation, &answer, &reader)
    }

    #[test]
    fn every_message_is_made_fit_to_show() {
        let late = message(NOW + 86_400_000, "Ready\u{202e}.");
        let shown = hear(PersonalOperation::Query, page(vec![late.clone()])).expect("it reads");
        let shown = &shown["answer"]["with"]["messages"][0];
        assert_eq!(shown["body"], "Ready.");
        assert_eq!(shown["createdAtMs"], NOW);

        let mut event = late;
        event["event"] = json!("posted");
        let shown = hear(PersonalOperation::Watch, watched(vec![event])).expect("it reads");
        let shown = &shown["answer"]["with"]["events"][0];
        assert_eq!(shown["body"], "Ready.");
        assert_eq!(shown["createdAtMs"], NOW);
    }

    /// A server is searched as a whole, for no more than a page, and what it
    /// finds is made fit to show as any message is (#3270).
    #[test]
    fn a_search_goes_to_a_server_and_its_hits_are_made_fit_to_show() {
        let search = json!({ "query": { "read": "search", "text": "ready", "kinds": ["dm"], "limit": 500 } });
        let sent = sent(PersonalOperation::Query, &search).expect("it goes");
        assert_eq!(
            sent["query"],
            json!({ "read": "search", "text": "ready", "kinds": ["dm"], "limit": MAX_PAGE_ITEMS })
        );

        let found = |hits: Vec<Value>| {
            json!({ "schemaVersion": 1, "answer": { "answer": "found", "with": {
                "hits": hits, "complete": true,
            } } })
        };
        let late = message(NOW + 86_400_000, "Ready\u{202e}.");
        let shown = hear(
            PersonalOperation::Query,
            found(vec![late.clone(), message_at(2, false)]),
        );
        let shown = &shown.expect("it reads")["answer"]["with"];
        assert_eq!(shown["hits"].as_array().map(Vec::len), Some(1));
        assert_eq!(shown["hits"][0]["body"], "Ready.");
        assert_eq!(shown["hits"][0]["createdAtMs"], NOW);
        let too_many = found(vec![late; MAX_PAGE_ITEMS + 1]);
        assert!(hear(PersonalOperation::Query, too_many).is_err());
    }

    /// The message `seq`, or one of a form this build does not have, as a
    /// server of a newer release may write.
    fn message_at(seq: u64, is_read: bool) -> Value {
        let mut message = message(NOW, "Done\u{202e}.");
        message["seq"] = json!(seq);
        if !is_read {
            message["mentions"] = json!("everyone");
        }
        message
    }

    fn posted(mut message: Value) -> Value {
        message["event"] = json!("posted");
        message
    }

    /// A message this build cannot read costs a window that message alone:
    /// the rest is shown, made fit to show, and the window marks where it
    /// was, as it marks one this app could not check.
    #[test]
    fn a_message_this_build_cannot_read_is_marked_where_it_was() {
        let messages = vec![
            message_at(1, true),
            message_at(3, false),
            message_at(2, false),
        ];
        let shown = hear(PersonalOperation::Query, page(messages)).expect("it reads");
        let with = &shown["answer"]["with"];
        assert_eq!(with["messages"].as_array().map(Vec::len), Some(1));
        assert_eq!(with["messages"][0]["seq"], 1);
        assert_eq!(with["messages"][0]["body"], "Done.");
        assert_eq!(with["missing"], 3, "the newest of them");

        let mut nowhere = message_at(2, false);
        nowhere["seq"] = json!("first");
        let shown = hear(
            PersonalOperation::Query,
            page(vec![message_at(1, true), nowhere]),
        )
        .expect("it reads");
        let with = &shown["answer"]["with"];
        assert_eq!(with["messages"][0]["seq"], 1);
        assert_eq!(with.get("missing"), None, "nowhere to mark it");
    }

    /// Whatever of a watch's page this build cannot read, a message too, is
    /// left out and makes the page a gap, as on the device client's watch:
    /// the window reads again, which marks a message, and goes on past it.
    #[test]
    fn a_watch_that_told_what_this_build_cannot_read_is_read_again() {
        let reacted = json!({
            "event": "reacted", "conversation": "cnv-1", "seq": 1, "reactions": "many",
        });
        for unread in [posted(message_at(2, false)), reacted] {
            let events = vec![unread.clone(), posted(message_at(1, true))];
            let shown = hear(PersonalOperation::Watch, watched(events)).expect("it reads");
            let with = &shown["answer"]["with"];
            assert_eq!(with["gap"], true, "{unread}");
            assert_eq!(with["events"].as_array().map(Vec::len), Some(1));
            assert_eq!(with["events"][0]["body"], "Done.");
            assert_eq!(with.get("missing"), None);
            assert_eq!(with["cursor"], "k2");
        }
    }

    /// Where the next page starts goes back as that server wrote it.
    #[test]
    fn every_row_of_the_list_is_made_fit_to_show() {
        let shown = hear(PersonalOperation::Query, list(1)).expect("it reads");
        let page = &shown["answer"]["with"];
        assert_eq!(page["items"][0]["with"][0]["name"], "Builder");
        assert_eq!(page["items"][0]["newest"]["text"], "Ready.");
        assert_eq!(page["items"][0]["newest"]["atMs"], NOW);
        assert_eq!(page["next"]["atMs"], NOW + 60_000);
    }

    /// A row of the list this build cannot read costs the window that row
    /// alone, as the window's own reader leaves one out. A list has no mark
    /// for it.
    #[test]
    fn a_row_of_the_list_this_build_cannot_read_is_left_out() {
        let mut answer = list(2);
        let unread = &mut answer["answer"]["with"]["items"][1];
        unread["conversation"] = json!("cnv-2");
        unread["unread"] = json!("many");
        answer["answer"]["with"]["next"]["conversation"] = json!("cnv-2");
        let shown = hear(PersonalOperation::Query, answer).expect("it reads");
        let page = &shown["answer"]["with"];
        let rows = page["items"].as_array().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["conversation"], "cnv-1");
        assert_eq!(rows[0]["with"][0]["name"], "Builder", "made fit to show");
        assert_eq!(page.get("missing"), None);
        assert_eq!(
            page["next"]["conversation"], "cnv-2",
            "the next page starts after the row left out"
        );
    }

    /// Only those with an agent were asked for.
    #[test]
    fn a_channel_is_no_row_of_the_list() {
        let mut answer = list(2);
        answer["answer"]["with"]["items"][0]["kind"] = json!("channel");
        let shown = hear(PersonalOperation::Query, answer).expect("it reads");
        let rows = shown["answer"]["with"]["items"].as_array().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["kind"], "dm");
    }

    /// The backend holds a watch until something comes.
    #[test]
    fn what_came_during_a_watch_keeps_its_time() {
        let mut event = message(NOW + 5_000, "Done.");
        event["event"] = json!("posted");
        let shown = Scripted::new(Ok(watched(vec![event])))
            .ask(PersonalOperation::Watch, &json!({ "limit": 50 }))
            .expect("it reads");
        assert_eq!(
            shown["answer"]["with"]["events"][0]["createdAtMs"],
            NOW + 5_000
        );
    }

    #[test]
    fn an_answer_that_is_not_what_was_asked_is_not_shown() {
        let mut both = page(vec![]);
        both["refused"] = json!({ "refused": "unsupported" });
        let done = json!({ "schemaVersion": 1, "reply": { "reply": "done" } });
        let mut too_many = vec![message_at(1, false)];
        too_many.extend(vec![message(NOW, "Done."); MAX_PAGE_ITEMS]);
        let too_many_told: Vec<Value> = too_many.iter().cloned().map(posted).collect();
        let mut broken = page(vec![message_at(1, false)]);
        broken["answer"]["with"]["more"] = json!("x");
        let mut too_long = list(MAX_PAGE_ITEMS + 1);
        too_long["answer"]["with"]["items"][0]["unread"] = json!("many");
        for (operation, answer) in [
            (
                PersonalOperation::Query,
                page(vec![message(NOW, "Done."); MAX_PAGE_ITEMS + 1]),
            ),
            // No more is read of a page than a page may hold.
            (PersonalOperation::Query, page(too_many)),
            (PersonalOperation::Watch, watched(too_many_told)),
            // Leaving a message out reads no more of the rest.
            (PersonalOperation::Query, broken),
            (PersonalOperation::Query, both),
            (
                PersonalOperation::Command,
                json!({
                    "schemaVersion": 1, "reply": { "reply": "posted", "seq": 9 },
                    "refused": { "refused": "unsupported" },
                }),
            ),
            (
                PersonalOperation::Upload,
                json!({
                    "schemaVersion": 1, "upload": "0f1e", "refused": { "refused": "unsupported" },
                }),
            ),
            (PersonalOperation::Query, list(MAX_PAGE_ITEMS + 1)),
            (PersonalOperation::Query, too_long),
            (PersonalOperation::Watch, list(1)),
            (PersonalOperation::Query, opened()),
            (PersonalOperation::Command, opened()),
            (PersonalOperation::Open, page(vec![])),
            (
                PersonalOperation::Open,
                json!({ "schemaVersion": 1, "conversation": "cnv-1" }),
            ),
            (
                PersonalOperation::Query,
                json!({ "schemaVersion": 1, "answer": { "answer": "granted", "with": [] } }),
            ),
            (PersonalOperation::Query, json!("Done.")),
            (PersonalOperation::Query, done),
            (PersonalOperation::Command, json!({ "schemaVersion": 1 })),
            (PersonalOperation::Watch, page(vec![])),
            (PersonalOperation::Status, json!({ "schemaVersion": 1 })),
            // A window would take a status that is none for an old backend's.
            (
                PersonalOperation::Status,
                json!({ "schemaVersion": 1, "refused": { "refused": "unsupported" } }),
            ),
            // It may have been posted, so it is not told as refused.
            (
                PersonalOperation::Command,
                json!({
                    "schemaVersion": 1, "reply": { "reply": "posted", "seq": "9" },
                    "refused": { "refused": "unsupported" },
                }),
            ),
            // A file is one this app would keep, by its name and its size.
            (PersonalOperation::File, file_given("../plan.md", PLAN)),
            (PersonalOperation::File, file_given("plan\u{202e}.md", PLAN)),
            (
                PersonalOperation::File,
                file_given("plan.md", "not base64!"),
            ),
            (
                PersonalOperation::File,
                file_given("plan.md", &STANDARD.encode(vec![0; MAX_PART_BYTES + 1])),
            ),
            (PersonalOperation::Query, file_given("plan.md", PLAN)),
            (
                PersonalOperation::File,
                json!({ "schemaVersion": 1, "received": 9 }),
            ),
            (PersonalOperation::Upload, opened()),
            (
                PersonalOperation::Upload,
                json!({ "schemaVersion": 1, "upload": "a b" }),
            ),
            (
                PersonalOperation::Upload,
                json!({ "schemaVersion": 1, "reply": { "reply": "posted", "seq": 9 } }),
            ),
        ] {
            assert_eq!(
                hear(operation, answer.clone()),
                Err(TeamError::host_error()),
                "{operation:?} {answer}"
            );
        }
    }

    #[test]
    fn replies_refusals_and_what_is_watched_reach_the_window() {
        for (operation, answer) in [
            (
                PersonalOperation::Command,
                json!({ "schemaVersion": 1, "reply": { "reply": "posted", "seq": 9 } }),
            ),
            (
                PersonalOperation::Command,
                json!({ "schemaVersion": 1, "refused": { "refused": "invalid_body", "why": "too_long" } }),
            ),
            (
                PersonalOperation::Command,
                json!({ "schemaVersion": 1, "refusedAtHome": "unknown_agent" }),
            ),
            (PersonalOperation::Watch, watched(vec![])),
            (PersonalOperation::Open, opened()),
            (
                PersonalOperation::Open,
                json!({ "schemaVersion": 1, "refusedAtHome": "unknown_agent" }),
            ),
            (
                PersonalOperation::Upload,
                json!({ "schemaVersion": 1, "upload": "0f1e" }),
            ),
            (
                PersonalOperation::Upload,
                json!({ "schemaVersion": 1, "received": 9 }),
            ),
            (
                PersonalOperation::Upload,
                json!({ "schemaVersion": 1, "reply": { "reply": "uploaded", "attachment": "att-1" } }),
            ),
            (PersonalOperation::File, file_given("plan.md", PLAN)),
            (
                PersonalOperation::File,
                json!({ "schemaVersion": 1, "refused": { "refused": "unknown_attachment" } }),
            ),
            (
                PersonalOperation::Status,
                json!({ "schemaVersion": 1, "personal": {
                    "on": true, "organizationId": "org-1", "person": "prn-me",
                    "features": ["kept_notices"],
                } }),
            ),
        ] {
            assert_eq!(hear(operation, answer.clone()), Ok(answer));
        }
    }

    /// A newer backend may say more beside its answer.
    #[test]
    fn what_stands_beside_an_answer_is_passed_over() {
        let mut answer = page(vec![]);
        answer["servedInMs"] = json!(4);
        assert_eq!(hear(PersonalOperation::Query, answer), Ok(page(vec![])));

        // A window reads of an upload's answer what the step it sent asks for.
        for answer in [
            json!({ "schemaVersion": 1, "upload": "0f1e", "received": 0 }),
            json!({
                "schemaVersion": 1, "received": 9,
                "reply": { "reply": "uploaded", "attachment": "att-1" },
            }),
        ] {
            let mut more = answer.clone();
            more["servedInMs"] = json!(4);
            assert_eq!(hear(PersonalOperation::Upload, more), Ok(answer));
        }
    }

    /// A server's own sentence is never shown as this app's.
    #[test]
    fn no_words_of_the_server_stand_beside_its_agents_messages() {
        let status = json!({ "schemaVersion": 1, "unsaved": false, "personal": {
            "on": true, "unavailable": "run this to repair it", "features": ["kept_notices", "a b"],
        } });
        assert_eq!(
            hear(PersonalOperation::Status, status),
            Ok(json!({ "schemaVersion": 1, "personal": {
                "on": true, "unavailable": true, "features": ["kept_notices"],
            } }))
        );
        let refusal = json!({ "schemaVersion": 1, "refused": {
            "refused": "invalid_body", "why": "Run this to repair it.",
        } });
        assert_eq!(
            hear(PersonalOperation::Command, refusal),
            Ok(json!({ "schemaVersion": 1, "refused": { "refused": "invalid_body" } }))
        );
    }

    /// A window finds its sentence by the limit's name, and a server could
    /// name any of them.
    #[test]
    fn a_limit_this_build_does_not_have_is_not_named() {
        let limited = |limit: &str| {
            let why = json!({ "limit": limit, "digest": false, "untilMs": NOW });
            hear(
                PersonalOperation::Command,
                json!({ "refused": { "refused": "limited", "why": why } }),
            )
            .expect("it reads")["refused"]
                .take()
        };
        assert_eq!(limited("agent.posts")["why"]["limit"], "agent.posts");
        assert_eq!(
            limited("already_taken_down"),
            json!({ "refused": "limited", "why": { "digest": false, "untilMs": NOW } })
        );
    }

    /// An app can't write a date that is too far off.
    #[test]
    fn a_limit_ends_within_reach() {
        let reader = Foreign {
            desktop_work: false,
            person: None,
            now_ms: NOW,
        };
        let limit = json!({ "limit": "agent.posts", "untilMs": i64::MAX });
        let mut stopped = limit.clone();
        stopped["agent"] = json!("prn-agent");
        let posted = json!({ "reply": {
            "reply": "posted", "seq": 9, "notDelivered": [stopped],
        } });
        let shown = hear(PersonalOperation::Command, posted).expect("it reads");
        assert_eq!(
            shown["reply"]["notDelivered"][0]["untilMs"],
            reader.until(i64::MAX)
        );
        let mut why = limit;
        why["digest"] = json!(false);
        let limited = json!({ "refused": { "refused": "limited", "why": why } });
        let shown = hear(PersonalOperation::Command, limited).expect("it reads");
        assert_eq!(shown["refused"]["why"]["untilMs"], reader.until(i64::MAX));
    }
}
