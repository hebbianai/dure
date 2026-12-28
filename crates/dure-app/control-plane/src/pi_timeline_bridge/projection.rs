use std::collections::BTreeMap;

use dure_app::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_conversation::AgentProviderCommandErrorV1 as Error;
use crate::pi_session_client::{Entries, field};
use crate::provider_timeline_journal::{digest, protocol_error, store_error};
use crate::provider_turn_boundary::TurnBoundary;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TurnContext {
    pub(super) turn_id: AgentTurnIdV1,
    pub(super) client_message_id: AgentClientMessageIdV1,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PromptAnchor {
    pub(super) context: TurnContext,
    pub(super) previous_leaf: Option<String>,
    pub(super) runtime: AgentProviderRuntimeFenceV1,
}

pub(super) fn item(
    key: &str,
    context: Option<&TurnContext>,
    provider: Option<&str>,
    body: AgentTimelineItemBodyV1,
    at: i64,
) -> Result<AgentTimelineItemDraftV1, Error> {
    let item = AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(format!("pi-{}", digest(key))).map_err(store_error)?,
        turn_id: context.map(|turn| turn.turn_id.clone()),
        client_message_id: context.map(|turn| turn.client_message_id.clone()),
        provider_message_id: provider
            .map(|id| AgentProviderMessageIdV1::new(format!("pi-{id}")).map_err(store_error))
            .transpose()?,
        // One oversized part must not fail its whole message.
        body: body.fitted(),
        created_at_ms: at,
    };
    item.validate().map_err(store_error)?;
    Ok(item)
}

pub(super) fn lifecycle(
    context: &TurnContext,
    boundary: TurnBoundary,
    at: i64,
) -> Result<AgentTimelineItemDraftV1, Error> {
    item(
        &format!("turn:{}:{}", context.turn_id, boundary.row_name()),
        Some(context),
        None,
        boundary.body(),
        at,
    )
}

/// The role of a message that belongs to a turn. Pi records four message
/// roles, and the fourth, `bashExecution`, belongs to none. A role it may add
/// later is left out, as an entry type the projection does not know is.
fn turn_role(entry: &Value) -> Option<&str> {
    entry
        .pointer("/message/role")
        .and_then(Value::as_str)
        .filter(|role| {
            entry.get("type").and_then(Value::as_str) == Some("message")
                && matches!(*role, "user" | "assistant" | "toolResult")
        })
}

/// Where Pi stands with the newest turn, which its last entry does not always
/// say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NewestTurn {
    Running,
    Settled,
    /// Settled after someone stopped it.
    Stopped,
}

/// How a turn ended on an error Pi recorded, by the entries after it on the
/// branch, if it ended there. Pi also records an error it recovers from: it
/// retries the request, or compacts the conversation first, and goes on in
/// the same turn. Stopped while it waits to retry, it records nothing more.
fn error_end(later: &[&Value], newest: NewestTurn) -> Option<TurnBoundary> {
    // Pi says why only in prose.
    let failed = TurnBoundary::Failed(AgentTurnFailureReasonV1::ProviderError);
    match (later.iter().find_map(|entry| turn_role(entry)), newest) {
        (Some("user"), _) | (None, NewestTurn::Settled) => Some(failed),
        (None, NewestTurn::Stopped) => Some(TurnBoundary::Canceled),
        (Some(_), _) | (None, NewestTurn::Running) => None,
    }
}

/// The selected conversation branch, oldest first.
pub(super) struct Branch<'a> {
    pub(super) entries: Vec<&'a Value>,
    /// The entry before the branch's oldest one, which a window leaves out.
    /// `None` when the branch starts the conversation.
    pub(super) before: Option<&'a str>,
}

/// Follow parent IDs from the explicit leaf. Append order also contains forks;
/// it is not the selected conversation branch and must never seed a transcript.
/// In a window that leaves older entries out, the branch starts at its oldest
/// entry the window holds.
pub(super) fn branch(entries: &Entries) -> Result<Branch<'_>, Error> {
    let mut by_id = BTreeMap::new();
    for entry in &entries.entries {
        let id = field(entry, "id")?;
        if by_id.insert(id, entry).is_some() {
            return Err(protocol_error("Pi entry IDs repeat"));
        }
    }
    let mut cursor = entries.leaf_id.as_deref();
    let mut selected = Vec::new();
    while let Some(id) = cursor {
        let Some(entry) = by_id.get(id).copied() else {
            if !entries.omits_older {
                return Err(protocol_error("Pi branch has a missing parent"));
            }
            break;
        };
        selected.push(entry);
        if selected.len() > entries.entries.len() {
            return Err(protocol_error("Pi branch contains a cycle"));
        }
        cursor = match entry.get("parentId") {
            Some(Value::Null) => None,
            Some(Value::String(id)) => Some(id),
            _ => return Err(protocol_error("Pi entry parent is missing")),
        };
    }
    selected.reverse();
    Ok(Branch {
        entries: selected,
        before: cursor,
    })
}

