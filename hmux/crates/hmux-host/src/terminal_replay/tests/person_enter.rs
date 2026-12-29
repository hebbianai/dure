//! A message waits while a person's Enter hasn't started a turn: what it
//! opened may stand where the prompt was. The prompts are those of the real
//! programs, as a Hmux Host shows them.
use super::super::held_prompts::{
    ENTER_OPENED_SOMETHING, HELD_PROMPTS_DUE_COUNT, HELD_PROMPTS_GRACE,
};
use super::super::line_reading::{COUNTED_TEXT_GONE, TURNLESS_SUBMIT_SETTLE};
use super::emptied_line::{after_a_turn, at_prompt, input_box, presses_uncounted_key};
use super::line_steps::{draws, ticks_for, ticks_from, types};
use super::*;
use crate::local_protocol::AgentInputReason;

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
const PANEL: &[u8] = b"\x1b[H\x1b[2JSelect model\r\n\r\n> 1. Default\r\n  2. Opus\r\n\x1b[?25l";
/// Longer than any look the Host makes for the prompt.
const LONG: Duration = Duration::from_secs(20);

/// A provider's program as the Host sees it: its screen with a line at the
/// prompt, and what it reports of itself at rest, if it does.
struct Program {
    name: &'static str,
    screen: fn(&str) -> Vec<u8>,
    at_rest: Option<&'static [u8]>,
}

fn claude(line: &str) -> Vec<u8> {
    input_box(30, 100, &[line])
}

