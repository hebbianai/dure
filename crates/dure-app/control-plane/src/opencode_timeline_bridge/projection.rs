use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TurnContext {
    pub(super) turn_id: AgentTurnIdV1,
    pub(super) client_message_id: AgentClientMessageIdV1,
}

impl TurnContext {
    /// The turn a timeline row belongs to, if any.
    pub(super) fn of_row(item: &AgentTimelineItemDraftV1) -> Option<Self> {
        Some(Self {
            turn_id: item.turn_id.clone()?,
            client_message_id: item.client_message_id.clone()?,
        })
    }

    /// The OpenCode user message that started the turn: the one Dure sent, or
    /// the one [`imported_turn`] names it after.
    pub(super) fn first_message(&self) -> String {
        self.client_message_id
            .as_str()
            .strip_prefix(IMPORTED_USER)
            .map_or_else(|| user_message_id(&self.client_message_id), str::to_owned)
    }
}

const IMPORTED_USER: &str = "opencode-user-";

/// The turn the bridge is waiting on: the one Dure sent, or one an attach
/// finds still running.
pub(super) struct RunningTurn {
    pub(super) context: TurnContext,
    /// No message created before this belongs to it. `None` when OpenCode
    /// does not have its first message.
    pub(super) started_at_ms: Option<i64>,
}

/// The turns of the session's messages.
#[derive(Default)]
pub(super) struct Turns {
    /// Each turn by the user messages that belong to it.
    by_message: BTreeMap<String, TurnContext>,
    /// The running turn, until a message ends it.
    pub(super) running: Option<RunningTurn>,
    /// What set off each compaction, by the message OpenCode asks for its
    /// summary with.
    compactions: BTreeMap<String, Option<AgentCompactionTriggerV1>>,
}

impl Turns {
    pub(super) fn know(&mut self, user: String, context: TurnContext) {
        self.by_message.insert(user, context);
    }

    /// The turn `user`'s message belongs to, seen first on a message created
    /// at `created`. OpenCode runs one turn at a time, so a message it adds
    /// before the running turn ends goes on with that turn: when the
    /// conversation outgrows the model's context, OpenCode compacts it and
    /// continues under user messages of its own. So messages are projected in
    /// the order they were created, the running turn's end among them.
    fn of(&mut self, user: &str, created: i64) -> Result<TurnContext, CommandError> {
        if let Some(context) = self.by_message.get(user) {
            return Ok(context.clone());
        }
        let context = match &self.running {
            Some(running) if running.started_at_ms.is_some_and(|start| start <= created) => {
                running.context.clone()
            }
            _ => imported_turn(user)?,
        };
        self.know(user.to_owned(), context.clone());
        Ok(context)
    }

    /// Keeps what set off the compaction `message` asks for a summary of,
    /// when it is OpenCode's message that asks for one, for the summary that
    /// answers it.
    pub(super) fn note_compaction(&mut self, message: &Value) {
        let Some(id) = message.pointer("/info/id").and_then(Value::as_str) else {
            return;
        };
        let Some(compaction) = message
            .get("parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|part| part.get("type").and_then(Value::as_str) == Some("compaction"))
        else {
            return;
        };
        let trigger = match compaction.get("auto").and_then(Value::as_bool) {
            Some(true) => Some(AgentCompactionTriggerV1::Auto),
            Some(false) => Some(AgentCompactionTriggerV1::Manual),
            None => None,
        };
        self.compactions.insert(id.to_owned(), trigger);
    }

    fn end(&mut self, context: &TurnContext) {
        self.running.take_if(|running| running.context == *context);
    }
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str, CommandError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| protocol_error("provider message is missing a required field"))
}

/// The turn of a message Dure did not send, named after the message.
fn imported_turn(id: &str) -> Result<TurnContext, CommandError> {
    Ok(TurnContext {
        turn_id: AgentTurnIdV1::new(format!("opencode-turn-{id}")).map_err(store_error)?,
        client_message_id: AgentClientMessageIdV1::new(format!("{IMPORTED_USER}{id}"))
            .map_err(store_error)?,
    })
}

pub(super) fn item(
    key: &str,
    context: Option<&TurnContext>,
    provider_id: Option<&str>,
    body: AgentTimelineItemBodyV1,
    created_at_ms: i64,
) -> Result<AgentTimelineItemDraftV1, CommandError> {
    let item = AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(format!("opencode-{}", digest(key)))
            .map_err(store_error)?,
        turn_id: context.map(|context| context.turn_id.clone()),
        client_message_id: context.map(|context| context.client_message_id.clone()),
        provider_message_id: provider_id
            .map(|id| AgentProviderMessageIdV1::new(format!("opencode-{id}")).map_err(store_error))
            .transpose()?,
        // One oversized part must not fail its whole message.
        body: body.fitted(),
        created_at_ms,
    };
    item.validate().map_err(store_error)?;
    Ok(item)
}

