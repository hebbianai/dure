use super::*;
use crate::conversation::{ConversationError, ConversationRefusal, HUB_CONVERSATION_VERSION};

/// The desktop's clock as it answers.
const NOW: u64 = 1_793_600_120_000;

fn item(id: usize, label: &str) -> HubBackgroundWorkItem {
    HubBackgroundWorkItem {
        id: format!("task-{id}"),
        kind: HubBackgroundWorkKind::Shell,
        label: Some(label.to_string()),
        started_unix_ms: 1_793_600_000_000 + id as u64,
        steps: Some(HubBackgroundWorkSteps { done: 1, total: 2 }),
        tokens: Some(4_700_000),
        last_activity_unix_ms: None,
        end: None,
    }
}

fn ended(id: usize, outcome: HubBackgroundWorkEndOutcome) -> HubBackgroundWorkItem {
    HubBackgroundWorkItem {
        end: Some(HubBackgroundWorkEnd {
            outcome,
            ended_unix_ms: 1_793_600_090_000 + id as u64,
        }),
        ..item(id, "Run the tests")
    }
}

#[test]
fn a_listed_answer_round_trips_through_its_frame() {
    let mut running = item(1, "Watch the release chain");
    running.last_activity_unix_ms = Some(1_793_600_060_000);
    let result = HubAgentBackgroundWorkResult::listed(
        vec![running],
        vec![ended(2, HubBackgroundWorkEndOutcome::Failed)],
        HubBackgroundWorkCounts {
            shells: 1,
            ..HubBackgroundWorkCounts::default()
        },
        false,
        NOW,
    );
    assert_eq!(result.hub_conversation_version, HUB_CONVERSATION_VERSION);
    assert_eq!(result.outcome, BackgroundWorkOutcome::Listed);
    assert_eq!(result.now_unix_ms, Some(NOW));
    let framed = encode_background_work(&result).expect("encodes");
    assert_eq!(
        read_background_work(&mut framed.as_slice()).expect("reads"),
        result
    );
}

#[test]
fn the_wire_shape_is_snake_case_and_omits_what_is_absent() {
    let mut bare = item(1, "x");
    bare.label = None;
    bare.steps = None;
    bare.tokens = None;
    let value = serde_json::to_value(HubAgentBackgroundWorkResult::listed(
        vec![bare],
        Vec::new(),
        HubBackgroundWorkCounts {
            shells: 1,
            ..HubBackgroundWorkCounts::default()
        },
        false,
        NOW,
    ))
    .unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "hub_conversation_version": HUB_CONVERSATION_VERSION,
            "outcome": "listed",
            "items": [{"id": "task-1", "kind": "shell", "started_unix_ms": 1_793_600_000_001u64}],
            "counts": {"subagents": 0, "workflows": 0, "shells": 1, "monitors": 0},
            "now_unix_ms": NOW,
        })
    );
}

#[test]
fn listed_bounds_items_and_labels() {
    let items: Vec<_> = (0..70).map(|id| item(id, &"가".repeat(200))).collect();
    let result = HubAgentBackgroundWorkResult::listed(
        items,
        vec![ended(70, HubBackgroundWorkEndOutcome::Completed)],
        HubBackgroundWorkCounts {
            shells: 70,
            ..HubBackgroundWorkCounts::default()
        },
        false,
        NOW,
    );
    assert_eq!(result.items.len(), MAX_BACKGROUND_WORK_ITEMS);
    assert!(result.truncated);
    // Running items fill the answer, so nothing that ended finds room.
    assert!(result.ended.is_empty());
    assert!(
        result
            .items
            .iter()
            .all(|item| item.label.as_deref().unwrap().chars().count()
                == MAX_BACKGROUND_WORK_LABEL_CHARS)
    );
    assert_eq!(result.counts.shells, 70);
}

#[test]
fn ended_items_take_the_room_running_items_leave() {
    let running: Vec<_> = (0..40).map(|id| item(id, "Build")).collect();
    let finished: Vec<_> = (40..80)
        .map(|id| ended(id, HubBackgroundWorkEndOutcome::Completed))
        .collect();
    let result = HubAgentBackgroundWorkResult::listed(
        running,
        finished,
        HubBackgroundWorkCounts {
            shells: 40,
            ..HubBackgroundWorkCounts::default()
        },
        false,
        NOW,
    );
    assert_eq!(result.items.len(), 40);
    assert_eq!(result.ended.len(), MAX_BACKGROUND_WORK_ITEMS - 40);
    // The most recently ended come first and stay; the oldest are left out.
    assert_eq!(result.ended[0].id, "task-40");
    assert!(!result.truncated);
}

