use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionRequestIdV1, AgentProviderMessageIdV1,
    AgentTimelineItemBodyV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineLiveTextV1, AgentTimelineMessageRoleV1, AgentTimelineRowV1,
    AgentTimelineStreamIdV1, AgentTimelineTextKindV1, AgentTimelineToolStateV1,
    AgentTurnFailureCauseV1, AgentTurnFailureReasonV1, AgentTurnIdV1,
    MAX_AGENT_TIMELINE_TEXT_BYTES_V1,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::edited_files::{EditedFile, edited_files};
use crate::agent_conversation::AgentProviderCommandErrorV1;
use crate::json_rpc_socket_client::JsonRpcSocketIncomingV1;

/// The methods that stream a text item's deltas, each into its own stream.
pub(super) const TEXT_DELTA_METHODS: [&str; 3] = [
    "item/agentMessage/delta",
    "item/reasoning/summaryTextDelta",
    "item/reasoning/textDelta",
];

/// What a history replay left in a running turn's live streams, which the
/// notifications that arrived before the snapshot's reply may repeat: the
/// connection driver replays what it kept while no backend was attached, and
/// Codex's snapshot already holds an answer that finished meanwhile (#2467).
#[derive(Debug, Default)]
pub(super) struct ReplayCover {
    /// Incoming messages with a sequence up to this arrived before the reply.
    incoming_before: u64,
    /// Per live stream, the text the replay appended to it.
    replayed: BTreeMap<String, String>,
}

impl ReplayCover {
    pub(super) fn new(incoming_before: u64) -> Self {
        Self {
            incoming_before,
            replayed: BTreeMap::new(),
        }
    }

    pub(super) fn incoming_before(&self) -> u64 {
        self.incoming_before
    }

    /// Records the text the replay appended to the live stream `stream_id`.
    pub(super) fn replayed(&mut self, stream_id: String, text: String) {
        self.replayed.insert(stream_id, text);
    }

    /// `arrived`, the messages that arrived before the snapshot's reply, in
    /// order, without the deltas that repeat text the replay already holds.
    /// For each replayed stream that is the longest run of its first deltas
    /// whose text ends what the replay appended to it. They all reached
    /// this backend after the one before it let go, so none is in the text
    /// that one stored, only in what the snapshot added. A delta the old
    /// backend took and never stored is missing before them, and one Codex
    /// sent after it took the snapshot follows them, so neither a prefix
    /// match nor arrival order alone tells which deltas the snapshot holds.
    pub(super) fn without_repeats(
        &self,
        arrived: Vec<JsonRpcSocketIncomingV1>,
    ) -> Vec<JsonRpcSocketIncomingV1> {
        let mut runs = BTreeMap::<String, Vec<(usize, &str)>>::new();
        for (index, event) in arrived.iter().enumerate() {
            if let Some((stream_id, delta)) = text_delta(event)
                && self.replayed.contains_key(&stream_id)
            {
                runs.entry(stream_id).or_default().push((index, delta));
            }
        }
        let mut repeats = BTreeSet::new();
        for (stream_id, run) in &runs {
            let text = &self.replayed[stream_id];
            let mut joined = String::new();
            let mut longest = 0;
            for (count, (_, delta)) in run.iter().enumerate() {
                joined.push_str(delta);
                if joined.len() > text.len() {
                    break;
                }
                if text.ends_with(joined.as_str()) {
                    longest = count + 1;
                }
            }
            repeats.extend(run[..longest].iter().map(|(index, _)| *index));
        }
        arrived
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !repeats.contains(index))
            .map(|(_, event)| event)
            .collect()
    }
}

/// The live stream and text of a text delta notification.
fn text_delta(event: &JsonRpcSocketIncomingV1) -> Option<(String, &str)> {
    if event.id.is_some() || !TEXT_DELTA_METHODS.contains(&event.method.as_str()) {
        return None;
    }
    let item_id = event.params.get("itemId")?.as_str()?;
    let delta = event.params.get("delta")?.as_str()?;
    let stream_id = timeline_stream_id(item_id, &event.method).ok()?;
    Some((stream_id.as_str().to_owned(), delta))
}

#[derive(Clone)]
pub(super) struct CodexTurnContext {
    pub(super) turn_id: AgentTurnIdV1,
    pub(super) client_message_id: AgentClientMessageIdV1,
    pub(super) observed_at_ms: i64,
}

pub(super) struct TimelineItemContext {
    pub(super) turn_id: Option<AgentTurnIdV1>,
    pub(super) client_message_id: Option<AgentClientMessageIdV1>,
    pub(super) provider_message_id: Option<AgentProviderMessageIdV1>,
    pub(super) created_at_ms: i64,
}

pub(super) struct CodexTextIdentity<'a> {
    pub(super) item_id: &'a str,
    pub(super) kind: AgentTimelineTextKindV1,
    pub(super) provider_message_id: AgentProviderMessageIdV1,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct AssistantTextPlan {
    pub(super) suffix: String,
    pub(super) finish: bool,
    pub(super) final_text: String,
    /// The snapshot doesn't extend the live text: a reattach in the middle
    /// of the answer stored part of it twice (#2467), or a backend ended
    /// before it stored a part of it (#3664). The live text stays as it was
    /// shown while the answer goes on, and the finished answer is Codex's.
    pub(super) diverges: bool,
    /// The answer finishes as Codex recorded it instead of as it was shown.
    /// One too large for the timeline can't.
    pub(super) replaces: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ProjectedText {
    Live(BTreeMap<String, AgentTimelineLiveTextV1>),
    Completed {
        kind: AgentTimelineTextKindV1,
        /// Byte length and SHA-256 of completed assistant text, kept in place
        /// of the full body so long conversations do not hold finished answers
        /// in RAM. Reasoning snapshots never compare completed text.
        len: usize,
        digest: [u8; 32],
    },
}

impl ProjectedText {
    pub(super) fn completed(kind: AgentTimelineTextKindV1, text: &str) -> Self {
        let (len, digest) = if kind == AgentTimelineTextKindV1::Assistant {
            (text.len(), text_digest(text))
        } else {
            (0, [0; 32])
        };
        Self::Completed { kind, len, digest }
    }
}

/// Compact representation of a projected tool item. Running tools retain their
/// full body for approval inspection and running-input conflict checks;
/// terminal tools keep only a SHA-256 digest of their serialized body so large
/// completed tool inputs/outputs are not held in memory indefinitely.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ProjectedTool {
    Running(Box<AgentTimelineItemBodyV1>),
    Terminal { digest: [u8; 32] },
}

