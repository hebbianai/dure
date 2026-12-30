//! The turns of a conversation that ran outside Chat, such as in a terminal
//! before the agent moved into it: an attach adds them to the timeline from
//! the replay of its `session/load`, which holds the whole conversation.
//!
//! agy and OpenCode repeat each reply and tool call under the ID it had, and
//! tell no time; only OpenCode names its prompts (measured on agy 1.6.4 and OpenCode
//! 1.19.6). So the newest turn that the timeline holds is known by those IDs.
//! A Chat turn after it, which failed or stopped before it had one, is known
//! by its prompt. Rows take the time of the attach.

use std::collections::BTreeMap;

use super::*;
use crate::provider_timeline_journal::HydratedTimeline;
use crate::provider_turn_boundary::TurnBoundary;
use crate::structured_provider_runtime::goal::is_continuation_input;

const TURN_PREFIX: &str = "acp-turn-";

/// Whether `turn` came from a replay. One still running is an import that was
/// cut off, which the next attach goes on with.
pub(super) fn is_replayed(turn: &AgentTurnIdV1) -> bool {
    turn.as_str().starts_with(TURN_PREFIX)
}

/// One prompt of the replay, and the updates of the turn it began.
#[derive(Clone, Default)]
struct Turn<'a> {
    /// Its place among the replay's updates.
    start: usize,
    /// The agent's ID of the prompt, if it names prompts.
    id: Option<&'a str>,
    prompt: String,
    /// The agent's IDs of the turn's messages, the prompt's among them.
    messages: Vec<&'a str>,
    updates: Vec<&'a Value>,
}

impl Turn<'_> {
    /// Whether this only goes on with `earlier`: when a turn outgrows the
    /// model's context, OpenCode compacts the conversation and records the
    /// turn's prompt once more.
    fn repeats(&self, earlier: &Self) -> bool {
        self.id.is_some() && self.prompt == earlier.prompt && !earlier.updates.is_empty()
    }

    /// Where the timeline last names this turn in a row of an older Dure.
    fn older_place(&self, older: &BTreeMap<String, i64>) -> Option<i64> {
        let messages = self.messages.iter();
        messages.filter_map(|id| older.get(*id).copied()).max()
    }
}

/// Where the newest turn of `replay` starts. Two turns with the same prompt
/// count as one: the rows of the first keep their IDs, but for a plan, which
/// then shows again. One that an older Dure stored has none of those IDs, and
/// a turn over ACP is never a part of it. Messages that joined the `running`
/// turn are prompts of their own in the replay, and its parts here.
pub(super) fn newest_turn<'a>(
    session: &str,
    replay: impl Iterator<Item = &'a Value>,
    timeline: &HydratedTimeline,
    running: Option<&TurnContext>,
) -> Option<usize> {
    let turns = turns(session, replay);
    let older = older_places(timeline);
    let mut newest = turns.len().checked_sub(1)?;
    let mut joined: Vec<_> = timeline
        .rows
        .iter()
        .map(|row| &row.item)
        .filter(|item| {
            running.is_some_and(|turn| {
                item.turn_id.as_ref() == Some(&turn.turn_id)
                    && item.client_message_id.as_ref() != Some(&turn.client_message_id)
            })
        })
        .collect();
    while newest > 0
        && let Some(message) = joined
            .iter()
            .position(|item| is_input(item, &turns[newest].prompt))
    {
        joined.swap_remove(message);
        newest -= 1;
    }
    while newest > 0
        && turns[newest].repeats(&turns[newest - 1])
        && turns[newest - 1].older_place(&older).is_none()
    {
        newest -= 1;
    }
    Some(turns[newest].start)
}

/// Whether `update` is a prompt, or a part of one. OpenCode also replays what
/// it told the model itself, for the model alone.
pub(super) fn is_prompt(update: &Value) -> bool {
    let audience = update["content"]["annotations"]["audience"].as_array();
    update["sessionUpdate"] == "user_message_chunk"
        && audience.is_none_or(|audience| audience.iter().any(|reader| reader == "user"))
}

/// OpenCode's messages that a row of Dure 0.3.93 and older names, from before
/// OpenCode's Chat ran over ACP. It goes in 0.5.0.
fn older_opencode_messages(item: &AgentTimelineItemDraftV1) -> impl Iterator<Item = String> {
    let message = item.provider_message_id.as_ref();
    let message = message.and_then(|id| id.as_str().strip_prefix("opencode-"));
    // Rows before Dure 0.2.72 name only the prompt, as Dure's own ID.
    let prompt = item.client_message_id.as_ref().map(|id| {
        let imported = id.as_str().strip_prefix("opencode-user-");
        imported.map_or_else(
            || format!("msg_dure_{}", digest(id.as_str())),
            str::to_owned,
        )
    });
    message.map(str::to_owned).into_iter().chain(prompt)
}

