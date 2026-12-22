//! What an ACP agent's updates, turn ends and requests are on the timeline,
//! apart from the connection that carries them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use dure_app::*;
use serde_json::{Map, Value, json};

use crate::agent_conversation::AgentProviderCommandErrorV1 as Error;
use crate::json_rpc_socket_client::JsonRpcSocketClientError;
use crate::provider_timeline_journal::{HydratedTimeline, digest, protocol_error, store_error};
use crate::provider_turn_boundary::TurnBoundary;

/// ACP's sign-in error code, which other refusals share, the driver's too.
const AUTH_REQUIRED: &str = "request_failed_-32000";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TurnContext {
    pub(super) turn_id: AgentTurnIdV1,
    pub(super) client_message_id: AgentClientMessageIdV1,
}

/// A change to the timeline, in the order the agent made it.
pub(super) enum Change {
    /// A row with a stable ID, which an earlier read may have stored.
    Row(AgentTimelineItemDraftV1),
    Text(AgentTimelineMutationV1),
}

/// The row `key` of `session`, which names it among the conversation's rows.
pub(super) fn item(
    session: &str,
    key: &str,
    context: Option<&TurnContext>,
    body: AgentTimelineItemBodyV1,
    at: i64,
) -> Result<AgentTimelineItemDraftV1, Error> {
    let item = AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(format!("acp-{}", digest(&format!("{session}:{key}"))))
            .map_err(store_error)?,
        turn_id: context.map(|turn| turn.turn_id.clone()),
        client_message_id: context.map(|turn| turn.client_message_id.clone()),
        provider_message_id: None,
        // One oversized part must not fail its whole row.
        body: body.fitted(),
        created_at_ms: at,
    };
    item.validate().map_err(store_error)?;
    Ok(item)
}

/// The text the agent is writing now. One stream is open at a time: the
/// agent's next message, a change between its reply and its thinking, a tool
/// or a plan ends it, so its row keeps its place among theirs.
struct Stream {
    message: String,
    fragment: AgentTimelineTextFragmentV1,
    /// The timeline holds its row: a reattach's replay repeats it.
    held: bool,
    /// The bytes of a replayed stream the store holds as live text.
    cover: usize,
}

/// The agent's updates, as a sequence of timeline changes.
pub(super) struct Projection {
    session: String,
    open: Option<Stream>,
    /// How many streams each message has had. A message the agent resumes
    /// after a tool goes on in a new row, numbered the same way when a
    /// reattach reads its turn again.
    segments: BTreeMap<String, u32>,
    held: BTreeSet<AgentProviderMessageIdV1>,
    live: BTreeMap<AgentTimelineStreamIdV1, AgentTimelineLiveTextV1>,
    /// Each tool call's fields so far, until it ends.
    tools: BTreeMap<String, Map<String, Value>>,
    /// The newest context window reading projected into the timeline.
    context_usage: Option<(u64, u64)>,
}