impl ProjectedTool {
    pub(super) fn from_body(body: &AgentTimelineItemBodyV1) -> Self {
        match body {
            AgentTimelineItemBodyV1::Tool {
                state: AgentTimelineToolStateV1::Running,
                ..
            } => Self::Running(Box::new(body.clone())),
            _ => Self::Terminal {
                digest: tool_body_digest(body),
            },
        }
    }
}

pub(super) fn text_digest(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

fn tool_body_digest(body: &AgentTimelineItemBodyV1) -> [u8; 32] {
    let encoded = serde_json::to_vec(body).unwrap_or_default();
    Sha256::digest(encoded).into()
}

#[derive(Default)]
pub(super) struct CodexTimelineProjection {
    /// The latest window for one provider turn. A stream of updates costs one row.
    pub(super) context_usage: Option<(String, u64, u64)>,
    pub(super) compacting: Option<String>,
    pub(super) provider_items: BTreeSet<String>,
    pub(super) client_messages: BTreeSet<String>,
    /// The starts of Dure's that Codex has not answered, or whose answer was
    /// lost. Codex reports no acceptance: it has the message once its history
    /// or an event names it.
    pub(super) unanswered: BTreeSet<AgentClientMessageIdV1>,
    pub(super) text: BTreeMap<String, ProjectedText>,
    /// The answer that a page's running turn ended with. Its own end may
    /// never be told: the backend before this one can have taken that message
    /// without storing it (#3664). [`Self::take_ended_answer`] ends it.
    pub(super) page_end: Option<(AgentProviderMessageIdV1, String)>,
    text_provider_ids_by_turn: BTreeMap<String, Vec<AgentProviderMessageIdV1>>,
    pub(super) tools: BTreeMap<String, ProjectedTool>,
    /// The files of the edits under way, by thread and item: also those of
    /// child agents, which never reach the timeline, and those of an edit too
    /// large for it.
    edits: BTreeMap<(String, String), Vec<EditedFile>>,
    pub(super) turn_by_client_message: BTreeMap<String, AgentTurnIdV1>,
    /// The timeline's turns by the provider turn their lifecycle rows name:
    /// whose turn a provider history means when it doesn't say (#2583). The
    /// first turn named wins, and a Dure turn wins over one under Codex's own
    /// ids, such as the extra row an earlier version wrote for the same
    /// provider turn at a reattach. That extra row was closed with the turn
    /// when the runtime that cut it was replaced.
    turn_by_provider_turn: BTreeMap<String, (AgentClientMessageIdV1, AgentTurnIdV1)>,
    turn_lifecycle: BTreeMap<String, AgentTimelineLifecycleStateV1>,
    /// The provider turn that the newest turn lifecycle row names: the turn
    /// the held history ends with. `None` when that row names none, as rows
    /// stored before a turn's rows kept it.
    newest_provider_turn: Option<AgentProviderMessageIdV1>,
    conversation_title: Option<String>,
}

/// The most edits under way whose files are kept.
const MAX_EDITS: usize = 256;

fn edit_key(thread_id: Option<&Value>, item_id: Option<&Value>) -> Option<(String, String)> {
    Some((thread_id?.as_str()?.into(), item_id?.as_str()?.into()))
}

impl CodexTimelineProjection {
    /// Whether `stream_id` is a live stream that can take more text.
    pub(super) fn holds_live_stream(&self, stream_id: &str) -> bool {
        self.text.values().any(|text| match text {
            ProjectedText::Live(streams) => streams.contains_key(stream_id),
            ProjectedText::Completed { .. } => false,
        })
    }

    /// Takes [`Self::page_end`] once Codex tells of something else, or ends
    /// the turn. More about the answer itself means that its end still comes.
    pub(super) fn take_ended_answer(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Option<(AgentProviderMessageIdV1, String)> {
        if method == "turn/completed" {
            return self.page_end.take();
        }
        let item = params.pointer("/item/id").or_else(|| params.get("itemId"));
        let told = provider_message_id(item?.as_str()?).ok()?;
        self.page_end.take().filter(|(answer, _)| *answer != told)
    }

    /// Keeps the files of an edit that starts, until it ends.
    pub(super) fn observe_edit(&mut self, method: &str, params: &Value) {
        let Some(item) = params
            .get("item")
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("fileChange"))
        else {
            return;
        };
        let Some(key) = edit_key(params.get("threadId"), item.get("id")) else {
            return;
        };
        match method {
            "item/started" => {
                if self.edits.len() >= MAX_EDITS {
                    self.edits.pop_first();
                }
                let files = item.get("changes").map(edited_files).unwrap_or_default();
                self.edits.insert(key, files);
            }
            "item/completed" => {
                self.edits.remove(&key);
            }
            _ => {}
        }
    }

    /// The files of the edit that a file approval is about; none when Codex
    /// did not say. `None` for any other request.
    pub(super) fn approval_files(
        &self,
        thread_id: &str,
        method: &str,
        params: &Value,
    ) -> Option<Vec<EditedFile>> {
        if method != "item/fileChange/requestApproval" {
            return None;
        }
        let kept = edit_key(params.get("threadId"), params.get("itemId"))
            .and_then(|key| self.edits.get(&key).cloned());
        Some(kept.unwrap_or_else(|| {
            // One that started before this backend attached.
            self.file_approval_input(thread_id, method, params)
                .and_then(|input| input.get("changes"))
                .map(edited_files)
                .unwrap_or_default()
        }))
    }

    pub(super) fn file_approval_input(
        &self,
        thread_id: &str,
        method: &str,
        params: &Value,
    ) -> Option<&Value> {
        if method != "item/fileChange/requestApproval"
            || params.get("threadId").and_then(Value::as_str) != Some(thread_id)
        {
            return None;
        }
        let item_id = params.get("itemId")?.as_str()?;
        let provider_id = provider_message_id(item_id).ok()?;
        let ProjectedTool::Running(body) = self.tools.get(provider_id.as_str())? else {
            return None;
        };
        match &**body {
            AgentTimelineItemBodyV1::Tool {
                name,
                state: AgentTimelineToolStateV1::Running,
                input,
                ..
            } if name == "fileChange" => input.as_ref(),
            _ => None,
        }
    }

    /// Adopts a provider-reported conversation title. Returns true when the
    /// title actually changed, i.e. a new evidence row is worth appending.
    /// Empty and cleared titles never regress an already-shown one.
    /// The client message and the timeline turn a provider history turn
    /// reconciles to: the Dure turn that sent its user message, or the turn
    /// named after the provider's own turn ID.
    pub(super) fn history_turn_identity(
        &self,
        turn: &Value,
    ) -> Result<(AgentClientMessageIdV1, AgentTurnIdV1), AgentProviderCommandErrorV1> {
        // Codex 0.128.0 reports a running turn without the clientId of its
        // user message. The turn's own rows name it by its provider turn.
        if reported_client_message_id(turn).is_none()
            && let Some((client_message_id, turn_id)) =
                self.turn_by_provider_turn.get(field_string(turn, "id")?)
        {
            return Ok((client_message_id.clone(), turn_id.clone()));
        }
        let client_message_id = turn_client_message_id(turn)?;
        let turn_id = match self.turn_by_client_message.get(client_message_id.as_str()) {
            Some(turn_id) => turn_id.clone(),
            None => codex_turn_id(field_string(turn, "id")?)?,
        };
        Ok((client_message_id, turn_id))
    }

    /// Whether the timeline holds any turn, which a provider history then
    /// continues rather than seeds.
    pub(super) fn holds_turns(&self) -> bool {
        !self.turn_lifecycle.is_empty()
    }

    /// Whether the timeline already holds this provider history turn.
    pub(super) fn holds_turn(&self, turn: &Value) -> Result<bool, AgentProviderCommandErrorV1> {
        let (_, turn_id) = self.history_turn_identity(turn)?;
        Ok(self.turn_lifecycle.contains_key(turn_id.as_str()))
    }

    /// The lifecycle state the timeline holds for a turn.
    pub(super) fn turn_state(
        &self,
        turn_id: &AgentTurnIdV1,
    ) -> Option<&AgentTimelineLifecycleStateV1> {
        self.turn_lifecycle.get(turn_id.as_str())
    }

    /// Records a turn lifecycle row, newest last, with the provider turn it
    /// names ([`provider_turn_identity`]). Closing a turn also drops any
    /// uncompleted live text fragments belonging to that turn so the in-memory
    /// projection stays aligned with the timeline store.
    pub(super) fn observe_turn_lifecycle(
        &mut self,
        turn_id: &AgentTurnIdV1,
        state: AgentTimelineLifecycleStateV1,
        provider_turn: Option<&AgentProviderMessageIdV1>,
    ) {
        if matches!(
            state,
            AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled
        ) && let Some(providers) = self.text_provider_ids_by_turn.get(turn_id.as_str())
        {
            for provider_message_id in providers {
                if matches!(
                    self.text.get(provider_message_id.as_str()),
                    Some(ProjectedText::Live(_))
                ) {
                    self.text.remove(provider_message_id.as_str());
                }
            }
        }
        self.turn_lifecycle.insert(turn_id.as_str().into(), state);
        self.newest_provider_turn = provider_turn.cloned();
    }

    /// The provider id of the newest turn the timeline holds, where a
    /// continued history's gap starts in the rollout; `None` when its rows
    /// do not name it.
    pub(super) fn newest_provider_turn(&self) -> Option<&str> {
        self.newest_provider_turn
            .as_ref()
            .map(AgentProviderMessageIdV1::as_str)
    }

    pub(super) fn adopt_conversation_title(&mut self, title: &str) -> bool {
        let title = title.trim();
        if title.is_empty() || self.conversation_title.as_deref() == Some(title) {
            return false;
        }
        self.conversation_title = Some(title.to_owned());
        true
    }

    pub(super) fn absorb_row(&mut self, row: &AgentTimelineRowV1) {
        if let AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } = &row.item.body
            && kind == "conversation_title"
            && let Some(title) = value.get("title").and_then(Value::as_str)
        {
            self.conversation_title = Some(title.to_owned());
        }
        if let Some(client_message_id) = &row.item.client_message_id {
            self.client_messages
                .insert(client_message_id.as_str().into());
            if let Some(turn_id) = &row.item.turn_id {
                self.turn_by_client_message
                    .insert(client_message_id.as_str().into(), turn_id.clone());
            }
        }
        if let (Some(turn_id), AgentTimelineItemBodyV1::Lifecycle { state, .. }) =
            (&row.item.turn_id, &row.item.body)
        {
            if let (Some(provider_turn), Some(client_message_id)) =
                (&row.item.provider_message_id, &row.item.client_message_id)
            {
                let named = self
                    .turn_by_provider_turn
                    .entry(provider_turn.as_str().into())
                    .or_insert_with(|| (client_message_id.clone(), turn_id.clone()));
                if is_codex_turn(&named.1) && !is_codex_turn(turn_id) {
                    *named = (client_message_id.clone(), turn_id.clone());
                }
            }
            // A turn's lifecycle row names its provider turn, not a message.
            self.observe_turn_lifecycle(
                turn_id,
                state.clone(),
                row.item.provider_message_id.as_ref(),
            );
            return;
        }
        let Some(provider_message_id) = &row.item.provider_message_id else {
            return;
        };
        let provider_key = provider_message_id.as_str().to_owned();
        self.provider_items.insert(provider_key.clone());
        if matches!(
            &row.item.body,
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                ..
            } | AgentTimelineItemBodyV1::Reasoning { .. }
        ) {
            self.remember_text_provider(row.item.turn_id.as_ref(), provider_message_id);
        }
        match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } => {
                self.text.insert(
                    provider_key,
                    ProjectedText::completed(AgentTimelineTextKindV1::Assistant, markdown),
                );
            }
            AgentTimelineItemBodyV1::Reasoning { .. } => {
                self.text.insert(
                    provider_key,
                    ProjectedText::completed(AgentTimelineTextKindV1::Reasoning, ""),
                );
            }
            body @ AgentTimelineItemBodyV1::Tool { .. } => {
                self.tools
                    .insert(provider_key, ProjectedTool::from_body(body));
            }
            _ => {}
        }
    }

    pub(super) fn absorb_live_text(&mut self, live: &AgentTimelineLiveTextV1) {
        if let Some(client_message_id) = &live.client_message_id {
            self.client_messages
                .insert(client_message_id.as_str().into());
            if let Some(turn_id) = &live.turn_id {
                self.turn_by_client_message
                    .insert(client_message_id.as_str().into(), turn_id.clone());
            }
        }
        let provider_key = live.provider_message_id.as_str().to_owned();
        self.provider_items.insert(provider_key.clone());
        self.remember_text_provider(live.turn_id.as_ref(), &live.provider_message_id);
        match self.text.entry(provider_key) {
            std::collections::btree_map::Entry::Occupied(mut entry) => match entry.get_mut() {
                ProjectedText::Live(streams) => {
                    streams.insert(live.stream_id.as_str().into(), live.clone());
                }
                completed @ ProjectedText::Completed { .. } => {
                    *completed = ProjectedText::Live(BTreeMap::from([(
                        live.stream_id.as_str().into(),
                        live.clone(),
                    )]));
                }
            },
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(ProjectedText::Live(BTreeMap::from([(
                    live.stream_id.as_str().into(),
                    live.clone(),
                )])));
            }
        }
    }

    pub(super) fn remember_text_provider(
        &mut self,
        turn_id: Option<&AgentTurnIdV1>,
        provider_message_id: &AgentProviderMessageIdV1,
    ) {
        let Some(turn_id) = turn_id else {
            return;
        };
        let providers = self
            .text_provider_ids_by_turn
            .entry(turn_id.as_str().into())
            .or_default();
        if !providers.contains(provider_message_id) {
            providers.push(provider_message_id.clone());
        }
    }

    pub(super) fn provider_for_history_text(
        &self,
        turn_id: &AgentTurnIdV1,
        kind: &AgentTimelineTextKindV1,
        ordinal: usize,
        observed: &AgentProviderMessageIdV1,
    ) -> AgentProviderMessageIdV1 {
        // App-server guarantees item identity within one streamed lifecycle. A
        // resumed snapshot can rematerialize the same turn with different item
        // ids, so its ordered turn shape selects the already durable identity.
        if self.text.contains_key(observed.as_str()) {
            return observed.clone();
        }
        self.text_provider_ids_by_turn
            .get(turn_id.as_str())
            .into_iter()
            .flatten()
            .filter(|provider_message_id| {
                self.text
                    .get(provider_message_id.as_str())
                    .is_some_and(|text| text.has_kind(kind))
            })
            .nth(ordinal)
            .cloned()
            .unwrap_or_else(|| observed.clone())
    }
}