/// Keeps what the next projection needs for the turn in progress: the
/// branch's newest prompt and the entries between it and the message before
/// it. A prompt Dure sent is anchored at the leaf it was sent at, and Pi may
/// append other entries, such as a model change, before the prompt itself.
/// The timeline holds what the entries before them projected, and what Pi
/// appends next follows them.
pub(super) fn retain_newest_turn(entries: &mut Entries) -> Result<(), Error> {
    let message = |entry: &&Value| entry.get("type").and_then(Value::as_str) == Some("message");
    let selected = branch(entries)?.entries;
    let Some(prompt) = selected.iter().rposition(|entry| {
        message(entry) && entry.pointer("/message/role").and_then(Value::as_str) == Some("user")
    }) else {
        return Ok(());
    };
    let Some(before) = selected[..prompt].iter().rposition(message) else {
        return Ok(());
    };
    let first = field(selected[before + 1], "id")?.to_owned();
    let start = entries
        .entries
        .iter()
        .position(|entry| entry.get("id").and_then(Value::as_str) == Some(&first))
        .ok_or_else(|| protocol_error("Pi branch entry missing"))?;
    entries.entries.drain(..start);
    entries.omits_older = true;
    // The next projection continues the rows this one gave; it opens no
    // window to place.
    entries.offsets.clear();
    Ok(())
}

pub(super) struct ProjectedHistory {
    pub(super) items: Vec<AgentTimelineItemDraftV1>,
    pub(super) accepted: BTreeMap<AgentClientMessageIdV1, String>,
    pub(super) completed: std::collections::BTreeSet<AgentClientMessageIdV1>,
    /// Whether the conversation continues before the oldest entry the items
    /// show, which a window left out.
    pub(super) omits_older: bool,
    /// Where that oldest entry starts in the session's transcript, when the
    /// window read it from there: the history before it pages from here.
    pub(super) window_start: Option<u64>,
}

/// The timeline items of `entries`, whose newest turn stands at `newest`.
pub(super) fn project(
    entries: &Entries,
    anchors: &BTreeMap<AgentClientMessageIdV1, PromptAnchor>,
    newest: NewestTurn,
) -> Result<ProjectedHistory, Error> {
    let mut at_leaf = BTreeMap::new();
    for anchor in anchors.values() {
        if at_leaf
            .insert(anchor.previous_leaf.as_deref(), &anchor.context)
            .is_some()
        {
            return Err(protocol_error("Pi prompt boundaries conflict"));
        }
    }
    let Branch {
        entries: selected,
        before,
    } = branch(entries)?;
    let window_start = match (before, selected.first()) {
        (Some(_), Some(oldest)) => entries.offsets.get(field(oldest, "id")?).copied(),
        _ => None,
    };
    // A prompt Dure sent follows the leaf it was sent at, which may precede
    // the branch's oldest entry in a window.
    let mut next = at_leaf.get(&before).copied();
    let mut context: Option<TurnContext> = None;
    let mut items = Vec::new();
    let mut accepted = BTreeMap::new();
    let mut completed = std::collections::BTreeSet::new();
    // When the newest entry before one was written, for an entry that says
    // so in another form.
    let mut last_at = 0;
    for (index, entry) in selected.iter().enumerate() {
        let id = field(entry, "id")?;
        if entry.get("type").and_then(Value::as_str) == Some("compaction") {
            // A compaction is in the turn Pi goes on with after it, as after
            // an answer the model's context cut off, and in none when a prompt
            // or nothing follows. While Pi runs with nothing after it, which
            // it is is not known yet.
            let turn = match selected[index + 1..]
                .iter()
                .find_map(|later| turn_role(later))
            {
                Some("user") => Some(None),
                Some(_) => Some(context.as_ref()),
                None if newest == NewestTurn::Running => None,
                None => Some(None),
            };
            if let Some(turn) = turn {
                items.push(conversation_summary(id, entry, turn, last_at)?);
            }
        }
        if entry.get("type").and_then(Value::as_str) == Some("message") {
            let message = entry
                .get("message")
                .ok_or_else(|| protocol_error("Pi message missing"))?;
            let role = field(message, "role")?;
            let at = message
                .get("timestamp")
                .and_then(Value::as_i64)
                .ok_or_else(|| protocol_error("Pi message timestamp missing"))?;
            last_at = at;
            if role == "bashExecution" {
                items.push(shell_command(id, message, at)?);
            }
            let mut imported_user = false;
            if role == "user" {
                context = Some(if let Some(owned) = next.take() {
                    accepted.insert(owned.client_message_id.clone(), id.to_owned());
                    owned.clone()
                } else {
                    imported_user = true;
                    TurnContext {
                        turn_id: AgentTurnIdV1::new(format!("pi-turn-{id}"))
                            .map_err(store_error)?,
                        client_message_id: AgentClientMessageIdV1::new(format!("pi-user-{id}"))
                            .map_err(store_error)?,
                    }
                });
            }
            // In a window, the entries before its oldest prompt end a turn
            // whose prompt the window left out. They show without that turn.
            if turn_role(entry).is_some() && (context.is_some() || before.is_some()) {
                let turn = context.as_ref();
                if let Some(context) = turn.filter(|_| role == "user") {
                    items.push(lifecycle(context, TurnBoundary::Started, at)?);
                }
                if role != "user" || imported_user {
                    let parts = match message.get("content") {
                        Some(Value::String(text)) if role == "user" => {
                            vec![json!({"type":"text","text":text})]
                        }
                        Some(Value::Array(parts)) => parts.clone(),
                        _ => return Err(protocol_error("Pi message content missing")),
                    };
                    if role == "toolResult" {
                        items.push(item(
                            &format!("entry:{id}:result"),
                            turn,
                            Some(id),
                            AgentTimelineItemBodyV1::Tool {
                                tool_call_id: field(message, "toolCallId")?.into(),
                                name: field(message, "toolName")?.into(),
                                state: if message.get("isError") == Some(&Value::Bool(true)) {
                                    AgentTimelineToolStateV1::Failed
                                } else {
                                    AgentTimelineToolStateV1::Completed
                                },
                                input: None,
                                output: Some(json!(parts)),
                            },
                            at,
                        )?);
                    } else {
                        for (index, part) in parts.iter().enumerate() {
                            let body = match field(part, "type")? {
                                "text" => AgentTimelineItemBodyV1::Message {
                                    role: if role == "user" {
                                        AgentTimelineMessageRoleV1::User
                                    } else {
                                        AgentTimelineMessageRoleV1::Assistant
                                    },
                                    markdown: part
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .ok_or_else(|| protocol_error("Pi text is missing"))?
                                        .into(),
                                },
                                "thinking" => AgentTimelineItemBodyV1::Reasoning {
                                    text: part
                                        .get("thinking")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .into(),
                                },
                                "toolCall" => AgentTimelineItemBodyV1::Tool {
                                    tool_call_id: field(part, "id")?.into(),
                                    name: field(part, "name")?.into(),
                                    state: AgentTimelineToolStateV1::Running,
                                    input: part.get("arguments").cloned(),
                                    output: None,
                                },
                                _ => continue,
                            };
                            items.push(item(
                                &format!("entry:{id}:{index}"),
                                turn,
                                Some(id),
                                body,
                                at,
                            )?);
                        }
                    }
                }
                let end = match message.get("stopReason").and_then(Value::as_str) {
                    Some("stop" | "length") => Some(TurnBoundary::Completed),
                    Some("aborted") => Some(TurnBoundary::Canceled),
                    Some("error") => error_end(&selected[index + 1..], newest),
                    _ => None,
                };
                if let (Some(end), Some(context)) = (end, turn) {
                    completed.insert(context.client_message_id.clone());
                    items.push(lifecycle(context, end, at)?);
                }
            }
        }
        if let Some(anchor) = at_leaf.get(&Some(id)) {
            next = Some(*anchor);
        }
    }
    Ok(ProjectedHistory {
        items,
        accepted,
        completed,
        omits_older: before.is_some(),
        window_start,
    })
}

