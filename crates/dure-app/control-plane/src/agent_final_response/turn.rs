//! One completed turn's response and the inputs it actually received.
//! Both personal replies and answer alerts use this backend reading.
use std::ops::Range;

use dure_app::{
    AgentIdV1, AgentInteractionBindingV1, AgentTimelineCursorV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineStore, AgentTurnIdV1, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use dure_provider_profile::transcript::final_turn::InputOrigin;

use crate::agent_conversation_outcome::latest_turn_completed;
use crate::agent_runtime_native_io::native_final_turns;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::timeline_turns::{RowTurns, ends};
use crate::{BackendDispatchError, ServiceState};

pub(crate) struct Input {
    pub(crate) client_message_id: Option<String>,
    pub(crate) origin: InputOrigin,
    /// Provider acceptance, separate from a prepared timeline input.
    pub(crate) taken: bool,
    /// On chat: marked as the person's own in `agent_person_inputs`.
    /// On terminal: no send/wake marker on the prompt (the Host's
    /// `last_turn_by_person` is the primary authority for terminal turns).
    pub(crate) by_person: bool,
}

/// What Claude answered to messages of a turn that then went on, because
/// another message waited in it for its own answer.
pub(crate) struct EarlierAnswer {
    /// The client message IDs of the messages it answers.
    pub(crate) to: Vec<String>,
    /// Empty if Claude failed at them.
    pub(crate) text: String,
}

pub(crate) struct Completed {
    /// Scoped to the agent's actual conversation, stable across reads.
    pub(crate) key: String,
    pub(crate) started_at_ms: Option<i64>,
    pub(crate) finished_at_ms: Option<i64>,
    pub(crate) inputs: Vec<Input>,
    /// A bounded read that did not reach the turn's start never proves all
    /// of its inputs came from one source.
    pub(crate) inputs_complete: bool,
    pub(crate) earlier: Vec<EarlierAnswer>,
    pub(crate) response: Option<String>,
    pub(crate) chat_turn_id: Option<AgentTurnIdV1>,
    pub(crate) initial_prompt_digest: Option<dure_app::AgentSpawnPromptDigestV1>,
}

#[derive(Default)]
pub(crate) struct History {
    pub turns: Vec<Completed>,
    pub limited: bool,
    pub preceding_ms: Option<i64>,
}

/// Whether a native CLI provider's transcript can be read to return a
/// completed turn's final response automatically.
pub(crate) fn native_provider_supports_auto_reply(provider_id: &str) -> bool {
    dure_provider_profile::transcript::turn_parser(provider_id).is_some()
}

pub(crate) async fn read(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<Option<Completed>, BackendDispatchError> {
    match source(state, agent).await? {
        Some(source) => Ok(source.read(state, None, i64::MAX).await?.turns.pop()),
        None => Ok(None),
    }
}

/// Keep the first prompt and the completed turn on the same conversation,
/// even if the agent changes runtimes between the two reads.
pub(crate) enum Source {
    Native {
        selection: Box<dure_app::AgentRuntimeSelectionV1>,
        conversation: String,
    },
    Chat(Box<AgentInteractionBindingV1>),
}

pub(crate) async fn source(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<Option<Source>, BackendDispatchError> {
    let (selection, authority, running) = match read_from(&state.store, agent)
        .await
        .map_err(|_| BackendDispatchError::from("agent_final_response_unavailable"))?
    {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (*selection, *authority, true),
        AgentRuntimeObservedV1::Closed { close, .. } => {
            (close.intent.source, close.intent.source_authority, false)
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } => {
            return Ok(transition
                .dormant_conversation()
                .cloned()
                .map(|binding| Source::Chat(Box::new(binding))));
        }
        AgentRuntimeObservedV1::Unmanaged => return Ok(None),
    };
    match authority {
        dure_app::AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            if !native_provider_supports_auto_reply(selection.provider_id.as_str()) {
                return Err(BackendDispatchError::terminal(
                    "agent_runtime_native_history_unsupported",
                ));
            }
            let inspection = if running {
                let Some(inspection) =
                    super::inspect_terminal(state, &selection, &authority).await?
                else {
                    return Ok(None);
                };
                Some(inspection)
            } else {
                None
            };
            let Some(super::AnswerSource::Native {
                selection,
                conversation,
            }) = super::terminal_source(&selection, &authority, inspection.as_ref())
            else {
                return Ok(None);
            };
            Ok(Some(Source::Native {
                selection,
                conversation,
            }))
        }
        dure_app::AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            Ok(Some(Source::Chat(Box::new(binding))))
        }
    }
}

impl Source {
    pub(crate) async fn read(
        self,
        state: &ServiceState,
        initial: Option<u64>,
        since: i64,
    ) -> Result<History, BackendDispatchError> {
        match self {
            Self::Chat(binding) => chat(state, &binding, since).await,
            Self::Native {
                selection,
                conversation,
            } => {
                let turns =
                    native_final_turns(state, &selection, &conversation, initial, since).await?;
                Ok(History {
                    limited: turns.limited,
                    preceding_ms: millis(turns.preceding.as_deref()),
                    turns: turns
                        .turns
                        .into_iter()
                        .map(|turn| Completed {
                            key: format!(
                                "native:{}:{}:{}",
                                selection.provider_id.as_str(),
                                conversation,
                                turn.key
                            ),
                            started_at_ms: millis(turn.started_at.as_deref()),
                            finished_at_ms: millis(turn.finished_at.as_deref()),
                            inputs_complete: turn.inputs_complete && turn.started_at.is_some(),
                            initial_prompt_digest: turn
                                .initial_prompt
                                .as_ref()
                                .map(dure_app::AgentSpawnPromptDigestV1::sha256),
                            inputs: turn
                                .inputs
                                .into_iter()
                                .map(|origin| Input {
                                    client_message_id: None,
                                    by_person: origin == InputOrigin::Unattributed,
                                    origin,
                                    taken: true,
                                })
                                .collect(),
                            earlier: Vec::new(),
                            response: turn.response,
                            chat_turn_id: None,
                        })
                        .collect(),
                })
            }
        }
    }
}

fn millis(timestamp: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(timestamp?)
        .ok()
        .map(|time| time.timestamp_millis())
}

async fn chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    since: i64,
) -> Result<History, BackendDispatchError> {
    let unavailable = || BackendDispatchError::from("agent_final_response_unavailable");
    let Some(sequence) = latest_turn_completed(&state.store, binding)
        .await
        .map_err(|_| unavailable())?
    else {
        return Ok(History::default());
    };
    let mut before = sequence + 1;
    // Newest first, until the conversation is read as far as it is needed.
    let mut rows: Vec<AgentTimelineItemDraftV1> = Vec::new();
    // Where the oldest completion read so far stands in `rows`.
    let mut oldest_end: Option<usize> = None;
    let mut limited = true;
    'pages: for _ in 0..32 {
        let read = state
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Before,
                cursor: Some(AgentTimelineCursorV1 {
                    epoch: binding.timeline_epoch.clone(),
                    sequence: before,
                }),
                limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
            })
            .await
            .map_err(|_| unavailable())?;
        let AgentTimelineReadV1::Page { page } = read else {
            return Err(unavailable());
        };
        if page.binding.runtime != binding.runtime
            || page.binding.timeline_epoch != binding.timeline_epoch
        {
            return Err(unavailable());
        }
        let first = page.rows.first().map(|row| row.cursor.sequence);
        for row in page.rows.into_iter().rev() {
            // A late item from a different turn may interleave the
            // current turn. Only another completion separates turns.
            if completes(&row.item)
                && !oldest_end.is_some_and(|end| same_turn(&rows[end], &row.item))
            {
                // A steer can arrive after the turn starts. Only its
                // completion can put it before the oldest waiting input.
                if oldest_end.is_some() && row.item.created_at_ms < since {
                    limited = false;
                    break 'pages;
                }
                oldest_end = Some(rows.len());
            }
            rows.push(row.item);
        }
        if !page.has_more {
            limited = false;
            break;
        }
        let first = first.ok_or_else(unavailable)?;
        if first >= before {
            return Err(unavailable());
        }
        before = first;
    }
    if limited {
        // The oldest turn may still have inputs on an unread page.
        // Only the turns bracketed by two completions are safe.
        rows.truncate(oldest_end.unwrap_or(0));
    }
    rows.reverse();
    Ok(History {
        turns: completed_turns(state, binding, &rows).await?,
        limited,
        preceding_ms: None,
    })
}