impl ProjectedText {
    fn has_kind(&self, expected: &AgentTimelineTextKindV1) -> bool {
        match self {
            Self::Live(streams) => streams.values().any(|stream| &stream.kind == expected),
            Self::Completed { kind, .. } => kind == expected,
        }
    }
}

/// The client message id a turn's user message carries, when Codex says.
fn reported_client_message_id(turn: &Value) -> Option<AgentClientMessageIdV1> {
    turn.get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| item.get("type").and_then(Value::as_str) == Some("userMessage"))
        .and_then(|item| item.get("clientId"))
        .and_then(Value::as_str)
        .and_then(|id| AgentClientMessageIdV1::new(id.to_owned()).ok())
}

pub(super) fn turn_client_message_id(
    turn: &Value,
) -> Result<AgentClientMessageIdV1, AgentProviderCommandErrorV1> {
    if let Some(client_message_id) = reported_client_message_id(turn) {
        return Ok(client_message_id);
    }
    let provider_turn_id = field_string(turn, "id")?;
    AgentClientMessageIdV1::new(format!(
        "codex-message-{}",
        &digest(&json!(provider_turn_id))[..24]
    ))
    .map_err(|_| AgentProviderCommandErrorV1::new("event_invalid", "invalid client message id"))
}

/// Whether a turn has Codex's own ids ([`codex_turn_id`]), not Dure's.
fn is_codex_turn(turn_id: &AgentTurnIdV1) -> bool {
    turn_id.as_str().starts_with("codex-turn-")
}