/// Those messages, each with the place of its newest row.
fn older_places(timeline: &HydratedTimeline) -> BTreeMap<String, i64> {
    let mut places = BTreeMap::new();
    for row in &timeline.rows {
        for id in older_opencode_messages(&row.item) {
            let place = places.entry(id).or_insert(row.cursor.sequence);
            *place = row.cursor.sequence.max(*place);
        }
    }
    places
}

/// The turn that Dure 0.3.93 or older left running, where it is `turn`: that
/// OpenCode went on until its replacement closed the turn.
fn replaced_older_turn(turn: &Turn, timeline: &HydratedTimeline) -> Option<TurnContext> {
    let replaced = AgentTurnFailureReasonV1::RuntimeReplaced.as_token();
    let closed = timeline.rows.iter().map(|row| &row.item).find(|item| {
        matches!(&item.body, AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some(detail),
        } if detail == replaced)
            && older_opencode_messages(item).any(|id| turn.messages.contains(&id.as_str()))
    })?;
    Some(TurnContext {
        turn_id: closed.turn_id.clone()?,
        client_message_id: closed.client_message_id.clone()?,
    })
}

/// The rest of that turn, where `turn` is all of it and `context` its own:
/// nobody saw what it did after the update. Its older rows name OpenCode's
/// parts, which ACP doesn't tell, so they are known by what they say. It goes
/// in 0.5.0.
fn rest_of_older_turn(
    session: &str,
    epoch: &AgentTimelineEpochV1,
    turn: Turn,
    context: TurnContext,
    timeline: &HydratedTimeline,
    at: i64,
) -> Result<Vec<AgentTimelineItemDraftV1>, Error> {
    let Some(name) = turn.id else {
        return Ok(Vec::new());
    };
    let mut texts = Vec::new();
    // Each tool the timeline holds, and whether with its end.
    let mut tools = BTreeMap::new();
    for row in &timeline.rows {
        let item = &row.item;
        if item.client_message_id.as_ref() != Some(&context.client_message_id)
            || !item.item_id.as_str().starts_with("opencode-")
        {
            continue;
        }
        if let AgentTimelineItemBodyV1::Tool {
            tool_call_id,
            state,
            ..
        } = &item.body
        {
            *tools.entry(tool_call_id.as_str()).or_insert(false) |=
                *state != AgentTimelineToolStateV1::Running;
        } else {
            texts.push(&item.body);
        }
    }
    let tool = |params: &Value| {
        let id = params["update"]["toolCallId"].as_str()?;
        tools.get(id).copied()
    };
    let mut through = 0;
    for (place, params) in turn.updates.iter().enumerate() {
        let text = text_body(&params["update"]);
        let text = text.and_then(|body| texts.iter().position(|held| **held == body));
        if let Some(text) = text {
            texts.swap_remove(text);
        }
        if text.is_some() || tool(params).is_some() {
            through = place + 1;
        }
    }
    let rest = turn.updates.into_iter().enumerate();
    let rest =
        rest.filter(|(place, params)| tool(params).map_or(*place >= through, |ended| !ended));
    let updates: Vec<_> = rest.map(|(_, params)| params).collect();
    // One that ends with a tool was cut off, not answered.
    let newest = updates.last();
    let answered =
        newest.is_some_and(|params| params["update"]["sessionUpdate"] == "agent_message_chunk");
    let mut open = OpenTurn::new(session, epoch, name.to_owned())?;
    open.context = context;
    let rest = Turn {
        id: answered.then_some(name),
        updates,
        ..Turn::default()
    };
    let mut rows = open.rows(rest, at)?.rows;
    rows.retain(|row| match &row.body {
        AgentTimelineItemBodyV1::Lifecycle { state, .. } => {
            answered && *state == AgentTimelineLifecycleStateV1::TurnCompleted
        }
        AgentTimelineItemBodyV1::Tool {
            tool_call_id,
            state: AgentTimelineToolStateV1::Running,
            ..
        } => !tools.contains_key(tool_call_id.as_str()),
        _ => true,
    });
    Ok(rows)
}