impl Projection {
    pub(super) fn new(session: &str, timeline: &HydratedTimeline) -> Self {
        let mut context_usage = None;
        for row in &timeline.rows {
            if let AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } = &row.item.body {
                if kind == "context_usage"
                    && let (Some(used), Some(capacity)) = (
                        value.get("usedTokens").and_then(Value::as_u64),
                        value
                            .get("capacityTokens")
                            .and_then(Value::as_u64)
                            .filter(|&capacity| capacity > 0),
                    )
                {
                    context_usage = Some((used, capacity));
                } else if kind == AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1 {
                    context_usage = None;
                }
            }
        }
        Self {
            session: session.to_owned(),
            open: None,
            segments: BTreeMap::new(),
            held: timeline
                .rows
                .iter()
                .filter_map(|row| row.item.provider_message_id.clone())
                .collect(),
            live: timeline
                .live_text
                .iter()
                .map(|text| (text.stream_id.clone(), text.clone()))
                .collect(),
            tools: BTreeMap::new(),
            context_usage,
        }
    }

    /// The changes one `session/update` makes, in `context`'s turn if any;
    /// `replayed` while a `session/load` repeats the conversation. An update
    /// of another session, or of a kind the timeline doesn't show, makes none.
    pub(super) fn update(
        &mut self,
        params: &Value,
        context: Option<&TurnContext>,
        replayed: bool,
        at: i64,
    ) -> Result<Vec<Change>, Error> {
        if params.get("sessionId").and_then(Value::as_str) != Some(self.session.as_str()) {
            return Ok(Vec::new());
        }
        let update = &params["update"];
        Ok(match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_message_chunk") => self.chunk(
                update,
                AgentTimelineTextKindV1::Assistant,
                context,
                replayed,
                at,
            )?,
            Some("agent_thought_chunk") => self.chunk(
                update,
                AgentTimelineTextKindV1::Reasoning,
                context,
                replayed,
                at,
            )?,
            Some("tool_call" | "tool_call_update") => {
                let mut changes = self.finish(at);
                changes.extend(self.tool(update, context, at)?);
                changes
            }
            Some("plan") => {
                let mut changes = self.finish(at);
                let entries = update.get("entries").cloned().unwrap_or_else(|| json!([]));
                let turn = context.map_or("", |turn| turn.client_message_id.as_str());
                let key = format!("plan:{turn}:{}", digest(&entries.to_string()));
                let body = AgentTimelineItemBodyV1::Plan {
                    value: json!({ "steps": entries }),
                };
                changes.push(Change::Row(item(&self.session, &key, context, body, at)?));
                changes
            }
            Some("usage_update") => {
                if let (Some(used), Some(capacity)) = (
                    update.get("used").and_then(Value::as_u64),
                    update
                        .get("size")
                        .and_then(Value::as_u64)
                        .filter(|&value| value > 0),
                ) && self.context_usage != Some((used, capacity))
                {
                    self.context_usage = Some((used, capacity));
                    let turn = context.map_or("", |turn| turn.client_message_id.as_str());
                    let key = format!("context-usage:{turn}:{used}:{capacity}:{at}");
                    let body = AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.acp".into(),
                        kind: "context_usage".into(),
                        value: json!({
                            "usedTokens": used,
                            "capacityTokens": capacity,
                        }),
                    };
                    vec![Change::Row(item(&self.session, &key, context, body, at)?)]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        })
    }

    /// A replay is over: what comes now is new.
    pub(super) fn end_replay(&mut self) {
        if let Some(open) = &mut self.open {
            open.cover = 0;
        }
        self.live.clear();
    }

    /// Ends the open stream, whose text becomes its row.
    pub(super) fn finish(&mut self, at: i64) -> Vec<Change> {
        let Some(open) = self.open.take() else {
            return Vec::new();
        };
        *self.segments.entry(open.message).or_default() += 1;
        if open.held {
            return Vec::new();
        }
        vec![Change::Text(
            AgentTimelineMutationV1::FinishTextForProviderMessage {
                provider_message_id: open.fragment.provider_message_id,
                finished_at_ms: at,
            },
        )]
    }

    /// Ends a turn: its open text and the tools it left running.
    pub(super) fn end_turn(&mut self, at: i64) -> Vec<Change> {
        self.tools.clear();
        self.finish(at)
    }

    fn chunk(
        &mut self,
        update: &Value,
        kind: AgentTimelineTextKindV1,
        context: Option<&TurnContext>,
        replayed: bool,
        at: i64,
    ) -> Result<Vec<Change>, Error> {
        // A replay leaves out empty chunks, so the live stream does too.
        let Some(text) = update
            .pointer("/content/text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        else {
            return Ok(Vec::new());
        };
        // An agent that names no message writes one per turn and kind.
        let message = update.get("messageId").and_then(Value::as_str).map_or_else(
            || {
                let turn = context.map_or("", |turn| turn.client_message_id.as_str());
                format!("unnamed:{turn}")
            },
            str::to_owned,
        );
        let mut changes = Vec::new();
        if !self
            .open
            .as_ref()
            .is_some_and(|open| open.message == message && open.fragment.kind == kind)
        {
            changes.extend(self.finish(at));
            self.open = Some(self.stream(message, kind, context, replayed, at)?);
        }
        let open = self.open.as_mut().expect("the stream was opened above");
        if open.held {
            return Ok(changes);
        }
        let fresh = if open.cover >= text.len() {
            open.cover -= text.len();
            ""
        } else {
            let fresh = text.get(open.cover..).unwrap_or_default();
            open.cover = 0;
            fresh
        };
        if !fresh.is_empty() {
            let mut fragment = open.fragment.clone();
            fragment.fragment = fresh.to_owned();
            fragment.observed_at_ms = at;
            changes.push(Change::Text(AgentTimelineMutationV1::AppendText {
                fragment,
            }));
        }
        Ok(changes)
    }

    fn stream(
        &mut self,
        message: String,
        kind: AgentTimelineTextKindV1,
        context: Option<&TurnContext>,
        replayed: bool,
        at: i64,
    ) -> Result<Stream, Error> {
        let segment = self.segments.get(&message).copied().unwrap_or_default();
        let name = match kind {
            AgentTimelineTextKindV1::Reasoning => "thought",
            _ => "reply",
        };
        let key = digest(&format!("{}:{message}:{segment}:{name}", self.session));
        let provider_message_id =
            AgentProviderMessageIdV1::new(format!("acp-{key}")).map_err(store_error)?;
        let stream_id = AgentTimelineStreamIdV1::new(format!("acp-{key}")).map_err(store_error)?;
        let live = self.live.remove(&stream_id);
        // The store keeps a stream's turn from its first fragment on.
        let (turn_id, client_message_id) = match &live {
            Some(live) => (live.turn_id.clone(), live.client_message_id.clone()),
            None => (
                context.map(|turn| turn.turn_id.clone()),
                context.map(|turn| turn.client_message_id.clone()),
            ),
        };
        Ok(Stream {
            message,
            held: self.held.contains(&provider_message_id),
            cover: live
                .as_ref()
                .filter(|_| replayed)
                .map_or(0, |live| live.text.len()),
            fragment: AgentTimelineTextFragmentV1 {
                stream_id,
                item_id: AgentTimelineItemIdV1::new(format!("acp-{key}")).map_err(store_error)?,
                kind,
                fragment: String::new(),
                turn_id,
                client_message_id,
                provider_message_id,
                observed_at_ms: at,
            },
        })
    }

    /// A tool call's row for each state it reaches: running, then how it ended.
    fn tool(
        &mut self,
        update: &Value,
        context: Option<&TurnContext>,
        at: i64,
    ) -> Result<Vec<Change>, Error> {
        let (Some(id), Some(fields)) = (
            update.get("toolCallId").and_then(Value::as_str),
            update.as_object(),
        ) else {
            return Ok(Vec::new());
        };
        let call = self.tools.entry(id.to_owned()).or_default();
        for (field, value) in fields {
            if field != "sessionUpdate" && !value.is_null() {
                call.insert(field.clone(), value.clone());
            }
        }
        let state = match call.get("status").and_then(Value::as_str) {
            Some("completed") => AgentTimelineToolStateV1::Completed,
            Some("failed") => AgentTimelineToolStateV1::Failed,
            _ => AgentTimelineToolStateV1::Running,
        };
        let ended = state != AgentTimelineToolStateV1::Running;
        let name = ["title", "kind"]
            .iter()
            .find_map(|field| call.get(*field).and_then(Value::as_str))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("Tool")
            .to_owned();
        let body = AgentTimelineItemBodyV1::Tool {
            tool_call_id: id.to_owned(),
            name,
            state: state.clone(),
            input: call.get("rawInput").cloned(),
            output: ended
                .then(|| {
                    call.get("rawOutput")
                        .or_else(|| call.get("content"))
                        .cloned()
                })
                .flatten(),
        };
        let row = item(
            &self.session,
            &format!("tool:{id}:{state:?}"),
            context,
            body,
            at,
        )?;
        if ended {
            self.tools.remove(id);
        }
        Ok(vec![Change::Row(row)])
    }
}

