//! Whether a failed turn may be sent again: only when it holds nothing but the
//! message that opened it.
//!
//! The desktop chat reads the same rule from what it shows: the turn's rows
//! (`onlyItsMessage` in `src/lib/agents/chat/agentChatProjection.ts`, held
//! with this one to `testdata/failed-turn-resend-v1.json`) and an answer the
//! failure cut off (`src/lib/agents/chat/failedTurnResend.ts`). The store
//! gives a message again by this rule too, when it replaces a runtime whose
//! provider ended in the turn ([`cut_turn_left_its_message_unread`]).

use super::{
    AGENT_PROVIDER_ERROR_CODE_V1, AgentConversationSummaryV1, AgentTimelineItemBodyV1,
    AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1, AgentTimelineLiveTextV1,
    AgentTimelineMessageRoleV1, AgentTimelineRowV1,
};

/// Whether `rows` show the whole turn that failed at `failure`, and it holds
/// only the person's message that opened it. Sending that message again would
/// otherwise repeat work the agent had begun, or leave out what else the turn
/// was given.
///
/// `live_text` is the page's: a failure that cuts an answer off leaves what
/// was written of it there, with no row. What the provider said about the
/// failure itself is not work; any body this does not name is.
#[must_use]
pub fn failed_turn_holds_only_its_message(
    rows: &[AgentTimelineRowV1],
    live_text: &[AgentTimelineLiveTextV1],
    failure: &AgentTimelineItemIdV1,
) -> bool {
    if !live_text.is_empty() {
        return false;
    }
    let Some(end) = rows.iter().position(|row| &row.item.item_id == failure) else {
        return false;
    };
    let prompt = rows[end].item.client_message_id.as_ref();
    let mut message = false;
    for row in rows[..end].iter().rev() {
        if AgentConversationSummaryV1::read(&row.item.body).is_some() {
            return false;
        }
        match &row.item.body {
            // The store writes the start before the message. One a runtime
            // repeats after it does not open the turn.
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            } if message => return true,
            AgentTimelineItemBodyV1::Lifecycle {
                state:
                    AgentTimelineLifecycleStateV1::TurnCompleted
                    | AgentTimelineLifecycleStateV1::TurnFailed
                    | AgentTimelineLifecycleStateV1::TurnCanceled,
                ..
            } => return false,
            AgentTimelineItemBodyV1::Lifecycle { .. }
            | AgentTimelineItemBodyV1::QueuedInput { .. }
            | AgentTimelineItemBodyV1::ProviderEvidence { .. } => {}
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == AGENT_PROVIDER_ERROR_CODE_V1
                    && prompt.is_some()
                    && row.item.client_message_id.as_ref() == prompt => {}
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } if !message => message = true,
            _ => return false,
        }
    }
    false
}