/// A line behind `marker` between two rules, `hint` showing while it is empty.
fn between_rules(marker: &str, line: &str, hint: &str) -> Vec<u8> {
    let rule = "─".repeat(100);
    let hint = if line.is_empty() { hint } else { "" };
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[27;1H{rule}\r\n{marker}{line}\x1b[2m{hint}\x1b[0m\r\n{rule}\r\n  a-model\x1b[28;{}H",
        1 + marker.chars().count() + line.chars().count()
    )
    .into_bytes()
}

/// Antigravity 1.6.1.
pub(super) fn antigravity(line: &str) -> Vec<u8> {
    between_rules("> ", line, "")
}

/// Codex 0.178.0 (bold `›` between horizontal rules).
pub(super) fn codex(line: &str) -> Vec<u8> {
    let rule = "─".repeat(100);
    let hint = if line.is_empty() {
        "Ask Codex to do anything"
    } else {
        ""
    };
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[27;1H{rule}\r\n\x1b[1m›\x1b[22m {line}\x1b[2m{hint}\x1b[0m\r\n{rule}\r\n  a-model\x1b[28;{}H",
        3 + line.chars().count()
    )
    .into_bytes()
}

/// Codex with a bold `»` prompt marker (Ultra effort) between full-width rules.
fn codex_guillemet_wide(columns: usize, line: &str) -> Vec<u8> {
    let rule = "─".repeat(columns);
    let hint = if line.is_empty() {
        "Ask Codex to do anything"
    } else {
        ""
    };
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[27;1H{rule}\r\n\x1b[1m»\x1b[22m {line}\x1b[2m{hint}\x1b[0m\r\n{rule}\r\n  a-model\x1b[28;{}H",
        3 + line.chars().count()
    )
    .into_bytes()
}

fn codex_guillemet(line: &str) -> Vec<u8> {
    codex_guillemet_wide(100, line)
}

/// Codex 0.180.0's `CustomPromptView` (`/rename`, `/review` custom
/// instructions): colored non-bold `›` in col 0, visible cursor in col 2,
/// faint placeholder, and blank rows directly above and below.
fn codex_custom_prompt_panel(title: &str, placeholder: &str) -> Vec<u8> {
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[24;1H  \x1b[1m{title}\x1b[22m\r\n\r\n\x1b[36m›\x1b[39m \x1b[2m{placeholder}\x1b[22m\r\n\r\n  \x1b[2menter submit · esc back\x1b[22m\x1b[26;3H"
    )
    .into_bytes()
}

/// Codex 0.180.0 shaded prompt: blank shaded padding rows above and below,
/// with no horizontal rules.
fn codex_shaded_wide(columns: usize, line: &str) -> Vec<u8> {
    let pad = " ".repeat(columns);
    let hint = if line.is_empty() {
        "Ask Codex to do anything"
    } else {
        ""
    };
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[26;1H\x1b[39;48;5;234m{pad}\x1b[0m\r\n\x1b[1m›\x1b[22m {line}\x1b[2m{hint}\x1b[22m\r\n\x1b[39;48;5;234m{pad}\x1b[0m\r\n  a-model · ~/project\x1b[27;{}H",
        3 + line.chars().count()
    )
    .into_bytes()
}

fn codex_shaded(line: &str) -> Vec<u8> {
    codex_shaded_wide(100, line)
}

/// Codex with a full-width rule above its prompt and a blank row below it.
fn codex_top_rule(line: &str) -> Vec<u8> {
    codex_top_rule_wide(100, line)
}

fn codex_top_rule_wide(columns: usize, line: &str) -> Vec<u8> {
    let rule = "─".repeat(columns);
    let hint = if line.is_empty() {
        "Ask Codex to do anything"
    } else {
        ""
    };
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[27;1H{rule}\r\n\x1b[1m›\x1b[22m {line}\x1b[2m{hint}\x1b[0m\r\n\r\n  a-model · ~/project\x1b[28;{}H",
        3 + line.chars().count()
    )
    .into_bytes()
}

/// Pi 0.85.1 draws nothing left of its line.
fn pi(line: &str) -> Vec<u8> {
    between_rules("", line, "")
}

/// A prompt no rule closes, above a blank row.
fn open_prompt(line: &str) -> Vec<u8> {
    format!(
        "\x1b[?25h\x1b[H\x1b[2J\x1b[20;1H› {line}\r\n\r\n  a-model · ~/project\x1b[20;{}H",
        3 + line.chars().count()
    )
    .into_bytes()
}

const PROGRAMS: [Program; 6] = [
    Program {
        name: "Claude Code",
        screen: claude,
        at_rest: Some(IDLE),
    },
    Program {
        name: "Antigravity",
        screen: antigravity,
        at_rest: Some(b"\x1b]7501;state=idle:app=antigravity\x07"),
    },
    Program {
        name: "Codex",
        screen: codex,
        at_rest: Some(b"\x1b]7501;state=idle:app=codex\x07"),
    },
    Program {
        name: "Codex (top rule)",
        screen: codex_top_rule,
        at_rest: Some(b"\x1b]7501;state=idle:app=codex\x07"),
    },
    Program {
        name: "Pi",
        screen: pi,
        at_rest: None,
    },
    Program {
        name: "a prompt no rule closes",
        screen: open_prompt,
        at_rest: None,
    },
];

impl Program {
    /// At its empty prompt, with a provider that has reported.
    fn rests(&self) -> TerminalReplay {
        let replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        let (mut replay, _) = provider_ready(replay);
        if let Some(report) = self.at_rest {
            draws(&mut replay, report);
        }
        draws(&mut replay, &(self.screen)(""));
        replay
    }

    /// The person types `line` there and presses Enter.
    fn runs(&self, replay: &mut TerminalReplay, line: &str) {
        types(replay, line);
        draws(replay, &(self.screen)(line));
        presses_enter(replay);
    }

    /// What a message gets just after the person's Enter at its prompt: a
    /// program that reports itself shows the Host whether that Enter settles
    /// without the person, so the message may wait for it; elsewhere only a
    /// report that may never come would end it.
    fn admits_behind_an_enter(&self) -> AgentPromptAdmission {
        if self.at_rest.is_some() {
            AgentPromptAdmission::Pending
        } else {
            AgentPromptAdmission::Refused
        }
    }

    /// The person opens a panel with `/model`, which is still on screen.
    fn opens_a_panel(&self, replay: &mut TerminalReplay) {
        self.runs(replay, "/model");
        draws(replay, PANEL);
    }
}

fn presses_enter(replay: &mut TerminalReplay) {
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
}

fn reports(replay: &mut TerminalReplay, observation: AgentRuntimeObservation) {
    replay.observe_agent_runtime_state(observation).unwrap();
}

/// Whether a guarded write waits for what holds the keys: the person's draft
/// is not why.
fn holds(replay: &TerminalReplay) -> bool {
    let holds = replay.input_reserved_within(DraftGuardScope::OverDraft);
    assert_eq!(
        replay.input_reserved_within(DraftGuardScope::Whole),
        holds || replay.has_unsubmitted_controller_draft()
    );
    holds
}

/// A message from another agent.
fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    replay.agent_prompt_admission(&existing_conversation_prompt_target())
}

#[test]
fn a_message_waits_while_what_a_persons_enter_opened_stands_there() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        assert!(!holds(&replay), "{name}");
        program.runs(&mut replay, "/model");
        assert!(holds(&replay), "{name}: from the Enter on");
        draws(&mut replay, PANEL);
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay), "{name}: the panel is open");

        // An Enter there chooses, and may open the next panel.
        presses_enter(&mut replay);
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay), "{name}: a choice in it");

        draws(&mut replay, &(program.screen)(""));
        let back = Instant::now();
        ticks_from(&mut replay, back, TURNLESS_SUBMIT_SETTLE / 2);
        assert!(holds(&replay), "{name}: it may be drawing the next one");
        ticks_from(&mut replay, back, TURNLESS_SUBMIT_SETTLE);
        assert!(!holds(&replay), "{name}: back at the prompt");
    }
}

#[test]
fn a_message_goes_after_the_turn_a_persons_enter_started_was_reported() {
    for program in &PROGRAMS {
        let mut replay = program.rests();
        program.runs(&mut replay, "Say hi.");
        assert!(holds(&replay), "{}", program.name);
        reports(
            &mut replay,
            AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        );
        assert!(!holds(&replay), "{}", program.name);
    }
}

/// A shell command of Claude's is work but no turn, so no report follows it.
#[test]
fn a_message_goes_once_the_enter_began_work() {
    let mut replay = after_a_turn();
    draws(&mut replay, IDLE);
    types(&mut replay, "!make");
    presses_enter(&mut replay);
    assert!(holds(&replay));
    draws(&mut replay, WORKING);
    assert!(!holds(&replay));
    assert!(
        replay.has_pending_controller_input(),
        "a message between agents keeps its turn"
    );

    // What the person opens after it is another Enter's.
    draws(&mut replay, IDLE);
    presses_enter(&mut replay);
    assert!(holds(&replay));
}

/// What the person types at the prompt is a draft, which `--ignore-draft`
/// goes over: the prompt takes keys.
#[test]
fn the_prompt_is_back_whatever_the_person_typed_there() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        program.opens_a_panel(&mut replay);
        presses_enter(&mut replay);
        draws(&mut replay, &(program.screen)(""));
        types(&mut replay, "half a thought");
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay), "{name}: the text is not drawn yet");
        draws(&mut replay, &(program.screen)("half a thought"));
        ticks_for(&mut replay, LONG);
        assert!(!holds(&replay), "{name}: text at the prompt");

        // An arrow chose something in the panel before Escape closed it.
        let mut replay = program.rests();
        program.opens_a_panel(&mut replay);
        presses_uncounted_key(&mut replay);
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay), "{name}: the panel is open");
        draws(&mut replay, &(program.screen)(""));
        ticks_for(&mut replay, LONG);
        assert!(!holds(&replay), "{name}: the panel is closed");
    }
}

/// The turn that ran at the Enter goes on behind what it opened, and its end
/// says nothing of it. Nor does a report that the agent still waits.
#[test]
fn only_a_turn_that_began_after_the_enter_ends_its_wait() {
    let provider = AgentRuntimeStateSource::ProviderEvent;
    for program in &PROGRAMS {
        let name = program.name;
        for ends in [
            AgentRuntimeObservation::waiting(provider),
            AgentRuntimeObservation::working(provider),
        ] {
            let mut replay = program.rests();
            reports(&mut replay, AgentRuntimeObservation::working(provider));
            program.opens_a_panel(&mut replay);
            reports(&mut replay, ends);
            reports(&mut replay, AgentRuntimeObservation::waiting(provider));
            ticks_for(&mut replay, LONG);
            assert!(holds(&replay), "{name}: the panel is open");
            assert_eq!(admission(&replay), AgentPromptAdmission::Refused, "{name}");

            draws(&mut replay, &(program.screen)(""));
            ticks_for(&mut replay, LONG);
            assert!(!holds(&replay), "{name}: back at the prompt");
            assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{name}");
        }

        let mut replay = program.rests();
        reports(&mut replay, AgentRuntimeObservation::working(provider));
        program.runs(&mut replay, "And then say bye.");
        reports(&mut replay, AgentRuntimeObservation::waiting(provider));
        assert!(holds(&replay), "{name}: the first turn");
        reports(&mut replay, AgentRuntimeObservation::working(provider));
        assert!(!holds(&replay), "{name}: the next one");
    }
}

/// Some providers report a turn only as it ends. Then the program knows
/// whether the Enter began it, and where it says nothing, that end is the
/// first word of any turn.
#[test]
fn the_end_of_a_turn_nobody_saw_begin_ends_the_wait_unless_the_program_knows() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    for program in &PROGRAMS {
        let name = program.name;
        // The turn may end while the panel is open, or have ended before it
        // was opened and be told of only now.
        for works in [true, false] {
            let mut replay = program.rests();
            if works && program.at_rest.is_some() {
                draws(&mut replay, WORKING);
            }
            program.opens_a_panel(&mut replay);
            assert!(holds(&replay), "{name}");
            replay
                .apply_agent_state_report(state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    true,
                ))
                .unwrap();
            assert_eq!(holds(&replay), program.at_rest.is_some(), "{name}");
        }
    }
}

/// Work in the background is no turn, so it says nothing of the Enter.
#[test]
fn background_work_ends_no_wait() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    for program in &PROGRAMS {
        let mut replay = program.rests();
        program.opens_a_panel(&mut replay);
        let mut report = state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        report.background_work = true;
        replay.apply_agent_state_report(report).unwrap();
        assert!(holds(&replay), "{}", program.name);
    }
}

/// What a turn left in the background goes on beside the prompt, so a turn
/// begun there is a new one.
#[test]
fn a_turn_begun_beside_background_work_ends_the_wait() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        let mut left_work = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        );
        left_work.background_work = true;
        replay.apply_agent_state_report(left_work).unwrap();
        assert!(replay.agent_runtime_state().unwrap().background_work);
        program.runs(&mut replay, "Say hi.");
        assert!(holds(&replay), "{name}");
        reports(
            &mut replay,
            AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        );
        assert!(!holds(&replay), "{name}");
    }
}

/// A key may open a panel without an Enter, and the Enter in it begins at no
/// prompt. The Host still knows the one the last turn showed.
#[test]
fn an_enter_away_from_the_prompt_waits_for_the_one_the_host_knows() {
    let mut replay = after_a_turn();
    draws(&mut replay, PANEL);
    presses_enter(&mut replay);
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    );
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay), "the panel is open");
    draws(&mut replay, &claude(""));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay), "back at the prompt");
}

/// Codex starts the brief behind the hook list. Enter opens a detail panel
/// before any typed turn has shown the Host the prompt (#3757).
#[test]
fn an_enter_in_a_startup_panel_releases_messages_at_the_first_empty_prompt() {
    startup_panel(Navigation::Direct);
}

#[test]
fn arrows_in_a_startup_panel_leave_no_draft_at_the_first_empty_prompt() {
    startup_panel(Navigation::BeforeEnter);
    startup_panel(Navigation::BetweenEscapes);
}

enum Navigation {
    Direct,
    BeforeEnter,
    BetweenEscapes,
}

fn startup_panel(navigation: Navigation) {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    let list = b"\x1b[H\x1b[2JHooks\r\n  Review hooks\r\n  Enter to review, Esc to close\x1b[3;100H\x1b[?25l";
    draws(&mut replay, list);
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    if matches!(navigation, Navigation::BeforeEnter) {
        presses_uncounted_key(&mut replay);
    }
    presses_enter(&mut replay);
    draws(
        &mut replay,
        b"\x1b[H\x1b[2JDetails\r\n  Esc to go back\x1b[?25l",
    );
    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, list);
    if matches!(navigation, Navigation::BetweenEscapes) {
        presses_uncounted_key(&mut replay);
    }
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        ))
        .unwrap();
    let start = Instant::now();
    ticks_from(&mut replay, start, LONG);
    assert!(holds(&replay), "the turn ended behind the list");
    message_arrives(&mut replay, b"next turn", start + LONG);
    let due = start + LONG + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), Some(AgentInputReason::TerminalDialog))
    );

    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, &codex("a recalled line"));
    ticks_from(&mut replay, due, LONG);
    assert!(holds(&replay), "the prompt contains text");
    draws(&mut replay, &codex(""));
    draws(&mut replay, b"\x1b[?25l");
    ticks_from(&mut replay, due + LONG, LONG);
    assert!(holds(&replay), "the cursor is still hidden");
    let back = due + LONG * 2;
    draws(&mut replay, &codex(""));
    ticks_from(&mut replay, back, TURNLESS_SUBMIT_SETTLE / 2);
    assert!(holds(&replay), "a transient prompt is not enough");
    ticks_from(&mut replay, back + TURNLESS_SUBMIT_SETTLE, LONG);
    assert!(!holds(&replay), "the panel closed");
    assert!(!replay.has_unsubmitted_controller_draft());
    assert_eq!(published(&replay), NOTHING_HELD);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// A turn that ran at the Enter stays that turn, whenever its provider tells
/// of it: late, after an approval in its middle, or while its end settles.
#[test]
fn a_turn_that_ran_at_the_enter_never_counts_as_a_new_one() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    let provider = AgentRuntimeStateSource::ProviderEvent;
    let working = || AgentRuntimeObservation::working(provider);
    for program in &PROGRAMS {
        let name = program.name;
        if program.at_rest.is_some() {
            // The program says that it works, the provider only later.
            let mut replay = program.rests();
            program.runs(&mut replay, "Say hi.");
            draws(&mut replay, WORKING);
            assert!(!holds(&replay), "{name}");
            program.opens_a_panel(&mut replay);
            reports(&mut replay, AgentRuntimeObservation::waiting(provider));
            reports(&mut replay, working());
            ticks_for(&mut replay, LONG);
            assert!(holds(&replay), "{name}: the report was late");
        }

        let mut replay = program.rests();
        reports(&mut replay, working());
        if program.at_rest.is_some() {
            draws(&mut replay, WORKING);
        }
        program.opens_a_panel(&mut replay);
        replay
            .apply_agent_state_report(state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                false,
            ))
            .unwrap();
        if program.at_rest.is_none() {
            presses_enter(&mut replay);
        }
        reports(&mut replay, working());
        assert!(holds(&replay), "{name}: it was approved");

        // Once that turn is over, what begins next is new.
        reports(&mut replay, AgentRuntimeObservation::waiting(provider));
        if let Some(at_rest) = program.at_rest {
            draws(&mut replay, at_rest);
        }
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay), "{name}: it ended");
        if program.at_rest.is_some() {
            draws(&mut replay, WORKING);
        } else {
            reports(&mut replay, working());
        }
        assert!(!holds(&replay), "{name}: the next turn");
    }

    // A provider that only tells of ends: this one is still settling.
    let completed = |id: &str| {
        let mut report = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        report.turn_completion_id = Some(id.into());
        report
    };
    let program = &PROGRAMS[5];
    let mut replay = program.rests();
    replay
        .apply_agent_state_report(completed("turn-1"))
        .unwrap();
    program.opens_a_panel(&mut replay);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay), "the first turn's end");
    replay
        .apply_agent_state_report(completed("turn-2"))
        .unwrap();
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay), "the next turn's");
}