/// How a turn ended, from its `session/prompt` answer, and the error row a
/// failure adds: the reason as its code and the agent's own words.
pub(super) fn turn_end(
    answer: &Result<Value, JsonRpcSocketClientError>,
) -> (TurnBoundary, Option<AgentTimelineItemBodyV1>) {
    let failed = |reason: AgentTurnFailureReasonV1, message: &str| {
        (
            TurnBoundary::Failed(reason),
            Some(AgentTimelineItemBodyV1::Error {
                code: reason.as_token().into(),
                message: message.into(),
            }),
        )
    };
    let reason = match answer {
        Err(error)
            if error.code == AUTH_REQUIRED
                && error.detail.to_ascii_lowercase().contains("authenticat") =>
        {
            return failed(
                AgentTurnFailureReasonV1::AuthenticationFailed,
                &error.detail,
            );
        }
        Err(error) => return failed(AgentTurnFailureReasonV1::ProviderError, &error.detail),
        Ok(result) => result.get("stopReason").and_then(Value::as_str),
    };
    let stopped = match reason {
        Some("end_turn") => return (TurnBoundary::Completed, None),
        Some("cancelled") => return (TurnBoundary::Canceled, None),
        Some("max_tokens") => "The model reached its output limit before it finished.".into(),
        Some("max_turn_requests") => {
            "The agent made as many model requests as one turn allows.".into()
        }
        Some("refusal") => "The model refused to go on.".into(),
        Some(other) => format!("The agent stopped the turn ({other})."),
        None => "The agent ended the turn without saying why.".into(),
    };
    failed(AgentTurnFailureReasonV1::ProviderError, &stopped)
}

