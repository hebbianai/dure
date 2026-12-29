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

/// A matcher for a full-screen startup dialog that `provider`'s program draws
/// without reporting OSC 7501 `blocked`.
///
/// Codex 0.166.0–0.180.0 shows a model migration menu before opening its
/// composer whenever the resolved model has an unacknowledged upgrade, and
/// emits no OSC 7501 status for it (unlike its folder-trust and hooks-review
/// prompts). Text sent into it is lost and Enter confirms the selected option,
/// switching the configured model without the person choosing it.
#[must_use]
pub fn startup_dialog(provider: &str) -> Option<fn(&str) -> bool> {
    (provider == "codex").then_some(is_codex_model_migration_dialog)
}

/// Whether `screen` shows Codex's full-screen startup model migration prompt:
/// the two choices (`1. Try new model`, `2. Use existing model`, one selected
/// with `›` or `>`) immediately above its `enter/esc confirm` footer at the
/// bottom of the screen.
///
/// Checking the bottom of the screen works for every upgraded model name,
/// macOS (`⌃c`) and Windows/Linux (`ctrl+c`), narrow panes where the footer
/// wraps, and never matches text quoted in a conversation where Codex's
/// composer and shortcut bar stand below it.
fn is_codex_model_migration_dialog(screen: &str) -> bool {
    let rows: Vec<&str> = screen
        .lines()
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .collect();
    let footer = match rows.as_slice() {
        [.., row] if row.starts_with("enter/esc confirm") => rows.len() - 1,
        [.., row, tail]
            if (row.starts_with("enter/esc confirm") && tail.ends_with("quit"))
                || (*row == "enter/esc"
                    && tail.starts_with("confirm")
                    && tail.ends_with("quit")) =>
        {
            rows.len() - 2
        }
        _ => return false,
    };
    fn parse_option(row: &str) -> (bool, &str) {
        if let Some(rest) = row.strip_prefix('›').or_else(|| row.strip_prefix('>')) {
            (true, rest.trim_start())
        } else {
            (false, row)
        }
    }
    let options = &rows[footer.saturating_sub(12)..footer];
    let first = options.iter().enumerate().find_map(|(index, row)| {
        let (selected, text) = parse_option(row);
        (text == "1. Try new model").then_some((index, selected))
    });
    let second = options.iter().enumerate().find_map(|(index, row)| {
        let (selected, text) = parse_option(row);
        (text == "2. Use existing model").then_some((index, selected))
    });
    matches!(
        (first, second),
        (
            Some((first_row, first_selected)),
            Some((second_row, second_selected))
        ) if first_row < second_row && (first_selected ^ second_selected)
    )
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
    fn only_codexs_model_migration_prompt_is_an_unreported_startup_dialog() {
        let matcher = startup_dialog("codex").expect("codex registers a startup dialog matcher");
        assert!(startup_dialog("claude").is_none());
        assert!(startup_dialog("antigravity").is_none());

        for screen in [
            // macOS 80x24, option 1 selected.
            "  Meet GPT-6 Sol\n\n  Our latest Sol is more intelligent.\n\n\
             › 1. Try new model\n  2. Use existing model\n\n  enter/esc confirm · ⌃c quit\n",
            // Windows / Linux, option 2 selected with ASCII marker.
            "  Meet GPT-6 Luna\n\n  1. Try new model\n> 2. Use existing model\n\n\
             enter/esc confirm · ctrl+c quit\n",
            // Narrow pane where the footer wraps onto two lines.
            "  Meet Future Model\n› 1. Try new model\n  2. Use existing model\n\
             enter/esc confirm ·\n  ctrl+c quit\n",
            // Override subtitle between the two choices.
            "  Meet GPT-6 Sol\n› 1. Try new model\n\
               A higher-priority setting overrides this choice.\n\
               2. Use existing model\n\n  enter/esc confirm · ⌃c quit\n",
            // Very narrow pane with wrapped override subtitle and wrapped footer.
            "  Meet GPT-6 Sol\n› 1. Try new model\n\
               A higher-priority\n  setting overrides\n  this choice.\n\
               2. Use existing model\n  enter/esc\n  confirm · ctrl+c quit\n",
        ] {
            assert!(matcher(screen), "expected migration dialog:\n{screen}");
        }

        for not_migration in [
            // Normal Codex composer after startup.
            "  >_ OpenAI Codex (v0.180.0)\n\n› Ask Codex to do anything\n\n\
             GPT-6 Astra default · /work\n  ← for agents · ? for shortcuts\n",
            // Conversation quoting the exact migration prompt above the composer.
            "  Meet GPT-6 Sol\n› 1. Try new model\n  2. Use existing model\n\
             enter/esc confirm · ⌃c quit\n\n› Ask Codex to do anything\n\
             ← for agents · ? for shortcuts\n",
            // Quoted options without a selection marker.
            "  1. Try new model\n  2. Use existing model\n  enter/esc confirm · ⌃c quit\n",
            // Folder trust prompt (already reported over OSC 7501).
            "  Folder access\n› 1. Trust and continue\n  2. Back to Agent Command Center\n\
             enter continue · esc back · ⌃c quit\n",
            // Hooks review prompt (already reported over OSC 7501 and driver).
            "  Hooks need review\n› 1. Review hooks\n  2. Trust all and continue\n\
             enter confirm · esc skip\n",
        ] {
            assert!(
                !matcher(not_migration),
                "unexpected match:\n{not_migration}"
            );
        }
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
