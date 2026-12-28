//! The turns of a conversation that ran outside Chat, such as in a terminal
//! before the agent moved into it: an attach adds them to the timeline from
//! the replay of its `session/load`, which holds the whole conversation.
//!
//! agy and OpenCode repeat each reply and tool call under the ID it had, and
//! tell no time; agy names no prompt (measured on agy 1.6.4 and OpenCode
//! 1.19.6). So the newest turn that the timeline holds is known by those IDs.
//! A Chat turn after it, which failed or stopped before it had one, is known
//! by its prompt. Rows take the time of the attach.

use std::collections::BTreeMap;

use super::*;
use crate::agent_goal::is_continuation_input;
use crate::provider_timeline_journal::HydratedTimeline;
use crate::provider_turn_boundary::TurnBoundary;

const TURN_PREFIX: &str = "acp-turn-";

/// Whether `turn` came from a replay. One still running is an import that was
/// cut off, which the next attach goes on with.
pub(super) fn is_replayed(turn: &AgentTurnIdV1) -> bool {
    turn.as_str().starts_with(TURN_PREFIX)
}

/// One prompt of the replay, and the updates of the turn it began.
#[derive(Default)]
struct Turn<'a> {
    prompt: String,
    /// The agent's IDs of the turn's messages, the prompt's among them.
    messages: Vec<&'a str>,
    updates: Vec<&'a Value>,
}

/// Whether `update` is a prompt, or a part of one. OpenCode also replays what
/// it told the model itself, for the model alone.
pub(super) fn is_prompt(update: &Value) -> bool {
    let audience = update["content"]["annotations"]["audience"].as_array();
    update["sessionUpdate"] == "user_message_chunk"
        && audience.is_none_or(|audience| audience.iter().any(|reader| reader == "user"))
}

/// Where `timeline` holds OpenCode's messages whose rows Dure 0.3.93 and older
/// wrote, before OpenCode's Chat ran over ACP. It goes in 0.5.0.
fn older_opencode_messages(timeline: &HydratedTimeline) -> BTreeMap<&str, i64> {
    let rows = timeline.rows.iter();
    rows.filter_map(|row| {
        let message = row.item.provider_message_id.as_ref()?.as_str();
        Some((message.strip_prefix("opencode-")?, row.cursor.sequence))
    })
    .collect()
}

/// The rows of the turns that `replay` has after those `timeline` holds in
/// `epoch`, oldest first. All of them: the agent pages no history, so what is
/// left out here could not be read later.
pub(super) fn missing_rows<'a>(
    session: &str,
    epoch: &AgentTimelineEpochV1,
    replay: impl Iterator<Item = &'a Value>,
    timeline: &HydratedTimeline,
    at: i64,
) -> Result<Vec<AgentTimelineItemDraftV1>, Error> {
    let places: BTreeMap<_, _> = timeline
        .rows
        .iter()
        .map(|row| (&row.item.item_id, row.cursor.sequence))
        .collect();
    let older = older_opencode_messages(timeline);
    let mut missing = Vec::new();
    let mut held_through = 0;
    for (number, turn) in turns(session, replay).into_iter().enumerate().rev() {
        let messages = turn.messages.iter();
        let older = messages.filter_map(|id| older.get(id).copied()).max();
        let turn = OpenTurn::new(session, epoch, number)?.rows(turn, at)?;
        if let Some(place) = turn.place_in(&places).or(older) {
            held_through = place;
            break;
        }
        missing.push(turn);
    }
    missing.reverse();
    let held = held_by_prompt(&missing, timeline, held_through);
    let missing = missing.into_iter().skip(held);
    Ok(missing.flat_map(|turn| turn.rows).collect())
}

/// A replayed turn as the rows an import adds.
struct ReplayedTurn {
    prompt: String,
    rows: Vec<AgentTimelineItemDraftV1>,
    /// The IDs of the same rows where Chat ran the turn.
    live: Vec<AgentTimelineItemIdV1>,
}