/// The prompt belongs to the agent that drew it: another one started in the
/// same shell has its own.
#[test]
fn the_prompt_of_an_agent_that_exited_is_not_looked_for() {
    let mut replay = after_a_turn();
    reports(&mut replay, AgentRuntimeObservation::exited());
    types(&mut replay, "codex");
    presses_enter(&mut replay);
    draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
    draws(&mut replay, &codex(""));
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    );
    types(&mut replay, "/model");
    draws(&mut replay, &codex("/model"));
    presses_enter(&mut replay);
    draws(&mut replay, PANEL);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
    draws(&mut replay, &codex(""));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay));
    assert!(!replay.has_pending_controller_input());
}

/// A row with nothing on it is the same at any width, and at the bottom of
/// the screen, where there is none.
#[test]
fn a_prompt_above_nothing_is_the_same_after_a_resize() {
    let at_the_bottom =
        |rows: u16| format!("\x1b[?25h\x1b[H\x1b[2J\x1b[{rows};1H› \x1b[{rows};3H").into_bytes();
    let open = &PROGRAMS[5];
    for (rows, columns, back) in [(30, 120, open_prompt("")), (24, 100, at_the_bottom(24))] {
        let mut replay = open.rests();
        open.opens_a_panel(&mut replay);
        replay.resize(rows, columns).unwrap();
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay));
        draws(&mut replay, &back);
        ticks_for(&mut replay, LONG);
        assert!(!holds(&replay), "{rows} x {columns}");
    }
}