/// Whether the turn its runtime's replacement cut at `failure` left the
/// message that began it unread (#3633): `rows` hold the exit status of its
/// provider's process in that turn, and nothing else but the message
/// ([`failed_turn_holds_only_its_message`]).
///
/// The provider's host tells the exit of the provider's process after what
/// it read of the provider's output, so the provider did nothing with the
/// message that Dure could read, and one that froze before it ended never
/// read it. A provider Dure lost or stopped has no exit status, and may have
/// worked unread.
#[must_use]
pub fn cut_turn_left_its_message_unread(
    rows: &[AgentTimelineRowV1],
    failure: &AgentTimelineItemIdV1,
) -> bool {
    let Some(end) = rows.iter().position(|row| &row.item.item_id == failure) else {
        return false;
    };
    let ended = rows[..end]
        .iter()
        .rev()
        .take_while(|row| {
            !matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                }
            )
        })
        .any(|row| {
            matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionExited,
                    detail,
                } if process_exit(detail.as_deref())
            )
        });
    ended && failed_turn_holds_only_its_message(rows, &[], failure)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentClientMessageIdV1, AgentTimelineCursorV1, AgentTimelineEpochV1,
        AgentTimelineItemDraftV1, AgentTimelineToolStateV1, AgentTurnIdV1,
    };
    use serde::Deserialize;
    use serde_json::json;

    /// The table, read past its `about` line.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        schema_version: u32,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        case: String,
        rows: Vec<AgentTimelineRowV1>,
        only_its_message: bool,
    }

    #[test]
    fn a_failed_turn_holds_only_its_message_as_the_shared_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../testdata/failed-turn-resend-v1.json"))
                .expect("the vectors read");
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            let failure = &case.rows.last().expect("a failure row").item.item_id;
            assert_eq!(
                failed_turn_holds_only_its_message(&case.rows, &[], failure),
                case.only_its_message,
                "{}",
                case.case
            );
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

    /// The row in which a provider's host says the provider's process ended.
    fn provider_ended() -> AgentTimelineItemBodyV1 {
        lifecycle(
            AgentTimelineLifecycleStateV1::SessionExited,
            Some(r#"{"code":null,"signal":"SIGKILL"}"#),
        )
    }

    /// A turn that held `steps` when its runtime's replacement cut it, as
    /// the store records one: its start, the message that began it, the
    /// steps and the cut. The cut is the last row.
    fn cut_turn(steps: Vec<AgentTimelineItemBodyV1>) -> Vec<AgentTimelineRowV1> {
        let mut bodies = vec![
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
            person("run the tests"),
        ];
        bodies.extend(steps);
        bodies.push(lifecycle(
            AgentTimelineLifecycleStateV1::TurnFailed,
            Some("runtime_replaced"),
        ));
        bodies
            .into_iter()
            .zip(1..)
            .map(|(body, sequence)| AgentTimelineRowV1 {
                cursor: AgentTimelineCursorV1 {
                    epoch: AgentTimelineEpochV1::new("timeline-cut").unwrap(),
                    sequence,
                },
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(format!("item-{sequence}")).unwrap(),
                    turn_id: Some(AgentTurnIdV1::new("message-1").unwrap()),
                    client_message_id: Some(AgentClientMessageIdV1::new("message-1").unwrap()),
                    provider_message_id: None,
                    body,
                    created_at_ms: 1_000,
                },
            })
            .collect()
    }

    fn unread(rows: &[AgentTimelineRowV1]) -> bool {
        let cut = &rows.last().expect("the cut").item.item_id;
        cut_turn_left_its_message_unread(rows, cut)
    }

    #[test]
    fn a_message_its_provider_ended_without_doing_anything_with_is_unread() {
        // The provider froze as the message came and was killed (#3633):
        // what stands between the message and the cut is Dure's own.
        let rows = cut_turn(vec![
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: "provider_user_message".into(),
                value: json!({ "clientMessageId": "message-1" }),
            },
            provider_ended(),
        ]);
        assert!(unread(&rows));
        // Input queued behind it while its provider was gone is Dure's too.
        let rows = cut_turn(vec![
            provider_ended(),
            AgentTimelineItemBodyV1::QueuedInput {
                state: crate::AgentQueuedTurnStateV1::Queued,
            },
        ]);
        assert!(unread(&rows));
        // A process that ended by itself has a code in place of a signal.
        let rows = cut_turn(vec![lifecycle(
            AgentTimelineLifecycleStateV1::SessionExited,
            Some(r#"{"code":1,"signal":null}"#),
        )]);
        assert!(unread(&rows));
    }

    #[test]
    fn a_message_is_not_unread_unless_its_providers_process_ended_with_nothing_done() {
        // A provider Dure lost, or stopped after it refused to attach, may
        // have worked where Dure could not read it.
        assert!(!unread(&cut_turn(Vec::new())));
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
            let rows = cut_turn(vec![lifecycle(
                AgentTimelineLifecycleStateV1::SessionExited,
                detail,
            )]);
            assert!(!unread(&rows), "{detail:?}");
        }

        for more in [
            // What the provider said, thought, ran, was writing, or planned.
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "On it.".into(),
            },
            AgentTimelineItemBodyV1::Reasoning {
                text: "The tests first.".into(),
            },
            AgentTimelineItemBodyV1::Tool {
                tool_call_id: "call-1".into(),
                name: "Bash".into(),
                state: AgentTimelineToolStateV1::Running,
                input: Some(json!({ "command": "cargo test" })),
                output: None,
            },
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
            let rows = cut_turn(vec![more, provider_ended()]);
            assert!(!unread(&rows), "{held}");
        }

        // The exit of an earlier turn's provider is not this turn's.
        let mut rows = cut_turn(Vec::new());
        rows.insert(
            0,
            AgentTimelineRowV1 {
                cursor: AgentTimelineCursorV1 {
                    epoch: AgentTimelineEpochV1::new("timeline-cut").unwrap(),
                    sequence: 0,
                },
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("item-0").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: provider_ended(),
                    created_at_ms: 900,
                },
            },
        );
        assert!(!unread(&rows));
        // Its start is past the rows read, or the cut is not among them.
        let rows = cut_turn(vec![provider_ended()]);
        assert!(!unread(&rows[1..]));
        assert!(!cut_turn_left_its_message_unread(
            &rows[..rows.len() - 1],
            &rows.last().unwrap().item.item_id
        ));
    }
}