impl ReplayedTurn {
    /// Where the timeline holds this turn, if it does. One it holds from an
    /// earlier replay counts only with its end: without it, the import was
    /// cut off and goes on.
    fn place_in(&self, places: &BTreeMap<&AgentTimelineItemIdV1, i64>) -> Option<i64> {
        let (start, end) = (self.rows.first()?, self.rows.last()?);
        if places.contains_key(&start.item_id) {
            return places.get(&end.item_id).copied();
        }
        let live = self.live.iter();
        live.filter_map(|id| places.get(id).copied()).max()
    }

    /// Whether the agent did anything but tell a failure.
    fn is_answered(&self) -> bool {
        self.rows.iter().any(|row| match &row.body {
            AgentTimelineItemBodyV1::Lifecycle { .. } => false,
            AgentTimelineItemBodyV1::Message { role, markdown } => {
                *role == AgentTimelineMessageRoleV1::Assistant && !markdown.starts_with("\n⚠ ")
            }
            _ => true,
        })
    }
}

/// How many of `missing`, from the oldest, are Chat turns the timeline holds
/// after `sequence` without a row that names them: they failed or stopped
/// before the agent did anything, so they are known by what Dure sent. A turn
/// the agent answered is never one of them, whatever its prompt.
fn held_by_prompt(missing: &[ReplayedTurn], timeline: &HydratedTimeline, sequence: i64) -> usize {
    let rows = timeline.rows.iter();
    let mut rows: Vec<_> = rows.filter(|row| row.cursor.sequence > sequence).collect();
    // The timeline is read page by page, the newest page first.
    rows.sort_by_key(|row| row.cursor.sequence);
    let mut held = 0;
    for row in rows {
        // An older Dure left terminal turns out, so others may lie between.
        let mut later = missing[held..].iter();
        held += later
            .position(|turn| !turn.is_answered() && is_input(&row.item, &turn.prompt))
            .map_or(0, |place| place + 1);
    }
    held
}

/// Whether `item` is the input of a Chat turn that sent the agent `prompt`.
fn is_input(item: &AgentTimelineItemDraftV1, prompt: &str) -> bool {
    let is_chat_turn = item.turn_id.as_ref().is_some_and(|turn| !is_replayed(turn));
    is_chat_turn
        && match &item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown,
            }
            | AgentTimelineItemBodyV1::Notice { markdown, .. } => markdown.trim() == prompt.trim(),
            AgentTimelineItemBodyV1::GoalContinuation { .. } => is_continuation_input(prompt),
            _ => false,
        }
}

/// The replay's turns, oldest first. Each prompt is one: agy replays nothing
/// after a prompt that was stopped before a reply, and Dure sends a prompt as
/// one text.
fn turns<'a>(session: &str, replay: impl Iterator<Item = &'a Value>) -> Vec<Turn<'a>> {
    let mut turns: Vec<Turn> = Vec::new();
    for params in replay.filter(|params| params["sessionId"] == session) {
        let update = &params["update"];
        let message = update["messageId"].as_str();
        if !is_prompt(update) {
            if let Some(turn) = turns.last_mut() {
                turn.messages.extend(message);
                turn.updates.push(params);
            }
            continue;
        }
        // A picture beside the text is a chunk of its own, without text.
        let text = update["content"]["text"].as_str().unwrap_or_default();
        match turns.last_mut() {
            Some(turn)
                if turn.updates.is_empty()
                    && (turn.prompt.is_empty()
                        || text.is_empty()
                        || message.is_some_and(|id| turn.messages.contains(&id))) =>
            {
                turn.prompt.push_str(text);
                turn.messages.extend(message);
            }
            _ => turns.push(Turn {
                prompt: text.to_owned(),
                messages: message.into_iter().collect(),
                ..Turn::default()
            }),
        }
    }
    turns
}

struct OpenTurn {
    session: String,
    epoch: AgentTimelineEpochV1,
    number: usize,
    context: TurnContext,
    projection: Projection,
    /// The agent's text whose end the projection has not told yet.
    text: Option<AgentTimelineTextFragmentV1>,
    rows: Vec<AgentTimelineItemDraftV1>,
}