fn completes(item: &AgentTimelineItemDraftV1) -> bool {
    matches!(
        item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnCompleted,
            ..
        }
    )
}

/// The messages answered by a result of Claude that didn't end the turn it
/// came in: its driver goes on waiting for the turn's answer
/// (`awaitLaterAnswer` in `agent-sdk-query.mjs`), and whether it failed. A
/// result names none if it ended work of Claude's own, or if an earlier driver
/// wrote it. `None` for any other row.
fn result_answers(item: &AgentTimelineItemDraftV1) -> Option<(Vec<String>, bool)> {
    match &item.body {
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace,
            kind,
            value,
        } if namespace == "provider.claude"
            && kind == "provider_event"
            && value["type"] == "result" =>
        {
            let answered = value["answered"].as_array().into_iter().flatten();
            let answered = answered.filter_map(|id| Some(id.as_str()?.to_owned()));
            Some((answered.collect(), value["failed"] == true))
        }
        _ => None,
    }
}

/// Whether two completions end the same turn: by its ID, or by the message
/// that began it where neither names the turn.
fn same_turn(left: &AgentTimelineItemDraftV1, right: &AgentTimelineItemDraftV1) -> bool {
    left.turn_id == right.turn_id
        && (left.turn_id.is_some() || left.client_message_id == right.client_message_id)
}

