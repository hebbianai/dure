//! "Always allow" is offered beside the rule it saves, which only the
//! program's dialog shows: the Host reads it from the option's row, offers it
//! once it has stood unchanged for `ALWAYS_RULE_SETTLE`, and takes the
//! option's key only while it still does (#2078).
use super::*;
use crate::local_protocol::{AgentApprovalAlways, AgentApprovalDialogAlways};
use crate::terminal_replay::ALWAYS_RULE_SETTLE;

/// What the program draws to ask for `command`, with `option` second.
fn drawn(command: &str, option: &str) -> Vec<u8> {
    let (top, request) = ("─".repeat(80), "╌".repeat(80));
    let rows = [
        &*top,
        " Bash command",
        "",
        &*request,
        &*format!(" {command}"),
        &*request,
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        option,
        "   3. No",
        "",
        " esc to cancel",
    ];
    format!("\x1b[2J\x1b[H{}\x1b[9;2H", rows.join("\r\n")).into_bytes()
}

/// The dialog of command `sequence`, drawn with `option` and reported.
fn dialog_with(sequence: u64, option: &str) -> Vec<u8> {
    let command = format!("command {sequence}");
    [
        drawn(&command, option),
        dialog(&format!("approve Bash: {command}")),
    ]
    .concat()
}

fn saves(rule: &str) -> String {
    format!("   2. Yes, and don’t ask again for: {rule}")
}

/// The provider asks to run command `sequence`, in a dialog whose second
/// option saves a rule.
fn ask_always(replay: &mut TerminalReplay, sequence: u64) {
    let mut asks = approval_event(sequence, sequence);
    let request = asks.approval_request.as_mut().unwrap();
    let drawing = request.dialog.as_mut().unwrap().drawing.as_mut().unwrap();
    drawing.always = Some(AgentApprovalDialogAlways {
        key: "2".into(),
        before: "Yes, and don’t ask again for: ".into(),
        saved_before: "Bash(".into(),
        saved_after: ")".into(),
    });
    replay.apply_agent_state_report(asks).unwrap();
}

/// The approval of command `sequence` is raised, its answers offered over
/// its dialog.
fn raised(replay: &TerminalReplay, sequence: u64) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
    let request = state.approval_request.as_ref().unwrap();
    assert_eq!(
        request.dialog_name.as_deref(),
        Some(&*format!("approve Bash: command {sequence}"))
    );
}

/// The rule the published approval offers "Always allow" with, if any.
fn offered_rule(replay: &TerminalReplay) -> Option<String> {
    let request = replay.agent_runtime_state()?.approval_request.as_ref()?;
    request.always.as_ref().map(|always| always.rule.clone())
}

/// The Host's periodic poll at `now`.
fn tick_at(replay: &mut TerminalReplay, now: Instant) {
    replay.expire_agent_runtime_state(now).unwrap();
}

/// A moment by which a rule drawn now has settled.
fn settled() -> Instant {
    Instant::now() + ALWAYS_RULE_SETTLE
}

/// A turn whose program asks for command 2 in `option`'s dialog.
fn asked_with(option: &str) -> TerminalReplay {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_with(2, option)).unwrap();
    ask_always(&mut replay, 2);
    replay
}

#[test]
fn always_allow_is_offered_once_its_rule_has_stood_beside_it() {
    let mut replay = asked_with(&saves("command *"));
    raised(&replay, 2);
    // Claude may still put another rule in its place.
    assert_eq!(offered_rule(&replay), None);
    assert!(!replay.takes_answer("2", Instant::now()));
    assert!(replay.takes_answer("1", Instant::now()));

    let later = settled();
    tick_at(&mut replay, later);
    raised(&replay, 2);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command *)"));
    assert!(replay.takes_answer("2", later));
    let request = replay
        .agent_runtime_state()
        .unwrap()
        .approval_request
        .clone()
        .unwrap();
    assert!(request.offers(AgentApprovalChoice::ApproveAlways));
    assert_eq!(
        request.choices,
        [AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        "surfaces that predate the rule never offer it"
    );
}

#[test]
fn a_dialog_whose_second_option_saves_no_rule_offers_none() {
    // An `ask` rule leaves Yes and No; more than one rule is worded otherwise.
    for option in [
        "   2. No",
        "   2. Yes, and don't ask again for command * and npm * commands in",
    ] {
        let mut replay = asked_with(option);
        let later = settled();
        tick_at(&mut replay, later);
        raised(&replay, 2);
        assert_eq!(offered_rule(&replay), None, "{option}");
        assert!(!replay.takes_answer("2", later), "{option}");
        assert!(replay.takes_answer("1", later), "{option}");
    }
}

/// Claude may draw the request's own command as the rule first, and a wider
/// one in its place once it has worked one out. The first goes at once, and
/// the second is offered once it has stood as long.
#[test]
fn a_rule_drawn_in_place_of_another_is_offered_once_it_has_stood() {
    let mut replay = asked_with(&saves("command 2"));
    let replaced = settled();
    tick_at(&mut replay, replaced);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command 2)"));

    replay
        .ingest_output_at(&dialog_with(2, &saves("command *")), replaced)
        .unwrap();
    raised(&replay, 2);
    assert_eq!(offered_rule(&replay), None, "withdrawn as it is drawn");
    assert!(!replay.takes_answer("2", replaced + ALWAYS_RULE_SETTLE / 2));

    let later = replaced + ALWAYS_RULE_SETTLE;
    tick_at(&mut replay, later);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command *)"));
    assert!(replay.takes_answer("2", later));
}

