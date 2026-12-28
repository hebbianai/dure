//! What a provider's program means by the status it reports about itself
//! (OSC 7501, the Program Status Protocol).
//!
//! The Hmux Host takes `blocked` for a dialog that holds the terminal's keys:
//! it shows the agent as waiting for the person and lets no sender write,
//! since text and Enter would answer the dialog. A program may say `blocked`
//! for less.
//!
//! agy does (1.6.1). When a turn that wrote an artifact ends, it reports
//! `blocked` with kind `permission` and "Approve plan" until the next message,
//! though its prompt is up and takes that message (#2652). The dialogs it
//! reports, a tool's approval, a question, a sign-in and a folder to trust,
//! come first and have words of their own.
//!
//! The words are the same for a plan that waits for the person's approval and
//! for a note they may look at. agy's hook adapter reads which it was
//! (`managed-antigravity-hook.mjs`): it reports an approval, or names the
//! turn that asks for nothing. The Host frees the agent only on that name.
//!
//! A program at rest may also end a turn its hooks never do. agy (1.5.32,
//! 1.6.2) runs no `Stop` for a turn the person cancels with Escape or Ctrl+C,
//! and none that says all is over for one that waited for a background
//! subagent. Its status tells both: it says `working` or `blocked` for as long
//! as the turn runs or waits for what it started, however quiet, and then
//! `done`, or `idle` once it was cancelled, though a command an earlier turn
//! left may still run (#2393).
use hmux_session_protocol::{
    AgentProvider, ProgramStatusBlockedKind, ProgramStatusProjection, ProgramStatusState,
};
use std::time::Duration;

/// What a program reports while something of a finished turn is left to
/// review, at its own prompt.
struct OpenReview {
    app: &'static str,
    blocked_kind: ProgramStatusBlockedKind,
    message: &'static str,
}

const OPEN_REVIEWS: &[OpenReview] = &[OpenReview {
    app: "antigravity",
    blocked_kind: ProgramStatusBlockedKind::Permission,
    message: "Approve plan",
}];

/// Whether `status` says that the program left a review open, at its own
/// prompt, and not that a dialog holds the keys.
#[must_use]
pub fn is_open_review(status: &ProgramStatusProjection) -> bool {
    status.state == ProgramStatusState::Blocked
        && OPEN_REVIEWS.iter().any(|review| {
            status.blocked_kind == Some(review.blocked_kind)
                && status.app.as_deref() == Some(review.app)
                && status.message.as_deref() == Some(review.message)
        })
}

/// A hook-backed program keeps the Host's report delay. A controller
/// turn requires a working report from the provider's own app first.
struct TurnStatus {
    app: &'static str,
    controller: Option<AgentProvider>,
}

const RESTS_ONCE_ITS_TURN_IS_OVER: &[TurnStatus] = &[
    TurnStatus {
        app: "antigravity",
        controller: None,
    },
    TurnStatus {
        app: "goose",
        controller: Some(AgentProvider::Goose),
    },
    TurnStatus {
        app: "hermes",
        controller: Some(AgentProvider::Hermes),
    },
    TurnStatus {
        app: "kimi-code",
        controller: Some(AgentProvider::Kimi),
    },
    TurnStatus {
        app: "omp",
        controller: Some(AgentProvider::OhMyPi),
    },
    TurnStatus {
        app: "copilot",
        controller: Some(AgentProvider::Copilot),
    },
];

fn turn_status(app: &str) -> Option<&'static TurnStatus> {
    RESTS_ONCE_ITS_TURN_IS_OVER
        .iter()
        .find(|entry| entry.app == app)
}

