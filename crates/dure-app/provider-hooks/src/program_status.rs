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
//! So that report means its turn is done, as agy says after any other.
//!
//! The words are the same whether agy asks for a plan's approval or only left
//! a note. Its hook adapter reads which it was and reports the approval with
//! the turn's end (`managed-antigravity-hook.mjs`).
use hmux_session_protocol::{
    ProgramStatusBlockedKind, ProgramStatusProjection, ProgramStatusState,
};

/// What a program reports while something of a finished turn is left to
/// review, at its own free prompt.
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

impl OpenReview {
    fn is(&self, status: &ProgramStatusProjection) -> bool {
        status.state == ProgramStatusState::Blocked
            && status.blocked_kind == Some(self.blocked_kind)
            && status.app.as_deref() == Some(self.app)
            && status.message.as_deref() == Some(self.message)
    }
}

/// What the program means by `status`. A review it left open is a finished
/// turn, and keeps its words; every other status says what it means.
#[must_use]
pub fn interpret(status: ProgramStatusProjection) -> ProgramStatusProjection {
    if !OPEN_REVIEWS.iter().any(|review| review.is(&status)) {
        return status;
    }
    ProgramStatusProjection {
        state: ProgramStatusState::Done,
        blocked_kind: None,
        ..status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(
        app: &str,
        blocked_kind: ProgramStatusBlockedKind,
        message: &str,
    ) -> ProgramStatusProjection {
        ProgramStatusProjection {
            state: ProgramStatusState::Blocked,
            blocked_kind: Some(blocked_kind),
            app: Some(app.into()),
            message: Some(message.into()),
        }
    }

    #[test]
    fn a_review_agy_left_open_is_a_finished_turn() {
        let review = interpret(blocked(
            "antigravity",
            ProgramStatusBlockedKind::Permission,
            "Approve plan",
        ));
        assert_eq!(review.state, ProgramStatusState::Done);
        assert_eq!(review.message.as_deref(), Some("Approve plan"));
        assert!(review.is_valid(), "what the Host publishes must be valid");
    }

    /// agy 1.6.1's other waits, each with a dialog that takes the keys, and
    /// the same words from another program.
    #[test]
    fn a_dialog_that_holds_the_keys_stays_one() {
        use ProgramStatusBlockedKind::{Auth, Permission, Question};
        for (app, kind, message) in [
            ("antigravity", Permission, "Approve Command: ls"),
            ("antigravity", Permission, "Approve subagent action"),
            ("antigravity", Permission, "Trust this folder?"),
            ("antigravity", Question, "Answer question"),
            ("antigravity", Question, "Approve plan"),
            ("antigravity", Auth, "Sign in required"),
            ("claude-code", Permission, "Approve plan"),
        ] {
            let status = blocked(app, kind, message);
            assert_eq!(interpret(status.clone()), status, "{app}: {message}");
        }
    }

    #[test]
    fn a_status_that_is_no_dialog_says_what_it_means() {
        for state in [
            ProgramStatusState::Idle,
            ProgramStatusState::Working,
            ProgramStatusState::Done,
            ProgramStatusState::Error,
        ] {
            let status = ProgramStatusProjection {
                state,
                blocked_kind: None,
                app: Some("antigravity".into()),
                message: Some("Approve plan".into()),
            };
            assert_eq!(interpret(status.clone()), status);
        }
    }
}
