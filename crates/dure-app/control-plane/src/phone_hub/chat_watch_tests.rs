use super::*;
use dure_phone_hub::attention;
use serde_json::Value;

/// The state of the agent `agent`, as the feed reads it.
pub(crate) fn activity(agent: &str, attention: Option<(&'static str, &str)>) -> AgentActivityV1 {
    AgentActivityV1 {
        agent_id: AgentIdV1::new(agent).unwrap(),
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        lifecycle: ActivityLifecycle::Running,
        activity: "waiting",
        attention: attention.map_or("none", |(attention, _)| attention),
        attention_id: attention.map(|(_, id)| id.to_owned()),
        attention_since_ms: None,
        compacting_since_ms: None,
        quiet_since_ms: None,
        held_until_ms: None,
        turn_failure: None,
        timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
        turn_completed_sequence: "0".to_owned(),
        background_work: None,
        reason_code: None,
        reason_check: None,
        wait_kind: None,
        cloud_turn_unconfirmed: false,
        at_limit: false,
    }
}

fn states(news: &[ChatNews]) -> Vec<String> {
    news.iter()
        .map(|news| match news {
            ChatNews::Shows(shown) => format!("{} {}", shown.agent_id.as_str(), shown.attention),
            ChatNews::Left(agent) => format!("{} left", agent.as_str()),
            ChatNews::Listed(listed) => {
                let agents: Vec<&str> = listed.agents.iter().map(AgentIdV1::as_str).collect();
                format!("listed {} {}", agents.join("+"), listed.complete)
            }
        })
        .collect()
}

fn taken(waiting: &mut Waiting) -> Vec<String> {
    let news: Vec<ChatNews> = std::iter::from_fn(|| waiting.take()).collect();
    states(&news)
}

/// The desktop names the same event alike (`src/lib/agents/chatEventIds.test.ts`),
/// or a phone is told it twice.
#[test]
fn a_chat_event_is_named_as_the_desktop_names_it() {
    let table: Value = serde_json::from_str(include_str!(
        "../../../phone-hub/testdata/chat-event-ids-v1.json"
    ))
    .unwrap();
    assert_eq!(table["chatEventIdsVersion"], 1);
    for case in table["cases"].as_array().unwrap() {
        let shown = &case["activity"];
        let text = |field: &str| shown[field].as_str().unwrap();
        let state = AgentActivityV1 {
            agent_id: AgentIdV1::new(text("agentId")).unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new(text("interactionSessionId"))
                .unwrap(),
            lifecycle: ActivityLifecycle::Running,
            activity: "waiting",
            attention: match text("attention") {
                "none" => "none",
                "approval_required" => "approval_required",
                "input_required" => "input_required",
                "error" => "error",
                other => panic!("{other}"),
            },
            attention_id: shown["attentionId"].as_str().map(str::to_owned),
            attention_since_ms: None,
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            turn_failure: None,
            timeline_epoch: AgentTimelineEpochV1::new(text("timelineEpoch")).unwrap(),
            turn_completed_sequence: text("turnCompletedSequence").to_owned(),
            background_work: None,
            reason_code: None,
            reason_check: None,
            wait_kind: None,
            cloud_turn_unconfirmed: false,
            at_limit: false,
        };
        let (reading, _) = reading(&state);
        let (due, _) = attention::due(&reading, None);
        let event_id = due.map(|episode| {
            episode.event_id(
                &format!("hmux:{}", state.agent_id.as_str()),
                &reading.terminal_epoch,
            )
        });
        assert_eq!(
            event_id.as_deref(),
            case["eventId"].as_str(),
            "{}",
            case["name"]
        );
    }
}

/// The watch takes the newest state of each agent, however many came while it
/// was busy, and hears of a list once it went through its agents.
#[test]
fn only_the_newest_state_of_an_agent_waits() {
    let mut waiting = Waiting::default();
    let snapshot = vec![activity("a", None), activity("b", None)];
    waiting.add(ActivityEvent::Snapshot(snapshot), true);
    for request in ["request-1", "request-2"] {
        let changes = vec![activity("b", Some(("approval_required", request)))];
        let removed = Vec::new();
        waiting.add(ActivityEvent::Changes { changes, removed }, true);
    }
    let Some(ChatNews::Shows(first)) = waiting.take() else {
        panic!("a comes first");
    };
    assert_eq!(first.agent_id.as_str(), "a");
    let Some(ChatNews::Shows(second)) = waiting.take() else {
        panic!("then b");
    };
    assert_eq!(second.attention_id.as_deref(), Some("request-2"));
    assert_eq!(taken(&mut waiting), ["listed a+b true"]);
    assert_eq!(taken(&mut waiting), Vec::<String>::new());
}

/// An agent that joins, or leaves, while the list still waits for the ones
/// before it: the list is told as of then, so it drops nothing of the new one.
#[test]
fn a_waiting_list_follows_who_joins_and_leaves() {
    let mut waiting = Waiting::default();
    let snapshot = vec![activity("a", None), activity("b", None)];
    waiting.add(ActivityEvent::Snapshot(snapshot), true);
    assert!(matches!(waiting.take(), Some(ChatNews::Shows(_))));
    let changes = vec![activity("c", Some(("approval_required", "request-1")))];
    let removed = vec![AgentIdV1::new("a").unwrap()];
    waiting.add(ActivityEvent::Changes { changes, removed }, true);
    assert_eq!(
        taken(&mut waiting),
        ["a left", "b none", "c approval_required", "listed b+c true"]
    );
}

/// After dropped announcements the list is newer than all that waited, also
/// for an agent it no longer holds.
#[test]
fn a_new_list_replaces_what_waited() {
    let mut waiting = Waiting::default();
    let changes = vec![activity("a", Some(("input_required", "question-1")))];
    let removed = vec![AgentIdV1::new("c").unwrap()];
    waiting.add(ActivityEvent::Changes { changes, removed }, true);
    waiting.add(ActivityEvent::Snapshot(vec![activity("b", None)]), false);
    assert_eq!(taken(&mut waiting), ["b none", "listed b false"]);
    let changes = Vec::new();
    let removed = vec![AgentIdV1::new("b").unwrap()];
    waiting.add(ActivityEvent::Changes { changes, removed }, false);
    assert_eq!(taken(&mut waiting), ["b left"]);
}

#[test]
fn chat_turn_failure_carries_only_the_activity_feeds_safe_fields() {
    let mut failed = activity("agent", Some(("error", "failed")));
    failed.turn_failure = Some(crate::agent_conversation_activity::TurnFailure {
        reason: dure_app::AgentTurnFailureReasonV1::ProviderError,
        cause: Some(dure_app::AgentTurnFailureCauseV1 {
            error: Some("private provider text".into()),
            status: Some(503),
            required_runtime_version: Some("2.1.0".into()),
        }),
    });
    assert_eq!(
        serde_json::json!(chat_activity(&failed).turn_failure),
        serde_json::json!({"reason":"provider_error", "status":503, "requiredRuntimeVersion":"2.1.0"})
    );
}
