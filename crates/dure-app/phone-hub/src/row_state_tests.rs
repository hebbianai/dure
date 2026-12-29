use super::*;
use hmux_session_protocol::{
    AgentRuntimeStateProjection, FrameBody, FrameLimits, PROTOCOL_V1, WireFrame,
};

/// Whether a Host sends `reading`: its projection, as the Host's own frame
/// validation takes it. The table holds only readings a Host can send.
pub(crate) fn host_sends(reading: &serde_json::Value) -> Result<(), String> {
    let projection: AgentRuntimeStateProjection =
        serde_json::from_value(reading.clone()).map_err(|error| error.to_string())?;
    WireFrame {
        protocol_version: PROTOCOL_V1,
        frame_id: 1,
        body: FrameBody::AgentRuntimeState(projection),
    }
    .validate(&FrameLimits::default())
    .map_err(|error| error.to_string())
}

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
    #[serde(default)]
    sign_out_move: Option<SignOutMove>,
    #[serde(default)]
    limit_reached: Option<LimitReached>,
    #[serde(default)]
    fault: Option<Recorded>,
    steps: Vec<Step>,
}

/// Recovery's record of a passing fault.
#[derive(Deserialize)]
struct Recorded {
    waits: bool,
    #[serde(default)]
    over: Option<FaultOver>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    reading: serde_json::Value,
    #[serde(default)]
    sign_out_age_ms: u64,
    /// The time the row is shown at, in a case with `limitReached`.
    #[serde(default)]
    now_ms: u64,
    #[serde(default)]
    fault_age_ms: u64,
    shows: Expected,
}

/// A step's `shows`, as the catalog spells a row.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Expected {
    display_state: String,
    #[serde(default)]
    signed_out: bool,
    #[serde(default)]
    at_limit: bool,
    #[serde(default)]
    switching_account: bool,
    #[serde(default)]
    terminal_dialog: bool,
    #[serde(default)]
    held_prompts: Option<u64>,
    #[serde(default)]
    limit_resets_at_ms: Option<u64>,
    dated: bool,
}

/// Every step of the shared table shows what it says, each read after the
/// one before. Each reading is the Host's own projection, so what a Host
/// sends reads.
#[test]
fn a_row_shows_what_the_shared_table_says() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("../testdata/host-readings-v1.json")).unwrap();
    assert_eq!(vectors.host_readings_version, 1);
    assert!(vectors.cases.len() >= 23);
    for case in vectors.cases {
        let mut before: Option<Reading> = None;
        for (number, step) in case.steps.iter().enumerate() {
            let context = format!("{}, step {number}", case.name);
            host_sends(&step.reading)
                .unwrap_or_else(|error| panic!("{context}: no Host sends it: {error}"));
            let reading: Reading = serde_json::from_value(step.reading.clone()).unwrap();
            let sign_out = case
                .sign_out_move
                .as_ref()
                .map(|move_| (move_, step.sign_out_age_ms));
            let fault = case.fault.as_ref().map(|fault| {
                if fault.waits {
                    Fault::Waits
                } else {
                    Fault::Recorded {
                        over: fault.over.as_ref(),
                        age_ms: step.fault_age_ms,
                    }
                }
            });
            let shown = shows(&reading, sign_out, fault).at_limit(
                &reading,
                case.limit_reached.as_ref(),
                step.now_ms,
            );
            let told = Expected {
                display_state: shown.display_state.as_str().to_owned(),
                signed_out: shown.signed_out,
                at_limit: shown.at_limit,
                switching_account: shown.switching_account,
                terminal_dialog: shown.terminal_dialog,
                held_prompts: shown.held_prompts,
                limit_resets_at_ms: shown.limit_resets_at_ms,
                dated: turn_moved(before.as_ref(), &reading),
            };
            assert_eq!(told, step.shows, "{context}");
            before = Some(reading);
        }
    }
}

/// Every state word the rule can write is in the table, where the desktop's
/// test checks it is one every phone knows: an older phone indexes its status
/// table by it, so a word it does not know would fail its whole home.
#[test]
fn every_state_word_the_rule_writes_is_in_the_table() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("../testdata/host-readings-v1.json")).unwrap();
    let words: Vec<String> = vectors
        .cases
        .into_iter()
        .flat_map(|case| case.steps)
        .map(|step| step.shows.display_state)
        .collect();
    // A new word fails to build here until it is listed.
    let listed = |state: RowState| match state {
        RowState::Working
        | RowState::Waiting
        | RowState::Connecting
        | RowState::Exited
        | RowState::Error
        | RowState::Input
        | RowState::Blocked => state,
    };
    for state in [
        RowState::Working,
        RowState::Waiting,
        RowState::Connecting,
        RowState::Exited,
        RowState::Error,
        RowState::Input,
        RowState::Blocked,
    ] {
        let word = listed(state).as_str();
        assert!(words.iter().any(|shown| shown == word), "{state:?}");
    }
}

