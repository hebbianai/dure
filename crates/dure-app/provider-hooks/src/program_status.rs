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
//! though its prompt is up and takes that message (#2652). It never says so
//! while a dialog of its own holds the keys: a tool's approval, a question, a
//! sign-in and a folder to trust all come first and have words of their own.
//!
//! The words are the same for a plan that waits for the person's approval and
//! for a note they may look at. agy's hook adapter reads which it was
//! (`managed-antigravity-hook.mjs`): it reports an approval, or names the
//! turn that asks for nothing. The Host frees the agent only on that name.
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