/// The completed turns in `rows`, which stand oldest first.
async fn completed_turns(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    rows: &[AgentTimelineItemDraftV1],
) -> Result<Vec<Completed>, BackendDispatchError> {
    let mut row_turns = RowTurns::default();
    let row_turns: Vec<_> = rows.iter().map(|item| row_turns.next(item)).collect();
    // Each turn with its rows, from the completion before it to its own.
    let mut spans: Vec<(&AgentTurnIdV1, Range<usize>)> = Vec::new();
    let mut from = 0;
    for (index, turn) in row_turns.iter().enumerate() {
        if !completes(&rows[index]) {
            continue;
        }
        // An end that no start explains says nothing about whose it is.
        let Some(turn) = turn else { continue };
        match spans.last_mut() {
            Some((last, span)) if *last == turn => span.end = index + 1,
            _ => spans.push((turn, from..index + 1)),
        }
        from = index + 1;
    }
    let mut turns = Vec::with_capacity(spans.len());
    for (id, span) in spans {
        let mut turn = Completed {
            key: format!(
                "chat:{}:{}",
                binding.interaction_session_id.as_str(),
                id.as_str()
            ),
            started_at_ms: None,
            finished_at_ms: Some(rows[span.end - 1].created_at_ms),
            inputs: Vec::new(),
            inputs_complete: false,
            earlier: Vec::new(),
            response: None,
            chat_turn_id: Some(id.clone()),
            initial_prompt_digest: None,
        };
        for index in span {
            let unexplained_end = row_turns[index].is_none() && ends(&rows[index]);
            let result = result_answers(&rows[index]);
            if unexplained_end || result.is_some() {
                // Something else ended here: the words so far are its own,
                // unless the result names the messages it answers.
                let said = turn.response.take();
                if let Some((to, failed)) = result
                    && !to.is_empty()
                {
                    let text = said.filter(|_| !failed).unwrap_or_default();
                    turn.earlier.push(EarlierAnswer { to, text });
                }
            } else if row_turns[index].as_ref() == Some(id) {
                read_row(state, binding, &rows[index], &mut turn).await?;
            }
        }
        turn.inputs_complete = turn.started_at_ms.is_some();
        turns.push(turn);
    }
    Ok(turns)
}

async fn read_row(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
    turn: &mut Completed,
) -> Result<(), BackendDispatchError> {
    let origin = match &item.body {
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnStarted,
            ..
        } => {
            // The runtime can repeat TurnStarted after the kept user input.
            // The first one is where the turn began.
            turn.started_at_ms.get_or_insert(item.created_at_ms);
            return Ok(());
        }
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown,
        } => {
            turn.response = Some(markdown.clone());
            return Ok(());
        }
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown,
        } => {
            let taken = taken(state, binding, item).await?;
            let by_person = by_person(state, binding, item).await?;
            turn.inputs.push(Input {
                client_message_id: item
                    .client_message_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned()),
                origin: dure_provider_profile::transcript::final_turn::input_origin(markdown),
                taken,
                by_person,
            });
            return Ok(());
        }
        AgentTimelineItemBodyV1::Notice { .. }
        | AgentTimelineItemBodyV1::GoalContinuation { .. } => {
            turn.inputs.push(Input {
                client_message_id: item
                    .client_message_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned()),
                origin: InputOrigin::AgentMessage,
                taken: taken(state, binding, item).await?,
                by_person: false,
            });
            return Ok(());
        }
        _ => return Ok(()),
    };
}

async fn by_person(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &dure_app::AgentTimelineItemDraftV1,
) -> Result<bool, BackendDispatchError> {
    let Some(id) = &item.client_message_id else {
        return Ok(false);
    };
    state
        .store
        .agent_input_is_the_persons(&binding.interaction_session_id, id)
        .await
        .map_err(|_| BackendDispatchError::from("agent_final_response_unavailable"))
}

async fn taken(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
) -> Result<bool, BackendDispatchError> {
    let Some(id) = &item.client_message_id else {
        return Ok(false);
    };
    let effect = state
        .store
        .agent_input_effect(&binding.interaction_session_id, id)
        .await
        .map_err(|_| BackendDispatchError::from("agent_final_response_unavailable"))?;
    Ok(effect.is_some_and(|effect| {
        effect.state == dure_app::AgentTurnEffectStateV1::Accepted
            && Some(&effect.intent.turn_id) == item.turn_id.as_ref()
            // A resume replaces the runtime but keeps committed rows and
            // their effects. The page's active epoch, session, turn and
            // client ID must all agree. A new conversation has a new epoch.
            && effect.intent.interaction_session_id == binding.interaction_session_id
            && &effect.intent.client_message_id == id
    }))
}