/// Whether `item` is the row of a compaction.
pub(super) fn is_conversation_summary(item: &AgentTimelineItemDraftV1) -> bool {
    matches!(&item.body, AgentTimelineItemBodyV1::ProviderEvidence { kind, .. }
        if kind == AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1)
}

/// A compaction of the conversation, which Pi records with the summary it
/// goes on from. It shows as any provider's compaction does: in the turn
/// that went on through it, after the request outgrew the model's context,
/// and in none when Pi compacted after the turn ended. Pi does not record what
/// set it off.
fn conversation_summary(
    id: &str,
    entry: &Value,
    turn: Option<&TurnContext>,
    after: i64,
) -> Result<AgentTimelineItemDraftV1, Error> {
    let at = entry
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map_or(after, |at| at.timestamp_millis());
    let summary = AgentConversationSummaryV1 {
        markdown: entry
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        trigger: None,
        command: None,
    };
    item(
        &format!("entry:{id}:summary"),
        turn,
        Some(id),
        summary.into_body("provider.pi"),
        at,
    )
}

/// A command the person ran in Pi itself (`!`, or `!!` to keep it out of the
/// model's context) instead of sending a prompt. It shows as that command
/// line, as Claude's shell input does. It belongs to no turn: Pi holds it back
/// while a turn runs and records it after the turn's last message. What it
/// printed stays out of the person's message.
fn shell_command(id: &str, message: &Value, at: i64) -> Result<AgentTimelineItemDraftV1, Error> {
    let prefix = if message.get("excludeFromContext") == Some(&Value::Bool(true)) {
        "!!"
    } else {
        "!"
    };
    item(
        &format!("entry:{id}:0"),
        None,
        Some(id),
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: format!("{prefix} {}", field(message, "command")?.trim()),
        },
        at,
    )
}

impl ProjectedHistory {
    /// The message whose turn is the newest one, while Pi recorded no end of
    /// it.
    pub(super) fn open_turn(&self) -> Option<&AgentClientMessageIdV1> {
        self.items
            .iter()
            .rev()
            .find(|item| item.body == TurnBoundary::Started.body())
            .and_then(|item| item.client_message_id.as_ref())
            .filter(|id| !self.completed.contains(*id))
    }

    /// The items to append, oldest first. A window that `meets_timeline`,
    /// whose items the timeline partly holds, continues its rows. One that
    /// leaves out older history the timeline does not hold opens with the
    /// existing boundary row: placed at the window's start in the session's
    /// transcript, where a reader pages the older history from, when it opens
    /// the timeline. After turns the timeline `holds_turns` of, it marks the
    /// gap between them and the window, at no place a reader could page
    /// from: paging back from the window's start would show the held turns
    /// again.
    pub(super) fn take_items(
        &mut self,
        meets_timeline: bool,
        holds_turns: bool,
    ) -> Result<Vec<AgentTimelineItemDraftV1>, Error> {
        let mut items = std::mem::take(&mut self.items);
        if let Some(oldest) = items
            .first()
            .filter(|_| self.omits_older && !meets_timeline)
        {
            let body = if holds_turns {
                AgentTimelineItemBodyV1::history_gap(None)
            } else {
                AgentTimelineItemBodyV1::history_window(
                    self.window_start
                        .and_then(|start| i64::try_from(start).ok()),
                )
            };
            let boundary = item(
                &format!("history-boundary:{}", oldest.item_id),
                None,
                None,
                body,
                oldest.created_at_ms,
            )?;
            items.insert(0, boundary);
        }
        Ok(items)
    }
}