/// Work that went on already when the Enter came says nothing of it, but the
/// prompt does, so a message need not wait for a long turn to end.
#[test]
fn a_message_goes_once_the_prompt_is_back_in_a_running_turn() {
    let mut replay = after_a_turn();
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    draws(&mut replay, WORKING);
    types(&mut replay, "Use tabs.");
    draws(&mut replay, &claude("Use tabs."));
    presses_enter(&mut replay);
    draws(
        &mut replay,
        b"\x1b]7501;state=working:app=claude-code:msg=VGhpbmtpbmc=\x07",
    );
    draws(&mut replay, &claude(""));
    assert!(holds(&replay));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay), "while the turn runs");
}

/// A program that has not taken the line up yet still shows it.
#[test]
fn a_prompt_that_still_shows_the_submitted_line_is_not_back() {
    for program in &PROGRAMS {
        let mut replay = program.rests();
        program.runs(&mut replay, "Say hi.");
        draws(&mut replay, &(program.screen)("Say hi."));
        ticks_for(&mut replay, LONG);
        assert!(holds(&replay), "{}", program.name);
    }
}

#[test]
fn a_frame_from_before_the_enter_frees_nothing() {
    let mut replay = at_prompt();
    types(&mut replay, "/model");
    // The program stalls: its empty prompt is the one from before the text.
    presses_enter(&mut replay);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
    draws(&mut replay, PANEL);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
}

/// The Host can't tell when such a prompt is back, so only a report of the
/// provider's frees the terminal.
#[test]
fn a_message_waits_for_a_report_where_the_host_knows_no_prompt() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    presses_enter(&mut replay);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    assert!(!holds(&replay));
}

/// Another sender may wait until the program took that message
/// (`left_message`), but not because its Enter opened something.
#[test]
fn a_senders_own_enter_opens_nothing_that_holds_the_keys() {
    let holds = |replay: &TerminalReplay| replay.input_reserved_within(DraftGuardScope::OverDraft);
    let mut replay = at_prompt();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert!(!holds(&replay));

    // A person's earlier Enter that was taken up is no reason either.
    let mut replay = at_prompt();
    presses_enter(&mut replay);
    for observation in [
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    ] {
        reports(&mut replay, observation);
    }
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert!(!holds(&replay));
}

/// Antigravity reports nothing to its provider's hooks before its first turn,
/// but its program says when it works.
#[test]
fn a_message_waits_before_the_agents_first_turn_where_its_program_reports_itself() {
    let in_a_new_agent = || {
        let mut replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        reports(
            &mut replay,
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
        );
        replay
    };
    let mut silent = in_a_new_agent();
    draws(&mut silent, &open_prompt(""));
    presses_enter(&mut silent);
    assert!(!holds(&silent), "nothing would end the wait");

    let mut replay = in_a_new_agent();
    // Its question whether to trust the folder holds the keys itself, so what
    // was pressed there holds nothing once it closed.
    draws(
        &mut replay,
        b"\x1b]7501;state=blocked:kind=permission:app=antigravity\x07",
    );
    presses_enter(&mut replay);
    assert!(holds(&replay), "the question");
    draws(&mut replay, b"\x1b]7501;state=idle:app=antigravity\x07");
    draws(&mut replay, &antigravity(""));
    assert!(!holds(&replay), "at the prompt");

    types(&mut replay, "/artifact");
    draws(&mut replay, &antigravity("/artifact"));
    presses_enter(&mut replay);
    draws(&mut replay, PANEL);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay), "the panel is open");
    draws(&mut replay, &antigravity(""));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay), "back at the prompt");

    types(&mut replay, "Say hi.");
    presses_enter(&mut replay);
    assert!(holds(&replay));
    draws(&mut replay, b"\x1b]7501;state=working:app=antigravity\x07");
    assert!(!holds(&replay), "the turn runs");
}

/// What an agent shows before its prompt is over once its provider reports
/// that it waits, so the brief it was started with need not be given up.
#[test]
fn an_enter_before_the_agents_prompt_holds_no_brief() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    let mut replay =
        TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
    );
    draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
    draws(&mut replay, b"\x1b[H\x1b[2JNew hooks\r\n\r\n> 1. Continue");
    presses_enter(&mut replay);
    assert!(holds(&replay));
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    assert!(!holds(&replay));
}

/// Answering a startup question such as Codex's hook review when the initial
/// brief rode the launch command causes the provider's first report to be a
/// running turn rather than rest. That Enter did not open a panel, so it must
/// not keep holding later messages after the turn starts and finishes.
#[test]
fn an_enter_before_the_agents_first_turn_releases_held_messages() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    let mut replay =
        TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
    );
    draws(&mut replay, b"\x1b]7501;state=working:app=codex\x07");
    draws(&mut replay, b"\x1b[H\x1b[2JNew hooks\r\n\r\n> 1. Continue");
    presses_enter(&mut replay);
    assert!(holds(&replay));

    let arrived = Instant::now();
    message_arrives(&mut replay, b"follow-up message", arrived);
    ticks_from(
        &mut replay,
        arrived + ENTER_OPENED_SOMETHING,
        Duration::ZERO,
    );
    assert_eq!(published(&replay), (Some((1, true)), None));

    // The launch-carried prompt runs as the provider's first reported turn.
    let started = replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    assert!(matches!(started, AgentStateReportFold::Applied(_)));
    assert!(
        !holds(&replay),
        "the first turn settles the pre-prompt Enter"
    );
    assert_eq!(published(&replay), NOTHING_HELD);

    // Once that turn finishes at Codex's top-ruled prompt, nothing waits.
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        ))
        .unwrap();
    draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
    draws(&mut replay, &codex_top_rule(""));
    ticks_from(&mut replay, arrived + HELD_PROMPTS_GRACE, Duration::ZERO);
    assert!(!holds(&replay));
    assert_eq!(published(&replay), NOTHING_HELD);
}