/// No Host sends an error without an attention id, so the table has none. One
/// that came anyway is an error at once: nothing counts how long it waits.
#[test]
fn an_error_without_an_attention_id_waits_for_nothing() {
    let mut reading: Reading = serde_json::from_value(serde_json::json!({
        "terminal_epoch": "e1",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "error",
        "attention_id": "attention-1",
        "turn_failure": "provider_error",
    }))
    .unwrap();
    let unjudged = Some(Fault::Recorded {
        over: None,
        age_ms: 0,
    });
    let state = |reading: &Reading| shows(reading, None, unjudged).display_state;
    assert_eq!(state(&reading), RowState::Waiting);
    reading.attention_id = None;
    assert_eq!(state(&reading), RowState::Error);
}

/// Held messages the rule cannot read are absent, as the desktop reads them,
/// and the reading still reads: its agent's alerts and row do not go.
#[test]
fn unreadable_held_messages_cost_nothing_else() {
    let reading: Reading = serde_json::from_value(serde_json::json!({
        "terminal_epoch": "e1",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "input_required",
        "attention_id": "held-1",
        "input_reason": "held_prompts",
        "held_prompts": { "count": 2 },
    }))
    .unwrap();
    assert_eq!(reading.held_prompts, None);
    let shown = shows(&reading, None, None);
    assert_eq!(shown.display_state, RowState::Input);
    assert_eq!(shown.held_prompts, None);
}

/// Unknown or non-limit `turn_failure` values never break the reading and stay
/// plain errors, while provider limits carry `at_limit` beside `error`.
#[test]
fn provider_limits_set_at_limit_and_unknown_failures_stay_plain_errors() {
    for (reason, expected_limit) in [
        (serde_json::json!("usage_limit"), true),
        (serde_json::json!("rate_limit"), true),
        (serde_json::json!("provider_error"), false),
        (serde_json::json!("future_reason_v9"), false),
        (serde_json::json!(42), false),
    ] {
        let reading: Reading = serde_json::from_value(serde_json::json!({
            "terminal_epoch": "e1",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "error",
            "attention_id": "err-1",
            "turn_failure": reason,
        }))
        .unwrap();
        let shown = shows(&reading, None, None);
        assert_eq!(shown.display_state, RowState::Error, "{reason}");
        assert_eq!(shown.at_limit, expected_limit, "{reason}");
        assert!(takes_no_message(&reading), "{reason}");
    }
    let chat = ChatActivity {
        interaction_session_id: "c1".into(),
        timeline_epoch: "t1".into(),
        lifecycle: AgentRuntimeLifecycle::Running,
        activity: "waiting".into(),
        attention: "error".into(),
        attention_id: Some("fail-1".into()),
        attention_since_ms: None,
        compacting_since_ms: None,
        turn_completed_sequence: "0".into(),
        turn_failure: None,
        cloud_turn_unconfirmed: false,
        at_limit: true,
    };
    let shown = shows(&chat_reading(&chat), None, None);
    assert_eq!(shown.display_state, RowState::Error);
    assert!(shown.at_limit);
}

/// The table's chat agents, which have no Host (`chatCases`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatVectors {
    chat_cases: Vec<ChatCase>,
}

#[derive(Deserialize)]
struct ChatCase {
    name: String,
    steps: Vec<ChatStep>,
}

#[derive(Deserialize)]
struct ChatStep {
    activity: ChatActivity,
    rows: Vec<TimelineMark>,
    shows: ChatShows,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChatShows {
    display_state: String,
    activity_at: Option<u64>,
}

/// Every chat step of the shared table shows what it says: the state of
/// the feed's activity, by the same rule as a Host's reading, and the time
/// of the newest committed row that marks activity. A finished turn has the
/// time of its last row, as the desktop dates it, so a card dismissed with
/// the app open stays dismissed when the hub serves the row.
#[test]
fn a_chat_row_shows_what_the_shared_table_says() {
    let vectors: ChatVectors =
        serde_json::from_str(include_str!("../testdata/host-readings-v1.json")).unwrap();
    assert!(vectors.chat_cases.len() >= 4);
    for case in vectors.chat_cases {
        for (number, step) in case.steps.iter().enumerate() {
            let shown = shows(&chat_reading(&step.activity), None, None);
            assert!(
                !shown.signed_out && !shown.switching_account && !shown.terminal_dialog,
                "{}, step {number}: a chat agent has no Host wait",
                case.name
            );
            let told = ChatShows {
                display_state: shown.display_state.as_str().to_owned(),
                activity_at: chat_activity_at(&step.rows),
            };
            assert_eq!(told, step.shows, "{}, step {number}", case.name);
        }
    }
}
