//! A turn its runtime's replacement cut off is told once (#3099). When a
//! Chat's provider ended inside a turn, as in a crash, after an attach it
//! refused for too long, or on an update from a backend older than 0.2.147,
//! the replacement closes the turn as `runtime_replaced` and the new runtime
//! resumes the conversation. The agent was never told, so it waited until
//! the person wrote. Once the new runtime takes input, the conversation is
//! given Dure's own input, as after an account move (#2790): its last turn
//! was cut off, its commands ended, and what its last step was.
//!
//! It is told only while the conversation still stands where the cut left
//! it: no turn runs, nothing is queued, the person hasn't written since and
//! its session hasn't ended since. A turn this input started is never told
//! of again when it is cut too, and a cut from more than an hour ago is not
//! told: the agent's work has moved on, or the person's has.
//!
//! A cut turn whose provider Dure saw end with nothing in it but the
//! message that began it gets that message again in place of the notice
//! (#3633): its provider had taken the message, so it reads as sent, and a
//! provider that froze before it ended never read it. The message waits in
//! the conversation's queue again under its second ID, as a steer its
//! provider refused does, so the new runtime's next turn begins with it.

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentStartTurnIntentV1, AgentTimelineItemBodyV1,
    AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineRowV1, AgentTimelineStore as _, AgentTurnEffectStateV1, AgentTurnFailureReasonV1,
};
use dure_app_sqlite::SqliteDomainStore;
use sha2::{Digest, Sha256};

use super::Stalled;
use crate::agent_conversation_api::{AgentConversationApiErrorV1, InputState};
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_runtime_transition_apply::newest_step;
use crate::{ServiceState, now_ms};

/// The newest rows read for the cut: its end, what came after, and the steps
/// before it.
const TAIL_ROWS: usize = 64;
/// How long after its cut a turn is told of.
const TOLD_WITHIN_MS: i64 = 60 * 60 * 1000;
/// The last step's line, in characters.
const STEP_CHARS: usize = 200;
/// What the input that tells a cut turn starts with, its turn's ID too.
const INPUT_PREFIX: &str = "cut-turn-";

/// A cut turn to tell: the input that tells it, its last step, the message
/// that began it when its provider ended without doing anything with it,
/// and when it started, or, when its start is past the rows read, the oldest
/// it may have.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Cut {
    pub(crate) input_id: String,
    step: Option<(&'static str, String)>,
    unread: Option<AgentClientMessageIdV1>,
    since_ms: i64,
}

