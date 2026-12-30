use super::*;
use crate::row_state::tests::host_sends;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    host_readings_version: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    /// Recovery's move of a sign-out, or its record of a passing fault: such
    /// a case pins only what a row shows, since the alert watch reads recovery
    /// itself.
    #[serde(default)]
    sign_out_move: Option<serde_json::Value>,
    #[serde(default)]
    fault: Option<serde_json::Value>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    reading: serde_json::Value,
    #[serde(default)]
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
        serde_json::from_str(include_str!("../testdata/host-readings-v1.json")).unwrap();
    assert_eq!(vectors.host_readings_version, 1);
    assert!(vectors.cases.len() >= 11);
    for case in vectors
        .cases
        .into_iter()
        .filter(|case| case.sign_out_move.is_none() && case.fault.is_none())
    {
        let mut heard = None;
        for (number, step) in case.steps.iter().enumerate() {
            let context = format!("{}, step {number}", case.name);
            host_sends(&step.reading)
                .unwrap_or_else(|error| panic!("{context}: no Host sends it: {error}"));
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
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::ApprovalRequired,
        attention_id: id.map(str::to_string),
        attention_since_unix_ms: None,
        compacting_since_unix_ms: None,
        startup_gate: None,
        turn_completed_count: 0,
        last_turn_by_person: false,
        background_work: false,
        input_reason: None,
        held_prompts: None,
        turn_failure: None,
    }
}

/// A lead answers its worker's approvals and questions. A sign-in, another gate
/// the provider is stopped at, an error, and what only the person settles in
/// the terminal are not its to answer (#4149). A reason this build doesn't
/// name is a plain question.
#[test]
fn a_lead_resolves_only_the_agents_own_requests() {
    let reading = |fields: serde_json::Value| -> Reading {
        let mut reading = serde_json::json!({
            "terminal_epoch": "e1", "lifecycle": "running", "activity": "waiting",
            "attention": "input_required", "attention_id": "a1",
        });
        for (name, value) in fields.as_object().unwrap() {
            reading[name] = value.clone();
        }
        serde_json::from_value(reading).unwrap()
    };
    for (fields, resolves) in [
        (serde_json::json!({}), true),
        (
            serde_json::json!({ "attention": "approval_required" }),
            true,
        ),
        (serde_json::json!({ "attention": "error" }), false),
        (serde_json::json!({ "attention": "none" }), false),
        (serde_json::json!({ "startup_gate": "login" }), false),
        (
            serde_json::json!({ "input_reason": "terminal_dialog" }),
            false,
        ),
        (
            serde_json::json!({ "input_reason": "resume_choice" }),
            false,
        ),
        (serde_json::json!({ "input_reason": "held_prompts" }), false),
        (
            serde_json::json!({ "input_reason": "first_run_prompt" }),
            false,
        ),
    ] {
        assert_eq!(
            lead_can_resolve(&reading(fields.clone())),
            resolves,
            "{fields}"
        );
    }
    // A start time that doesn't read never costs the reading.
    let since = |value| reading(serde_json::json!({ "attention_since_unix_ms": value }));
    assert_eq!(since(serde_json::json!(7)).attention_since_unix_ms, Some(7));
    assert_eq!(
        since(serde_json::json!("soon")).attention_since_unix_ms,
        None
    );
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