/// A top-ruled prompt (like Codex above a blank row) is learned from a typed
/// turn, so an Enter pressed inside a panel opened without Enter still clears
/// once the prompt returns, even after a resize.
#[test]
fn an_enter_away_from_a_top_ruled_prompt_waits_for_the_one_the_host_knows() {
    let codex = &PROGRAMS[3];
    let mut replay = codex.rests();
    codex.runs(&mut replay, "Say hi.");
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    );
    draws(&mut replay, &codex_top_rule(""));
    assert!(!holds(&replay));

    // A shortcut opens a panel without Enter; an Enter inside it anchors to the panel.
    draws(&mut replay, PANEL);
    presses_enter(&mut replay);
    replay.resize(30, 120).unwrap();
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay), "the panel is open");

    draws(&mut replay, &codex_top_rule_wide(120, ""));
    ticks_for(&mut replay, LONG);
    assert!(
        !holds(&replay),
        "back at Codex's top-ruled prompt after resize"
    );
}

/// An agent takes its panels with it, and a shell's Enter opens none.
#[test]
fn an_enter_in_a_shell_holds_no_message() {
    let mut replay = at_prompt();
    types(&mut replay, "/exit");
    presses_enter(&mut replay);
    assert!(holds(&replay));
    reports(&mut replay, AgentRuntimeObservation::exited());
    assert!(!holds(&replay), "the agent exited");

    types(&mut replay, "claude");
    presses_enter(&mut replay);
    assert!(!holds(&replay), "a shell");
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    );
    assert!(!holds(&replay), "the agent it started");
    presses_enter(&mut replay);
    assert!(holds(&replay), "an Enter in that agent");

    // Any program may report itself, not only an agent's.
    let mut never_an_agent = replay_with_limits(TerminalReplayLimits::default());
    draws(&mut never_an_agent, b"\x1b]7501;state=idle:app=a-build\x07");
    presses_enter(&mut never_an_agent);
    assert!(!holds(&never_an_agent));
}

/// A dialog the program reports holds the keys itself until it is closed, so
/// its answer holds nothing more.
#[test]
fn the_answer_to_a_reported_dialog_holds_no_message() {
    let mut replay = at_prompt();
    draws(
        &mut replay,
        b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07",
    );
    presses_enter(&mut replay);
    assert!(holds(&replay), "the dialog is open");
    draws(&mut replay, WORKING);
    assert!(!holds(&replay), "it closed, and the work goes on");
}

/// Another agent's message arrives at `now` and is refused; what that publishes.
fn message_arrives(
    replay: &mut TerminalReplay,
    text: &[u8],
    now: Instant,
) -> Option<AgentRuntimeStateProjection> {
    message_arrives_as(replay, text, now, AgentPromptAdmission::Refused)
}

/// As `message_arrives`, where the Host answers it `admitted`: one that
/// would wait is refused all the same to a sender that may not, such as an
/// inbox wake (`input_transaction::agent_prompt_refusal`).
fn message_arrives_as(
    replay: &mut TerminalReplay,
    text: &[u8],
    now: Instant,
    admitted: AgentPromptAdmission,
) -> Option<AgentRuntimeStateProjection> {
    assert_eq!(admission(replay), admitted);
    replay
        .hold_agent_prompt_at(AgentPromptKey::of(text).into(), 1_000, now)
        .unwrap()
}

/// What the Host publishes now of the messages it holds: how many, whether an
/// Enter opened what holds them, and the wait it raises.
fn published(replay: &TerminalReplay) -> (Option<(u64, bool)>, Option<AgentInputReason>) {
    let state = replay.published_agent_runtime_state.as_ref().unwrap();
    assert_eq!(
        state.input_reason.is_some(),
        state.attention == AgentRuntimeAttention::InputRequired
    );
    (
        state
            .held_prompts
            .as_ref()
            .map(|held| (held.count, held.opened_by_enter)),
        state.input_reason,
    )
}

const NOTHING_HELD: (Option<(u64, bool)>, Option<AgentInputReason>) = (None, None);

#[test]
fn messages_behind_what_an_enter_opened_are_counted_and_then_wait_on_the_person() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        program.opens_a_panel(&mut replay);
        let start = Instant::now();
        assert_eq!(message_arrives(&mut replay, b"message 1", start), None);
        assert_eq!(message_arrives(&mut replay, b"message 1", start), None);
        let shown = start + ENTER_OPENED_SOMETHING;
        ticks_from(&mut replay, start, ENTER_OPENED_SOMETHING / 2);
        assert_eq!(published(&replay), NOTHING_HELD, "{name}: an Enter so far");

        ticks_from(&mut replay, shown, Duration::ZERO);
        assert_eq!(published(&replay), (Some((1, true)), None), "{name}");
        let stoppable = replay.is_stop_boundary();
        let due = start + HELD_PROMPTS_GRACE;
        ticks_from(&mut replay, due - Duration::from_secs(1), Duration::ZERO);
        assert_eq!(published(&replay), (Some((1, true)), None), "{name}");
        ticks_from(&mut replay, due, Duration::ZERO);
        assert_eq!(
            published(&replay),
            (Some((1, true)), Some(AgentInputReason::TerminalDialog)),
            "{name}: the person closes what is open"
        );
        assert_eq!(admission(&replay), AgentPromptAdmission::Refused, "{name}");
        assert_eq!(
            replay.is_stop_boundary(),
            stoppable,
            "{name}: raising it decides nothing about a stop"
        );

        draws(&mut replay, &(program.screen)(""));
        ticks_from(&mut replay, due, TURNLESS_SUBMIT_SETTLE);
        assert_eq!(published(&replay), NOTHING_HELD, "{name}: closed");
        assert!(!holds(&replay), "{name}");
    }
}

#[test]
fn enough_messages_behind_what_an_enter_opened_wait_on_the_person_at_once() {
    let program = &PROGRAMS[0];
    let mut replay = program.rests();
    program.opens_a_panel(&mut replay);
    let start = Instant::now();
    for message in 0..HELD_PROMPTS_DUE_COUNT {
        message_arrives(&mut replay, &message.to_be_bytes(), start);
    }
    assert_eq!(published(&replay), NOTHING_HELD, "an Enter so far");
    ticks_from(&mut replay, start + ENTER_OPENED_SOMETHING, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (
            Some((HELD_PROMPTS_DUE_COUNT, true)),
            Some(AgentInputReason::TerminalDialog)
        )
    );

    // Whoever presses a key there is there: what the choice opens next holds
    // the messages anew.
    presses_enter(&mut replay);
    ticks_from(&mut replay, start + LONG, Duration::ZERO);
    assert_eq!(published(&replay), NOTHING_HELD);
    assert!(holds(&replay));
}