/// Recognize the prompt slots emitted by the native launch adapter. A
/// conversation ID or Goose's empty interactive placeholder carries no input.
/// Never parse shell text, and keep the message itself out of replay.
#[must_use]
pub fn launch_brief(
    provider_id: &str,
    args: &[String],
    private_input: bool,
) -> Option<AgentProvider> {
    use AgentProvider::{Copilot, Goose, Hermes, OhMyPi};
    let provider = AgentProvider::from_id(provider_id)?;
    let named = |flag: &str| {
        // The launch adapter joins a leading dash to the flag with '='.
        matches!(args, [.., key, text] if key == flag && !text.starts_with('-') && !text.trim().is_empty())
            || args.last().is_some_and(|last| {
                last.strip_prefix(flag)
                    .and_then(|arg| arg.strip_prefix('='))
                    .is_some_and(|text| !text.trim().is_empty())
            })
    };
    let carries = match provider {
        Goose => args.windows(3).any(|slot| {
            slot[0] == "run"
                && slot[1] == "--interactive"
                && ((private_input && slot[2] == "--instructions")
                    || slot[2]
                        .strip_prefix("--text=")
                        .is_some_and(|text| !text.trim().is_empty()))
        }),
        Hermes => named("-q"),
        OhMyPi => {
            matches!(args, [.., separator, text] if separator == "--" && !text.trim().is_empty())
        }
        Copilot => named("--interactive"),
        _ => false,
    };
    carries.then_some(provider)
}

/// The provider and minimum continuous rest for a controller-submitted turn.
#[must_use]
pub fn controller_turn(app: &str, state: ProgramStatusState) -> Option<(AgentProvider, Duration)> {
    use AgentProvider::{Hermes, OhMyPi};
    use ProgramStatusState::{Done, Error, Idle};
    let provider = turn_status(app)?.controller?;
    let rest = match (provider, state) {
        // Hermes v1.1.2 can repeat the previous outcome before message.start.
        // Under load we saw done for 1.381 s and idle for 2.085 s.
        (Hermes, Done) => Duration::from_millis(1500),
        (Hermes, Idle) => Duration::from_millis(2500),
        // These clients can leave error up during model retry backoff.
        // Give a failure its own bound even if the command ran for hours.
        (Hermes | OhMyPi, Error) => Duration::from_secs(120),
        _ => Duration::from_millis(250),
    };
    Some((provider, rest))
}

/// Whether `status` says that the program's turn is over, though the
/// provider may never report its end.
#[must_use]
pub fn ends_turn(status: &ProgramStatusProjection) -> bool {
    matches!(
        status.state,
        ProgramStatusState::Idle | ProgramStatusState::Done
    ) && status.app.as_deref().and_then(turn_status).is_some()
}

/// How a row begins that `provider`'s program draws under every menu of its
/// own, below its prompt, where it reports no status for the menu. Such a menu
/// takes the keys: text goes to its search, and Enter takes the row it selects.
///
/// agy (1.6.4) opens one by itself at a usage limit, with "Add AI credits"
/// selected, and says `working` or `error` meanwhile. `/model`, `/config` and
/// its other panels end with the same row. The lists it completes a line from
/// don't: the prompt has the keys there.
#[must_use]
pub fn menu_row(provider: &str) -> Option<&'static str> {
    (provider == "antigravity").then_some("Keyboard: ")
}

/// How the menus begin that agy (1.6.4) opens by itself at a usage limit.
const LIMIT_MENU_TITLES: [&str; 3] = [
    "Quota limit reached",
    "Out of AI credits",
    "Upgrade to keep going",
];

/// A menu the provider's program draws below its prompt ([`menu_row`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenMenu {
    /// One the program opened by itself at a usage limit. Escape closes it,
    /// and the agent stays stopped at its prompt.
    AtLimit,
    /// One the person may have opened, or whose title the screen cuts off.
    Other,
}

