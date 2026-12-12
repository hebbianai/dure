use super::*;
use hmux_session_protocol::AgentRuntimeStateProjection;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    alert_episodes_version: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    reading: serde_json::Value,
    due: Option<Expected>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Expected {
    kind: EpisodeKind,
    id: String,
}

/// Every case of the shared table, each step after the one before was told.
/// Each reading is the Host's own projection, so what a Host sends reads.
#[test]
fn the_rule_tells_what_the_shared_table_says() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("../testdata/alert-episodes-v1.json")).unwrap();
    assert_eq!(vectors.alert_episodes_version, 1);
    assert!(vectors.cases.len() >= 11);
    for case in vectors.cases {
        let mut heard = None;
        for (number, step) in case.steps.iter().enumerate() {
            let context = format!("{}, step {number}", case.name);
            serde_json::from_value::<AgentRuntimeStateProjection>(step.reading.clone())
                .unwrap_or_else(|error| panic!("{context}: not the Host's shape: {error}"));
            let reading: Reading = serde_json::from_value(step.reading.clone()).unwrap();
            let (episode, now_heard) = due(&reading, heard.as_ref());
            let told = episode.map(|episode| Expected {
                kind: episode.kind,
                id: episode.id,
            });
            assert_eq!(told, step.due, "{context}");
            heard = Some(now_heard);
        }
    }
}

fn waiting(id: Option<&str>) -> Reading {
    Reading {
        terminal_epoch: "e1".into(),
        lifecycle: AgentRuntimeLifecycle::Running,
        attention: AgentRuntimeAttention::ApprovalRequired,
        attention_id: id.map(str::to_string),
        startup_gate: None,
        turn_completed_count: 0,
    }
}

/// A Host always names a wait; one it did not name has no id to be told by.
#[test]
fn a_wait_without_an_attention_id_tells_nothing() {
    assert_eq!(due(&waiting(None), None).0, None);
}

#[test]
fn only_the_newest_waits_are_remembered() {
    let mut heard = None;
    for number in 0..=HEARD_WAITS {
        let id = format!("attention-{number}");
        let (episode, now) = due(&waiting(Some(&id)), heard.as_ref());
        assert!(episode.is_some());
        heard = Some(now);
    }
    let heard = heard.unwrap();
    assert_eq!(heard.waits.len(), HEARD_WAITS);
    assert_eq!(heard.waits.first().unwrap(), "attention-1");
}

#[test]
fn an_episode_is_named_as_the_desktop_names_it() {
    let (episode, _) = due(&waiting(Some("attention-7")), None);
    assert_eq!(
        episode.unwrap().event_id("hmux:session-1", "e1"),
        "hmux:session-1:e1:attention:attention-7"
    );
}