pub(super) fn pending_draft(
    request: &Value,
    context: Option<&TurnContext>,
) -> Result<AgentPendingRequestDraftV1, Error> {
    let id = field(request, "id")?;
    let method = field(request, "method")?;
    let (kind, payload) = if method == "confirm" {
        let says_something = ["title", "message"].iter().any(|text| {
            request
                .get(text)
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
        });
        (
            AgentPendingRequestKindV1::Permission,
            // The question is all that Pi asks.
            json!({"presentation":{"title":request.get("title"),"description":request.get("message"),"whole":says_something},"providerRequest":request}),
        )
    } else {
        let options = match method {
            "select" => request
                .get("options")
                .and_then(Value::as_array)
                .ok_or_else(|| protocol_error("Pi question options missing"))?
                .iter()
                .map(|option| json!({"label":option}))
                .collect(),
            "input" | "editor" => Vec::new(),
            _ => return Err(protocol_error("Pi question method unsupported")),
        };
        (
            AgentPendingRequestKindV1::Question,
            json!({"input":{"questions":[{"id":"answer","question":request.get("title"),"options":options,"multiSelect":false,"allowOther":matches!(method,"input"|"editor")}]},"providerRequest":request}),
        )
    };
    Ok(AgentPendingRequestDraftV1 {
        request_id: AgentInteractionRequestIdV1::new(format!("pi-{id}")).map_err(store_error)?,
        kind,
        turn_id: context.map(|context| context.turn_id.clone()),
        client_message_id: AgentClientMessageIdV1::new(format!("pi-question-{id}"))
            .map_err(store_error)?,
        payload,
        created_at_ms: 0,
    })
}

