//! Whether a failed turn may be sent again: only when it holds nothing but the
//! message that opened it.
//!
//! The desktop chat reads the same rule from what it shows: the turn's rows
//! (`onlyItsMessage` in `src/lib/agents/chat/agentChatProjection.ts`, held
//! with this one to `testdata/failed-turn-resend-v1.json`) and an answer the
//! failure cut off (`src/lib/agents/chat/failedTurnResend.ts`). The phone
//! hub and the desktop chat read a turn as its reader shows it, without the
//! rows [`InputShownOnce`] leaves out. The store
//! gives messages again by what a turn held too, when it replaces a runtime
//! whose provider ended in the turn ([`cut_turn_unread_messages`]), and
//! reads the rows as they are stored.
//! Where no exit status says that they went unread, Dure's notice of the cut
//! gives them ([`cut_turn_only_messages`]).

use std::collections::BTreeSet;

use super::{
    AGENT_INPUT_UNCONFIRMED_ERROR_CODE, AGENT_PROMPT_STATE_EVIDENCE_KIND_V1,
    AGENT_PROVIDER_ERROR_CODE_V1, AgentConversationSummaryV1, AgentPromptStateV1,
    AgentTimelineItemBodyV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineLiveTextV1, AgentTimelineMessageRoleV1, AgentTimelineRowV1, InputShownOnce,
    prompt_take_up::prompt_state,
};
use crate::AgentClientMessageIdV1;

/// The person's message that opened the turn that failed at `failure`, where
/// `rows` show the whole turn and it holds nothing else. Sending that message
/// again would otherwise repeat work the agent had begun, or leave out what
/// else the turn was given. Where the failure names its message's ID, the
/// message is the one under that ID.
///
/// `live_text` is the page's: a failure that cuts an answer off leaves what
/// was written of it there, with no row. What the provider said about the
/// failure itself is not work; any body this does not name is.
///
/// `shown` is what a reader shows of `rows` once, and a row it leaves out is
/// not counted. A follow-up whose steer its provider refused stands in the
/// journal of the turn it joined, and waits, or waited, in the queue instead.
/// What a cut turn held and Dure gave again shows where it waits or ran.
#[must_use]
pub fn failed_turn_only_message<'a>(
    rows: &'a [AgentTimelineRowV1],
    live_text: &[AgentTimelineLiveTextV1],
    failure: &AgentTimelineItemIdV1,
    shown: &InputShownOnce,
) -> Option<&'a str> {
    if !live_text.is_empty() {
        return None;
    }
    let end = rows.iter().position(|row| &row.item.item_id == failure)?;
    let prompt = rows[end].item.client_message_id.as_ref();
    let mut message = None;
    for row in rows[..end]
        .iter()
        .rev()
        .filter(|row| !shown.leaves_out(row))
    {
        match &row.item.body {
            // The store writes the start before the message. One a runtime
            // repeats after it does not open the turn.
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            } if message.is_some() => return message,
            // The message under the failure's own ID opened the turn. Any
            // other is more than that: one steered in, also after a start
            // its runtime repeated.
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown,
            } if message.is_none()
                && prompt
                    .is_none_or(|prompt| row.item.client_message_id.as_ref() == Some(prompt)) =>
            {
                message = Some(markdown.as_str());
            }
            _ if no_work(row, prompt) => {}
            _ => return None,
        }
    }
    None
}

/// Whether `row` is none of a turn's work: a state of the session, the turn
/// or the queue, what a provider's host recorded of the provider, or what the
/// provider said about the failure of the turn `prompt` began. The end of a
/// turn is none of these, and neither is a compaction's summary.
fn no_work(row: &AgentTimelineRowV1, prompt: Option<&AgentClientMessageIdV1>) -> bool {
    match &row.item.body {
        AgentTimelineItemBodyV1::Lifecycle {
            state:
                AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        } => false,
        AgentTimelineItemBodyV1::Lifecycle { .. } | AgentTimelineItemBodyV1::QueuedInput { .. } => {
            true
        }
        body @ AgentTimelineItemBodyV1::ProviderEvidence { .. } => {
            AgentConversationSummaryV1::read(body).is_none()
        }
        AgentTimelineItemBodyV1::Error { code, .. } => {
            (code == AGENT_PROVIDER_ERROR_CODE_V1 || code.starts_with("cloud_"))
                && prompt.is_some()
                && row.item.client_message_id.as_ref() == prompt
        }
        _ => false,
    }
}