#[test]
fn an_enter_that_opened_nothing_never_says_that_messages_wait() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        program.runs(&mut replay, "");
        let start = Instant::now();
        for message in 0..HELD_PROMPTS_DUE_COUNT {
            message_arrives_as(
                &mut replay,
                &message.to_be_bytes(),
                start,
                program.admits_behind_an_enter(),
            );
        }
        let mut now = start;
        while now < start + LONG {
            ticks_from(&mut replay, now, Duration::ZERO);
            assert_eq!(published(&replay), NOTHING_HELD, "{name}");
            now += Duration::from_millis(250);
        }
        assert!(!holds(&replay), "{name}");
    }
}

#[test]
fn a_turn_that_began_after_the_enter_releases_the_messages_behind_it() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        program.runs(&mut replay, "do it");
        message_arrives_as(
            &mut replay,
            b"message 1",
            Instant::now(),
            program.admits_behind_an_enter(),
        );
        // The program says so first, where it reports itself at all.
        if program.at_rest.is_some() {
            draws(&mut replay, WORKING);
        } else {
            reports(
                &mut replay,
                AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
            );
        }
        assert!(!replay.held_agent_prompts.holds_any(), "{name}");
        assert_eq!(published(&replay), NOTHING_HELD, "{name}");
    }
}

#[test]
fn messages_behind_a_panel_wait_for_the_turn_before_they_wait_on_the_person() {
    let program = &PROGRAMS[0];
    let mut replay = program.rests();
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    draws(&mut replay, WORKING);
    program.opens_a_panel(&mut replay);
    let start = Instant::now();
    message_arrives(&mut replay, b"message 1", start);
    let due = start + HELD_PROMPTS_GRACE;
    replay.working_deadline = None;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), None),
        "the turn still runs"
    );
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    );
    draws(&mut replay, IDLE);
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), Some(AgentInputReason::TerminalDialog))
    );
}

#[test]
fn unsent_text_is_named_before_what_an_enter_opened() {
    let program = &PROGRAMS[0];
    let mut replay = program.rests();
    program.opens_a_panel(&mut replay);
    types(&mut replay, "opus");
    let start = Instant::now();
    message_arrives(&mut replay, b"message 1", start);
    assert_eq!(published(&replay), (Some((1, false)), None));
    let due = start + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, false)), Some(AgentInputReason::HeldPrompts))
    );
    assert_eq!(
        offered_draft(&replay),
        None,
        "the panel would take the keys that send or clear it"
    );
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(4), ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(published(&replay), NOTHING_HELD, "another hold");
    message_arrives(&mut replay, b"message 1", due);
    ticks_from(&mut replay, due + ENTER_OPENED_SOMETHING, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), None),
        "the panel still holds it"
    );
}

/// The text a person may send or clear from outside the terminal.
fn offered_draft(replay: &TerminalReplay) -> Option<String> {
    let held = replay.published_agent_runtime_state.as_ref()?;
    let draft = held.held_prompts.as_ref()?.draft.as_ref()?;
    assert!(replay.draft_resolution_admitted(draft.revision));
    Some(draft.preview.clone())
}

#[test]
fn keys_that_choose_in_what_an_enter_opened_are_no_unsent_text() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        program.opens_a_panel(&mut replay);
        let start = Instant::now();
        message_arrives(&mut replay, b"message 1", start);
        presses_uncounted_key(&mut replay);
        ticks_from(&mut replay, start + HELD_PROMPTS_GRACE, Duration::ZERO);
        assert_eq!(
            published(&replay),
            (Some((1, true)), Some(AgentInputReason::TerminalDialog)),
            "{name}"
        );
    }

    // At a prompt the same key may have recalled a line.
    let program = &PROGRAMS[0];
    let mut replay = program.rests();
    presses_uncounted_key(&mut replay);
    message_arrives(&mut replay, b"message 1", Instant::now());
    assert_eq!(published(&replay), (Some((1, false)), None));
}

/// The Host saw no line typed at this prompt yet, as with a worker that only
/// had its brief.
#[test]
fn keys_pressed_in_a_panel_leave_no_unsent_text_once_it_is_closed() {
    for program in &PROGRAMS {
        for key in ["an arrow", "2"] {
            let name = format!("{}, {key}", program.name);
            let mut replay = program.rests();
            program.opens_a_panel(&mut replay);
            if key == "2" {
                types(&mut replay, key);
            } else {
                presses_uncounted_key(&mut replay);
            }
            draws(&mut replay, PANEL);
            ticks_for(&mut replay, LONG);
            assert!(replay.has_unsubmitted_controller_draft(), "{name}");
            replay
                .record_controller_non_inserting_key()
                .expect("Escape closes it");
            draws(&mut replay, &(program.screen)(""));
            ticks_for(&mut replay, LONG);
            assert!(!holds(&replay), "{name}");
            assert!(!replay.has_unsubmitted_controller_draft(), "{name}");

            // What stands at the prompt is a draft still.
            let mut replay = program.rests();
            program.opens_a_panel(&mut replay);
            presses_uncounted_key(&mut replay);
            draws(&mut replay, &(program.screen)("an earlier line"));
            ticks_for(&mut replay, LONG);
            assert!(!holds(&replay), "{name}");
            assert!(replay.has_unsubmitted_controller_draft(), "{name}");
        }
    }
}

/// An arrow's draft is read as soon as it may have been drawn; text a person
/// typed after it may come late from a busy program.
#[test]
fn text_typed_after_a_key_in_a_panel_stays_while_a_slow_program_draws_it() {
    for program in &PROGRAMS {
        let name = program.name;
        let mut replay = program.rests();
        program.opens_a_panel(&mut replay);
        presses_uncounted_key(&mut replay);
        draws(&mut replay, &(program.screen)(""));
        let closed = Instant::now();
        for look in [Duration::ZERO, TURNLESS_SUBMIT_SETTLE] {
            ticks_from(&mut replay, closed + look, Duration::ZERO);
        }
        assert!(!holds(&replay), "{name}: the prompt is back");
        assert!(replay.has_unsubmitted_controller_draft(), "{name}");
        types(&mut replay, "fix");
        let typed = Instant::now();
        ticks_from(&mut replay, typed, COUNTED_TEXT_GONE * 2);
        assert!(replay.has_unsubmitted_controller_draft(), "{name}");

        // A frame from before the text comes first.
        draws(&mut replay, &(program.screen)(""));
        ticks_from(&mut replay, typed, COUNTED_TEXT_GONE / 2);
        assert!(replay.has_unsubmitted_controller_draft(), "{name}");
        draws(&mut replay, &(program.screen)("fix"));
        ticks_from(&mut replay, typed, LONG);
        assert!(replay.has_unsubmitted_controller_draft(), "{name}");

        // Taken off the line, it is gone.
        draws(&mut replay, &(program.screen)(""));
        ticks_from(&mut replay, typed + LONG, LONG);
        assert!(!replay.has_unsubmitted_controller_draft(), "{name}");
    }
}

