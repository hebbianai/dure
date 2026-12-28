//! The turns of a conversation that ran outside Chat, such as in a terminal
//! before the agent moved into it: an attach adds them to the timeline from
//! the replay of its `session/load`, which holds the whole conversation.
//!
//! agy repeats each reply and tool call under the ID it had, but names no
//! prompt and tells no time (measured on 1.6.4). So the newest turn that the
//! timeline holds is known by those IDs. A Chat turn after it, which failed or
//! stopped before it had one, is known by its prompt. Rows take the time of
//! the attach.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::agent_goal::continuation_input;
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
    updates: Vec<&'a Value>,
}

/// The rows of the turns that `replay` has after those `timeline` holds,
/// oldest first. All of them: the agent pages no history, so what is left out
/// here could not be read later.
pub(super) fn missing_rows<'a>(
    session: &str,
    agent: &AgentIdV1,
    replay: impl Iterator<Item = &'a Value>,
    timeline: &HydratedTimeline,
    at: i64,
) -> Result<Vec<AgentTimelineItemDraftV1>, Error> {
    let places: BTreeMap<_, _> = timeline
        .rows
        .iter()
        .map(|row| (&row.item.item_id, row.cursor.sequence))
        .collect();
    let mut missing = Vec::new();
    let mut held_through = 0;
    for (number, turn) in turns(session, replay).into_iter().enumerate().rev() {
        let rows = OpenTurn::new(session, number, &turn.prompt)?.rows(&turn.updates, at)?;
        if let Some(place) = place_of(&rows, &places) {
            held_through = place;
            break;
        }
        missing.push((turn.prompt, rows));
    }
    let mut missing = missing.into_iter().rev().peekable();
    for sent in sent_after(agent, timeline, held_through) {
        missing.next_if(|(prompt, _)| prompt.trim() == sent.trim());
    }
    Ok(missing.flat_map(|(_, rows)| rows).collect())
}

/// Where the timeline holds the turn of `rows`, if it does. One it holds from
/// an earlier replay counts only with its end: without it, the import was cut
/// off and goes on.
fn place_of(
    rows: &[AgentTimelineItemDraftV1],
    places: &BTreeMap<&AgentTimelineItemIdV1, i64>,
) -> Option<i64> {
    let place = |row: &AgentTimelineItemDraftV1| places.get(&row.item_id).copied();
    let (start, end) = (rows.first()?, rows.last()?);
    if place(start).is_some() {
        return place(end);
    }
    rows.iter().filter_map(place).max()
}

/// What Dure sent the agent after `sequence`, oldest first. A prompt that
/// never reached the agent is in no replay, so it is left out.
fn sent_after(agent: &AgentIdV1, timeline: &HydratedTimeline, sequence: i64) -> Vec<String> {
    let rows = timeline.rows.iter();
    let mut rows: Vec<_> = rows.filter(|row| row.cursor.sequence > sequence).collect();
    // The timeline is read page by page, the newest page first.
    rows.sort_by_key(|row| row.cursor.sequence);
    let lost: BTreeSet<_> = rows
        .iter()
        .filter(|row| {
            matches!(&row.item.body, AgentTimelineItemBodyV1::Error { message, .. } if message == LOST_WORDS)
        })
        .filter_map(|row| row.item.turn_id.as_ref())
        .collect();
    rows.iter()
        .filter(|row| {
            let turn = row.item.turn_id.as_ref();
            turn.is_some_and(|turn| !is_replayed(turn) && !lost.contains(turn))
        })
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown,
            }
            | AgentTimelineItemBodyV1::Notice { markdown, .. } => Some(markdown.clone()),
            AgentTimelineItemBodyV1::GoalContinuation {
                objective,
                goal_revision,
            } => Some(continuation_input(agent, *goal_revision, objective)),
            _ => None,
        })
        .collect()
}

/// The replay's turns, oldest first. Each prompt is one: agy replays nothing
/// after a prompt that was stopped before a reply, and Dure sends a prompt as
/// one text.
fn turns<'a>(session: &str, replay: impl Iterator<Item = &'a Value>) -> Vec<Turn<'a>> {
    let mut turns: Vec<Turn> = Vec::new();
    for params in replay.filter(|params| params["sessionId"] == session) {
        let update = &params["update"];
        if update["sessionUpdate"] != "user_message_chunk" {
            if let Some(turn) = turns.last_mut() {
                turn.updates.push(params);
            }
            continue;
        }
        // A picture beside the text is a chunk of its own, without text.
        let text = update["content"]["text"].as_str().unwrap_or_default();
        match turns.last_mut() {
            Some(turn)
                if turn.updates.is_empty() && (turn.prompt.is_empty() || text.is_empty()) =>
            {
                turn.prompt.push_str(text);
            }
            _ => turns.push(Turn {
                prompt: text.to_owned(),
                ..Turn::default()
            }),
        }
    }
    turns
}

struct OpenTurn {
    session: String,
    number: usize,
    context: TurnContext,
    prompt: String,
    projection: Projection,
    /// The agent's text whose end the projection has not told yet.
    text: Option<AgentTimelineTextFragmentV1>,
    rows: Vec<AgentTimelineItemDraftV1>,
}

impl OpenTurn {
    fn new(session: &str, number: usize, prompt: &str) -> Result<Self, Error> {
        let id = digest(&format!("{session}:replayed-turn:{number}"));
        Ok(Self {
            session: session.to_owned(),
            number,
            context: TurnContext {
                turn_id: AgentTurnIdV1::new(format!("{TURN_PREFIX}{id}")).map_err(store_error)?,
                client_message_id: AgentClientMessageIdV1::new(format!("acp-user-{id}"))
                    .map_err(store_error)?,
            },
            prompt: prompt.to_owned(),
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

    /// The turn's rows between its start and its end. The end says
    /// nothing of a failure, whose words stay the agent's last message:
    /// recovery would send a turn again that failed just now, as this one's
    /// time says.
    fn rows(mut self, updates: &[&Value], at: i64) -> Result<Vec<AgentTimelineItemDraftV1>, Error> {
        for params in updates {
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
        if !self.prompt.is_empty() {
            let prompt = AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown: without_nul(&self.prompt),
            };
            rows.push(row("prompt", prompt)?);
        }
        let completed = row("ended", TurnBoundary::Completed.body())?;
        rows.append(&mut self.rows);
        rows.push(completed);
        Ok(rows)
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