/// Whether `row` is Dure's word that the delivery of a message that joined
/// the turn `prompt` began could not be confirmed (#4301): none of that
/// turn's work. Under `prompt` itself it stays what it was: that turn may
/// have run where Dure could not read it.
fn unconfirmed_steer(row: &AgentTimelineRowV1, prompt: &AgentClientMessageIdV1) -> bool {
    let of = row.item.client_message_id.as_ref();
    matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
        if code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        && of.is_some_and(|of| of != prompt)
}

/// Whether `row` says that the provider has the message `prompt` after all,
/// where its start had been left unconfirmed: Dure does not give that message
/// again by itself either.
fn confirmed_start(row: &AgentTimelineRowV1, prompt: &AgentClientMessageIdV1) -> bool {
    matches!(&row.item.body, AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, .. }
        if namespace == "dure.delivery" && kind == "confirmed")
        && row.item.client_message_id.as_ref() == Some(prompt)
}

/// What the turn its runtime's replacement cut at a failure row held, where
/// its rows show all of it and nothing but its messages.
struct CutTurnMessages<'a> {
    /// Its messages, oldest first, each with its row's body: the one that
    /// began it, then those steered into it since.
    messages: Vec<(&'a AgentClientMessageIdV1, &'a AgentTimelineItemBodyV1)>,
    /// Whether the rows hold the exit status of its provider's process,
    /// after the turn's last start.
    ended: bool,
    /// The prompts its provider dropped, by its newest word of each.
    dropped: BTreeSet<&'a AgentClientMessageIdV1>,
}

impl<'a> CutTurnMessages<'a> {
    /// `None` for a turn that held anything else, one whose rows do not
    /// reach back to its start, and one whose provider dropped the message
    /// that began it: what followed a message is not given without it.
    fn read(rows: &'a [AgentTimelineRowV1], failure: &AgentTimelineItemIdV1) -> Option<Self> {
        let end = rows.iter().position(|row| &row.item.item_id == failure)?;
        let prompt = rows[end].item.client_message_id.as_ref()?;
        Self::from_start(&rows[..end], prompt)
    }

    fn from_start(rows: &'a [AgentTimelineRowV1], prompt: &AgentClientMessageIdV1) -> Option<Self> {
        // The store writes a turn's start before its message, under that
        // message's ID. A start its runtime repeats comes after it, and may
        // follow a steered message: the walk back from the failure that
        // `failed_turn_only_message` makes would end there.
        let start = rows.iter().position(|row| {
            row.item.client_message_id.as_ref() == Some(prompt)
                && matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnStarted,
                        ..
                    }
                )
        })?;
        let mut turn = Self {
            messages: Vec::new(),
            ended: false,
            dropped: BTreeSet::new(),
        };
        for row in &rows[start + 1..] {
            match &row.item.body {
                body if input_given_again(body) => {
                    turn.messages
                        .push((row.item.client_message_id.as_ref()?, body));
                }
                // A turn its runtime started again did not end with a process
                // that exited before that.
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                } => turn.ended = false,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionExited,
                    detail,
                } if provider_process_exited(detail.as_deref()) => turn.ended = true,
                AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                    if kind == AGENT_PROMPT_STATE_EVIDENCE_KIND_V1 =>
                {
                    let Some(of) = row.item.client_message_id.as_ref() else {
                        continue;
                    };
                    if prompt_state(value) == Some(AgentPromptStateV1::Canceled) {
                        turn.dropped.insert(of);
                    } else {
                        turn.dropped.remove(of);
                    }
                }
                // A late refusal is neither work on the prompt nor a
                // follow-up to include when giving the turn again.
                AgentTimelineItemBodyV1::Error { code, .. }
                    if code == "agent_conversation_provider_failed" =>
                {
                    let refused = row.item.client_message_id.as_ref()?;
                    turn.messages.retain(|(id, _)| *id != refused);
                }
                _ if confirmed_start(row, prompt) => return None,
                _ if unconfirmed_steer(row, prompt) || no_work(row, Some(prompt)) => {}
                _ => return None,
            }
        }
        let began = turn.messages.first().is_some_and(|(id, _)| *id == prompt);
        (began && !turn.dropped.contains(prompt)).then_some(turn)
    }
}