pub(super) fn codex_turn_id(
    provider_turn_id: &str,
) -> Result<AgentTurnIdV1, AgentProviderCommandErrorV1> {
    AgentTurnIdV1::new(format!(
        "codex-turn-{}",
        &digest(&json!(provider_turn_id))[..24]
    ))
    .map_err(|_| AgentProviderCommandErrorV1::new("event_invalid", "invalid turn id"))
}

/// The provider identity a Codex turn's lifecycle rows keep: the turn's own
/// id in the thread, by which its records are found in the rollout. A turn's
/// timeline id never names it: a turn sent from Chat has Dure's id, and a
/// seeded one a digest of the provider's. `None` for an id a timeline row
/// cannot hold.
pub(super) fn provider_turn_identity(provider_turn_id: &str) -> Option<AgentProviderMessageIdV1> {
    AgentProviderMessageIdV1::new(provider_turn_id).ok()
}

pub(super) fn provider_timestamp_ms(
    value: &Value,
    field: &str,
) -> Result<Option<i64>, AgentProviderCommandErrorV1> {
    let Some(seconds) = value.get(field) else {
        return Ok(None);
    };
    if seconds.is_null() {
        return Ok(None);
    }
    let seconds = seconds.as_i64().ok_or_else(|| {
        AgentProviderCommandErrorV1::new("event_invalid", format!("invalid {field}"))
    })?;
    seconds
        .checked_mul(1_000)
        .map(Some)
        .ok_or_else(|| AgentProviderCommandErrorV1::new("event_invalid", "timestamp overflow"))
}