impl OpenTurn {
    fn new(session: &str, epoch: &AgentTimelineEpochV1, number: usize) -> Result<Self, Error> {
        let key = format!("{}:{session}:replayed-turn:{number}", epoch.as_str());
        let id = digest(&key);
        Ok(Self {
            session: session.to_owned(),
            epoch: epoch.clone(),
            number,
            context: TurnContext {
                turn_id: AgentTurnIdV1::new(format!("{TURN_PREFIX}{id}")).map_err(store_error)?,
                client_message_id: AgentClientMessageIdV1::new(format!("acp-user-{id}"))
                    .map_err(store_error)?,
            },
            projection: Projection::new(session, &HydratedTimeline::default()),
            text: None,
            rows: Vec::new(),
        })
    }

    /// Keeps the rows of `changes`: the turn is over, so its text is whole.
    fn take(&mut self, changes: Vec<Change>) {
        for change in changes {
            match change {
                Change::Row(row) => self.rows.push(row),
                Change::Text(AgentTimelineMutationV1::AppendText { fragment }) => {
                    match &mut self.text {
                        Some(text) if text.stream_id == fragment.stream_id => {
                            text.fragment.push_str(&fragment.fragment);
                        }
                        text => *text = Some(fragment),
                    }
                }
                Change::Text(_) => self.rows.extend(self.text.take().map(text_row)),
            }
        }
    }

    /// The turn's rows between its start and its end. The end says nothing of
    /// a failure, whose words stay the agent's last message: recovery would
    /// send a turn again that failed just now, as this one's time says.
    fn rows(mut self, turn: Turn, at: i64) -> Result<ReplayedTurn, Error> {
        for params in &turn.updates {
            // An update with no row to show for it is left out, as a live one is.
            if let Ok(changes) = self
                .projection
                .update(params, Some(&self.context), true, at)
            {
                self.take(changes);
            }
        }
        let (changes, _) = self.projection.end_turn(false, at)?;
        self.take(changes);
        let row = |name: &str, body| {
            let key = format!("replayed-turn:{}:{name}", self.number);
            item(&self.session, &key, Some(&self.context), body, at)
        };
        let mut rows = vec![row("started", TurnBoundary::Started.body())?];
        if !turn.prompt.is_empty() {
            let prompt = AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown: without_nul(&turn.prompt),
            };
            rows.push(row("prompt", prompt)?);
        }
        let completed = row("ended", TurnBoundary::Completed.body())?;
        rows.append(&mut self.rows);
        rows.push(completed);
        // A conversation opened again after another one has a new epoch, and
        // the store takes no ID twice in any.
        let mut live = Vec::with_capacity(rows.len());
        for row in &mut rows {
            let id = digest(&format!("{}:{}", self.epoch.as_str(), row.item_id.as_str()));
            let id =
                AgentTimelineItemIdV1::new(format!("acp-replayed-{id}")).map_err(store_error)?;
            live.push(std::mem::replace(&mut row.item_id, id));
        }
        Ok(ReplayedTurn {
            prompt: turn.prompt,
            rows,
            live,
        })
    }
}

/// No row takes a NUL, and one in an old turn must not keep the Chat from
/// opening.
fn without_nul(text: &str) -> String {
    text.replace('\0', "\u{FFFD}")
}

/// The row that the live text of `text` becomes when it ends.
fn text_row(mut text: AgentTimelineTextFragmentV1) -> AgentTimelineItemDraftV1 {
    text.fragment = without_nul(&text.fragment);
    let body = match text.kind {
        AgentTimelineTextKindV1::Reasoning => AgentTimelineItemBodyV1::Reasoning {
            text: text.fragment,
        },
        // The projection streams no tool input.
        AgentTimelineTextKindV1::Assistant | AgentTimelineTextKindV1::ToolInput => {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: text.fragment,
            }
        }
    };
    AgentTimelineItemDraftV1 {
        item_id: text.item_id,
        turn_id: text.turn_id,
        client_message_id: text.client_message_id,
        provider_message_id: Some(text.provider_message_id),
        body: body.fitted(),
        created_at_ms: text.observed_at_ms,
    }
}