/// The messages that the turn its runtime's replacement cut at `failure`
/// left unread (#3633), oldest first: the one that began it, then those
/// steered into it since. `rows` hold the exit status of its provider's
/// process in that turn, after the turn's last start, and nothing else but
/// those messages. Empty for any other turn.
///
/// A notice of Dure's own is such a message: the agent reads it as it reads
/// a person's, and one it never read is as lost. One of a kind this build
/// does not know is left as it is, and so is its turn.
///
/// The provider's host tells the exit of the provider's process after what
/// it read of the provider's output, so the provider did no work on these
/// messages that Dure could read, and one that froze before it ended never
/// read them. A provider Dure lost or stopped has no exit status, and may
/// have worked unread ([`cut_turn_only_messages`]).
///
/// What a provider said of a prompt it held
/// ([`AGENT_PROMPT_STATE_EVIDENCE_KIND_V1`]) is no work either. That it took
/// the prompt up says no more than its silence does of one it takes up at
/// once. A steered message it dropped is left out, and so is the whole turn
/// when it dropped the message that began it: what followed a message is not
/// given without it.
#[must_use]
pub fn cut_turn_unread_messages<'a>(
    rows: &'a [AgentTimelineRowV1],
    failure: &AgentTimelineItemIdV1,
) -> Vec<&'a AgentClientMessageIdV1> {
    unread_messages(CutTurnMessages::read(rows, failure))
}

/// An agent stop can leave the last turn open indefinitely. Its rows
/// start at the open turn's start and have no replacement failure row.
#[must_use]
pub fn stopped_turn_unread_messages(rows: &[AgentTimelineRowV1]) -> Vec<&AgentClientMessageIdV1> {
    let turn = rows
        .first()
        .and_then(|row| CutTurnMessages::from_start(rows, row.item.client_message_id.as_ref()?));
    unread_messages(turn)
}

fn unread_messages(turn: Option<CutTurnMessages<'_>>) -> Vec<&AgentClientMessageIdV1> {
    let Some(turn) = turn.filter(|turn| turn.ended) else {
        return Vec::new();
    };
    let unread = turn.messages.iter().map(|(id, _)| *id);
    unread.filter(|id| !turn.dropped.contains(id)).collect()
}

/// The person's messages of the turn its runtime's replacement cut at
/// `failure`, oldest first and each with its ID: the one that began it, then
/// those steered into it since. `rows` show the whole turn and it held
/// nothing else, no row and no text of the agent's (`live_text` is the
/// page's), so nothing shows that the agent began on them. Empty for any
/// other turn.
///
/// Unlike [`cut_turn_unread_messages`] this asks for no exit status of the
/// provider's process, so it does not say that the messages went unread.
/// Dure's notice of the cut gives them again in words that say so
/// ([`crate::cut_notice_with_messages`]). That notice is one input, which
/// holds every message of the turn or none: this is empty too for a turn
/// whose provider dropped a prompt, and for one that held a notice of Dure's
/// own, which waits again only as the notice it was.
#[must_use]
pub fn cut_turn_only_messages<'a>(
    rows: &'a [AgentTimelineRowV1],
    live_text: &[AgentTimelineLiveTextV1],
    failure: &AgentTimelineItemIdV1,
) -> Vec<(&'a AgentClientMessageIdV1, &'a str)> {
    if !live_text.is_empty() {
        return Vec::new();
    }
    let Some(turn) = CutTurnMessages::read(rows, failure).filter(|turn| turn.dropped.is_empty())
    else {
        return Vec::new();
    };
    let written = turn.messages.into_iter().map(|(id, body)| match body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown,
        } => Some((id, markdown.as_str())),
        _ => None,
    });
    written.collect::<Option<_>>().unwrap_or_default()
}

/// Whether `body` is input of a turn that Dure can give its agent again as
/// it was: a person's message, or a notice of Dure's own
/// ([`crate::AgentNoticeKindV1::given_again`]).
pub(super) fn input_given_again(body: &AgentTimelineItemBodyV1) -> bool {
    match body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            ..
        } => true,
        AgentTimelineItemBodyV1::Notice { notice, .. } => notice.kind.given_again(),
        _ => false,
    }
}