pub(super) fn terminal_turn_state(turn: &Value) -> Option<AgentTimelineLifecycleStateV1> {
    match turn.get("status").and_then(Value::as_str) {
        Some("completed") => Some(AgentTimelineLifecycleStateV1::TurnCompleted),
        Some("interrupted") => Some(AgentTimelineLifecycleStateV1::TurnCanceled),
        Some("failed") => Some(AgentTimelineLifecycleStateV1::TurnFailed),
        _ => None,
    }
}

/// Classifies the app-server's `TurnError.codexErrorInfo` into the shared
/// turn-failure vocabulary. The enum is the provider's own contract (codex
/// app-server protocol v2), so no text matching is involved. `None` means the
/// error carried no classification at all.
///
/// Every limit of the signed-in account is a usage limit, so a move to
/// another account goes at once (#3246): the plan's usage or quota
/// (`usageLimitExceeded`, which Codex also sends for a plan without the
/// model's usage) and the spend limit set on the account's API key, project,
/// organization or gateway. A session budget is Codex's own limit on the
/// conversation, checked before anything is sent, so another account would
/// stop at it too: it stays a provider error.
pub(super) fn codex_error_reason(error: &Value) -> Option<AgentTurnFailureReasonV1> {
    match error.get("codexErrorInfo")? {
        Value::String(info) => Some(match info.as_str() {
            "usageLimitExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded"
            | "gatewaySpendLimitExceeded" => AgentTurnFailureReasonV1::UsageLimit,
            "rateLimitExceeded" => AgentTurnFailureReasonV1::RateLimit,
            "unauthorized" => AgentTurnFailureReasonV1::AuthenticationFailed,
            "contextWindowExceeded" => AgentTurnFailureReasonV1::ContextWindowExceeded,
            _ => AgentTurnFailureReasonV1::ProviderError,
        }),
        // Transport variants ({httpConnectionFailed: {httpStatusCode}}, ...)
        // only classify through the upstream HTTP status they forward.
        Value::Object(info) => Some(AgentTurnFailureReasonV1::from_http_status(
            info.values()
                .next()
                .and_then(|detail| detail.get("httpStatusCode"))
                .and_then(Value::as_u64),
        )),
        _ => None,
    }
}

fn stream_broke(turn: &Value) -> bool {
    turn.pointer("/error/message")
        .and_then(Value::as_str)
        .is_some_and(|words| words.starts_with("stream disconnected before completion"))
}

/// Why the turn failed, when that fault passes by itself, so that recovery can
/// go on with the turn (#4529): Codex got no answer, or the provider answered
/// with a server error or was overloaded.
pub(crate) fn passing_failure_cause(turn: &Value) -> Option<AgentTurnFailureCauseV1> {
    if turn.get("status").and_then(Value::as_str) != Some("failed") {
        return None;
    }
    let (error, status) = match turn.pointer("/error/codexErrorInfo")? {
        Value::String(info) => match info.as_str() {
            "serverOverloaded" => ("overloaded", None),
            // Codex names an HTTP 500 so, and leaves its status out.
            "internalServerError" => ("server_error", Some(500)),
            // Codex 0.180 classifies a broken stream only while it still
            // tries again. The turn it then gives up on says so in its words.
            "other" if stream_broke(turn) => ("server_error", None),
            _ => return None,
        },
        Value::Object(info) => {
            let (kind, detail) = info.iter().next()?;
            if !matches!(
                kind.as_str(),
                "httpConnectionFailed"
                    | "responseStreamConnectionFailed"
                    | "responseStreamDisconnected"
                    | "responseTooManyFailedAttempts"
            ) {
                return None;
            }
            let status = detail.get("httpStatusCode").and_then(Value::as_u64);
            (
                "server_error",
                status.and_then(|status| status.try_into().ok()),
            )
        }
        _ => return None,
    };
    let cause = AgentTurnFailureCauseV1 {
        error: Some(error.into()),
        status,
        required_runtime_version: None,
    };
    cause.passing().is_some().then_some(cause)
}

/// The reason a failed turn carries as its lifecycle detail; `None` for any
/// other terminal status, so callers cannot attach a reason to a completed
/// or interrupted turn.
pub(crate) fn turn_failure_reason(turn: &Value) -> Option<AgentTurnFailureReasonV1> {
    if turn.get("status").and_then(Value::as_str) != Some("failed") {
        return None;
    }
    Some(
        turn.get("error")
            .and_then(codex_error_reason)
            .unwrap_or(AgentTurnFailureReasonV1::ProviderError),
    )
}

/// When the limit an App Server rate-limit snapshot (`RateLimitSnapshot`)
/// reports full resets, in milliseconds: the latest reset of its full
/// windows, since the limit holds until each has reset. Codex sends the
/// snapshot of the limit that refused a request just before the turn fails.
pub(super) fn full_limit_reset_ms(snapshot: &Value) -> Option<i64> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|window| snapshot.get(window))
        .filter(|window| {
            window
                .get("usedPercent")
                .and_then(Value::as_f64)
                .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| window.get("resetsAt").and_then(Value::as_i64))
        .filter(|seconds| *seconds > 0)
        .filter_map(|seconds| seconds.checked_mul(1_000))
        .max()
}

