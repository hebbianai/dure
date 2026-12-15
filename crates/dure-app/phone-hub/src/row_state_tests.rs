use super::*;
use hmux_session_protocol::AgentRuntimeStateProjection;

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
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    reading: serde_json::Value,
    #[serde(default)]
    sign_out_age_ms: u64,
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
    switching_account: bool,
    #[serde(default)]
    terminal_dialog: bool,
    #[serde(default)]
    held_prompts: Option<u64>,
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
    assert!(vectors.cases.len() >= 22);
    for case in vectors.cases {
        let mut before: Option<Reading> = None;
        for (number, step) in case.steps.iter().enumerate() {
            let context = format!("{}, step {number}", case.name);
            serde_json::from_value::<AgentRuntimeStateProjection>(step.reading.clone())
                .unwrap_or_else(|error| panic!("{context}: not the Host's shape: {error}"));
            let reading: Reading = serde_json::from_value(step.reading.clone()).unwrap();
            let sign_out = case
                .sign_out_move
                .as_ref()
                .map(|move_| (move_, step.sign_out_age_ms));
            let shown = shows(&reading, sign_out);
            let told = Expected {
                display_state: shown.display_state.as_str().to_owned(),
                signed_out: shown.signed_out,
                switching_account: shown.switching_account,
                terminal_dialog: shown.terminal_dialog,
                held_prompts: shown.held_prompts,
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
    for state in [
        RowState::Working,
        RowState::Waiting,
        RowState::Connecting,
        RowState::Exited,
        RowState::Error,
        RowState::Input,
        RowState::Blocked,
    ] {
        assert!(words.iter().any(|word| word == state.as_str()), "{state:?}");
    }
}
