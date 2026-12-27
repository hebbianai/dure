//! The turns of a conversation that ran outside Chat, such as in a terminal
//! before the agent moved into it: an attach adds them to the timeline from
//! the replay of its `session/load`, which holds the whole conversation.
//!
//! agy repeats each reply and tool call under the ID it had, but names no
//! prompt and tells no time (measured on 1.6.4). So a turn is known by those
//! IDs, or by its prompt for one that has none, and its rows take the time of
//! the attach.

use std::collections::BTreeSet;

use super::*;
use crate::provider_timeline_journal::HydratedTimeline;
use crate::provider_turn_boundary::TurnBoundary;

/// One prompt of the replay, and what the agent did for it.
struct Turn {
    prompt: String,
    rows: Vec<AgentTimelineItemDraftV1>,
}

/// The rows of the turns that `replay` has after the newest one `timeline`
/// holds, oldest first: the newest turns within the bound of a history, behind
/// a boundary that says when older ones are left out.
pub(super) fn missing_rows<'a>(
    session: &str,
    replay: impl Iterator<Item = &'a Value>,
    timeline: &HydratedTimeline,
    at: i64,
) -> Result<Vec<AgentTimelineItemDraftV1>, Error> {
    let mut turns = turns(session, replay, at)?;
    let held = held_turns(&turns, &timeline.rows);
    let mut rows = Vec::new();
    let mut kept = turns.len();
    while kept > held
        && (kept == turns.len()
            || rows.len() + turns[kept - 1].rows.len() < MAX_AGENT_HISTORY_ITEMS_V1)
    {
        kept -= 1;
        rows.splice(0..0, std::mem::take(&mut turns[kept].rows));
    }
    if kept > held {
        let body = if timeline.rows.iter().any(|row| row.item.turn_id.is_some()) {
            AgentTimelineItemBodyV1::history_gap(None)
        } else {
            AgentTimelineItemBodyV1::history_window(None)
        };
        let key = format!("history-boundary:{kept}");
        rows.insert(0, item(session, &key, None, body, at)?);
    }
    Ok(rows)
}

/// How many of `turns`, from the oldest, the timeline holds: up to the newest
/// with a row of it, or whose prompt is one Dure sent, in the order it did.
fn held_turns(turns: &[Turn], rows: &[AgentTimelineRowV1]) -> usize {
    let ids: BTreeSet<_> = rows.iter().map(|row| &row.item.item_id).collect();
    let named = turns
        .iter()
        .rposition(|turn| turn.rows.iter().any(|row| ids.contains(&row.item_id)))
        .map_or(0, |newest| newest + 1);
    let prompts = rows.iter().filter_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown,
        }
        | AgentTimelineItemBodyV1::Notice { markdown, .. } => Some(markdown),
        _ => None,
    });
    let mut sent = 0;
    for prompt in prompts {
        if let Some(next) = turns[sent..].iter().position(|turn| turn.prompt == *prompt) {
            sent += next + 1;
        }
    }
    named.max(sent)
}

/// The replay's turns, each with its rows.
fn turns<'a>(
    session: &str,
    replay: impl Iterator<Item = &'a Value>,
    at: i64,
) -> Result<Vec<Turn>, Error> {
    let mut turns = Vec::new();
    let mut open = None;
    for params in replay.filter(|params| params["sessionId"] == session) {
        let update = &params["update"];
        if update["sessionUpdate"] == "user_message_chunk" {
            let text = update["content"]["text"].as_str().unwrap_or_default();
            // A prompt of several parts is several chunks in a row.
            if let Some(turn) = open.as_mut().filter(|turn: &&mut OpenTurn| !turn.answered) {
                turn.prompt.push_str(text);
                continue;
            }
            if let Some(turn) = open.take() {
                turns.push(turn.end(at)?);
            }
            open = Some(OpenTurn::new(session, turns.len(), text)?);
        } else if let Some(turn) = &mut open {
            turn.update(params, at);
        }
    }
    if let Some(turn) = open {
        turns.push(turn.end(at)?);
    }
    Ok(turns)
}

struct OpenTurn {
    session: String,
    number: usize,
    context: TurnContext,
    prompt: String,
    projection: Projection,
    answered: bool,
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
                turn_id: AgentTurnIdV1::new(format!("acp-turn-{id}")).map_err(store_error)?,
                client_message_id: AgentClientMessageIdV1::new(format!("acp-user-{id}"))
                    .map_err(store_error)?,
            },
            prompt: prompt.to_owned(),
            projection: Projection::new(session, &HydratedTimeline::default()),
            answered: false,
            text: None,
            rows: Vec::new(),
        })
    }

    fn update(&mut self, params: &Value, at: i64) {
        self.answered = true;
        // An update with no row to show for it is left out, as a live one is.
        if let Ok(changes) = self
            .projection
            .update(params, Some(&self.context), true, at)
        {
            self.take(changes);
        }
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

    /// The turn with its rows between its start and its end. The end says
    /// nothing of a failure, whose words stay the agent's last message:
    /// recovery would send a turn again that failed just now, as this one's
    /// time says.
    fn end(mut self, at: i64) -> Result<Turn, Error> {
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
                markdown: self.prompt.clone(),
            };
            rows.push(row("prompt", prompt)?);
        }
        let completed = row("ended", TurnBoundary::Completed.body())?;
        rows.append(&mut self.rows);
        rows.push(completed);
        Ok(Turn {
            prompt: self.prompt,
            rows,
        })
    }
}

/// The row that the live text of `text` becomes when it ends.
fn text_row(text: AgentTimelineTextFragmentV1) -> AgentTimelineItemDraftV1 {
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
