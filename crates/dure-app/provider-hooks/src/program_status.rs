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

/// Whether `status` is an open review that the Host already freed as `done`.
#[must_use]
pub fn is_freed_open_review(status: &ProgramStatusProjection) -> bool {
    status.state == ProgramStatusState::Done
        && status.blocked_kind.is_none()
        && OPEN_REVIEWS.iter().any(|review| {
            status.app.as_deref() == Some(review.app)
                && status.message.as_deref() == Some(review.message)
        })
}

/// Whether `status` says that `provider_id` is resting at its prompt before
/// its first provider hook report in this process: Antigravity reports `idle`
/// (or a resumed open review freed as `done`) with `app == "antigravity"` and
/// emits no hook until its first turn. Other providers and hookless
/// controller-turn providers are excluded.
#[must_use]
pub fn rests_before_first_report(provider_id: &str, status: &ProgramStatusProjection) -> bool {
    provider_id == "antigravity"
        && status.app.as_deref() == Some("antigravity")
        && (status.state == ProgramStatusState::Idle || is_freed_open_review(status))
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

/// Only launch plans and saved restart commands from older Dure versions
/// pass the empty text that Goose answers as a turn.
/// Match only that argument, never a mention of it inside the brief.
#[must_use]
pub fn empty_launch_turn(provider_id: &str, args: &[String]) -> Option<AgentProvider> {
    let provider = AgentProvider::Goose;
    if provider_id != provider.as_str() {
        return None;
    }
    let empty = match args {
        [.., flag, command] if flag == "-lc" => {
            // SSH with a setup command quotes the entire inner shell command once more.
            let inner = command
                .split_once(" && exec '/bin/sh' '-lc' '")
                .and_then(|(_, line)| line.strip_suffix('\''))
                .map(|line| line.replace(r#"'"'"'"#, "'"));
            let mut words = inner.as_deref().unwrap_or(command).split_ascii_whitespace();
            // The app quotes words as needed. SSH quotes every argument.
            words.find(|word| matches!(*word, "--interactive" | "'--interactive'"))?;
            matches!(
                words.next()?,
                "--text=" | "--text=''" | "--text=\"\"" | "'--text='"
            )
        }
        _ => args
            .windows(3)
            .any(|slot| slot == ["run", "--interactive", "--text="]),
    };
    empty.then_some(provider)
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

/// The primary usage-limit menu heading agy (1.6.4) draws below its prompt.
/// Kept in one place for both Host guarded Escape ([`limit_menu_heading`],
/// [`host_dismisses_limit_menu`]) and older-Host fallback ([`open_menu`]).
const QUOTA_LIMIT_REACHED_TITLE: &str = "Quota limit reached";

/// How the menus begin that agy (1.6.4) opens by itself at a usage limit.
const LIMIT_MENU_TITLES: [&str; 3] = [
    QUOTA_LIMIT_REACHED_TITLE,
    "Out of AI credits",
    "Upgrade to keep going",
];

/// How a row begins inside `provider`'s usage-limit menu, below its prompt and
/// beside [`menu_row`], so the Host tells that menu apart from `/model`,
/// `/config` and its other panels.
///
/// agy (1.6.4) titles that menu "Quota limit reached" (followed by the plan
/// name) and closes it on Escape.
#[must_use]
pub fn limit_menu_heading(provider: &str) -> Option<&'static str> {
    (provider == "antigravity").then_some(QUOTA_LIMIT_REACHED_TITLE)
}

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

/// Whether `screen` shows the usage-limit menu whose closing belongs to a Host
/// advertising `limit_menu_dismiss_v1` ([`limit_menu_heading`]).
#[must_use]
pub fn host_dismisses_limit_menu(provider: &str, screen: &str) -> bool {
    let Some(last_row) = menu_row(provider) else {
        return false;
    };
    let Some(heading) = limit_menu_heading(provider) else {
        return false;
    };
    let below_prompt = || {
        screen
            .lines()
            .rev()
            .take_while(|row| !row.starts_with("───"))
    };
    below_prompt().any(|row| row.starts_with(last_row))
        && below_prompt().any(|row| row.trim_start().starts_with(heading))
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
    fn only_agys_freed_review_matches_freed_open_review() {
        assert!(is_freed_open_review(&status(
            ProgramStatusState::Done,
            None,
            "antigravity",
            "Approve plan",
        )));
        for non_match in [
            ProgramStatusProjection {
                state: ProgramStatusState::Done,
                blocked_kind: None,
                app: Some("antigravity".into()),
                message: None,
            },
            status(
                ProgramStatusState::Blocked,
                Some(Permission),
                "antigravity",
                "Approve plan",
            ),
            status(
                ProgramStatusState::Done,
                Some(Permission),
                "antigravity",
                "Approve plan",
            ),
            status(
                ProgramStatusState::Idle,
                None,
                "antigravity",
                "Approve plan",
            ),
            status(ProgramStatusState::Done, None, "antigravity", "Other"),
            status(
                ProgramStatusState::Done,
                None,
                "claude-code",
                "Approve plan",
            ),
        ] {
            assert!(!is_freed_open_review(&non_match), "{non_match:?}");
        }
    }

    #[test]
    fn only_antigravity_rests_before_first_report_with_matching_app() {
        let idle = ProgramStatusProjection {
            state: ProgramStatusState::Idle,
            blocked_kind: None,
            app: Some("antigravity".into()),
            message: None,
        };
        let freed = status(
            ProgramStatusState::Done,
            None,
            "antigravity",
            "Approve plan",
        );
        assert!(rests_before_first_report("antigravity", &idle));
        assert!(rests_before_first_report("antigravity", &freed));

        for (provider, status) in [
            ("claude", idle.clone()),
            ("codex", idle.clone()),
            ("goose", idle.clone()),
            ("claude", freed.clone()),
            (
                "antigravity",
                ProgramStatusProjection {
                    state: ProgramStatusState::Idle,
                    blocked_kind: None,
                    app: None,
                    message: None,
                },
            ),
            (
                "antigravity",
                ProgramStatusProjection {
                    state: ProgramStatusState::Idle,
                    blocked_kind: None,
                    app: Some("goose".into()),
                    message: None,
                },
            ),
            (
                "antigravity",
                ProgramStatusProjection {
                    state: ProgramStatusState::Done,
                    blocked_kind: None,
                    app: Some("antigravity".into()),
                    message: None,
                },
            ),
        ] {
            assert!(
                !rests_before_first_report(provider, &status),
                "{provider}: {status:?}"
            );
        }
    }

    #[test]
    fn only_agy_draws_a_known_row_under_its_menus() {
        assert_eq!(menu_row("antigravity"), Some("Keyboard: "));
        assert_eq!(menu_row("claude"), None);
        assert_eq!(
            limit_menu_heading("antigravity"),
            Some("Quota limit reached")
        );
        assert_eq!(limit_menu_heading("claude"), None);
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

    #[test]
    fn only_quota_limit_reached_menu_belongs_to_the_host() {
        let rule = "─".repeat(80);
        let screen = |above: &str, below: &str| format!("{above}\n{rule}\n>\n{rule}\n{below}\n");
        let keys = "Keyboard: ↑/↓ Navigate  enter Select  esc Close";
        let quota_menu = format!(
            "Antigravity CLI\n{QUOTA_LIMIT_REACHED_TITLE}  (Google AI Ultra)\n> Add AI credits\n{keys}"
        );
        assert!(host_dismisses_limit_menu(
            "antigravity",
            &screen("", &quota_menu)
        ));
        assert!(!host_dismisses_limit_menu(
            "claude",
            &screen("", &quota_menu)
        ));
        assert!(!host_dismisses_limit_menu(
            "antigravity",
            &screen(&quota_menu, "? for shortcuts")
        ));
        assert!(!host_dismisses_limit_menu(
            "antigravity",
            &screen("", QUOTA_LIMIT_REACHED_TITLE)
        ));
        // The other two limit-menu titles stay with the backend fallback.
        for other_title in ["Out of AI credits", "Upgrade to keep going"] {
            let other_menu = format!(
                "Antigravity CLI\n{other_title}  (Google AI Ultra)\n> Add AI credits\n{keys}"
            );
            assert!(!host_dismisses_limit_menu(
                "antigravity",
                &screen("", &other_menu)
            ));
        }
        assert!(!host_dismisses_limit_menu(
            "antigravity",
            &screen(QUOTA_LIMIT_REACHED_TITLE, &format!("Switch Model\n{keys}"))
        ));
    }

    #[test]
    fn direct_app_and_ssh_launches_skip_only_an_empty_goose_turn() {
        for resume in [false, true] {
            for brief in [false, true] {
                let text = if brief {
                    "--text=task brief"
                } else {
                    "--text="
                };
                let mut direct = vec!["run", "--interactive", text];
                if resume {
                    direct.extend(["--resume", "--session-id", "previous"]);
                }
                // The app quotes only words that need it. SSH quotes every word.
                let app = format!(
                    concat!(
                        r#"PATH='/channel/bin':"${{HOME:+$HOME/.local/bin:}}${{PATH:-}}" "#,
                        r#"exec '/bin/sh' '-c' 'unset CARGO; export DURE_APP_CHANNEL="$1"; "#,
                        r#"shift; exec "$@"' 'dure-managed-environment' 'dev' goose {}"#,
                    ),
                    direct
                        .join(" ")
                        .replace("--text=task brief", "'--text=task brief'")
                );
                let ssh = format!(
                    concat!(
                        r#"export PATH="${{PATH:+$PATH:}}$HOME/.local/bin"; "#,
                        r#"if ! command -v 'goose' >/dev/null 2>&1 && [ -s "$HOME/.nvm/nvm.sh" ]; "#,
                        r#"then NVM_DIR="$HOME/.nvm"; export NVM_DIR; . "$NVM_DIR/nvm.sh"; "#,
                        "nvm use --silent node >/dev/null; fi; ",
                        "command -v 'goose' >/dev/null 2>&1 || exit 127; exec 'goose' '{}'",
                    ),
                    direct.join("' '")
                );
                let setup = format!(
                    "setup && exec '/bin/sh' '-lc' '{}'",
                    ssh.replace('\'', r#"'"'"'"#)
                );
                for args in [
                    &direct[..],
                    &["-lc", &app],
                    &["-lc", &ssh],
                    &["-lc", &setup],
                ] {
                    let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
                    assert_eq!(
                        empty_launch_turn("goose", &args),
                        (!brief).then_some(AgentProvider::Goose),
                        "{args:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_shell_must_pass_an_empty_text_word_to_goose() {
        for (command, skip) in [
            ("exec goose run --interactive --text=", true),
            ("exec goose run --interactive --text='' --resume", true),
            ("exec goose run --interactive --text=\"\"", true),
            ("exec 'goose' 'run' '--interactive' '--text='", true),
            ("exec goose run --interactive '--text= a brief'", false),
            (
                "exec goose run --interactive --text='act on --text= now'",
                false,
            ),
            ("exec goose run --interactive --text=''brief", false),
            ("exec goose run --interactive --text=brief", false),
        ] {
            let args = ["-lc".into(), command.into()];
            assert_eq!(
                empty_launch_turn("goose", &args),
                skip.then_some(AgentProvider::Goose),
                "{command}"
            );
        }
    }

    #[test]
    fn only_the_empty_goose_launch_starts_a_turn_to_skip() {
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
        for (provider, args, skip) in [
            (Goose, &empty[..], true),
            (Goose, &resume, true),
            (Goose, &text, false),
            (Goose, &["run", "--interactive", "--text=brief"], false),
            (Goose, &instructions, false),
            (Hermes, &["chat", "--tui"], false),
            (Hermes, &["chat", "--tui", "-q", "task brief"], false),
            (Hermes, &["chat", "--tui", "--resume", "id"], false),
            (Hermes, &["chat", "--tui", "-q", "brief"], false),
            (Hermes, &["chat", "--tui", "-q=-literal"], false),
            (Kimi, &[], false),
            (Kimi, &["-S", "id"], false),
            (OhMyPi, &[], false),
            (OhMyPi, &["--", "task brief"], false),
            (OhMyPi, &["--resume", "id"], false),
            (OhMyPi, &["--resume", "id", "--", "brief"], false),
            (Copilot, &[], false),
            (Copilot, &["--interactive", "task brief"], false),
            (Copilot, &["--resume=id"], false),
            (Copilot, &["--interactive", "brief"], false),
            (Copilot, &["--interactive="], false),
            (Copilot, &["--interactive", "--resume=id"], false),
            (Copilot, &empty, false),
        ] {
            let arguments = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            assert_eq!(
                empty_launch_turn(provider.as_str(), &arguments),
                skip.then_some(provider),
                "{provider:?} {args:?}"
            );
        }
    }

    #[test]
    fn measured_turns_end_on_done_or_cancellation_but_not_retry() {
        use AgentProvider::{Copilot, Goose, Hermes, Kimi, OhMyPi};
        use ProgramStatusState::{Blocked, Done, Error, Idle, Working};
        for (app, provider, done_ms, idle_ms, error_ms) in [
            ("goose", Goose, 250, 250, 250),
            ("hermes", Hermes, 1500, 2500, 120_000),
            ("kimi-code", Kimi, 250, 250, 250),
            ("omp", OhMyPi, 250, 250, 120_000),
            ("copilot", Copilot, 250, 250, 250),
        ] {
            for (state, rest_ms) in [
                (Working, 250),
                (Blocked, 250),
                (Error, error_ms),
                (Done, done_ms),
                (Idle, idle_ms),
            ] {
                assert_eq!(
                    controller_turn(app, state),
                    Some((provider, Duration::from_millis(rest_ms))),
                    "{app}: {state:?}"
                );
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