/// The OpenCode message a row names as its provider record, when it names a
/// message rather than one of its parts: a turn's lifecycle row names the
/// message it comes from, a part's row names the part.
pub(super) fn provider_message(item: &AgentTimelineItemDraftV1) -> Option<&str> {
    item.provider_message_id
        .as_ref()?
        .as_str()
        .strip_prefix("opencode-")
        .filter(|id| id.starts_with("msg_"))
}

/// The user message a row that starts a turn, or goes on with one, names.
pub(super) fn started_message(item: &AgentTimelineItemDraftV1) -> Option<&str> {
    provider_message(item).filter(|_| {
        matches!(
            item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            }
        )
    })
}

/// The row that ends a turn, which names the OpenCode `message` the end comes
/// from, if any.
pub(super) fn turn_end(
    context: &TurnContext,
    message: Option<&str>,
    end: TurnBoundary,
    at: i64,
) -> Result<AgentTimelineItemDraftV1, CommandError> {
    lifecycle(&context.first_message(), context, message, end, at)
}

fn lifecycle(
    user: &str,
    context: &TurnContext,
    message: Option<&str>,
    boundary: TurnBoundary,
    at: i64,
) -> Result<AgentTimelineItemDraftV1, CommandError> {
    item(
        &format!("turn:{user}:{}", boundary.row_name()),
        Some(context),
        message,
        boundary.body(),
        at,
    )
}

/// How a turn ended on the `error` OpenCode records for it, by the error's
/// own name and the status of the request that failed.
pub(super) fn error_boundary(error: &Value) -> TurnBoundary {
    match error.get("name").and_then(Value::as_str) {
        Some("MessageAbortedError") => TurnBoundary::Canceled,
        Some("ProviderAuthError") => {
            TurnBoundary::Failed(AgentTurnFailureReasonV1::AuthenticationFailed)
        }
        Some("ContextOverflowError") => {
            TurnBoundary::Failed(AgentTurnFailureReasonV1::ContextWindowExceeded)
        }
        _ => TurnBoundary::Failed(AgentTurnFailureReasonV1::from_http_status(
            error.pointer("/data/statusCode").and_then(Value::as_u64),
        )),
    }
}

/// The timeline rows of one message. One that ends the running turn releases
/// it from `turns`.
pub(super) fn message_items(
    message: &Value,
    turns: &mut Turns,
) -> Result<Vec<AgentTimelineItemDraftV1>, CommandError> {
    let info = message
        .get("info")
        .ok_or_else(|| protocol_error("message info missing"))?;
    let id = field(info, "id")?;
    let role = field(info, "role")?;
    let created = info
        .pointer("/time/created")
        .and_then(Value::as_i64)
        .ok_or_else(|| protocol_error("message timestamp missing"))?;
    let user = if role == "user" {
        id
    } else {
        field(info, "parentID")?
    };
    let context = &turns.of(user, created)?;
    // Not so for a turn Dure sent, nor for a message that goes on with one.
    let imported = *context == imported_turn(user)?;
    let parts = message
        .get("parts")
        .and_then(Value::as_array)
        .ok_or_else(|| protocol_error("message parts missing"))?;
    // OpenCode asks for a compaction's summary with a message of its own,
    // which says whether the person asked for it.
    turns.note_compaction(message);
    let summary = role == "assistant" && info.get("summary") == Some(&Value::Bool(true));
    let mut items = Vec::new();
    if role == "user" {
        items.push(lifecycle(
            user,
            context,
            Some(id),
            TurnBoundary::Started,
            created,
        )?);
        // Dure already journals its user input before the provider effect, and
        // a message that goes on with a turn is not the person's.
        if !imported {
            return Ok(items);
        }
    }
    for part in parts {
        let part_id = field(part, "id")?;
        let at = part
            .pointer("/time/start")
            .and_then(Value::as_i64)
            .unwrap_or(created);
        let complete =
            info.pointer("/time/completed").is_some() || part.pointer("/time/end").is_some();
        // Text OpenCode adds in the person's place, such as its prompt to go
        // on after a compaction, is not theirs. A comment the person left on
        // a file in OpenCode's app is sent as such text too, and says so.
        let marked = |mark: &str| part.get(mark) == Some(&Value::Bool(true));
        let comment = part
            .pointer("/metadata/opencodeComment")
            .is_some_and(Value::is_object);
        let written = !marked("ignored") && (!marked("synthetic") || comment);
        let body = match field(part, "type")? {
            // The summary a compaction goes on from.
            "text" if summary && complete => AgentConversationSummaryV1 {
                markdown: part
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| protocol_error("text part missing text"))?
                    .into(),
                trigger: turns.compactions.get(user).copied().flatten(),
                command: None,
            }
            .into_body("provider.opencode"),
            _ if summary => continue,
            "text" if written && (role == "user" || complete) => AgentTimelineItemBodyV1::Message {
                role: if role == "user" {
                    AgentTimelineMessageRoleV1::User
                } else {
                    AgentTimelineMessageRoleV1::Assistant
                },
                markdown: part
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| protocol_error("text part missing text"))?
                    .into(),
            },
            "reasoning" if complete => AgentTimelineItemBodyV1::Reasoning {
                text: part
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| protocol_error("reasoning part missing text"))?
                    .into(),
            },
            "tool" => {
                let state = part
                    .get("state")
                    .ok_or_else(|| protocol_error("tool state missing"))?;
                AgentTimelineItemBodyV1::Tool {
                    tool_call_id: field(part, "callID")?.into(),
                    name: field(part, "tool")?.into(),
                    state: match field(state, "status")? {
                        "pending" | "running" => AgentTimelineToolStateV1::Running,
                        "completed" => AgentTimelineToolStateV1::Completed,
                        "error" => AgentTimelineToolStateV1::Failed,
                        _ => return Err(protocol_error("unknown tool state")),
                    },
                    input: state.get("input").cloned(),
                    output: state.get("output").or_else(|| state.get("error")).cloned(),
                }
            }
            _ => continue,
        };
        let key = match &body {
            AgentTimelineItemBodyV1::Tool { state, .. } => format!("part:{part_id}:{state:?}"),
            _ => format!("part:{part_id}"),
        };
        items.push(item(&key, Some(context), Some(part_id), body, at)?);
    }
    let completed = info.pointer("/time/completed").and_then(Value::as_i64);
    let end = if let Some(error) = info.get("error").filter(|error| !error.is_null()) {
        Some(error_boundary(error))
    } else if completed.is_some()
        && matches!(
            info.get("finish").and_then(Value::as_str),
            Some("stop" | "length" | "content-filter")
        )
        // A summary ends only the compaction someone asked for. Within a turn,
        // OpenCode goes on after it.
        && (imported || info.get("summary") != Some(&Value::Bool(true)))
    {
        Some(TurnBoundary::Completed)
    } else {
        None
    };
    if let Some(end) = end {
        let at = completed.unwrap_or(created);
        items.push(turn_end(context, Some(id), end, at)?);
        turns.end(context);
    }
    Ok(items)
}