pub(super) fn text_delta_method(kind: &AgentTimelineTextKindV1) -> &'static str {
    match kind {
        AgentTimelineTextKindV1::Assistant => "item/agentMessage/delta",
        AgentTimelineTextKindV1::Reasoning => "item/reasoning/summaryTextDelta",
        AgentTimelineTextKindV1::ToolInput => "item/toolInput/delta",
    }
}

pub(super) fn should_append_tool_snapshot(
    existing: Option<&ProjectedTool>,
    candidate: &AgentTimelineItemBodyV1,
) -> Result<bool, AgentProviderCommandErrorV1> {
    let AgentTimelineItemBodyV1::Tool {
        state: candidate_state,
        ..
    } = candidate
    else {
        return Err(history_conflict("Codex tool candidate is not a tool"));
    };
    let Some(existing) = existing else {
        return Ok(true);
    };
    match existing {
        ProjectedTool::Terminal { digest } => {
            if *candidate_state == AgentTimelineToolStateV1::Running
                || *digest == tool_body_digest(candidate)
            {
                return Ok(false);
            }
            Err(history_conflict(
                "terminal Codex tool snapshot changed after it was committed",
            ))
        }
        ProjectedTool::Running(existing_body) => {
            let existing_body = &**existing_body;
            let AgentTimelineItemBodyV1::Tool {
                state: existing_state,
                ..
            } = existing_body
            else {
                return Err(history_conflict(
                    "provider item identity changed from a non-tool to a tool",
                ));
            };
            if *existing_state != AgentTimelineToolStateV1::Running {
                if *candidate_state == AgentTimelineToolStateV1::Running
                    || existing_body == candidate
                {
                    return Ok(false);
                }
                return Err(history_conflict(
                    "terminal Codex tool snapshot changed after it was committed",
                ));
            }
            if *candidate_state == AgentTimelineToolStateV1::Running {
                if existing_body == candidate {
                    return Ok(false);
                }
                return Err(history_conflict(
                    "running Codex tool input changed for the same item",
                ));
            }
            Ok(true)
        }
    }
}

pub(super) fn assistant_text_plan(
    live_text: &str,
    snapshot_text: &str,
    terminal: bool,
) -> AssistantTextPlan {
    let (suffix, diverges) = match snapshot_text.strip_prefix(live_text) {
        Some(suffix) => (suffix.to_owned(), false),
        None => (String::new(), !live_text.starts_with(snapshot_text)),
    };
    let replaces = diverges && terminal && snapshot_text.len() <= MAX_AGENT_TIMELINE_TEXT_BYTES_V1;
    let final_text = if suffix.is_empty() && !replaces {
        live_text.to_owned()
    } else {
        snapshot_text.to_owned()
    };
    AssistantTextPlan {
        suffix,
        finish: terminal,
        final_text,
        diverges,
        replaces,
    }
}

pub(super) fn history_conflict(detail: impl Into<String>) -> AgentProviderCommandErrorV1 {
    AgentProviderCommandErrorV1::new("codex_history_conflict", detail)
}

pub(super) fn is_tool_item(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some(
            "commandExecution"
                | "fileChange"
                | "mcpToolCall"
                | "dynamicToolCall"
                | "collabAgentToolCall"
                | "webSearch"
                | "imageView"
                | "imageGeneration"
        )
    )
}

pub(super) fn snapshot_tool_state(
    item: &Value,
    terminal_phase: bool,
) -> Result<AgentTimelineToolStateV1, AgentProviderCommandErrorV1> {
    match item.get("status").and_then(Value::as_str) {
        Some("completed") => Ok(AgentTimelineToolStateV1::Completed),
        Some("declined" | "interrupted" | "canceled") => Ok(AgentTimelineToolStateV1::Canceled),
        Some("failed") => Ok(AgentTimelineToolStateV1::Failed),
        Some("inProgress" | "running") if terminal_phase => Err(history_conflict(
            "terminal Codex turn contains a running tool snapshot",
        )),
        Some("inProgress" | "running") => Ok(AgentTimelineToolStateV1::Running),
        Some(status) => Err(history_conflict(format!(
            "unknown Codex tool status {status}"
        ))),
        None if terminal_phase => Ok(AgentTimelineToolStateV1::Completed),
        None => Ok(AgentTimelineToolStateV1::Running),
    }
}

pub(super) fn completed_text(item: &Value) -> Option<String> {
    match item.get("type").and_then(Value::as_str) {
        Some("agentMessage") => item.get("text").and_then(Value::as_str).map(str::to_owned),
        Some("reasoning") => {
            let values = item
                .get("summary")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .chain(
                    item.get("content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            (!values.is_empty()).then(|| values.join("\n\n"))
        }
        _ => None,
    }
}

pub(super) fn tool_input(item: &Value) -> Value {
    compact_value(
        &json!({
            "command": item.get("command"),
            "cwd": item.get("cwd"),
            "changes": item.get("changes"),
            "arguments": item.get("arguments"),
            "prompt": item.get("prompt"),
            "tool": item.get("tool"),
        }),
        48 * 1024,
    )
}

pub(super) fn tool_output(item: &Value) -> Value {
    compact_value(
        &json!({
            "status": item.get("status"),
            "exitCode": item.get("exitCode"),
            "durationMs": item.get("durationMs"),
            "aggregatedOutput": item.get("aggregatedOutput"),
            "result": item.get("result"),
            "error": item.get("error"),
            "contentItems": item.get("contentItems"),
        }),
        64 * 1024,
    )
}

/// The bytes a provider value encodes to.
pub(super) fn encoded_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |encoded| encoded.len())
}