pub(super) fn pending_answer(request: &Value, answer: &Value) -> Result<Value, Error> {
    let id = field(request, "id")?;
    if field(request, "method")? == "confirm" {
        return match answer.get("decision").and_then(Value::as_str) {
            Some("allow") => Ok(json!({"id":id,"confirmed":true})),
            Some("deny") => Ok(json!({"id":id,"confirmed":false})),
            _ => Err(protocol_error("Pi confirmation answer invalid")),
        };
    }
    let answer = answer
        .pointer("/answers/answer")
        .and_then(Value::as_str)
        .ok_or_else(|| protocol_error("Pi answer missing"))?;
    if field(request, "method")? == "select"
        && !request
            .get("options")
            .and_then(Value::as_array)
            .is_some_and(|options| options.iter().any(|option| option.as_str() == Some(answer)))
    {
        return Err(protocol_error(
            "Pi selection is outside the offered options",
        ));
    }
    Ok(json!({"id":id,"value":answer}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follows_exact_leaf_and_rejects_ambiguous_history() {
        let mut entries = Entries {
            entries: vec![
                json!({"id":"a","parentId":null}),
                json!({"id":"b","parentId":"a"}),
                json!({"id":"decoy","parentId":"a"}),
            ],
            leaf_id: Some("b".into()),
            omits_older: false,
            offsets: BTreeMap::new(),
        };
        assert_eq!(
            branch(&entries)
                .unwrap()
                .entries
                .iter()
                .map(|entry| entry["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        entries.entries[0]["parentId"] = json!("b");
        assert!(branch(&entries).is_err());
        entries.entries[0]["parentId"] = json!("missing");
        assert!(branch(&entries).is_err());
    }
    #[test]
    fn correlates_provider_echo_by_predecessor_and_keeps_imported_string_messages() {
        let context = TurnContext {
            turn_id: AgentTurnIdV1::new("owned-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("owned-client").unwrap(),
        };
        let anchor = PromptAnchor {
            context: context.clone(),
            previous_leaf: Some("before".into()),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime".into(),
                provider_epoch: "epoch".into(),
            },
        };
        let anchors = BTreeMap::from([(context.client_message_id.clone(), anchor)]);
        let mut entries = Entries {
            entries: vec![
                json!({"id":"imported","parentId":null,"type":"message","message":{"role":"user","content":"same text","timestamp":1}}),
                json!({"id":"before","parentId":"imported","type":"model_change"}),
                json!({"id":"owned","parentId":"before","type":"message","message":{"role":"user","content":"same text","timestamp":2}}),
                json!({"id":"answer","parentId":"owned","type":"message","message":{"role":"assistant","content":[{"type":"text","text":"answer"}],"stopReason":"stop","timestamp":3}}),
            ],
            leaf_id: Some("answer".into()),
            omits_older: false,
            offsets: BTreeMap::new(),
        };
        let history = project(&entries, &anchors, NewestTurn::Settled).unwrap();
        assert_eq!(
            history
                .accepted
                .get(&context.client_message_id)
                .map(String::as_str),
            Some("owned")
        );
        assert!(history.completed.contains(&context.client_message_id));
        let users = history
            .items
            .iter()
            .filter(|item| {
                matches!(
                    &item.body,
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        ..
                    }
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(users.len(), 1);
        assert_eq!(
            users[0].provider_message_id.as_ref().unwrap().as_str(),
            "pi-imported"
        );
        entries.entries.push(json!({"id":"answer","parentId":null}));
        assert!(project(&entries, &anchors, NewestTurn::Settled).is_err());
    }

    #[test]
    fn uses_common_consent_and_exact_question_answers() {
        let confirm = json!({"id":"confirm","method":"confirm","title":"Continue?","message":"Provider context"});
        let pending = pending_draft(&confirm, None).unwrap();
        assert_eq!(pending.kind, AgentPendingRequestKindV1::Permission);
        assert_eq!(
            pending.payload.pointer("/presentation/description"),
            Some(&json!("Provider context"))
        );
        assert_eq!(
            pending.payload.pointer("/presentation/whole"),
            Some(&json!(true))
        );
        let unsaid = json!({"id":"confirm","method":"confirm","title":" "});
        assert_eq!(
            pending_draft(&unsaid, None)
                .unwrap()
                .payload
                .pointer("/presentation/whole"),
            Some(&json!(false))
        );
        assert_eq!(
            pending_answer(&confirm, &json!({"decision":"allow"})).unwrap(),
            json!({"id":"confirm","confirmed":true})
        );
        assert_eq!(
            pending_answer(&confirm, &json!({"decision":"deny"})).unwrap(),
            json!({"id":"confirm","confirmed":false})
        );
        assert!(pending_answer(&confirm, &json!({"decision":"unknown"})).is_err());
        let select =
            json!({"id":"select","method":"select","title":"Choose","options":["first","second"]});
        assert!(pending_answer(&select, &json!({"answers":{"answer":"third"}})).is_err());
        assert_eq!(
            pending_answer(&select, &json!({"answers":{"answer":"second"}})).unwrap(),
            json!({"id":"select","value":"second"})
        );
        let input = json!({"id":"input","method":"input","title":"Reply"});
        assert_eq!(
            pending_answer(&input, &json!({"answers":{"answer":"한글\ninput"}})).unwrap(),
            json!({"id":"input","value":"한글\ninput"})
        );
    }

    /// One tool call, tool result or message over the timeline's item bound
    /// fits by the shared rule instead of failing the history, which fails
    /// the attach and every later sync.
    #[test]
    fn oversized_entries_fit_the_timeline_instead_of_failing_the_history() {
        let large = "x".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1 + 1);
        let entries = Entries {
            entries: vec![
                json!({"id":"user","parentId":null,"type":"message","message":{"role":"user","content":format!("Paste {large}"),"timestamp":1}}),
                json!({"id":"call","parentId":"user","type":"message","message":{"role":"assistant","content":[{"type":"toolCall","id":"tool-write","name":"write","arguments":{"path":"/fixture/a","content":large}}],"stopReason":"toolUse","timestamp":2}}),
                json!({"id":"result","parentId":"call","type":"message","message":{"role":"toolResult","toolCallId":"tool-write","toolName":"write","content":[{"type":"text","text":large}],"isError":false,"timestamp":3}}),
                json!({"id":"answer","parentId":"result","type":"message","message":{"role":"assistant","content":[{"type":"text","text":"Done"}],"stopReason":"stop","timestamp":4}}),
            ],
            leaf_id: Some("answer".into()),
            omits_older: false,
            offsets: BTreeMap::new(),
        };
        let history = project(&entries, &BTreeMap::new(), NewestTurn::Settled).unwrap();
        let tools = history
            .items
            .iter()
            .filter_map(|item| match &item.body {
                AgentTimelineItemBodyV1::Tool {
                    tool_call_id,
                    input,
                    output,
                    ..
                } => Some((tool_call_id.as_str(), input.is_some(), output.is_some())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            tools,
            [("tool-write", false, false), ("tool-write", false, false)]
        );
        let texts = history
            .items
            .iter()
            .filter_map(|item| match &item.body {
                AgentTimelineItemBodyV1::Message { markdown, .. } => Some(markdown.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(texts.len(), 2);
        assert!(texts[0].starts_with("Paste xxx") && texts[0].ends_with('…'));
        assert_eq!(texts[1], "Done");
        for item in &history.items {
            item.validate().unwrap();
        }
    }

    /// A session of `turns` answered prompts as Pi appends them: each prompt,
    /// a tool call and its result, then the answer.
    fn session(turns: usize) -> Vec<Value> {
        let mut entries = Vec::new();
        let mut parent = Value::Null;
        for turn in 0..turns {
            let at = turn as i64 * 4;
            let ids = ["prompt", "call", "result", "answer"].map(|kind| format!("{kind}-{turn}"));
            entries.extend([
                json!({"id":ids[0],"parentId":parent,"type":"message","message":{"role":"user","content":format!("Prompt {turn}"),"timestamp":at}}),
                json!({"id":ids[1],"parentId":ids[0],"type":"message","message":{"role":"assistant","content":[{"type":"toolCall","id":format!("tool-{turn}"),"name":"read","arguments":{"path":"a"}}],"stopReason":"toolUse","timestamp":at + 1}}),
                json!({"id":ids[2],"parentId":ids[1],"type":"message","message":{"role":"toolResult","toolCallId":format!("tool-{turn}"),"toolName":"read","content":[{"type":"text","text":"file"}],"isError":false,"timestamp":at + 2}}),
                json!({"id":ids[3],"parentId":ids[2],"type":"message","message":{"role":"assistant","content":[{"type":"text","text":format!("Answer {turn}")}],"stopReason":"stop","timestamp":at + 3}}),
            ]);
            parent = json!(ids[3]);
        }
        entries
    }

    /// The entries of `session` from `start` on, as a window reads them from
    /// the transcript, where entry `index` starts at [`offset`]`(index)`.
    fn window(session: &[Value], start: usize) -> Entries {
        Entries {
            entries: session[start..].to_vec(),
            leaf_id: session
                .last()
                .map(|entry| entry["id"].as_str().unwrap().into()),
            omits_older: start > 0,
            offsets: session
                .iter()
                .enumerate()
                .skip(start)
                .map(|(index, entry)| (entry["id"].as_str().unwrap().into(), offset(index)))
                .collect(),
        }
    }

    fn offset(index: usize) -> u64 {
        100 * (index as u64 + 1)
    }

    /// Each item as its kind, turn and text, oldest first.
    fn shown(items: &[AgentTimelineItemDraftV1]) -> Vec<String> {
        items
            .iter()
            .map(|item| {
                let turn = item.turn_id.as_ref().map_or("-", |turn| turn.as_str());
                match &item.body {
                    AgentTimelineItemBodyV1::HistoryBoundary { reason, .. } => {
                        format!("boundary {reason}")
                    }
                    AgentTimelineItemBodyV1::Message { markdown, .. } => {
                        format!("{turn} {markdown}")
                    }
                    AgentTimelineItemBodyV1::Tool {
                        tool_call_id,
                        state,
                        ..
                    } => format!("{turn} {tool_call_id} {state:?}"),
                    AgentTimelineItemBodyV1::Lifecycle { state, .. } => {
                        format!("{turn} {state:?}")
                    }
                    other => format!("{turn} {other:?}"),
                }
            })
            .collect()
    }

    /// Appends `items` the way the journal does: each item once, in order.
    fn append(timeline: &mut Vec<AgentTimelineItemDraftV1>, items: Vec<AgentTimelineItemDraftV1>) {
        for item in items {
            if !timeline.iter().any(|held| held.item_id == item.item_id) {
                timeline.push(item);
            }
        }
    }

    /// A window that cuts a turn shows the rest of that turn without it,
    /// then its whole turns, behind one boundary. As Pi appends, each sync
    /// keeps only the turn in progress, and the timeline gets each item once,
    /// in order, as a projection of the whole session gives them.
    #[test]
    fn a_window_opens_behind_a_boundary_and_continues_each_item_once() {
        let whole = session(6);
        let full = project(&window(&whole, 0), &BTreeMap::new(), NewestTurn::Settled).unwrap();
        assert!(!full.omits_older);

        // The window starts at turn 2's tool result.
        let mut entries = window(&whole[..20], 10);
        let mut history = project(&entries, &BTreeMap::new(), NewestTurn::Settled).unwrap();
        assert!(history.omits_older);
        let mut timeline = Vec::new();
        append(&mut timeline, history.take_items(false, false).unwrap());
        assert_eq!(
            shown(&timeline)[..4],
            [
                "boundary provider_transcript_window",
                "- tool-2 Completed",
                "- Answer 2",
                "pi-turn-prompt-3 TurnStarted",
            ]
        );
        // The boundary is placed where the window's oldest entry starts in
        // the transcript, which the older history pages back from.
        assert_eq!(
            timeline[0].body,
            AgentTimelineItemBodyV1::history_window(Some(offset(10) as i64))
        );

        // Only the turn in progress stays for the next sync.
        retain_newest_turn(&mut entries).unwrap();
        assert_eq!(entries.entries[0]["id"], "prompt-4");
        assert_eq!(entries.entries.len(), 4);
        assert!(entries.omits_older);

        // Pi appends turn 5. Its window meets the timeline, so no second
        // boundary appears.
        entries.entries.extend_from_slice(&whole[20..]);
        entries.leaf_id = Some("answer-5".into());
        let mut history = project(&entries, &BTreeMap::new(), NewestTurn::Settled).unwrap();
        assert!(history.omits_older);
        let meets = history
            .items
            .iter()
            .any(|item| timeline.iter().any(|held| held.item_id == item.item_id));
        assert!(meets);
        append(&mut timeline, history.take_items(meets, true).unwrap());

        // The whole session's turns 3 to 5, unchanged and each once.
        let from = full
            .items
            .iter()
            .position(|item| item.turn_id.as_ref().unwrap().as_str() == "pi-turn-prompt-3")
            .unwrap();
        assert_eq!(timeline[3..], full.items[from..]);
        assert_eq!(
            shown(&timeline)
                .iter()
                .filter(|row| row.starts_with("boundary"))
                .count(),
            1
        );
    }

    /// A prompt Dure sent at the entry right before a window keeps its own
    /// turn, as it does when the whole session is read.
    #[test]
    fn a_prompt_sent_right_before_a_window_keeps_its_turn() {
        let whole = session(3);
        let context = TurnContext {
            turn_id: AgentTurnIdV1::new("dure-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("dure-client").unwrap(),
        };
        let anchors = BTreeMap::from([(
            context.client_message_id.clone(),
            PromptAnchor {
                context: context.clone(),
                previous_leaf: Some("answer-1".into()),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime".into(),
                    provider_epoch: "epoch".into(),
                },
            },
        )]);
        for start in [0, 8] {
            let history = project(&window(&whole, start), &anchors, NewestTurn::Settled).unwrap();
            assert_eq!(
                history
                    .accepted
                    .get(&context.client_message_id)
                    .map(String::as_str),
                Some("prompt-2")
            );
            assert!(history.completed.contains(&context.client_message_id));
            assert!(history.items.iter().any(|item| {
                item.turn_id.as_ref().map(AgentTurnIdV1::as_str) == Some("dure-turn")
            }));
        }
    }

    /// Pi may append an entry, such as a model change, between the leaf a
    /// prompt Dure sent is anchored at and the prompt itself. Later syncs
    /// still give that prompt its own turn, so it shows once and its turn
    /// completes, with no second boundary.
    #[test]
    fn a_prompt_after_an_entry_pi_appended_keeps_its_turn_across_syncs() {
        let whole = session(2);
        let context = TurnContext {
            turn_id: AgentTurnIdV1::new("dure-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("dure-client").unwrap(),
        };
        let anchors = BTreeMap::from([(
            context.client_message_id.clone(),
            PromptAnchor {
                context: context.clone(),
                previous_leaf: Some("answer-1".into()),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime".into(),
                    provider_epoch: "epoch".into(),
                },
            },
        )]);
        let mut entries = window(&whole, 4);
        let mut timeline = Vec::new();
        let sync = |entries: &mut Entries, timeline: &mut Vec<AgentTimelineItemDraftV1>| {
            let mut history = project(entries, &anchors, NewestTurn::Settled).unwrap();
            let meets = history
                .items
                .iter()
                .any(|item| timeline.iter().any(|held| held.item_id == item.item_id));
            let holds_turns = timeline.iter().any(|item| item.turn_id.is_some());
            append(timeline, history.take_items(meets, holds_turns).unwrap());
            retain_newest_turn(entries).unwrap();
            history
        };
        sync(&mut entries, &mut timeline);
        for (newer, leaf) in [
            (
                vec![
                    json!({"id":"model","parentId":"answer-1","type":"model_change"}),
                    json!({"id":"dure-prompt","parentId":"model","type":"message","message":{"role":"user","content":"Dure prompt","timestamp":10}}),
                ],
                "dure-prompt",
            ),
            (
                vec![
                    json!({"id":"dure-answer","parentId":"dure-prompt","type":"message","message":{"role":"assistant","content":[{"type":"text","text":"Dure answer"}],"stopReason":"stop","timestamp":11}}),
                ],
                "dure-answer",
            ),
        ] {
            entries.entries.extend(newer);
            entries.leaf_id = Some(leaf.into());
            let history = sync(&mut entries, &mut timeline);
            assert_eq!(
                history
                    .accepted
                    .get(&context.client_message_id)
                    .map(String::as_str),
                Some("dure-prompt")
            );
        }
        let shown = shown(&timeline);
        assert_eq!(
            shown
                .iter()
                .filter(|row| row.starts_with("boundary"))
                .count(),
            1
        );
        assert_eq!(
            shown[shown.len() - 3..],
            [
                "dure-turn TurnStarted",
                "dure-turn Dure answer",
                "dure-turn TurnCompleted",
            ]
        );
    }

    /// Pi's compaction is the same summary row as any provider's: in the turn
    /// that went on through it after an overflow, and in none after a turn
    /// that ended.
    #[test]
    fn a_compaction_is_its_summary_where_pi_ran_it() {
        let compaction = |id: &str, parent: &str, summary: &str| json!({"type":"compaction","id":id,"parentId":parent,"timestamp":"1970-01-01T00:00:01.500Z","summary":summary,"firstKeptEntryId":"prompt-0","tokensBefore":180_000});
        let mut entries = session(2);
        // Turn 1 outgrew the context: Pi records the error, compacts and
        // retries in the same turn.
        entries[5]["message"]["content"] = json!([]);
        entries[5]["message"]["stopReason"] = json!("error");
        entries[5]["message"]["errorMessage"] = json!("prompt is too long");
        entries[6] = compaction("overflow", "call-1", "## Goal\nFix the menu");
        entries[7]["parentId"] = json!("overflow");
        // After turn 1 ended, Pi compacted again by itself.
        let last = entries.last().unwrap()["id"].as_str().unwrap().to_owned();
        entries.push(compaction("after", &last, ""));
        let history = project(&window(&entries, 0), &BTreeMap::new(), NewestTurn::Settled).unwrap();
        let summaries = history
            .items
            .iter()
            .filter_map(|item| match &item.body {
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace,
                    kind,
                    value,
                } if kind == AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1 => Some((
                    item.turn_id.as_ref().map(|turn| turn.as_str().to_owned()),
                    item.provider_message_id
                        .as_ref()
                        .unwrap()
                        .as_str()
                        .to_owned(),
                    namespace.clone(),
                    value.clone(),
                    item.created_at_ms,
                )),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summaries,
            [
                (
                    Some("pi-turn-prompt-1".to_owned()),
                    "pi-overflow".to_owned(),
                    "provider.pi".to_owned(),
                    json!({"markdown": "## Goal\nFix the menu"}),
                    1500,
                ),
                (
                    None,
                    "pi-after".to_owned(),
                    "provider.pi".to_owned(),
                    json!({"markdown": ""}),
                    1500,
                ),
            ]
        );
        // The turn still ends on its retried answer.
        assert_eq!(
            shown(&history.items)
                .iter()
                .filter(|row| row.starts_with("pi-turn-prompt-1"))
                .cloned()
                .collect::<Vec<_>>()
                .last()
                .unwrap(),
            "pi-turn-prompt-1 TurnCompleted"
        );
    }

    /// A `!` or `!!` command the person ran in Pi is a `bashExecution`
    /// message with no content. It shows as that command line, outside any
    /// turn, and what it printed stays out. A message role the projection
    /// does not know is left out instead of failing the whole history, which
    /// fails the attach and every later sync.
    #[test]
    fn shell_commands_show_as_the_command_line_the_person_ran() {
        let shell = |id: &str, parent: &str, command: &str, excluded: bool| json!({"id":id,"parentId":parent,"type":"message","message":{"role":"bashExecution","command":command,"output":"dure\n","exitCode":0,"cancelled":false,"truncated":false,"timestamp":10,"excludeFromContext":excluded}});
        let mut entries = session(2);
        entries.splice(
            4..4,
            [
                shell("shell", "answer-0", "echo dure\n", false),
                shell("private", "shell", "echo private", true),
                json!({"id":"future","parentId":"private","type":"message","message":{"role":"futureRole","timestamp":11}}),
            ],
        );
        entries[7]["parentId"] = json!("future");
        let first = json!({"id":"first","parentId":null,"type":"message","message":{"role":"bashExecution","command":"ls","output":"","exitCode":0,"cancelled":false,"truncated":false,"timestamp":0}});
        entries[0]["parentId"] = json!("first");
        entries.insert(0, first);
        let history = project(&window(&entries, 0), &BTreeMap::new(), NewestTurn::Settled).unwrap();
        assert_eq!(
            shown(&history.items),
            [
                "- ! ls",
                "pi-turn-prompt-0 TurnStarted",
                "pi-turn-prompt-0 Prompt 0",
                "pi-turn-prompt-0 tool-0 Running",
                "pi-turn-prompt-0 tool-0 Completed",
                "pi-turn-prompt-0 Answer 0",
                "pi-turn-prompt-0 TurnCompleted",
                "- ! echo dure",
                "- !! echo private",
                "pi-turn-prompt-1 TurnStarted",
                "pi-turn-prompt-1 Prompt 1",
                "pi-turn-prompt-1 tool-1 Running",
                "pi-turn-prompt-1 tool-1 Completed",
                "pi-turn-prompt-1 Answer 1",
                "pi-turn-prompt-1 TurnCompleted",
            ]
        );
        let command = history
            .items
            .iter()
            .find(|item| {
                item.provider_message_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == "pi-shell")
            })
            .unwrap();
        assert!(matches!(
            command.body,
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            }
        ));
        assert_eq!(command.client_message_id, None);

        // A prompt Dure sends after them still gets its own turn.
        let context = TurnContext {
            turn_id: AgentTurnIdV1::new("dure-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("dure-client").unwrap(),
        };
        let anchors = BTreeMap::from([(
            context.client_message_id.clone(),
            PromptAnchor {
                context: context.clone(),
                previous_leaf: Some("future".into()),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime".into(),
                    provider_epoch: "epoch".into(),
                },
            },
        )]);
        let history = project(&window(&entries, 0), &anchors, NewestTurn::Settled).unwrap();
        assert_eq!(
            history
                .accepted
                .get(&context.client_message_id)
                .map(String::as_str),
            Some("prompt-1")
        );
        assert!(history.completed.contains(&context.client_message_id));
    }

    /// Only a window that leaves out history the timeline does not hold opens
    /// with a boundary: placed at the window's start when it opens the
    /// timeline, and at no place after turns the timeline holds, between
    /// which and the window history is missing. A whole session still needs
    /// every parent it names.
    #[test]
    fn only_a_window_that_leaves_history_out_opens_with_a_boundary() {
        let whole = session(2);
        let opens = |entries: Entries, meets_timeline, holds_turns| {
            let mut history = project(&entries, &BTreeMap::new(), NewestTurn::Settled).unwrap();
            history
                .take_items(meets_timeline, holds_turns)
                .unwrap()
                .remove(0)
        };
        let boundary = |start| AgentTimelineItemBodyV1::history_window(start);
        assert_eq!(
            opens(window(&whole, 4), false, false).body,
            boundary(Some(offset(4) as i64))
        );
        assert_eq!(opens(window(&whole, 4), false, true).body, boundary(None));
        // An oldest entry Pi answered after the transcript has no place.
        let mut answered = window(&whole, 4);
        answered.offsets.clear();
        assert_eq!(opens(answered, false, false).body, boundary(None));
        assert_eq!(
            shown(&[opens(window(&whole, 4), true, false)]),
            ["pi-turn-prompt-1 TurnStarted"]
        );
        assert_eq!(
            shown(&[opens(window(&whole, 0), false, false)]),
            ["pi-turn-prompt-0 TurnStarted"]
        );
        let mut empty = project(&window(&whole, 8), &BTreeMap::new(), NewestTurn::Settled).unwrap();
        assert!(empty.take_items(false, false).unwrap().is_empty());
        let mut cut = window(&whole, 4);
        cut.omits_older = false;
        assert!(project(&cut, &BTreeMap::new(), NewestTurn::Settled).is_err());
    }
}
