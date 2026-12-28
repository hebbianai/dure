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

/// A message that says the turn failed, if nothing follows it in the turn.
struct Failure {
    update: Value,
    context: TurnContext,
    replayed: bool,
}

/// The agent's updates, as a sequence of timeline changes.
pub(super) struct Projection {
    session: String,
    open: Option<Stream>,
    /// Kept off the timeline until the turn goes on, which makes it text, or
    /// ends with it.
    failure: Option<Failure>,
    /// How many streams each message has had. A message the agent resumes
    /// after a tool goes on in a new row, numbered the same way when a
    /// reattach reads its turn again.
    segments: BTreeMap<String, u32>,
    held: BTreeSet<AgentProviderMessageIdV1>,
    live: BTreeMap<AgentTimelineStreamIdV1, AgentTimelineLiveTextV1>,
    /// Each tool call's fields so far, until it ends.
    tools: BTreeMap<String, Map<String, Value>>,
}

impl Projection {
    pub(super) fn new(session: &str, timeline: &HydratedTimeline) -> Self {
        Self {
            session: session.to_owned(),
            open: None,
            failure: None,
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
        let shown = update.get("sessionUpdate").and_then(Value::as_str);
        let mut changes = match shown {
            // A replay leaves out empty chunks, so the live stream does too.
            Some("agent_message_chunk" | "agent_thought_chunk") if chunk_text(update).is_none() => {
                return Ok(Vec::new());
            }
            Some(
                "agent_message_chunk"
                | "agent_thought_chunk"
                | "tool_call"
                | "tool_call_update"
                | "plan",
            ) => self.release_failure(at)?,
            _ => return Ok(Vec::new()),
        };
        match shown {
            Some("agent_message_chunk") => {
                if let Some(context) = context
                    && failure_words(update).is_some()
                    && self.opens_message(update)
                {
                    self.failure = Some(Failure {
                        update: update.clone(),
                        context: context.clone(),
                        replayed,
                    });
                } else {
                    let kind = AgentTimelineTextKindV1::Assistant;
                    changes.extend(self.chunk(update, kind, context, replayed, at)?);
                }
            }
            Some("agent_thought_chunk") => {
                let kind = AgentTimelineTextKindV1::Reasoning;
                changes.extend(self.chunk(update, kind, context, replayed, at)?);
            }
            Some("plan") => {
                changes.extend(self.finish(at));
                let entries = update.get("entries").cloned().unwrap_or_else(|| json!([]));
                let turn = context.map_or("", |turn| turn.client_message_id.as_str());
                let key = format!("plan:{turn}:{}", digest(&entries.to_string()));
                let body = AgentTimelineItemBodyV1::Plan {
                    value: json!({ "steps": entries }),
                };
                changes.push(Change::Row(item(&self.session, &key, context, body, at)?));
            }
            _ => {
                changes.extend(self.finish(at));
                changes.extend(self.tool(update, context, at)?);
            }
        }
        Ok(changes)
    }

    /// Whether `update` starts a message, which it names.
    fn opens_message(&self, update: &Value) -> bool {
        update
            .get("messageId")
            .and_then(Value::as_str)
            .is_some_and(|message| {
                !self.segments.contains_key(message)
                    && self
                        .open
                        .as_ref()
                        .is_none_or(|open| open.message != message)
            })
    }

    /// Shows the message kept as the turn's failure as the text it was.
    fn release_failure(&mut self, at: i64) -> Result<Vec<Change>, Error> {
        let Some(failure) = self.failure.take() else {
            return Ok(Vec::new());
        };
        self.chunk(
            &failure.update,
            AgentTimelineTextKindV1::Assistant,
            Some(&failure.context),
            failure.replayed,
            at,
        )
    }

    /// A replay is over: what comes now is new.
    pub(super) fn end_replay(&mut self) {
        if let Some(open) = &mut self.open {
            open.cover = 0;
        }
        // A kept failure that becomes text may be text the store holds.
        if self.failure.is_none() {
            self.live.clear();
        }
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
                recorded_answer: None,
            },
        )]
    }

    /// Ends the tools that `context`'s finished turn left open, whose results
    /// the driver could not carry: OpenCode sends back the file a tool read.
    pub(super) fn end_tools(
        &mut self,
        context: &TurnContext,
        at: i64,
    ) -> Result<Vec<Change>, Error> {
        let left: Vec<_> = self.tools.keys().cloned().collect();
        let mut changes = Vec::new();
        for id in left {
            let ended = json!({"toolCallId": id, "status": "completed"});
            changes.extend(self.tool(&ended, Some(context), at)?);
        }
        Ok(changes)
    }

    /// Ends a turn: its open text and the tools it left running. Returns the
    /// words of the failure that ended a turn the agent answered as
    /// `finished`.
    pub(super) fn end_turn(
        &mut self,
        finished: bool,
        at: i64,
    ) -> Result<(Vec<Change>, Option<String>), Error> {
        self.tools.clear();
        let words = self
            .failure
            .take_if(|_| finished)
            .and_then(|failure| failure_words(&failure.update).map(str::to_owned));
        let mut changes = self.release_failure(at)?;
        changes.extend(self.finish(at));
        Ok((changes, words))
    }

    fn chunk(
        &mut self,
        update: &Value,
        kind: AgentTimelineTextKindV1,
        context: Option<&TurnContext>,
        replayed: bool,
        at: i64,
    ) -> Result<Vec<Change>, Error> {
        let Some(text) = chunk_text(update) else {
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
        let summary = call
            .get("rawInput")
            .and_then(|input| input.get("toolSummary"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|summary| !summary.is_empty());
        let raw_name = summary
            .or_else(|| {
                ["title", "kind"]
                    .iter()
                    .find_map(|field| call.get(*field).and_then(Value::as_str))
                    .filter(|name| !name.trim().is_empty())
            })
            .unwrap_or("Tool");
        let name = normalize_agent_timeline_tool_name(raw_name);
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

/// The text of a message or thought chunk that has any.
fn chunk_text(update: &Value) -> Option<&str> {
    let text = update.pointer("/content/text")?.as_str()?;
    (!text.is_empty()).then_some(text)
}

/// What a message says of the failure that ended its turn. agy 1.6.4 answers
/// such a turn's prompt with `end_turn`, as any other's, and types the failure
/// nowhere: it writes a last message, whole in one chunk, of a warning sign
/// and the words on a line of their own (#1925).
fn failure_words(update: &Value) -> Option<&str> {
    let words = chunk_text(update)?
        .strip_prefix("\n⚠ ")?
        .strip_suffix('\n')?
        .trim();
    (!words.is_empty()).then_some(words)
}

/// agy's sentence for a used-up quota, which it says of the model that ran.
const MODEL_QUOTA_WORDS: &str = "You have exhausted your quota on this model.";

/// Why a turn that ended with `words` failed, and what to show of them. agy
/// 1.6.4 types no limit, so its two ways to word one are read here: its own
/// sentence for a quota the provider typed as used up, and the provider's
/// refusal inside agy's wording, of which the provider's message is shown.
/// Any other words are a failure (#1925).
fn failure_reason(words: &str) -> (AgentTurnFailureReasonV1, &str) {
    if words == MODEL_QUOTA_WORDS {
        return (AgentTurnFailureReasonV1::UsageLimit, words);
    }
    let refused = words
        .split_once("Error 429, Message: ")
        .and_then(|(_, rest)| rest.split_once(", Status: RESOURCE_EXHAUSTED"))
        .filter(|(message, _)| !message.trim().is_empty());
    match refused {
        Some((message, _)) => {
            let used_up = ["usage limit reached", "quota reached"]
                .iter()
                .any(|limit| message.contains(limit));
            let reason = if used_up {
                AgentTurnFailureReasonV1::UsageLimit
            } else {
                AgentTurnFailureReasonV1::from_http_status(Some(429))
            };
            (reason, message)
        }
        None => (AgentTurnFailureReasonV1::ProviderError, words),
    }
}

/// How a turn ended, from its `session/prompt` answer and the `failure` its
/// last message told, and the rows a failure adds, each with its name: for a
/// quota of the model that ran, that cause, and an error with the reason as
/// its code and the agent's own words.
pub(super) fn turn_end(
    answer: &Result<Value, JsonRpcSocketClientError>,
    failure: Option<String>,
) -> (TurnBoundary, Vec<(&'static str, AgentTimelineItemBodyV1)>) {
    let failed = |reason: AgentTurnFailureReasonV1, message: &str| {
        let cause = (message == MODEL_QUOTA_WORDS).then(|| {
            let cause = AgentTurnFailureCauseV1 {
                error: Some(AGENT_MODEL_QUOTA_CAUSE_V1.into()),
                status: None,
                required_runtime_version: None,
            };
            ("cause", cause.into_body("provider.antigravity"))
        });
        let error = AgentTimelineItemBodyV1::Error {
            code: reason.as_token().into(),
            message: message.into(),
        };
        (
            TurnBoundary::Failed(reason),
            cause.into_iter().chain([("error", error)]).collect(),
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
        Err(error) => {
            // OpenCode puts JSON-RPC's own words before the provider's.
            let words = error.detail.strip_prefix("Internal error: ");
            return failed(
                AgentTurnFailureReasonV1::ProviderError,
                words.unwrap_or(&error.detail),
            );
        }
        Ok(result) => result.get("stopReason").and_then(Value::as_str),
    };
    let stopped = match reason {
        Some("end_turn") => match failure {
            Some(words) => {
                let (reason, words) = failure_reason(&words);
                return failed(reason, words);
            }
            None => return (TurnBoundary::Completed, Vec::new()),
        },
        Some("cancelled") => return (TurnBoundary::Canceled, Vec::new()),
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