/// Tells the conversation of the turn its runtime's replacement cut off, if
/// it still stands there. True once its notice is given, or the message that
/// began it waits again in its place ([`give_again`]).
pub(super) async fn tell(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, Stalled> {
    // Only a runtime that takes input now is told: this never starts one.
    if state.agent_conversation_runtimes.resolve(binding).is_err() {
        return Ok(false);
    }
    let now = now_ms().map_err(|_| Stalled::owed("agent_conversation_clock_unavailable"))?;
    let Some(cut) = cut_to_tell(&state.store, binding, now).await? else {
        return Ok(false);
    };
    if let Some(message) = &cut.unread
        && let Some(waits) = give_again(state, binding, message, now).await?
    {
        return Ok(waits);
    }
    AgentInbox::Conversation(binding.clone())
        .deliver(
            state,
            InboxMessage {
                ids: InboxMessageIds {
                    interaction_id: format!("message.{}", cut.input_id),
                    input_id: cut.input_id,
                },
                title: "Last turn cut off".into(),
                markdown: text(cut.step.as_ref()),
                from: None,
                hearing: Hearing::NextStep,
                chat_notice: None,
            },
        )
        .await
        .map_err(|_| Stalled::owed("agent_cut_turn_tell_failed"))?;
    Ok(true)
}

/// Gives the conversation `message` again: its provider's process ended in
/// the turn it began, with nothing else in that turn. It waits in the queue
/// under its second ID, as a steer its provider refused does. It waits
/// there as Dure's delivery, without the mark of the person's own message:
/// what they did since they wrote it, such as pausing a goal, stands, and
/// other input may join the turn it begins. True while it waits there.
/// False once its sender withdrew it from there: nothing more is told.
/// `None` when it is not given again, so the cut is told instead:
///
/// - Its provider never acknowledged it. Its sender was not told that it was
///   delivered, and an input whose acknowledgement was lost is never sent
///   again by itself ([`dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE`]).
/// - It waited under a second ID before, as a refused steer or as a message
///   given again. A provider that ends on a message each time would
///   otherwise be given it for ever.
async fn give_again(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    message: &AgentClientMessageIdV1,
    now_ms: i64,
) -> Result<Option<bool>, Stalled> {
    if dure_app::refused_steer_original_id(message.as_str()).is_some() {
        return Ok(None);
    }
    let Some(effect) = state
        .store
        .agent_input_effect(&binding.interaction_session_id, message)
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?
        .filter(|effect| effect.state == AgentTurnEffectStateV1::Accepted)
    else {
        return Ok(None);
    };
    let intent = AgentStartTurnIntentV1 {
        runtime: binding.runtime.clone(),
        requested_at_ms: now_ms,
        ..effect.intent
    };
    match state
        .agent_conversations
        .queue_again(&intent, None, None)
        .await
    {
        Ok(held) => Ok(Some(held.state == InputState::Queued)),
        // No second ID can be made of its own.
        Err(AgentConversationApiErrorV1::RequestInvalid) => Ok(None),
        Err(_) => Err(Stalled::owed("agent_cut_turn_tell_failed")),
    }
}

/// The turn of `binding`'s conversation that its runtime's recovery cut off
/// and that is still to be told of as of `now_ms`, when there is one.
pub(crate) async fn cut_to_tell(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    now_ms: i64,
) -> Result<Option<Cut>, Stalled> {
    // The loop steps on each row a running turn writes: one row says that
    // it runs, before the tail a cut is read from.
    if tail(store, binding, 1).await?.is_none() {
        return Ok(None);
    }
    let Some(page) = tail(store, binding, TAIL_ROWS).await? else {
        return Ok(None);
    };
    let Some(cut) = untold_cut(&page.rows, &binding.interaction_session_id, now_ms) else {
        return Ok(None);
    };
    // A runtime transition replaced the runtime, as a Resume after the
    // person's Stop, or a move to another account or project, does: what the
    // person or the agent chose, which this never undoes. Only a turn its
    // recovery cut is told of.
    let (transitions, partial) = store
        .recent_agent_runtime_transitions()
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?;
    let transitions: Vec<_> = transitions
        .iter()
        .map(|record| {
            (
                &record.intent.source.agent_id,
                record.created_at_ms,
                record.updated_at_ms,
            )
        })
        .collect();
    Ok((!transitioned(&transitions, partial, &binding.agent_id, cut.since_ms)).then_some(cut))
}

/// The newest `limit` rows of the conversation, while no turn runs and
/// nothing waits in its queue.
async fn tail(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    limit: usize,
) -> Result<Option<Box<AgentTimelinePageV1>>, Stalled> {
    let read = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit,
        })
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?;
    Ok(match read {
        AgentTimelineReadV1::Page { page }
            if page.active_turn.is_none() && page.queued_inputs.inputs.is_empty() =>
        {
            Some(page)
        }
        _ => None,
    })
}

/// Whether `transitions`, the newest first as (Agent, admitted, last moved),
/// show that `agent_id`'s runtime moved through one since `since_ms`, or
/// cannot show it did not: `partial` when older ones were left out, and the
/// oldest read is not older than that.
fn transitioned(
    transitions: &[(&AgentIdV1, i64, i64)],
    partial: bool,
    agent_id: &AgentIdV1,
    since_ms: i64,
) -> bool {
    let reaches_back = !partial
        || transitions
            .last()
            .is_some_and(|(_, admitted, _)| *admitted < since_ms);
    !reaches_back
        || transitions.iter().any(|(agent, admitted, moved)| {
            *agent == agent_id && (*admitted).max(*moved) >= since_ms
        })
}