/// The menu `screen` shows open.
#[must_use]
pub fn open_menu(provider: &str, screen: &str) -> Option<OpenMenu> {
    let last_row = menu_row(provider)?;
    let below_prompt = || {
        screen
            .lines()
            .rev()
            .take_while(|row| !row.starts_with("───"))
    };
    if !below_prompt().any(|row| row.starts_with(last_row)) {
        return None;
    }
    let at_limit =
        below_prompt().any(|row| LIMIT_MENU_TITLES.iter().any(|title| row.starts_with(title)));
    Some(if at_limit {
        OpenMenu::AtLimit
    } else {
        OpenMenu::Other
    })
}

/// agy accepts successive messages while a command runs, but reports no
/// new provider step until the command returns. Only the durable Work
/// sender opts into this queue.
#[must_use]
pub fn queued_message_key(provider: &str) -> Option<(&'static str, &'static str, u32)> {
    // Alt+M (modifier bit 2) asks for the messages at the next step.
    (provider == "antigravity").then_some(("m", "KeyM", 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProgramStatusBlockedKind::{Auth, Permission, Question};

    fn status(
        state: ProgramStatusState,
        blocked_kind: Option<ProgramStatusBlockedKind>,
        app: &str,
        message: &str,
    ) -> ProgramStatusProjection {
        ProgramStatusProjection {
            state,
            blocked_kind,
            app: Some(app.into()),
            message: Some(message.into()),
        }
    }

    /// agy 1.6.1's report, its other waits, each with a dialog that takes the
    /// keys, and the same words from another program.
    #[test]
    fn only_agys_own_report_is_an_open_review() {
        for (app, kind, message, review) in [
            ("antigravity", Permission, "Approve plan", true),
            ("antigravity", Permission, "Approve Command: ls", false),
            ("antigravity", Permission, "Approve subagent action", false),
            ("antigravity", Permission, "Trust this folder?", false),
            ("antigravity", Question, "Answer question", false),
            ("antigravity", Question, "Approve plan", false),
            ("antigravity", Auth, "Sign in required", false),
            ("claude-code", Permission, "Approve plan", false),
        ] {
            let status = status(ProgramStatusState::Blocked, Some(kind), app, message);
            assert_eq!(is_open_review(&status), review, "{app}: {message}");
        }
    }

    #[test]
    fn only_agy_draws_a_known_row_under_its_menus() {
        assert_eq!(menu_row("antigravity"), Some("Keyboard: "));
        assert_eq!(menu_row("claude"), None);
    }

    #[test]
    fn only_the_menu_agy_opens_at_a_limit_is_one_of_a_limit() {
        let rule = "─".repeat(80);
        let open = |provider: &str, above: &str, below: &str| {
            open_menu(provider, &format!("{above}\n{rule}\n>\n{rule}\n{below}\n"))
        };
        let keys = "Keyboard: ↑/↓ Navigate  enter Select  esc Close";
        for title in LIMIT_MENU_TITLES {
            let menu =
                format!("Antigravity CLI\n{title}  (Google AI Ultra)\n> Add AI credits\n{keys}");
            assert_eq!(open("antigravity", "", &menu), Some(OpenMenu::AtLimit));
            assert_eq!(open("claude", "", &menu), None);
            // An answer that quotes it stands above the prompt.
            assert_eq!(open("antigravity", &menu, "? for shortcuts"), None);
            assert_eq!(open("antigravity", "", title), None);
        }
        // A pane too short for the title says nothing of a limit.
        for menu in ["Switch Model\n> Gemini 4 Neon", "> Add AI credits"] {
            let menu = format!("{menu}\n{keys}");
            assert_eq!(
                open("antigravity", "Quota limit reached", &menu),
                Some(OpenMenu::Other)
            );
        }
    }

    #[test]
    fn a_launch_has_to_carry_a_message_to_own_an_answer() {
        use AgentProvider::{Copilot, Goose, Hermes, Kimi, OhMyPi};

        let empty = ["run", "--interactive", "--text="];
        let resume = [
            "run",
            "--interactive",
            "--text=",
            "--resume",
            "--session-id",
            "id",
        ];
        let text = ["run", "--interactive", "--text=brief", "--model", "model"];
        let instructions = ["run", "--interactive", "--instructions", "/dev/fd/3"];
        for (provider, args, private, carries) in [
            (Goose, &empty[..], false, false),
            (Goose, &resume, false, false),
            (Goose, &empty, true, false),
            (Goose, &text, false, true),
            (Goose, &instructions, true, true),
            (Goose, &instructions, false, false),
            (Hermes, &["chat", "--tui", "--resume", "id"], false, false),
            (Hermes, &["chat", "--tui", "-q", "brief"], false, true),
            (Hermes, &["chat", "--tui", "-q=-literal"], false, true),
            (Kimi, &["-S", "id"], false, false),
            (OhMyPi, &["--resume", "id"], false, false),
            (OhMyPi, &["--resume", "id", "--", "brief"], false, true),
            (Copilot, &["--resume=id"], false, false),
            (Copilot, &["--interactive", "brief"], false, true),
            (Copilot, &["--interactive="], false, false),
            (Copilot, &["--interactive", "--resume=id"], false, false),
        ] {
            let arguments = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            assert_eq!(
                launch_brief(provider.as_str(), &arguments, private),
                carries.then_some(provider),
                "{provider:?} {args:?}"
            );
        }
    }

    #[test]
    fn measured_turns_end_on_done_or_cancellation_but_not_retry() {
        use AgentProvider::{Copilot, Goose, Hermes, Kimi, OhMyPi};
        use ProgramStatusState::{Blocked, Done, Error, Idle, Working};
        for (app, provider, rest_ms) in [
            ("goose", Goose, 250),
            ("hermes", Hermes, 1500),
            ("kimi-code", Kimi, 250),
            ("omp", OhMyPi, 250),
            ("copilot", Copilot, 250),
        ] {
            assert_eq!(
                controller_turn(app, Done),
                Some((provider, Duration::from_millis(rest_ms)))
            );
            for state in [Working, Blocked, Error, Done, Idle] {
                assert_eq!(
                    ends_turn(&status(state, None, app, "")),
                    matches!(state, Done | Idle),
                    "{app}: {state:?}"
                );
            }
        }
    }

    #[test]
    fn a_hook_or_an_unknown_program_cannot_confirm_a_controller_turn() {
        for app in ["antigravity", "claude-code", "codex", "gemini", "other"] {
            assert_eq!(controller_turn(app, ProgramStatusState::Done), None);
        }
    }

    #[test]
    fn a_starting_turn_and_a_model_retry_outlast_short_rests() {
        use ProgramStatusState::{Error, Idle};
        assert!(controller_turn("hermes", Idle).unwrap().1 > Duration::from_millis(2085));
        for app in ["hermes", "omp"] {
            assert!(controller_turn(app, Error).unwrap().1 > Duration::from_secs(30));
        }
    }

    /// What agy says while it works or asks ends nothing, nor does its error,
    /// which its hook reports, nor the rest of a program not known to mean it.
    #[test]
    fn agy_ends_its_turn_only_at_rest() {
        use ProgramStatusState::{Blocked, Done, Error, Idle, Working};
        for (app, state, ends) in [
            ("antigravity", Idle, true),
            ("antigravity", Done, true),
            ("antigravity", Working, false),
            ("antigravity", Blocked, false),
            ("antigravity", Error, false),
            ("claude-code", Idle, false),
            ("codex", Done, false),
        ] {
            assert_eq!(
                ends_turn(&status(state, None, app, "")),
                ends,
                "{app}: {state:?}"
            );
        }
    }

    #[test]
    fn a_program_that_is_not_blocked_left_no_review_open() {
        for state in [
            ProgramStatusState::Idle,
            ProgramStatusState::Working,
            ProgramStatusState::Done,
            ProgramStatusState::Error,
        ] {
            assert!(!is_open_review(&status(
                state,
                None,
                "antigravity",
                "Approve plan"
            )));
        }
    }
}