/// Whether `detail`, a `SessionExited` row's, is the exit status of the
/// provider's process, a code or a signal, as its host read it. A row with a
/// reason in its place says that Dure lost the provider, stopped it or could
/// not start it, and a planned close has no detail.
#[must_use]
pub fn provider_process_exited(detail: Option<&str>) -> bool {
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
        AgentTimelineCursorV1, AgentTimelineEpochV1, AgentTimelineItemDraftV1,
        AgentTimelineToolStateV1, AgentTurnIdV1,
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
            // As the desktop's test reads them: nothing waits in the queue
            // but what the rows say.
            let shown = crate::input_shown_once(&case.rows, std::iter::empty());
            assert_eq!(
                failed_turn_only_message(&case.rows, &[], failure, &shown).is_some(),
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

    /// The messages the cut turn `rows` end in left unread.
    fn unread(rows: &[AgentTimelineRowV1]) -> Vec<&str> {
        let cut = &rows.last().expect("the cut").item.item_id;
        cut_turn_unread_messages(rows, cut)
            .into_iter()
            .map(AgentClientMessageIdV1::as_str)
            .collect()
    }

    /// `rows` with the row at `index` as the message `id` names.
    fn steered(
        mut rows: Vec<AgentTimelineRowV1>,
        index: usize,
        id: &str,
    ) -> Vec<AgentTimelineRowV1> {
        rows[index].item.client_message_id = Some(AgentClientMessageIdV1::new(id).unwrap());
        rows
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
        assert_eq!(unread(&rows), ["message-1"]);
        // Input queued behind it while its provider was gone is Dure's too.
        let rows = cut_turn(vec![
            provider_ended(),
            AgentTimelineItemBodyV1::QueuedInput {
                state: crate::AgentQueuedTurnStateV1::Queued,
            },
        ]);
        assert_eq!(unread(&rows), ["message-1"]);
        // A process that ended by itself has a code in place of a signal.
        let rows = cut_turn(vec![lifecycle(
            AgentTimelineLifecycleStateV1::SessionExited,
            Some(r#"{"code":1,"signal":null}"#),
        )]);
        assert_eq!(unread(&rows), ["message-1"]);
    }

    #[test]
    fn a_stopped_turn_needs_the_same_evidence_before_a_runtime_replacement() {
        let rows = steered(
            cut_turn(vec![person("also run clippy"), provider_ended()]),
            2,
            "message-2",
        );
        let (cut, open) = rows.split_last().unwrap();
        assert_eq!(
            stopped_turn_unread_messages(open),
            cut_turn_unread_messages(&rows, &cut.item.item_id)
        );
        assert!(stopped_turn_unread_messages(&open[..open.len() - 1]).is_empty());
    }

    #[test]
    fn messages_steered_into_the_turn_are_unread_with_the_one_that_began_it() {
        // Two more messages came while the provider was frozen (#3633).
        let rows = cut_turn(vec![
            person("also run clippy"),
            person("and the docs"),
            provider_ended(),
        ]);
        let rows = steered(steered(rows, 2, "message-2"), 3, "message-3");
        assert_eq!(unread(&rows), ["message-1", "message-2", "message-3"]);
        // A start its runtime wrote again between them is the same turn's.
        let rows = cut_turn(vec![
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
            person("also run clippy"),
            provider_ended(),
        ]);
        assert_eq!(
            unread(&steered(rows, 3, "message-2")),
            ["message-1", "message-2"]
        );
        // What the provider did between them is work, and so is a message
        // that has no ID to wait again under: nothing of the turn is unread.
        let rows = cut_turn(vec![
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "On it.".into(),
            },
            person("also run clippy"),
            provider_ended(),
        ]);
        assert!(unread(&steered(rows, 3, "message-2")).is_empty());
        let mut rows = cut_turn(vec![person("also run clippy"), provider_ended()]);
        rows[2].item.client_message_id = None;
        assert!(unread(&rows).is_empty());
        // Neither is a turn whose rows do not hold the message that began
        // it: what followed a message is not given without it.
        let rows = cut_turn(vec![provider_ended()]);
        assert!(unread(&steered(rows, 1, "message-2")).is_empty());
    }

    /// Dure's own notice, which the agent reads as input.
    fn notice() -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Notice {
            notice: crate::AgentNoticeV1::account_move(crate::AgentTurnFailureReasonV1::UsageLimit),
            markdown: "Your conversation moved to another account. Continue.".into(),
        }
    }

    #[test]
    fn a_notice_of_dures_is_unread_like_a_message() {
        // Dure's notice began the turn, and the person's message joined it
        // while the provider was frozen (#3633).
        let mut rows = cut_turn(vec![person("also run clippy"), provider_ended()]);
        rows[1].item.body = notice();
        assert_eq!(
            unread(&steered(rows, 2, "message-2")),
            ["message-1", "message-2"]
        );
        // A notice that joined the person's turn.
        let rows = cut_turn(vec![notice(), provider_ended()]);
        assert_eq!(
            unread(&steered(rows, 2, "message-2")),
            ["message-1", "message-2"]
        );
        // What the provider did on a notice is work, as on a message.
        let mut rows = cut_turn(vec![
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "On it.".into(),
            },
            provider_ended(),
        ]);
        rows[1].item.body = notice();
        assert!(unread(&rows).is_empty());
        // A provider Dure lost has no exit status: it may have read the notice.
        let mut rows = cut_turn(vec![lifecycle(
            AgentTimelineLifecycleStateV1::SessionExited,
            Some(r#"{"reason":"provider_lost"}"#),
        )]);
        rows[1].item.body = notice();
        assert!(unread(&rows).is_empty());
        // A notice of a kind a newer Dure wrote is left as it is, and so is
        // its turn: this build cannot keep it the notice it was.
        let mut rows = cut_turn(vec![provider_ended()]);
        rows[1].item.body = AgentTimelineItemBodyV1::Notice {
            notice: serde_json::from_value(json!({
                "kind": "later_kind",
                "parts": [],
                "revision": "later",
                "summary": "Something happened.",
            }))
            .unwrap(),
            markdown: "Something happened.".into(),
        };
        assert!(unread(&rows).is_empty());
    }

    /// What the provider said of `message`, a prompt it held.
    fn held(mut row: AgentTimelineRowV1, message: &str, state: &str) -> AgentTimelineRowV1 {
        row.item.client_message_id = Some(AgentClientMessageIdV1::new(message).unwrap());
        row.item.body = AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.claude".into(),
            kind: AGENT_PROMPT_STATE_EVIDENCE_KIND_V1.into(),
            value: json!({ "state": state }),
        };
        row
    }

    #[test]
    fn a_message_its_provider_dropped_is_not_unread() {
        // The turn of two messages, with what the provider said of each in
        // the rows between them and its end.
        let said = |states: &[(&str, &str)]| {
            let mut steps = vec![person("also run clippy")];
            steps.extend(states.iter().map(|_| person("")));
            steps.push(provider_ended());
            let mut rows = steered(cut_turn(steps), 2, "message-2");
            for (at, (message, state)) in states.iter().enumerate() {
                rows[3 + at] = held(rows[3 + at].clone(), message, state);
            }
            rows
        };
        // It held the steered message, and took it up: no work on record.
        let rows = said(&[("message-2", "waiting"), ("message-2", "started")]);
        assert_eq!(unread(&rows), ["message-1", "message-2"]);
        // It dropped the steered message.
        let rows = said(&[("message-2", "waiting"), ("message-2", "canceled")]);
        assert_eq!(unread(&rows), ["message-1"]);
        // It dropped the message that began the turn.
        let rows = said(&[("message-1", "waiting"), ("message-1", "canceled")]);
        assert!(unread(&rows).is_empty());
    }

    #[test]
    fn dures_word_that_a_steered_message_is_unconfirmed_is_no_work() {
        // A follow-up joined the turn and its steer got no answer (#4301):
        // Dure wrote under it that its delivery could not be confirmed.
        let unconfirmed = || AgentTimelineItemBodyV1::Error {
            code: crate::AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into(),
            message: "Message delivery could not be confirmed.".into(),
        };
        let rows = cut_turn(vec![
            person("also run clippy"),
            unconfirmed(),
            provider_ended(),
        ]);
        let rows = steered(steered(rows, 2, "message-2"), 3, "message-2");
        // Which of them waits again is the store's to say: one whose
        // provider never acknowledged it does not.
        assert_eq!(unread(&rows), ["message-1", "message-2"]);
        // Under the message that began the turn it stays what it was: the
        // turn may have run where Dure could not read it.
        let rows = cut_turn(vec![unconfirmed(), provider_ended()]);
        assert!(unread(&rows).is_empty());
    }

    #[test]
    fn a_message_is_not_unread_unless_its_providers_process_ended_with_nothing_done() {
        // A provider Dure lost, or stopped after it refused to attach, may
        // have worked where Dure could not read it.
        assert!(unread(&cut_turn(Vec::new())).is_empty());
        // So may one whose runtime started the turn again after a process
        // ended.
        let rows = cut_turn(vec![
            provider_ended(),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
        ]);
        assert!(unread(&rows).is_empty());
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
            assert!(unread(&rows).is_empty(), "{detail:?}");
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
        ] {
            let held = format!("{more:?}");
            let rows = cut_turn(vec![more, provider_ended()]);
            assert!(unread(&rows).is_empty(), "{held}");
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
        assert!(unread(&rows).is_empty());
        // Its start is past the rows read, or the cut is not among them.
        let rows = cut_turn(vec![provider_ended()]);
        assert!(unread(&rows[1..]).is_empty());
        assert!(
            cut_turn_unread_messages(&rows[..rows.len() - 1], &rows.last().unwrap().item.item_id)
                .is_empty()
        );
    }

    /// The person's messages that the cut turn `rows` end in held, when it
    /// held nothing else, each with its ID.
    fn alone(rows: &[AgentTimelineRowV1]) -> Vec<(&str, &str)> {
        let cut = &rows.last().expect("the cut").item.item_id;
        cut_turn_only_messages(rows, &[], cut)
            .into_iter()
            .map(|(id, text)| (id.as_str(), text))
            .collect()
    }

    #[test]
    fn a_cut_turn_of_nothing_but_messages_holds_them_with_no_exit_status() {
        // Dure only lost the provider (#3633): nothing says that it read the
        // message, and nothing that it began on it.
        assert_eq!(
            alone(&cut_turn(Vec::new())),
            [("message-1", "run the tests")]
        );
        let both = [
            ("message-1", "run the tests"),
            ("message-2", "also run clippy"),
        ];
        let rows = cut_turn(vec![person("also run clippy")]);
        assert_eq!(alone(&steered(rows, 2, "message-2")), both);
        // The same turn of a provider whose process ended.
        let rows = cut_turn(vec![person("also run clippy"), provider_ended()]);
        assert_eq!(alone(&steered(rows, 2, "message-2")), both);
        // The provider held the steered message, and took it up.
        let mut rows = steered(
            cut_turn(vec![person("also run clippy"), person("")]),
            2,
            "message-2",
        );
        rows[3] = held(rows[3].clone(), "message-2", "started");
        assert_eq!(alone(&rows), both);
    }

    #[test]
    fn a_cut_turn_holds_only_messages_when_each_can_be_given_whole() {
        let two = |more: AgentTimelineItemBodyV1| {
            steered(
                cut_turn(vec![person("also run clippy"), more]),
                2,
                "message-2",
            )
        };
        // What the provider did is work.
        let rows = two(AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown: "On it.".into(),
        });
        assert!(alone(&rows).is_empty());
        // So is the start of an answer that has no row yet.
        let rows = cut_turn(Vec::new());
        let written = AgentTimelineLiveTextV1 {
            stream_id: crate::AgentTimelineStreamIdV1::new("stream-1").unwrap(),
            item_id: AgentTimelineItemIdV1::new("item-live").unwrap(),
            kind: crate::AgentTimelineTextKindV1::Assistant,
            text: "On".into(),
            turn_id: Some(AgentTurnIdV1::new("message-1").unwrap()),
            client_message_id: Some(AgentClientMessageIdV1::new("message-1").unwrap()),
            provider_message_id: crate::AgentProviderMessageIdV1::new("answer-1").unwrap(),
            updated_at_ms: 1_000,
        };
        let cut = &rows.last().unwrap().item.item_id;
        assert!(cut_turn_only_messages(&rows, &[written], cut).is_empty());
        // A notice of Dure's own waits again only as the notice it was,
        // whether it joined the turn or began it.
        assert!(alone(&two(notice())).is_empty());
        let mut rows = cut_turn(Vec::new());
        rows[1].item.body = notice();
        assert!(alone(&rows).is_empty());
        // A message its provider dropped is not given again, and the others
        // are not given without it.
        let mut rows = two(person(""));
        rows[3] = held(rows[3].clone(), "message-2", "canceled");
        assert!(alone(&rows).is_empty());
        rows[3] = held(rows[3].clone(), "message-1", "canceled");
        assert!(alone(&rows).is_empty());
        // Neither is a turn whose rows do not reach back to its start.
        assert!(alone(&cut_turn(Vec::new())[1..]).is_empty());
    }
}