/// The cut turn `rows` (oldest first) end in, when there is one to tell as
/// of `now_ms`.
fn untold_cut(
    rows: &[AgentTimelineRowV1],
    session: &AgentInteractionSessionIdV1,
    now_ms: i64,
) -> Option<Cut> {
    // The newest row that starts or ends a turn, or a message the person
    // wrote, which starts one.
    let newest = |rows: &[AgentTimelineRowV1]| {
        rows.iter().rposition(|row| {
            turn_boundary(&row.item.body)
                || matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        ..
                    }
                )
        })
    };
    let mut end = newest(rows)?;
    // A relaunched Codex reloads its thread and reports the turn the
    // replacement cut as canceled: a cancel of the same turn after the cut is
    // the cut. One before it is the person's stop, which is never told.
    if matches!(
        rows[end].item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    ) && rows[end].item.turn_id.is_some()
    {
        if let Some(before) = newest(&rows[..end]).filter(|&before| {
            rows[before].item.turn_id == rows[end].item.turn_id
                && matches!(
                    rows[before].item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnFailed,
                        ..
                    }
                )
        }) {
            end = before;
        }
    }
    let cut = &rows[end].item;
    let AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::TurnFailed,
        detail: Some(detail),
    } = &cut.body
    else {
        return None;
    };
    if AgentTurnFailureReasonV1::from_token(detail)
        != Some(AgentTurnFailureReasonV1::RuntimeReplaced)
        || now_ms.saturating_sub(cut.created_at_ms) > TOLD_WITHIN_MS
    {
        return None;
    }
    // A turn the person stopped before the replacement ended there.
    if cut.turn_id.is_some()
        && rows[..end].iter().any(|row| {
            row.item.turn_id == cut.turn_id
                && matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCanceled,
                        ..
                    }
                )
        })
    {
        return None;
    }
    // A session that ended since, as one that hibernated: the cut is behind
    // what the person did next.
    if rows[end + 1..].iter().any(|row| {
        matches!(
            row.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited
                    | AgentTimelineLifecycleStateV1::SessionFailed,
                ..
            }
        )
    }) {
        return None;
    }
    let message = cut.client_message_id.as_ref()?.as_str();
    if message.starts_with(INPUT_PREFIX) {
        return None;
    }
    let digest: String = Sha256::digest(format!("{}\n{message}", session.as_str()).as_bytes())
        [..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let step = newest_step(
        rows[..end]
            .iter()
            .rev()
            .take_while(|row| !turn_boundary(&row.item.body)),
    );
    let since_ms = rows[..end]
        .iter()
        .rev()
        .find(|row| {
            matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                }
            ) && row.item.client_message_id == cut.client_message_id
        })
        .map_or(cut.created_at_ms - TOLD_WITHIN_MS, |started| {
            started.item.created_at_ms
        });
    // The provider's host tells the exit of the provider's process after
    // what it read of the provider's output: a turn that holds only its
    // message then, by the rule the person's own Send again goes by, is one
    // the provider did nothing with that Dure could read. A provider Dure
    // lost or stopped has no exit status, and may have worked unread.
    let ended = rows[..end]
        .iter()
        .rev()
        .take_while(|row| !turn_boundary(&row.item.body))
        .any(|row| {
            matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionExited,
                    detail,
                } if process_exit(detail.as_deref())
            )
        });
    let unread = (ended && dure_app::failed_turn_holds_only_its_message(rows, &[], &cut.item_id))
        .then(|| cut.client_message_id.clone())
        .flatten();
    Some(Cut {
        input_id: format!("{INPUT_PREFIX}{digest}"),
        step,
        unread,
        since_ms,
    })
}

/// Whether `detail`, a `SessionExited` row's, is the exit status of the
/// provider's process, a code or a signal, as its host read it. A row with a
/// reason in its place says that Dure lost the provider, stopped it or could
/// not start it, and a planned close has no detail.
fn process_exit(detail: Option<&str>) -> bool {
    detail
        .and_then(|detail| serde_json::from_str::<serde_json::Value>(detail).ok())
        .is_some_and(|detail| {
            detail.get("reason").is_none()
                && detail["code"].is_number() != detail["signal"].is_string()
        })
}

/// A row that starts or ends a turn.
fn turn_boundary(body: &AgentTimelineItemBodyV1) -> bool {
    matches!(
        body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnStarted
                | AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    )
}