pub(super) fn compact_value(value: &Value, limit: usize) -> Value {
    match serde_json::to_vec(value) {
        Ok(encoded) if encoded.len() <= limit => value.clone(),
        _ => json!({ "truncated": true }),
    }
}

pub(super) fn field_string<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a str, AgentProviderCommandErrorV1> {
    value.get(field).and_then(Value::as_str).ok_or_else(|| {
        AgentProviderCommandErrorV1::new("event_invalid", format!("missing {field}"))
    })
}

pub(super) fn timeline_item_id(
    key: &str,
    scope: &str,
) -> Result<AgentTimelineItemIdV1, AgentProviderCommandErrorV1> {
    AgentTimelineItemIdV1::new(format!("codex-item-{}", digest(&json!([key, scope]))))
        .map_err(|_| AgentProviderCommandErrorV1::new("event_invalid", "invalid item id"))
}

pub(super) fn timeline_stream_id(
    key: &str,
    scope: &str,
) -> Result<AgentTimelineStreamIdV1, AgentProviderCommandErrorV1> {
    AgentTimelineStreamIdV1::new(format!("codex-stream-{}", digest(&json!([key, scope]))))
        .map_err(|_| AgentProviderCommandErrorV1::new("event_invalid", "invalid stream id"))
}

pub(super) fn provider_message_id(
    value: &str,
) -> Result<AgentProviderMessageIdV1, AgentProviderCommandErrorV1> {
    AgentProviderMessageIdV1::new(format!("codex-message-{}", digest(&json!(value))))
        .map_err(|_| AgentProviderCommandErrorV1::new("event_invalid", "invalid message id"))
}

pub(super) fn interaction_request_id(
    connection_generation: &str,
    method: &str,
    id: &Value,
) -> Result<AgentInteractionRequestIdV1, AgentProviderCommandErrorV1> {
    AgentInteractionRequestIdV1::new(format!(
        "codex-request-{}",
        digest(&json!([connection_generation, method, id]))
    ))
    .map_err(|_| AgentProviderCommandErrorV1::new("event_invalid", "invalid request id"))
}

pub(super) fn provider_request_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

pub(super) fn source_fingerprint(method: &str, source: &Value) -> String {
    format!("sha256:{}", digest(&json!([method, source])))
}

fn digest(value: &Value) -> String {
    let source = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(source))
}

#[cfg(test)]
mod turn_failure_reason_tests {
    use super::*;

    fn failed(error: Value) -> Value {
        json!({ "id": "turn-1", "status": "failed", "items": [], "error": error })
    }