/// The row an older Dure stored of a finished part that `update` repeats.
fn text_body(update: &Value) -> Option<AgentTimelineItemBodyV1> {
    let text = update["content"]["text"].as_str()?.to_owned();
    let body = match update["sessionUpdate"].as_str()? {
        "agent_message_chunk" => AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown: text,
        },
        "agent_thought_chunk" => AgentTimelineItemBodyV1::Reasoning { text },
        _ => return None,
    };
    Some(body.fitted())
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
    let older = older_places(timeline);
    let imported = |number: usize, turn: Turn| {
        // Its place says nothing once a terminal has undone turns.
        let name = turn.id.map_or_else(|| number.to_string(), str::to_owned);
        OpenTurn::new(session, epoch, name)?.rows(turn, at)
    };
    let mut turns = turns(session, replay);
    let newest = turns
        .iter()
        .rposition(|turn| turn.older_place(&older).is_some());
    let replaced = newest.and_then(|newest| {
        let context = replaced_older_turn(&turns[newest], timeline)?;
        Some((newest, context))
    });
    let mut rest = Vec::new();
    if let Some((newest, context)) = replaced {
        // The prompts that OpenCode repeated in that turn, but not one that
        // the person sent again in Chat.
        let mut end = newest + 1;
        while end < turns.len() && turns[end].repeats(&turns[end - 1]) {
            let turn = imported(end, turns[end].clone())?;
            if turn.place_in(&places).is_some() || !turn.is_answered() {
                break;
            }
            end += 1;
        }
        let mut whole = Turn::default();
        let repeats: Vec<_> = turns.drain(newest + 1..end).collect();
        for turn in std::iter::once(&turns[newest]).chain(&repeats) {
            whole.id = whole.id.or(turn.id);
            whole.messages.extend(&turn.messages);
            whole.updates.extend(&turn.updates);
        }
        rest = rest_of_older_turn(session, epoch, whole, context, timeline, at)?;
    }
    let mut missing = Vec::new();
    let mut held_through = 0;
    for (number, turn) in turns.into_iter().enumerate().rev() {
        let older = turn.older_place(&older);
        let turn = imported(number, turn)?;
        if let Some(place) = turn.place_in(&places).or(older) {
            held_through = place;
            break;
        }
        missing.push(turn);
    }
    missing.reverse();
    let held = held_by_prompt(&missing, timeline, held_through);
    let missing = missing.into_iter().skip(held);
    rest.extend(missing.flat_map(|turn| turn.rows));
    Ok(rest)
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
/// before the agent did anything, so they are known by what Dure sent. So are
/// messages that joined the turn of the row at `sequence`, which lie before
/// it. A turn the agent answered is never one of them, whatever its prompt.
fn held_by_prompt(missing: &[ReplayedTurn], timeline: &HydratedTimeline, sequence: i64) -> usize {
    let mut rows: Vec<_> = timeline.rows.iter().collect();
    // The timeline is read page by page, the newest page first.
    rows.sort_by_key(|row| row.cursor.sequence);
    let newest = rows.iter().find(|row| row.cursor.sequence == sequence);
    let newest = newest.and_then(|row| row.item.turn_id.as_ref());
    // The turn's first input began it.
    let joined = |row: &&&AgentTimelineRowV1| {
        row.item.body.is_turn_input() && newest.is_some() && row.item.turn_id.as_ref() == newest
    };
    let joined: Vec<_> = rows
        .iter()
        .filter(joined)
        .skip(1)
        .map(|row| row.cursor.sequence)
        .collect();
    rows.retain(|row| row.cursor.sequence > sequence || joined.contains(&row.cursor.sequence));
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
    for (start, params) in replay.enumerate() {
        if params["sessionId"] != session {
            continue;
        }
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
                start,
                id: message,
                prompt: text.to_owned(),
                messages: message.into_iter().collect(),
                ..Turn::default()
            }),
        }
    }
    // A repeated prompt that got nothing is no turn to show.
    let mut kept: Vec<Turn> = Vec::with_capacity(turns.len());
    for turn in turns {
        let repeats = kept.last().is_some_and(|earlier| turn.repeats(earlier));
        if !(repeats && turn.updates.is_empty()) {
            kept.push(turn);
        }
    }
    kept
}

struct OpenTurn {
    session: String,
    epoch: AgentTimelineEpochV1,
    /// What tells the turn from the replay's others.
    name: String,
    context: TurnContext,
    projection: Projection,
    /// The agent's text whose end the projection has not told yet.
    text: Option<AgentTimelineTextFragmentV1>,
    rows: Vec<AgentTimelineItemDraftV1>,
}

impl OpenTurn {
    fn new(session: &str, epoch: &AgentTimelineEpochV1, name: String) -> Result<Self, Error> {
        let key = format!("{}:{session}:replayed-turn:{name}", epoch.as_str());
        let id = digest(&key);
        Ok(Self {
            session: session.to_owned(),
            epoch: epoch.clone(),
            name,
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
        // agy's tools can outlive their turn, OpenCode's can't.
        if turn.id.is_some() {
            let ended = self.projection.end_tools(&self.context, at)?;
            self.take(ended);
        }
        let (changes, _) = self.projection.end_turn(false, at)?;
        self.take(changes);
        let row = |name: &str, body| {
            let key = format!("replayed-turn:{}:{name}", self.name);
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