/// What the agent is told: `step` is its cut turn's last step, how it ended
/// and what it ran.
fn text(step: Option<&(&'static str, String)>) -> String {
    let mut text = String::from(
        "Your last turn was cut off before it finished: Dure restarted this conversation's \
         runtime, and commands that turn started have ended. Check what already happened \
         before you repeat a step that changes something.",
    );
    if let Some((status, summary)) = step {
        text.push_str(&format!(
            " Its last step: {} ({status}).",
            one_line(summary, STEP_CHARS)
        ));
    }
    text.push_str(" Continue where you left off.");
    text
}

/// `text` on one line of at most `chars` characters, cut on a word: an
/// ellipsis marks what was left out.
fn one_line(text: &str, chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= chars {
        return line;
    }
    let kept: String = line.chars().take(chars).collect();
    let kept = match kept.rfind(' ') {
        Some(at) if at > 0 => &kept[..at],
        _ => kept.as_str(),
    };
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentClientMessageIdV1, AgentTimelineCursorV1, AgentTimelineEpochV1,
        AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineToolStateV1, AgentTurnIdV1,
    };
    use serde_json::json;

    use super::*;

    const NOW: i64 = 10_000_000;

    fn session() -> AgentInteractionSessionIdV1 {
        AgentInteractionSessionIdV1::new("interaction-cut").unwrap()
    }

    fn row(
        sequence: i64,
        message: Option<&str>,
        body: AgentTimelineItemBodyV1,
    ) -> AgentTimelineRowV1 {
        AgentTimelineRowV1 {
            cursor: AgentTimelineCursorV1 {
                epoch: AgentTimelineEpochV1::new("timeline-cut").unwrap(),
                sequence,
            },
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(format!("item-{sequence}")).unwrap(),
                turn_id: message.map(|message| AgentTurnIdV1::new(message).unwrap()),
                client_message_id: message
                    .map(|message| AgentClientMessageIdV1::new(message).unwrap()),
                provider_message_id: None,
                body,
                created_at_ms: NOW - 1_000,
            },
        }
    }

    fn lifecycle(
        state: AgentTimelineLifecycleStateV1,
        detail: Option<&str>,
    ) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: detail.map(Into::into),
        }
    }

    fn person(markdown: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: markdown.into(),
        }
    }

    fn command(command: &str, state: AgentTimelineToolStateV1) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "Bash".into(),
            state,
            input: Some(json!({ "command": command })),
            output: None,
        }
    }

    /// A turn that ran `steps` and was cut off by its runtime's replacement,
    /// as the store records one: its start, then the message that began it.
    fn cut_turn(message: &str, steps: Vec<AgentTimelineItemBodyV1>) -> Vec<AgentTimelineRowV1> {
        let mut rows = vec![
            row(
                1,
                Some(message),
                lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
            ),
            row(2, Some(message), person("run the tests")),
        ];
        for step in steps {
            rows.push(row(rows.len() as i64 + 1, Some(message), step));
        }
        rows.push(row(
            rows.len() as i64 + 1,
            Some(message),
            lifecycle(
                AgentTimelineLifecycleStateV1::TurnFailed,
                Some("runtime_replaced"),
            ),
        ));
        rows.push(row(
            rows.len() as i64 + 1,
            None,
            lifecycle(AgentTimelineLifecycleStateV1::SessionReady, None),
        ));
        rows
    }

    #[test]
    fn a_cut_turn_is_told_with_its_last_step_under_one_id() {
        let rows = cut_turn(
            "message-1",
            vec![
                command("git status", AgentTimelineToolStateV1::Completed),
                command("cargo test --workspace", AgentTimelineToolStateV1::Running),
            ],
        );

        let cut = untold_cut(&rows, &session(), NOW).unwrap();

        assert!(cut.input_id.starts_with(INPUT_PREFIX));
        assert_eq!(
            cut.step,
            Some(("no result", "Bash: cargo test --workspace".to_owned()))
        );
        assert_eq!(
            untold_cut(&rows, &session(), NOW).unwrap().input_id,
            cut.input_id,
            "the same cut is told under the same ID, so only once"
        );
        assert_eq!(cut.unread, None, "the provider ran commands in it");
        assert_eq!(
            text(cut.step.as_ref()),
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, and commands that turn started have ended. Check what already happened \
             before you repeat a step that changes something. Its last step: Bash: cargo test \
             --workspace (no result). Continue where you left off."
        );
        assert_eq!(
            text(None),
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, and commands that turn started have ended. Check what already happened \
             before you repeat a step that changes something. Continue where you left off."
        );
    }

    #[test]
    fn a_cut_is_dated_from_its_turns_start_or_the_oldest_it_may_have() {
        let rows = cut_turn("message-1", Vec::new());
        assert_eq!(
            untold_cut(&rows, &session(), NOW).unwrap().since_ms,
            NOW - 1_000
        );

        // Its start is past the rows read.
        assert_eq!(
            untold_cut(&rows[2..], &session(), NOW).unwrap().since_ms,
            NOW - 1_000 - TOLD_WITHIN_MS
        );
    }

    #[test]
    fn a_turn_a_runtime_transition_cut_is_not_told() {
        let agent = AgentIdV1::new("agent-cut").unwrap();
        let other = AgentIdV1::new("agent-other").unwrap();
        let since = NOW - 1_000;

        // None of the Agent's since, all read: a recovery cut it.
        assert!(!transitioned(&[], false, &agent, since));
        assert!(!transitioned(
            &[(&other, since, since)],
            false,
            &agent,
            since
        ));
        assert!(!transitioned(
            &[(&agent, since - 5, since - 1)],
            false,
            &agent,
            since
        ));
        // Its Resume after a Stop, admitted or moved on since.
        assert!(transitioned(
            &[(&agent, since + 5, since + 5)],
            false,
            &agent,
            since
        ));
        assert!(transitioned(
            &[(&agent, since - 5, since + 5)],
            false,
            &agent,
            since
        ));
        // Older ones left out, and the oldest read is not older than the cut
        // turn: one of the Agent's may be among them.
        assert!(transitioned(&[(&other, since, since)], true, &agent, since));
        assert!(!transitioned(
            &[
                (&other, since + 5, since + 5),
                (&other, since - 5, since - 5)
            ],
            true,
            &agent,
            since
        ));
    }

    #[test]
    fn nothing_is_told_once_the_conversation_moved_on() {
        let told = |rows: &[AgentTimelineRowV1]| untold_cut(rows, &session(), NOW).is_some();
        assert!(told(&cut_turn("message-1", Vec::new())));

        // The person wrote since.
        let mut rows = cut_turn("message-1", Vec::new());
        rows.push(row(9, Some("message-2"), person("go on")));
        assert!(!told(&rows));

        // Its session ended since, as one that hibernated.
        let mut rows = cut_turn("message-1", Vec::new());
        rows.push(row(
            9,
            None,
            lifecycle(AgentTimelineLifecycleStateV1::SessionExited, None),
        ));
        assert!(!told(&rows));

        // A turn that ended otherwise.
        let mut rows = cut_turn("message-1", Vec::new());
        let end = rows.len() - 2;
        rows[end].item.body = lifecycle(AgentTimelineLifecycleStateV1::TurnCompleted, None);
        assert!(!told(&rows));
        rows[end].item.body = lifecycle(
            AgentTimelineLifecycleStateV1::TurnFailed,
            Some("provider_error"),
        );
        assert!(!told(&rows));

        // A cut more than an hour ago.
        let rows = cut_turn("message-1", Vec::new());
        assert!(untold_cut(&rows, &session(), NOW - 1_000 + TOLD_WITHIN_MS).is_some());
        assert!(untold_cut(&rows, &session(), NOW - 1_000 + TOLD_WITHIN_MS + 1).is_none());
    }

    /// `rows` with a cancel of turn `message` put in before row `at`.
    fn canceled_at(
        mut rows: Vec<AgentTimelineRowV1>,
        at: usize,
        message: &str,
    ) -> Vec<AgentTimelineRowV1> {
        rows.insert(
            at,
            row(
                0,
                Some(message),
                lifecycle(AgentTimelineLifecycleStateV1::TurnCanceled, None),
            ),
        );
        rows
    }

    #[test]
    fn a_cut_turn_its_relaunched_provider_reports_canceled_is_told_as_the_cut() {
        let steps = || vec![command("sleep 900", AgentTimelineToolStateV1::Running)];
        let plain = cut_turn("message-1", steps());
        // After the cut, before the relaunched session's ready row: Codex
        // reloads its thread and lists the cut turn as interrupted.
        let replayed = canceled_at(cut_turn("message-1", steps()), plain.len() - 1, "message-1");

        let told = untold_cut(&replayed, &session(), NOW).unwrap();

        assert_eq!(Some(told), untold_cut(&plain, &session(), NOW));
    }

    #[test]
    fn a_turn_the_person_stopped_is_not_told_whatever_comes_after() {
        let steps = || vec![command("sleep 900", AgentTimelineToolStateV1::Running)];
        // The person's stop, before the replacement's row.
        let cut_at = cut_turn("message-1", steps()).len() - 2;
        let stopped = canceled_at(cut_turn("message-1", steps()), cut_at, "message-1");
        // The person's stop alone.
        let mut stopped_only = cut_turn("message-1", steps());
        stopped_only.truncate(cut_at);
        let stopped_only = canceled_at(stopped_only, cut_at, "message-1");
        // A cancel of another turn after the cut is not this turn's.
        let other = canceled_at(cut_turn("message-1", steps()), cut_at + 1, "message-2");

        assert_eq!(untold_cut(&stopped, &session(), NOW), None);
        assert_eq!(untold_cut(&stopped_only, &session(), NOW), None);
        assert_eq!(untold_cut(&other, &session(), NOW), None);
    }

    #[test]
    fn a_turn_its_own_notice_started_is_never_told_of_again() {
        let first = untold_cut(&cut_turn("message-1", Vec::new()), &session(), NOW).unwrap();

        assert_eq!(
            untold_cut(&cut_turn(&first.input_id, Vec::new()), &session(), NOW),
            None
        );
    }

    /// The row in which a provider's host says the provider ended.
    fn provider_ended() -> AgentTimelineItemBodyV1 {
        lifecycle(
            AgentTimelineLifecycleStateV1::SessionExited,
            Some(r#"{"code":null,"signal":"SIGKILL"}"#),
        )
    }

    #[test]
    fn a_message_its_provider_ended_without_doing_anything_with_is_unread() {
        // The provider froze as the message came and was killed (#3633):
        // what stands between the message and the cut is Dure's own.
        let rows = cut_turn(
            "message-1",
            vec![
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "provider.claude".into(),
                    kind: "provider_user_message".into(),
                    value: json!({ "clientMessageId": "message-1" }),
                },
                provider_ended(),
            ],
        );

        let cut = untold_cut(&rows, &session(), NOW).unwrap();

        assert_eq!(
            cut.unread,
            Some(AgentClientMessageIdV1::new("message-1").unwrap())
        );
        assert_eq!(cut.step, None);
    }

    #[test]
    fn a_message_is_not_unread_unless_its_providers_process_ended_with_nothing_done() {
        // A provider Dure lost, or stopped after it refused to attach, may
        // have worked where Dure could not read it.
        let lost = cut_turn("message-1", Vec::new());
        assert_eq!(untold_cut(&lost, &session(), NOW).unwrap().unread, None);
        // So may one whose session Dure ended itself: it could not follow
        // the provider's output, lost its relay, could not start it, or
        // closed it as planned.
        for detail in [
            Some(r#"{"reason":"sdk_stream_failed:message_invalid"}"#),
            Some(r#"{"reason":"relay_transport_error"}"#),
            Some(r#"{"reason":"process_exit_invalid"}"#),
            Some(r#"{"reason":"runtime_start_failed"}"#),
            Some("not an exit status"),
            None,
        ] {
            let rows = cut_turn(
                "message-1",
                vec![lifecycle(
                    AgentTimelineLifecycleStateV1::SessionExited,
                    detail,
                )],
            );
            assert_eq!(
                untold_cut(&rows, &session(), NOW).unwrap().unread,
                None,
                "{detail:?}"
            );
        }
        // A process that ended by itself has a code in place of a signal.
        let rows = cut_turn(
            "message-1",
            vec![lifecycle(
                AgentTimelineLifecycleStateV1::SessionExited,
                Some(r#"{"code":1,"signal":null}"#),
            )],
        );
        assert!(untold_cut(&rows, &session(), NOW).unwrap().unread.is_some());

        for more in [
            // What the provider said, thought, ran, was writing, or planned.
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "On it.".into(),
            },
            AgentTimelineItemBodyV1::Reasoning {
                text: "The tests first.".into(),
            },
            command("cargo test", AgentTimelineToolStateV1::Running),
            AgentTimelineItemBodyV1::ToolInput {
                json_text: r#"{"command":"#.into(),
            },
            AgentTimelineItemBodyV1::Plan {
                value: json!({ "steps": [] }),
            },
            // A second message, steered into the turn.
            person("also run clippy"),
        ] {
            let held = format!("{more:?}");
            let rows = cut_turn("message-1", vec![more, provider_ended()]);
            assert_eq!(
                untold_cut(&rows, &session(), NOW).unwrap().unread,
                None,
                "{held}"
            );
        }

        // Its start is past the rows read: what else it held is not known.
        let rows = cut_turn("message-1", vec![provider_ended()]);
        assert_eq!(
            untold_cut(&rows[1..], &session(), NOW).unwrap().unread,
            None
        );
    }

    #[test]
    fn the_last_step_is_one_line_of_about_200_characters_cut_on_a_word() {
        let long = format!("cargo test {}", "--package dure-control-plane\n".repeat(12));

        let line = one_line(&long, STEP_CHARS);

        assert!(!line.contains('\n'));
        assert!(line.chars().count() <= STEP_CHARS + 1);
        // The 200th character falls in the 7th "--package dure-": the cut
        // comes before that word.
        assert!(line.ends_with("dure-control-plane --package…"), "{line}");
        assert_eq!(
            one_line("cargo   test\n-p x", STEP_CHARS),
            "cargo test -p x"
        );
        assert_eq!(one_line(&"x".repeat(300), 200).chars().count(), 201);
    }
}