    /// Each `CodexErrorInfo` variant of codex app-server protocol v2
    /// (`app-server-protocol/src/protocol/v2/shared.rs`) that a limit of the
    /// account sends, and the ones that look like a limit but are not the
    /// account's.
    #[test]
    fn maps_the_app_server_error_enum_onto_the_shared_vocabulary() {
        for (info, expected) in [
            ("usageLimitExceeded", AgentTurnFailureReasonV1::UsageLimit),
            (
                "apiKeySpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            (
                "projectSpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            (
                "organizationSpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            (
                "gatewaySpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            ("rateLimitExceeded", AgentTurnFailureReasonV1::RateLimit),
            (
                "sessionBudgetExceeded",
                AgentTurnFailureReasonV1::ProviderError,
            ),
            ("serverOverloaded", AgentTurnFailureReasonV1::ProviderError),
            (
                "unauthorized",
                AgentTurnFailureReasonV1::AuthenticationFailed,
            ),
            (
                "contextWindowExceeded",
                AgentTurnFailureReasonV1::ContextWindowExceeded,
            ),
            (
                "internalServerError",
                AgentTurnFailureReasonV1::ProviderError,
            ),
            ("someFutureVariant", AgentTurnFailureReasonV1::ProviderError),
        ] {
            let turn = failed(json!({ "message": "m", "codexErrorInfo": info }));
            assert_eq!(turn_failure_reason(&turn), Some(expected), "{info}");
        }
    }

    #[test]
    fn transport_variants_classify_only_through_their_http_status() {
        let unauthorized = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseStreamConnectionFailed": { "httpStatusCode": 401 } }
        }));
        assert_eq!(
            turn_failure_reason(&unauthorized),
            Some(AgentTurnFailureReasonV1::AuthenticationFailed)
        );
        // A refusal is not a sign-out: signing in again cannot fix it.
        let forbidden = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseStreamConnectionFailed": { "httpStatusCode": 403 } }
        }));
        assert_eq!(
            turn_failure_reason(&forbidden),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
        let throttled = failed(json!({
            "message": "m",
            "codexErrorInfo": { "httpConnectionFailed": { "httpStatusCode": 429 } }
        }));
        assert_eq!(
            turn_failure_reason(&throttled),
            Some(AgentTurnFailureReasonV1::RateLimit)
        );
        let out_of_credits = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseTooManyFailedAttempts": { "httpStatusCode": 402 } }
        }));
        assert_eq!(
            turn_failure_reason(&out_of_credits),
            Some(AgentTurnFailureReasonV1::UsageLimit)
        );
        let dropped = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseStreamDisconnected": { "httpStatusCode": null } }
        }));
        assert_eq!(
            turn_failure_reason(&dropped),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
    }

    #[test]
    fn a_failed_turn_without_classification_is_a_provider_error() {
        assert_eq!(
            turn_failure_reason(&failed(json!({ "message": "boom" }))),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
        assert_eq!(
            turn_failure_reason(&json!({ "id": "turn-1", "status": "failed" })),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
        assert_eq!(codex_error_reason(&json!({ "message": "boom" })), None);
    }

    #[test]
    fn only_a_fault_that_passes_keeps_its_cause() {
        use dure_app::AgentPassingFaultCauseV1::{ConnectionLost, Overloaded, ServerError};
        let http = |kind: &str, status: Value| json!({ kind: { "httpStatusCode": status } });
        for (info, expected) in [
            (
                http("responseStreamDisconnected", Value::Null),
                Some(ConnectionLost),
            ),
            (
                http("httpConnectionFailed", Value::Null),
                Some(ConnectionLost),
            ),
            (
                http("responseTooManyFailedAttempts", json!(503)),
                Some(ServerError),
            ),
            (json!("serverOverloaded"), Some(Overloaded)),
            (json!("internalServerError"), Some(ServerError)),
            (http("httpConnectionFailed", json!(403)), None),
            (http("someFutureVariant", Value::Null), None),
            (json!("badRequest"), None),
            (json!("usageLimitExceeded"), None),
        ] {
            let cause =
                passing_failure_cause(&failed(json!({ "message": "m", "codexErrorInfo": info })));
            assert_eq!(cause.and_then(|cause| cause.passing()), expected, "{info}");
        }
        assert_eq!(
            passing_failure_cause(&failed(json!({ "message": "m" }))),
            None
        );
        // As Codex 0.180 ends a turn whose stream broke, and one the provider
        // refused.
        for (message, expected) in [
            (
                "stream disconnected before completion: Transport error: network error: error \
                 decoding response body",
                Some(ConnectionLost),
            ),
            ("{\"error\":{\"message\":\"bad\"}}", None),
        ] {
            let cause = passing_failure_cause(&failed(
                json!({ "message": message, "codexErrorInfo": "other" }),
            ));
            assert_eq!(
                cause.and_then(|cause| cause.passing()),
                expected,
                "{message}"
            );
        }
    }

    #[test]
    fn a_snapshot_names_the_latest_reset_of_its_full_windows() {
        let window =
            |used: Value, resets_at: Value| json!({ "usedPercent": used, "resetsAt": resets_at });
        let snapshot = |primary: Value, secondary: Value| json!({ "limitId": "codex", "primary": primary, "secondary": secondary });
        for (limits, expected) in [
            // The five-hour window refused; the weekly one still has room.
            (
                snapshot(
                    window(json!(100), json!(1_800)),
                    window(json!(40), json!(9_000)),
                ),
                Some(1_800_000),
            ),
            // Both full: the limit holds until the later one resets.
            (
                snapshot(
                    window(json!(100), json!(1_800)),
                    window(json!(100.0), json!(9_000)),
                ),
                Some(9_000_000),
            ),
            (
                snapshot(
                    window(json!(99), json!(1_800)),
                    window(json!(40), json!(9_000)),
                ),
                None,
            ),
            (snapshot(window(json!(100), Value::Null), Value::Null), None),
            (snapshot(window(json!(100), json!(0)), Value::Null), None),
            (
                json!({ "limitId": "codex", "primary": null, "secondary": null }),
                None,
            ),
        ] {
            assert_eq!(full_limit_reset_ms(&limits), expected, "{limits}");
        }
    }

    #[test]
    fn only_a_failed_status_carries_a_reason() {
        for status in ["completed", "interrupted", "inProgress"] {
            let turn = json!({
                "id": "turn-1",
                "status": status,
                "error": { "message": "m", "codexErrorInfo": "usageLimitExceeded" }
            });
            assert_eq!(turn_failure_reason(&turn), None, "{status}");
        }
    }

    #[test]
    fn terminal_turn_lifecycle_drops_abandoned_live_text_but_keeps_completed_entries() {
        let mut projection = CodexTimelineProjection::default();
        let turn_id = AgentTurnIdV1::new("turn-1").unwrap();
        let live_provider = AgentProviderMessageIdV1::new("codex-message-live").unwrap();
        let completed_provider = AgentProviderMessageIdV1::new("codex-message-done").unwrap();
        projection.absorb_live_text(&AgentTimelineLiveTextV1 {
            stream_id: AgentTimelineStreamIdV1::new("stream-live").unwrap(),
            item_id: AgentTimelineItemIdV1::new("item-live").unwrap(),
            kind: AgentTimelineTextKindV1::Assistant,
            text: "partial draft".into(),
            turn_id: Some(turn_id.clone()),
            client_message_id: None,
            provider_message_id: live_provider.clone(),
            updated_at_ms: 100,
        });
        projection.remember_text_provider(Some(&turn_id), &completed_provider);
        projection.text.insert(
            completed_provider.as_str().into(),
            ProjectedText::completed(AgentTimelineTextKindV1::Assistant, "final answer"),
        );

        projection.observe_turn_lifecycle(
            &turn_id,
            AgentTimelineLifecycleStateV1::TurnCompleted,
            None,
        );
        assert!(!projection.text.contains_key(live_provider.as_str()));
        assert!(matches!(
            projection.text.get(completed_provider.as_str()),
            Some(ProjectedText::Completed { .. })
        ));
    }

    #[test]
    fn terminal_tool_projection_uses_digest_and_detects_conflicts() {
        let running = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Running,
            input: Some(json!({ "command": "echo hi" })),
            output: None,
        };
        let completed = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Completed,
            input: Some(json!({ "command": "echo hi" })),
            output: Some(json!({ "aggregatedOutput": "hi\n" })),
        };
        let mutated = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Completed,
            input: Some(json!({ "command": "echo hi" })),
            output: Some(json!({ "aggregatedOutput": "different\n" })),
        };
        let running_entry = ProjectedTool::from_body(&running);
        assert!(matches!(running_entry, ProjectedTool::Running(_)));
        assert!(should_append_tool_snapshot(Some(&running_entry), &completed).unwrap());

        let terminal_entry = ProjectedTool::from_body(&completed);
        assert!(matches!(terminal_entry, ProjectedTool::Terminal { .. }));
        assert!(!should_append_tool_snapshot(Some(&terminal_entry), &running).unwrap());
        assert!(!should_append_tool_snapshot(Some(&terminal_entry), &completed).unwrap());
        assert!(should_append_tool_snapshot(Some(&terminal_entry), &mutated).is_err());
    }
}