#[test]
fn text_typed_after_a_panel_closed_has_the_whole_grace() {
    let program = &PROGRAMS[0];
    let mut replay = program.rests();
    program.opens_a_panel(&mut replay);
    let start = Instant::now();
    message_arrives(&mut replay, b"message 1", start);
    let back = start + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, back, Duration::ZERO);
    assert_eq!(published(&replay).1, Some(AgentInputReason::TerminalDialog));

    // They close it and type at once, before the prompt counts as back.
    draws(&mut replay, &(program.screen)(""));
    types(&mut replay, "and");
    draws(&mut replay, &(program.screen)("and"));
    assert_eq!(published(&replay), NOTHING_HELD);
    message_arrives(&mut replay, b"message 1", back);
    ticks_from(&mut replay, back, HELD_PROMPTS_GRACE / 2);
    assert!(!holds(&replay), "the prompt takes keys");
    assert_eq!(published(&replay), (Some((1, false)), None));
    assert_eq!(offered_draft(&replay).as_deref(), Some("and"));
    ticks_from(&mut replay, back, HELD_PROMPTS_GRACE);
    assert_eq!(
        published(&replay),
        (Some((1, false)), Some(AgentInputReason::HeldPrompts))
    );
}

/// A Codex prompt that uses `»` instead of `›` recovers after an Enter in a
/// panel — both after a running turn (#3757) and while resting at idle when no
/// prompt frame was learned yet or when the prompt marker/frame changed (#5131).
#[test]
fn a_codex_prompt_with_guillemet_clears_a_panel_enter_after_a_turn_or_at_rest() {
    use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention};

    // 1. Enter in a startup/running-turn panel with hidden cursor at the right
    // margin, then returning to `» Ask Codex to do anything`.
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    let list = b"\x1b[H\x1b[2JHooks\r\n  Review hooks\r\n  Enter to review, Esc to close\x1b[3;100H\x1b[?25l";
    draws(&mut replay, list);
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    presses_enter(&mut replay);
    draws(
        &mut replay,
        b"\x1b[H\x1b[2JDetails\r\n  Esc to go back\x1b[?25l",
    );
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        ))
        .unwrap();
    let start = Instant::now();
    message_arrives(&mut replay, b"follow-up", start);
    let due = start + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), Some(AgentInputReason::TerminalDialog))
    );

    // Must keep holding on non-empty prompt, hidden cursor, or open sync update.
    draws(&mut replay, &codex_guillemet("typed text"));
    ticks_from(&mut replay, due, LONG);
    assert!(holds(&replay), "non-empty prompt still holds");
    draws(&mut replay, &codex_guillemet(""));
    draws(&mut replay, b"\x1b[?25l");
    ticks_from(&mut replay, due + LONG, LONG);
    assert!(holds(&replay), "hidden cursor still holds");
    draws(&mut replay, b"\x1b[?2026h");
    draws(&mut replay, &codex_guillemet(""));
    ticks_from(&mut replay, due + LONG * 2, LONG);
    assert!(holds(&replay), "open synchronized update still holds");
    draws(&mut replay, b"\x1b[?2026l");

    let back = due + LONG * 3;
    ticks_from(&mut replay, back, TURNLESS_SUBMIT_SETTLE / 2);
    assert!(holds(&replay), "transient prompt is not enough");
    ticks_from(&mut replay, back + TURNLESS_SUBMIT_SETTLE, LONG);
    assert!(!holds(&replay), "panel closed back to guillemet prompt");
    assert_eq!(published(&replay), NOTHING_HELD);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    // 2. Resting Codex with no learned KnownPrompt: panel opened without Enter,
    // Enter pressed at col 0 (pressed_at = None) or on a panel item (non-margin
    // LineAnchor), messages held as terminal_dialog, then closed back to a
    // resized `» Ask Codex to do anything` prompt.
    let panel_with_item_cursor: &[u8] = b"\x1b[H\x1b[2JSelect model\r\n\r\n> 1. Default\x1b[3;13H";
    for (case, panel, arrow_before_close) in [
        ("col-0 hidden panel", PANEL, false),
        ("item-cursor panel", panel_with_item_cursor, false),
        ("arrow in panel before Escape", PANEL, true),
    ] {
        let replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        let (mut replay, _) = provider_ready(replay);
        draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
        draws(&mut replay, panel);
        presses_enter(&mut replay);
        draws(&mut replay, PANEL);
        if arrow_before_close {
            presses_uncounted_key(&mut replay);
        }
        let arrived = Instant::now();
        message_arrives(&mut replay, b"waiting msg", arrived);
        let due = arrived + HELD_PROMPTS_GRACE;
        ticks_from(&mut replay, due, Duration::ZERO);
        assert_eq!(
            published(&replay),
            (Some((1, true)), Some(AgentInputReason::TerminalDialog)),
            "{case}: open panel raises terminal_dialog"
        );

        if arrow_before_close {
            replay.record_controller_non_inserting_key().unwrap();
        }
        replay.resize(30, 62).unwrap();
        draws(&mut replay, &codex_guillemet_wide(62, ""));
        ticks_from(&mut replay, due, LONG);
        assert!(!holds(&replay), "{case}: person_enter clears");
        assert!(
            !replay.has_unsubmitted_controller_draft(),
            "{case}: panel navigation leaves no draft"
        );
        assert!(
            !replay.has_pending_controller_input(),
            "{case}: turnless submit clears"
        );
        assert_eq!(published(&replay), NOTHING_HELD, "{case}");
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
    }

    // 3. Earlier typed turn taught KnownPrompt with `› ` top-rule, then Codex
    // switched to `» ` between two rules.
    let codex_top = &PROGRAMS[3];
    let mut replay = codex_top.rests();
    codex_top.runs(&mut replay, "Say hi.");
    reports(
        &mut replay,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    );
    reports(
        &mut replay,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    );
    draws(&mut replay, &codex_guillemet(""));
    types(&mut replay, "/model");
    draws(&mut replay, &codex_guillemet("/model"));
    presses_enter(&mut replay);
    draws(&mut replay, PANEL);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay), "panel stays held");
    draws(&mut replay, &codex_guillemet(""));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay), "marker/frame change still settles");
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// Codex 0.180.0 draws shaded blank rows above and below its prompt with no
/// horizontal rules (`PromptFrame::around` is `None`). Panel Enters and
/// turnless submits still settle once the shaded empty prompt returns, while
/// real prompts, undrawn submits, and agents without program status keep their
/// guards (#5131).
#[test]
fn a_shaded_ruleless_codex_prompt_clears_a_panel_enter_and_guards_real_turns() {
    let resting_shaded = || {
        let replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        let (mut replay, _) = provider_ready(replay);
        draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
        draws(&mut replay, &codex_shaded(""));
        replay
    };

    // 1. `/model` -> panel -> resize -> shaded empty prompt settles both holds.
    let mut replay = resting_shaded();
    types(&mut replay, "/model");
    draws(&mut replay, &codex_shaded("/model"));
    presses_enter(&mut replay);
    draws(&mut replay, PANEL);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
    assert!(replay.has_pending_controller_input());
    replay.resize(30, 80).unwrap();
    draws(&mut replay, &codex_shaded_wide(80, ""));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay));
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    // 2. Panel opened without Enter + arrow + Escape back to shaded prompt.
    let mut replay = resting_shaded();
    draws(&mut replay, PANEL);
    presses_enter(&mut replay);
    presses_uncounted_key(&mut replay);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
    replay.record_controller_non_inserting_key().unwrap();
    draws(&mut replay, &codex_shaded(""));
    ticks_for(&mut replay, LONG);
    assert!(!holds(&replay));
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    // 3. Stalled program that has not drawn `/model` yet still holds.
    let mut replay = resting_shaded();
    types(&mut replay, "/model");
    presses_enter(&mut replay);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay), "undrawn text cannot settle on stale prompt");
    assert!(replay.has_pending_controller_input());

    // 4. A real prompt the program took up still waits for its provider report,
    // even if Codex returns to idle and draws an empty prompt first.
    let mut replay = resting_shaded();
    types(&mut replay, "Say hi.");
    draws(&mut replay, &codex_shaded("Say hi."));
    presses_enter(&mut replay);
    draws(&mut replay, b"\x1b]7501;state=working:app=codex\x07");
    draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
    draws(&mut replay, &codex_shaded(""));
    ticks_for(&mut replay, LONG);
    assert!(
        replay.has_pending_controller_input(),
        "busy report means a turn may have started; wait for provider report"
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);

    // 5. Without program status, a submitted prompt waits for a provider report.
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    draws(&mut replay, &codex_shaded(""));
    types(&mut replay, "Say hi.");
    draws(&mut replay, &codex_shaded("Say hi."));
    presses_enter(&mut replay);
    draws(&mut replay, &codex_shaded(""));
    ticks_for(&mut replay, LONG);
    assert!(
        replay.has_pending_controller_input(),
        "without program status, submit waits for provider report"
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
}