/// The row that closes card `request_id`, which the agent no longer waits
/// on, in `context`'s turn; `stopped` when Dure's reconnect stopped the turn
/// the attach found running, which counts only in that turn.
pub(super) fn closed_card(
    session: &str,
    request_id: impl std::fmt::Display,
    context: Option<&TurnContext>,
    stopped: bool,
    at: i64,
) -> Result<AgentTimelineItemDraftV1, Error> {
    let body = AgentTimelineItemBodyV1::Error {
        code: "approval_closed".into(),
        message: if stopped && context.is_some() {
            "Dure reconnected to the agent while it waited for your approval, so the agent stopped the turn. Send your message again to go on."
        } else {
            "The agent no longer waits for this approval."
        }
        .into(),
    };
    item(session, &format!("closed:{request_id}"), context, body, at)
}

/// The card for a request the agent waits on the person for.
pub(super) fn pending_draft(
    request_id: &AgentInteractionRequestIdV1,
    request: &Value,
    context: Option<&TurnContext>,
    cwd: &Path,
) -> Result<AgentPendingRequestDraftV1, Error> {
    if request["method"] != "session/request_permission" {
        return Err(protocol_error(
            "the agent asked for something no card answers",
        ));
    }
    let draft = AgentPendingRequestDraftV1 {
        request_id: request_id.clone(),
        kind: AgentPendingRequestKindV1::Permission,
        turn_id: context.map(|turn| turn.turn_id.clone()),
        client_message_id: AgentClientMessageIdV1::new(format!("{request_id}-question"))
            .map_err(store_error)?,
        payload: permission_payload(&request["params"], cwd),
        created_at_ms: 0,
    };
    draft.validate().map_err(store_error)?;
    Ok(draft)
}

/// What the agent is told of a request no card can show: that it was
/// cancelled, which it takes as no answer.
pub(super) fn dismissed() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

/// The agent's answer to its permission `request` from the card's `answer`:
/// the agent's own one-time option.
pub(super) fn pending_answer(request: &Value, answer: &Value) -> Result<Value, Error> {
    let kind = match answer.get("decision").and_then(Value::as_str) {
        Some("allow") => "allow_once",
        Some("deny") => "reject_once",
        _ => return Err(protocol_error("the permission answer is not allow or deny")),
    };
    let option = request["params"]["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["kind"] == kind)
        .and_then(|option| option.get("optionId"))
        .ok_or_else(|| protocol_error(format!("the agent offers no {kind} answer")))?;
    Ok(json!({"outcome": {"outcome": "selected", "optionId": option}}))
}

fn permission_payload(params: &Value, cwd: &Path) -> Value {
    let call = &params["toolCall"];
    let files = call["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|content| content["type"] == "diff")
        .filter_map(|diff| {
            let path = diff["path"].as_str()?;
            Some(json!({
                "path": path,
                "change": if diff["oldText"].is_null() { "add" } else { "update" },
                "outsideWorkspace": !Path::new(path).starts_with(cwd),
            }))
        })
        .collect::<Vec<_>>();
    let mut presentation = json!({"title": call.get("title"), "whole": false});
    if !files.is_empty() {
        presentation["files"] = json!(files);
    }
    json!({
        "presentation": presentation,
        "input": call.get("rawInput"),
        "providerRequest": {"options": params.get("options")},
    })
}