#[test]
fn the_largest_list_fits_its_frame() {
    // The worst case JSON escaping can make of a label: control characters
    // are removed upstream, so the widest is a quote or backslash per char.
    // Every item carries every field, and half of them ended, so the frame
    // an older phone reads holds the newer answer too.
    let wide = |id: usize| {
        let mut wide = ended(id, HubBackgroundWorkEndOutcome::Completed);
        wide.label = Some("\"".repeat(MAX_BACKGROUND_WORK_LABEL_CHARS));
        wide.id = "i".repeat(256);
        wide.started_unix_ms = u64::MAX;
        wide.steps = Some(HubBackgroundWorkSteps {
            done: u32::MAX,
            total: u32::MAX,
        });
        wide.tokens = Some(u64::MAX);
        wide.last_activity_unix_ms = Some(u64::MAX);
        wide
    };
    let half = MAX_BACKGROUND_WORK_ITEMS / 2;
    let result = HubAgentBackgroundWorkResult::listed(
        (0..half).map(wide).collect(),
        (half..MAX_BACKGROUND_WORK_ITEMS).map(wide).collect(),
        HubBackgroundWorkCounts {
            subagents: u32::MAX,
            workflows: u32::MAX,
            shells: u32::MAX,
            monitors: u32::MAX,
        },
        true,
        u64::MAX,
    );
    assert_eq!(
        result.items.len() + result.ended.len(),
        MAX_BACKGROUND_WORK_ITEMS
    );
    encode_background_work(&result).expect("the largest list fits one frame");
}

#[test]
fn the_wire_names_how_and_when_an_item_ended() {
    let mut running = item(1, "x");
    running.steps = None;
    running.tokens = None;
    running.label = None;
    running.last_activity_unix_ms = Some(1_793_600_060_000);
    let mut stopped = ended(2, HubBackgroundWorkEndOutcome::Stopped);
    stopped.steps = None;
    stopped.tokens = None;
    stopped.label = None;
    let value = serde_json::to_value(HubAgentBackgroundWorkResult::listed(
        vec![running],
        vec![stopped],
        HubBackgroundWorkCounts {
            shells: 1,
            ..HubBackgroundWorkCounts::default()
        },
        false,
        NOW,
    ))
    .unwrap();
    assert_eq!(
        value["items"],
        serde_json::json!([{"id": "task-1", "kind": "shell", "started_unix_ms": 1_793_600_000_001u64, "last_activity_unix_ms": 1_793_600_060_000u64}])
    );
    assert_eq!(
        value["ended"],
        serde_json::json!([{"id": "task-2", "kind": "shell", "started_unix_ms": 1_793_600_000_002u64, "end": {"outcome": "stopped", "ended_unix_ms": 1_793_600_090_002u64}}])
    );
}

#[test]
fn an_older_desktops_answer_reads_as_nothing_ended_and_no_clock() {
    let older = serde_json::json!({
        "hub_conversation_version": HUB_CONVERSATION_VERSION,
        "outcome": "listed",
        "items": [{"id": "task-1", "kind": "shell", "started_unix_ms": 1}],
        "counts": {"subagents": 0, "workflows": 0, "shells": 1, "monitors": 0},
    });
    let framed = crate::frame::encode(&older, MAX_BACKGROUND_WORK_RESULT_BYTES).unwrap();
    let read = read_background_work(&mut framed.as_slice()).unwrap();
    assert!(read.ended.is_empty());
    assert_eq!(read.now_unix_ms, None);
    assert_eq!(read.items[0].last_activity_unix_ms, None);
    assert_eq!(read.items[0].end, None);
}

#[test]
fn an_unknown_outcome_reads_as_unknown() {
    let end: HubBackgroundWorkEnd = serde_json::from_value(serde_json::json!({
        "outcome": "timed_out", "ended_unix_ms": 1
    }))
    .unwrap();
    assert_eq!(end.outcome, HubBackgroundWorkEndOutcome::Unknown);
}

#[test]
fn a_refusal_carries_its_code() {
    let result =
        HubAgentBackgroundWorkResult::refused(ConversationRefusal::SessionNotFound, "gone");
    assert_eq!(result.outcome, BackgroundWorkOutcome::Refused);
    assert!(result.items.is_empty());
    assert!(result.ended.is_empty());
    assert_eq!(result.now_unix_ms, None);
    let framed = encode_background_work(&result).unwrap();
    let back = read_background_work(&mut framed.as_slice()).unwrap();
    assert_eq!(back.code, Some(ConversationRefusal::SessionNotFound));
}

#[test]
fn an_unknown_kind_reads_as_unknown() {
    let item: HubBackgroundWorkItem = serde_json::from_value(serde_json::json!({
        "id": "x", "kind": "cron", "started_unix_ms": 1
    }))
    .unwrap();
    assert_eq!(item.kind, HubBackgroundWorkKind::Unknown);
}

#[test]
fn a_newer_version_is_refused() {
    let mut value = serde_json::to_value(HubAgentBackgroundWorkResult::listed(
        Vec::new(),
        Vec::new(),
        HubBackgroundWorkCounts::default(),
        false,
        NOW,
    ))
    .unwrap();
    value["hub_conversation_version"] = serde_json::json!(HUB_CONVERSATION_VERSION + 1);
    let framed = crate::frame::encode(&value, MAX_BACKGROUND_WORK_RESULT_BYTES).unwrap();
    assert!(matches!(
        read_background_work(&mut framed.as_slice()),
        Err(ConversationError::UnsupportedVersion { .. })
    ));
}
