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
    ProgramStatusBlockedKind, ProgramStatusProjection, ProgramStatusState,
};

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

/// The programs that report themselves at rest only once their turn is over,
/// also where their hooks report no end of it.
const RESTS_ONCE_ITS_TURN_IS_OVER: &[&str] = &["antigravity"];

/// Whether `status` says that the program's turn is over, though the
/// provider may never report its end.
#[must_use]
pub fn ends_turn(status: &ProgramStatusProjection) -> bool {
    matches!(
        status.state,
        ProgramStatusState::Idle | ProgramStatusState::Done
    ) && status
        .app
        .as_deref()
        .is_some_and(|app| RESTS_ONCE_ITS_TURN_IS_OVER.contains(&app))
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

/// Whether `screen` shows a menu the provider's program opened by itself at
/// a usage limit: below its prompt, a row that begins as one of those does and
/// the row that ends every menu. Escape closes it, and the agent stays stopped
/// at its prompt. Nothing here says so of a menu the person opened.
#[must_use]
pub fn limit_menu_open(provider: &str, screen: &str) -> bool {
    let Some(last_row) = menu_row(provider) else {
        return false;
    };
    let below_prompt = || {
        screen
            .lines()
            .rev()
            .take_while(|row| !row.starts_with("───"))
    };
    below_prompt().any(|row| row.starts_with(last_row))
        && below_prompt().any(|row| LIMIT_MENU_TITLES.iter().any(|title| row.starts_with(title)))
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
    fn only_the_menu_agy_opens_at_a_limit_is_one() {
        let rule = "─".repeat(80);
        let screen = |above: &str, below: &str| format!("{above}\n{rule}\n>\n{rule}\n{below}\n");
        let keys = "Keyboard: ↑/↓ Navigate  enter Select  esc Close";
        for title in LIMIT_MENU_TITLES {
            let menu =
                format!("Antigravity CLI\n{title}  (Google AI Ultra)\n> Add AI credits\n{keys}");
            assert!(limit_menu_open("antigravity", &screen("", &menu)));
            assert!(!limit_menu_open("claude", &screen("", &menu)));
            // An answer that quotes it stands above the prompt.
            assert!(!limit_menu_open(
                "antigravity",
                &screen(&menu, "? for shortcuts")
            ));
            // The notice that stays after the menu closed takes no keys.
            assert!(!limit_menu_open("antigravity", &screen("", title)));
        }
        let person = format!("Switch Model\n> Gemini 4 Neon\n{keys}");
        assert!(!limit_menu_open(
            "antigravity",
            &screen("Quota limit reached", &person)
        ));
    }

    /// What agy says while it works or asks ends nothing, nor does its error,
    /// which its hook reports, nor the rest of a program not known to mean it.
    #[test]
    fn only_agy_at_rest_ends_its_turn() {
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