#[test]
fn a_rule_is_read_once_the_dialog_shows_it_whole_and_each_request_its_own() {
    // Wrapped in a narrow pane, it is not read; drawn on one row, it is.
    let wrapped = "   2. Yes, and don’t ask again for:\r\n      command *";
    let mut replay = asked_with(wrapped);
    tick_at(&mut replay, settled());
    raised(&replay, 2);
    assert_eq!(offered_rule(&replay), None);
    replay
        .ingest_output(&dialog_with(2, &saves("command *")))
        .unwrap();
    tick_at(&mut replay, settled());
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command *)"));

    replay.ingest_output(WORKING).unwrap();
    replay
        .ingest_output(&dialog_with(3, &saves("other *")))
        .unwrap();
    ask_always(&mut replay, 3);
    raised(&replay, 3);
    assert_eq!(
        offered_rule(&replay),
        None,
        "a new request's rule settles anew"
    );
    let later = settled();
    tick_at(&mut replay, later);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(other *)"));
    assert!(replay.takes_answer("2", later));
}

#[test]
fn a_reporters_rule_is_not_offered() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_with(2, "   2. No")).unwrap();
    let mut asks = approval_event(2, 2);
    asks.approval_request.as_mut().unwrap().always = Some(AgentApprovalAlways {
        rule: "Bash(*)".into(),
    });
    replay.apply_agent_state_report(asks).unwrap();
    tick_at(&mut replay, settled());
    raised(&replay, 2);
    assert_eq!(offered_rule(&replay), None);
}

#[test]
fn the_rule_goes_with_the_answers_when_a_key_reaches_the_terminal() {
    let mut replay = asked_with(&saves("command *"));
    tick_at(&mut replay, settled());
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command *)"));
    replay.record_controller_key_input();
    let later = settled();
    tick_at(&mut replay, later);
    assert_eq!(offered_rule(&replay), None);
    assert!(!replay.takes_answer("2", later));
}

/// An answer names only its attention: the rule it saves is the one that had
/// settled when it reached the Host, and any rule drawn while it waits starts
/// over, so it is never the one written for.
#[test]
fn an_answer_saves_only_the_rule_that_had_settled_when_it_arrived() {
    let mut replay = asked_with(&saves("command 2"));
    let arrived = settled();
    tick_at(&mut replay, arrived);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command 2)"));
    let answer = AttentionResponse {
        expected_attention_id: replay
            .agent_runtime_state()
            .unwrap()
            .attention_id
            .clone()
            .unwrap(),
        key: Some("2".into()),
        arrived_at: arrived,
    };
    let admitted = |replay: &TerminalReplay, answer: &AttentionResponse, at| {
        replay.attention_response_admitted(answer, ProgramStatusRead::Settled, at)
    };
    assert!(admitted(&replay, &answer, arrived + APPROVAL_ANSWER_DELAY));

    // Another rule is drawn while it waits, and settles before it is written.
    replay
        .ingest_output_at(&dialog_with(2, &saves("command *")), arrived)
        .unwrap();
    let written = arrived + 2 * ALWAYS_RULE_SETTLE;
    tick_at(&mut replay, written);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command *)"));
    assert!(!admitted(&replay, &answer, written));
    // An answer that came once it was offered saves it.
    let fresh = AttentionResponse {
        arrived_at: written,
        ..answer
    };
    assert!(admitted(&replay, &fresh, written));
}

/// A rule that allows far more than the request is offered exactly as the
/// dialog draws it, so the card says what a press would save.
#[test]
fn a_broad_rule_is_offered_as_it_is_drawn() {
    for (drawn, saved) in [
        ("*", "Bash(*)"),
        ("/opt/tools/*", "Bash(/opt/tools/*)"),
        ("cd /srv/app && *", "Bash(cd /srv/app && *)"),
    ] {
        let mut replay = asked_with(&saves(drawn));
        let later = settled();
        tick_at(&mut replay, later);
        assert_eq!(offered_rule(&replay).as_deref(), Some(saved), "{drawn}");
        assert!(replay.takes_answer("2", later), "{drawn}");
    }
}

/// An answer goes to the dialog it was offered over: once the program shows
/// another one, `2` is not typed, whatever that one's option says.
#[test]
fn an_answer_is_not_typed_into_another_dialog() {
    let mut replay = asked_with(&saves("command *"));
    let later = settled();
    tick_at(&mut replay, later);
    assert_eq!(offered_rule(&replay).as_deref(), Some("Bash(command *)"));
    let answer = AttentionResponse {
        expected_attention_id: replay
            .agent_runtime_state()
            .unwrap()
            .attention_id
            .clone()
            .unwrap(),
        key: Some("2".into()),
        arrived_at: later,
    };
    // The program reports and draws another request's dialog, with the
    // same rule, before any report of it reaches the Host.
    replay
        .ingest_output_at(&dialog_with(3, &saves("command *")), later)
        .unwrap();
    let written = later + 2 * ALWAYS_RULE_SETTLE;
    tick_at(&mut replay, written);
    assert_eq!(offered_rule(&replay), None);
    assert!(!replay.takes_answer("2", written));
    assert!(!replay.attention_response_admitted(&answer, ProgramStatusRead::Settled, written));
}