pub(super) fn pending_draft(
    kind: PendingKind,
    request: &Value,
) -> Result<AgentPendingRequestDraftV1, CommandError> {
    let id = field(request, "id")?;
    let payload = match kind {
        PendingKind::Permission => json!({
            "presentation": {"title": request.get("permission"), "description": request.get("patterns").map(Value::to_string)},
            "providerRequest": request,
        }),
        PendingKind::Question => {
            let questions = request
                .get("questions")
                .and_then(Value::as_array)
                .ok_or_else(|| protocol_error("questions missing"))?;
            json!({"input": {"questions": questions.iter().enumerate().map(|(index, question)| json!({
                "id": format!("q{index}"), "question": question.get("question"), "header": question.get("header"), "options": question.get("options"),
                "multiSelect": false, "allowOther": question.get("custom").and_then(Value::as_bool).unwrap_or(true),
            })).collect::<Vec<_>>()}, "providerRequest": request})
        }
    };
    Ok(AgentPendingRequestDraftV1 {
        request_id: AgentInteractionRequestIdV1::new(format!("opencode-{id}"))
            .map_err(store_error)?,
        kind: match kind {
            PendingKind::Permission => AgentPendingRequestKindV1::Permission,
            PendingKind::Question => AgentPendingRequestKindV1::Question,
        },
        turn_id: None,
        client_message_id: AgentClientMessageIdV1::new(format!("opencode-request-{id}"))
            .map_err(store_error)?,
        payload,
        created_at_ms: 0,
    })
}

pub(super) fn pending_answer(
    kind: PendingKind,
    request: &Value,
    answer: &Value,
) -> Result<Value, CommandError> {
    match kind {
        PendingKind::Permission => match answer.get("decision").and_then(Value::as_str) {
            Some("allow") => Ok(json!({"reply":"once"})),
            Some("deny") => Ok(json!({"reply":"reject"})),
            _ => Err(protocol_error("permission decision missing")),
        },
        PendingKind::Question => {
            let count = request
                .get("questions")
                .and_then(Value::as_array)
                .ok_or_else(|| protocol_error("questions missing"))?
                .len();
            let submitted = answer
                .get("answers")
                .and_then(Value::as_object)
                .ok_or_else(|| protocol_error("question answers missing"))?;
            let answers = (0..count)
                .map(|index| {
                    submitted
                        .get(&format!("q{index}"))
                        .and_then(Value::as_str)
                        .map(|answer| vec![answer.to_owned()])
                        .ok_or_else(|| protocol_error("question answer missing"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"answers": answers}))
        }
    }
}

#[cfg(test)]
mod tests;
