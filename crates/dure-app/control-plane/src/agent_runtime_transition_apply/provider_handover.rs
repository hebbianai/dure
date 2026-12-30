//! Reads the conversation an Agent moved to another provider had, for what
//! [`handover`] tells that provider (#2857).

use dure_agent_transcripts::handover::{self, MESSAGES};
use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeSelectionV1, AgentTimelineCursorV1,
    AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore as _,
    MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use dure_provider_profile::transcript;

use super::ServiceState;

/// The pages of the conversation it reads back for the person's messages.
const PAGES: usize = 4;

/// The handover of the conversation `binding` now continues on its new
/// provider, read from its rows, the earlier provider's and any after them.
/// `None` when they can't be read: the move stands, and the new provider is
/// pointed to the transcript alone.
pub(super) async fn read(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<Vec<AgentTimelineItemBodyV1>> {
    let mut bodies = Vec::new();
    let mut cursor = None;
    for number in 1..=PAGES {
        let read = state
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: if cursor.is_some() {
                    AgentTimelineReadDirectionV1::Before
                } else {
                    AgentTimelineReadDirectionV1::Tail
                },
                cursor: cursor.clone(),
                limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
            })
            .await
            .ok()?;
        let AgentTimelineReadV1::Page { page } = read else {
            return None;
        };
        if page.binding.runtime != binding.runtime {
            return None;
        }
        let first: Option<AgentTimelineCursorV1> = page.rows.first().map(|row| row.cursor.clone());
        let more = page.has_more;
        bodies.splice(0..0, page.rows.into_iter().map(|row| row.item.body));
        let messages = bodies.iter().filter_map(handover::person_message).count();
        if !more || messages >= MESSAGES {
            break;
        }
        // A long turn can leave both its start and its request before the
        // oldest page. The failure still names the input the turn answered.
        if number == PAGES
            && messages == 0
            && let Some(markdown) = page.latest_failure.and_then(|failure| failure.user_input)
        {
            bodies.insert(
                0,
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown,
                },
            );
        }
        match first {
            Some(first) => cursor = Some(first),
            None => break,
        }
    }
    Some(bodies)
}

/// The same of the terminal conversation `source` had, from its provider's
/// transcript. `None` when that can't be read or holds nothing.
pub(super) async fn read_terminal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<Vec<AgentTimelineItemBodyV1>> {
    let roots = crate::agent_runtime_native_io::native_transcript_roots(state, source)
        .await
        .ok()?;
    let provider = source.provider_id.as_str().to_owned();
    let conversation = conversation.to_owned();
    let activity = tokio::task::spawn_blocking(move || {
        transcript::read_roots_activity(&roots, &provider, &conversation)
    })
    .await
    .ok()?
    .ok()?;
    let bodies = handover::transcript_bodies(activity);
    (!bodies.is_empty()).then_some(bodies)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_provider_move_continues_a_failed_turn_longer_than_the_handover_pages() {
    use crate::claude_sdk_host_client::{ClaudeDch1ProviderEvent, ClaudeDch1QueryIdentity};
    use crate::timeline_bridge_test_support::turn_intent;
    use crate::workflow_tests::provider_move_tests::{agent, fixture, go_on_with_codex, personal};
    use dure_app::{AgentInputOriginV1, AgentQueuedTurnStore as _};
    use serde_json::json;

    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    let binding = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    let session = &binding.interaction_session_id;
    let asked = turn_intent(
        &binding,
        "audit",
        "Review every invoice and report the discrepancies.",
    );
    state
        .store
        .record_agent_turn_intent(&asked, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();

    let identity = ClaudeDch1QueryIdentity {
        runtime_generation: binding.runtime.runtime_generation,
        query_epoch: binding.runtime.provider_epoch,
        relay_id: "relay".into(),
    };
    let mut sequence = 0;
    let mut event = async |kind: &str, payload| {
        sequence += 1;
        let event = ClaudeDch1ProviderEvent {
            sequence,
            kind: kind.into(),
            payload,
        };
        let commit = crate::claude_timeline_bridge::map_event(
            session,
            &identity,
            &event,
            crate::now_ms().unwrap(),
        )
        .unwrap();
        state
            .store
            .apply_agent_provider_event(&commit)
            .await
            .unwrap();
    };
    event(
        "user_message_accepted",
        json!({"clientMessageId": asked.client_message_id}),
    )
    .await;
    // Each read adds two rows, pushing the start and the request off the oldest page.
    let reads = PAGES * MAX_AGENT_TIMELINE_PAGE_ITEMS_V1 / 2;
    for n in 1..=reads {
        let mut call = json!({
            "providerMessageId": format!("message-{n}"), "parentToolUseId": null,
            "toolCallId": format!("read-{n}"), "name": "Read",
            "input": {"file_path": format!("invoice-{n}")}
        });
        event("tool_started", call.clone()).await;
        call["isError"] = json!(false);
        call["output"] = json!("Paid");
        event("tool_result", call).await;
    }
    event(
        "turn_failed",
        json!({"clientMessageId": asked.client_message_id, "reason": "usage_limit"}),
    )
    .await;

    super::apply(
        state,
        "move-at-limit",
        go_on_with_codex(&fixture.codex_login),
    )
    .await
    .unwrap();
    let queued = state
        .store
        .read_queued_agent_turns(session, 0)
        .await
        .unwrap();
    let kept = state
        .agent_conversations
        .kept(session, &queued.inputs[0].client_message_id)
        .await
        .unwrap()
        .unwrap();
    let told = &kept.intent().input;
    assert!(
        told.contains("Go on from where the last turn stopped."),
        "{told}"
    );
    assert_eq!(told.matches(&asked.input).count(), 1);
    assert!(told.contains(&format!("[done] Read: invoice-{reads}")));
    assert!(told.contains("Paid"));
}
