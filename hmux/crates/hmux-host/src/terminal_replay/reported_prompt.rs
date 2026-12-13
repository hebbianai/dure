//! A question or approval as its provider reported it, and whether the dialog
//! its program shows is that prompt.
//!
//! An approval is answered with keys typed into the program's dialog, so its
//! request belongs to one dialog. The program names its dialog in its status
//! (OSC 7501 `kind` and `msg`), and the provider's adapter says which name a
//! request's dialog has (`AgentApprovalRequest::dialog`). Only that exact name
//! is the request's dialog. A request with no such name, or a dialog that does
//! not say what it asks, leaves the answer to the terminal. So do two requests
//! that wait with one name.
use crate::local_protocol::{
    AgentApprovalDialog, AgentApprovalRequest, AgentRuntimeAttention, ProgramStatusBlockedKind,
    ProgramStatusProjection,
};

/// A question or approval a provider reported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ReportedPrompt {
    pub attention: AgentRuntimeAttention,
    pub approval_request: Option<AgentApprovalRequest>,
}

impl ReportedPrompt {
    /// What `dialog` asks when it is no reported prompt's: what its kind says
    /// it wants, or else what the provider last asked.
    pub(super) fn of_another(
        dialog: &ProgramStatusProjection,
        asked: AgentRuntimeAttention,
    ) -> Self {
        Self {
            attention: match dialog.blocked_kind {
                Some(ProgramStatusBlockedKind::Question) => AgentRuntimeAttention::InputRequired,
                Some(ProgramStatusBlockedKind::Permission) => {
                    AgentRuntimeAttention::ApprovalRequired
                }
                Some(ProgramStatusBlockedKind::Auth) | None => asked,
            },
            approval_request: None,
        }
    }

    /// The dialog its request is asked with, if its adapter knows it.
    pub(super) fn dialog(&self) -> Option<&AgentApprovalDialog> {
        self.approval_request.as_ref()?.dialog.as_ref()
    }

    /// Whether `dialog`, a status that reports one open, is this prompt's: the
    /// dialog its request names, or any question for a question, which carries
    /// no request. An approval without a request names no dialog.
    pub(super) fn is_shown_by(&self, dialog: &ProgramStatusProjection) -> bool {
        match (dialog.blocked_kind, &self.approval_request) {
            (Some(ProgramStatusBlockedKind::Permission), Some(_)) => self
                .dialog()
                .is_some_and(|asked| dialog.message.as_ref() == Some(&asked.name)),
            (Some(ProgramStatusBlockedKind::Question), None) => {
                self.attention == AgentRuntimeAttention::InputRequired
            }
            _ => false,
        }
    }

    /// Whether both requests' dialogs have the same name, so that a dialog
    /// with that name may be either's.
    pub(super) fn shares_its_name_with(&self, other: &Self) -> bool {
        self.dialog()
            .zip(other.dialog())
            .is_some_and(|(own, others)| own.name == others.name)
    }

    /// Its request as surfaces see it while the program shows its dialog,
    /// which they learn of only if it takes an answer.
    pub(super) fn shown_request(&self) -> Option<AgentApprovalRequest> {
        self.approval_request
            .as_ref()
            .map(|request| AgentApprovalRequest {
                dialog_name: request
                    .dialog
                    .as_ref()
                    .filter(|dialog| dialog.drawing.is_some())
                    .map(|dialog| dialog.name.clone()),
                dialog: None,
                ..request.clone()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_protocol::{AgentApprovalChoice, ProgramStatusState};

    fn approval(name: Option<&str>) -> ReportedPrompt {
        ReportedPrompt {
            attention: AgentRuntimeAttention::ApprovalRequired,
            approval_request: Some(AgentApprovalRequest {
                tool_name: "Bash".into(),
                summary: "cargo test".into(),
                choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
                whole: true,
                dialog: name.map(|name| AgentApprovalDialog {
                    name: name.into(),
                    drawing: None,
                }),
                dialog_name: None,
            }),
        }
    }

    fn dialog(
        kind: Option<ProgramStatusBlockedKind>,
        name: Option<&str>,
    ) -> ProgramStatusProjection {
        ProgramStatusProjection {
            state: ProgramStatusState::Blocked,
            blocked_kind: kind,
            app: Some("claude-code".into()),
            message: name.map(Into::into),
        }
    }

    #[test]
    fn a_request_is_shown_by_the_dialog_it_names() {
        let permission = |name| dialog(Some(ProgramStatusBlockedKind::Permission), name);
        let named = approval(Some("approve Bash: cargo test"));
        assert!(named.is_shown_by(&permission(Some("approve Bash: cargo test"))));
        for other in [
            Some("approve Bash: cargo test --all"),
            Some("approve Write: cargo test"),
            Some("permission prompt"),
            None,
        ] {
            assert!(!named.is_shown_by(&permission(other)), "{other:?}");
        }
        for kind in [None, Some(ProgramStatusBlockedKind::Question)] {
            assert!(!named.is_shown_by(&dialog(kind, Some("approve Bash: cargo test"))));
        }
        for name in [None, Some("approve Bash: cargo test")] {
            assert!(!approval(None).is_shown_by(&permission(name)));
        }
    }

    #[test]
    fn a_question_is_shown_by_a_question() {
        let prompt = |attention| ReportedPrompt {
            attention,
            approval_request: None,
        };
        let question = prompt(AgentRuntimeAttention::InputRequired);
        let plan = prompt(AgentRuntimeAttention::ApprovalRequired);
        let asks = dialog(
            Some(ProgramStatusBlockedKind::Question),
            Some("answer: which?"),
        );
        let permits = dialog(
            Some(ProgramStatusBlockedKind::Permission),
            Some("approve plan"),
        );
        assert!(question.is_shown_by(&asks));
        assert!(!question.is_shown_by(&permits));
        assert!(!plan.is_shown_by(&asks) && !plan.is_shown_by(&permits));
    }
}