/// Codex 0.180.0's text-input panel (`CustomPromptView` for `/rename` and
/// `/review` custom instructions) draws a non-bold `›`, visible cursor, faint
/// placeholder, and blank rows above and below while still reporting `idle`.
/// Both the Enter hold and the pending submit must stay held for longer than
/// `LONG` while that panel is open, and clear once Escape returns the real
/// bold Codex prompt (#5131).
#[test]
fn codex_custom_prompt_panel_holds_enter_and_submit_until_escape_returns_the_prompt() {
    let resting_shaded = || {
        let replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        let (mut replay, _) = provider_ready(replay);
        draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
        draws(&mut replay, &codex_shaded(""));
        replay
    };
    let rename_panel = codex_custom_prompt_panel("Name thread", "Type a name and press Enter");
    let review_custom_panel = codex_custom_prompt_panel(
        "Custom review instructions",
        "Type instructions and press Enter",
    );
    let review_list = "\x1b[H\x1b[2J  \x1b[1mSelect a review preset\x1b[22m\r\n\r\n  1. Review against a base branch\r\n\x1b[1m\x1b[36m› 4. Custom review instructions\x1b[0m\r\n\x1b[?25l".as_bytes();

    // 1. `/rename` typed at the shaded prompt opens the text-input panel.
    let mut replay = resting_shaded();
    types(&mut replay, "/rename");
    draws(&mut replay, &codex_shaded("/rename"));
    presses_enter(&mut replay);
    draws(&mut replay, &rename_panel);
    let opened = Instant::now();
    message_arrives(&mut replay, b"waiting msg", opened);
    ticks_from(&mut replay, opened, LONG * 2);
    assert!(holds(&replay), "/rename panel keeps Enter hold past LONG");
    assert!(
        replay.has_pending_controller_input(),
        "/rename panel keeps submit pending past LONG"
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    let due = opened + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), Some(AgentInputReason::TerminalDialog))
    );

    // Escape closes `/rename` back to the real bold shaded prompt.
    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, &codex_shaded(""));
    ticks_from(&mut replay, due, TURNLESS_SUBMIT_SETTLE);
    assert!(!holds(&replay), "Enter hold clears once /rename closes");
    assert!(
        !replay.has_pending_controller_input(),
        "submit settles once /rename closes"
    );
    assert_eq!(published(&replay), NOTHING_HELD);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    // 2. `/review` typed at the shaded prompt opens the preset list, then
    // Enter in that list opens custom review instructions.
    let mut replay = resting_shaded();
    types(&mut replay, "/review");
    draws(&mut replay, &codex_shaded("/review"));
    presses_enter(&mut replay);
    draws(&mut replay, review_list);
    ticks_for(&mut replay, LONG);
    assert!(holds(&replay));
    assert!(replay.has_pending_controller_input());

    presses_uncounted_key(&mut replay);
    presses_enter(&mut replay);
    draws(&mut replay, &review_custom_panel);
    let opened = Instant::now();
    message_arrives(&mut replay, b"waiting msg", opened);
    ticks_from(&mut replay, opened, LONG * 2);
    assert!(
        holds(&replay),
        "/review custom panel keeps Enter hold past LONG"
    );
    assert!(
        replay.has_pending_controller_input(),
        "/review custom panel keeps submit pending past LONG"
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    let due = opened + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), Some(AgentInputReason::TerminalDialog))
    );

    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, &codex_shaded(""));
    ticks_from(&mut replay, due, TURNLESS_SUBMIT_SETTLE);
    assert!(
        !holds(&replay),
        "Enter hold clears once /review custom closes"
    );
    assert!(
        !replay.has_pending_controller_input(),
        "submit settles once /review custom closes"
    );
    assert_eq!(published(&replay), NOTHING_HELD);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    // 3. Enter directly inside a review list with no prior KnownPrompt opens
    // custom review instructions, then Escape brings back the bold Ultra prompt.
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
    draws(&mut replay, review_list);
    presses_enter(&mut replay);
    draws(&mut replay, &review_custom_panel);
    let opened = Instant::now();
    message_arrives(&mut replay, b"waiting msg", opened);
    ticks_from(&mut replay, opened, LONG * 2);
    assert!(holds(&replay), "list-opened panel keeps Enter hold");
    assert!(
        replay.has_pending_controller_input(),
        "list-opened panel keeps submit pending"
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    let due = opened + HELD_PROMPTS_GRACE;
    ticks_from(&mut replay, due, Duration::ZERO);
    assert_eq!(
        published(&replay),
        (Some((1, true)), Some(AgentInputReason::TerminalDialog))
    );

    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, &codex_guillemet(""));
    ticks_from(&mut replay, due, TURNLESS_SUBMIT_SETTLE);
    assert!(!holds(&replay));
    assert!(!replay.has_pending_controller_input());
    assert_eq!(published(&replay), NOTHING_HELD);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}
