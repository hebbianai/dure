//! A question or approval as its provider reported it, and whether the dialog
//! its program shows is that prompt.
//!
//! An approval is answered with keys typed into the program's dialog, so its
//! request belongs to one dialog, and a question's shows only over its own.
//! The program names its dialog in its status (OSC 7501 `kind` and `msg`),
//! and the provider's adapter says which name a request's dialog has
//! (`AgentApprovalRequest::dialog`, `AgentQuestionRequest::dialog`). Only that
//! exact name is the request's dialog. A request with no such name, or a
//! dialog that does not say what it asks, leaves the answer to the terminal.
//! So do two requests that wait with one name.
use super::AgentStateReportObservation;
use crate::local_protocol::{
    AgentApprovalDialog, AgentApprovalRequest, AgentQuestionRequest, AgentRuntimeAttention,
    AgentRuntimeStateProjection, ProgramStatusBlockedKind, ProgramStatusProjection,
};

/// A question or approval a provider reported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ReportedPrompt {
    pub attention: AgentRuntimeAttention,
    pub request: Option<PromptRequest>,
    /// The event that reported it, where the provider orders its events.
    pub source_sequence: Option<u64>,
}

/// What a question or approval asks, as its provider's adapter described it.
/// An approval is boxed, as in a projection: it is the larger by far.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PromptRequest {
    Approval(Box<AgentApprovalRequest>),
    Question(AgentQuestionRequest),
}

impl PromptRequest {
    /// The request carried beside `attention`: an approval's beside an
    /// approval, a question's beside a question.
    fn beside(
        attention: AgentRuntimeAttention,
        approval: Option<&AgentApprovalRequest>,
        question: Option<&AgentQuestionRequest>,
    ) -> Option<Self> {
        match attention {
            AgentRuntimeAttention::ApprovalRequired => {
                approval.map(|request| Self::Approval(Box::new(request.clone())))
            }
            AgentRuntimeAttention::InputRequired => question.cloned().map(Self::Question),
            AgentRuntimeAttention::None | AgentRuntimeAttention::Error => None,
        }
    }

    /// The request `state` projects.
    pub(super) fn of_projection(state: &AgentRuntimeStateProjection) -> Option<Self> {
        Self::beside(
            state.attention,
            state.approval_request.as_deref(),
            state.question_request.as_deref(),
        )
    }

    /// The fields a projection carries `request` in.
    pub(super) fn projected(
        request: Option<Self>,
    ) -> (
        Option<Box<AgentApprovalRequest>>,
        Option<Box<AgentQuestionRequest>>,
    ) {
        match request {
            Some(Self::Approval(request)) => (Some(request), None),
            Some(Self::Question(request)) => (None, Some(Box::new(request))),
            None => (None, None),
        }
    }

    pub(super) fn attention(&self) -> AgentRuntimeAttention {
        match self {
            Self::Approval(_) => AgentRuntimeAttention::ApprovalRequired,
            Self::Question(_) => AgentRuntimeAttention::InputRequired,
        }
    }

    /// The dialog it is asked with, if its adapter knows it.
    fn dialog(&self) -> Option<&AgentApprovalDialog> {
        match self {
            Self::Approval(request) => request.dialog.as_ref(),
            Self::Question(request) => request.dialog.as_ref(),
        }
    }

    /// It as surfaces see it while the program shows its dialog: it names
    /// that dialog when its adapter says how it is drawn, which it keeps only
    /// while the dialog takes an answer (`TerminalReplay::answerable`).
    /// Neither carries the dialog or its drawing, and the Host reads what
    /// "Always allow" saves, and why the program asks, from the dialog
    /// itself.
    fn shown(&self) -> Self {
        match self {
            Self::Approval(request) => Self::Approval(Box::new(AgentApprovalRequest {
                dialog_name: request
                    .dialog
                    .as_ref()
                    .filter(|dialog| dialog.drawing.is_some())
                    .map(|dialog| dialog.name.clone()),
                dialog: None,
                always: None,
                reason: None,
                ..AgentApprovalRequest::clone(request)
            })),
            Self::Question(request) => Self::Question(AgentQuestionRequest {
                dialog_name: request
                    .dialog
                    .as_ref()
                    .filter(|_| request.drawing.is_some())
                    .map(|dialog| dialog.name.clone()),
                dialog: None,
                drawing: None,
                ..request.clone()
            }),
        }
    }

    /// Whether it is an approval asked in its dialog alone, such as Claude
    /// Code's plan review, so that surfaces have nothing of it to show. A
    /// question always shows what it asks.
    fn is_terminal_only(&self) -> bool {
        match self {
            Self::Approval(request) => request
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.terminal_only),
            Self::Question(_) => false,
        }
    }

    /// It as surfaces see it when nothing says its dialog is on the
    /// terminal: it takes no answer from them. One asked in its dialog alone
    /// they do not see.
    pub(super) fn unshown(self) -> Option<Self> {
        if self.is_terminal_only() {
            return None;
        }
        Some(match self {
            Self::Approval(request) => Self::Approval(Box::new(AgentApprovalRequest {
                dialog: None,
                dialog_name: None,
                always: None,
                reason: None,
                ..*request
            })),
            Self::Question(request) => Self::Question(AgentQuestionRequest {
                dialog: None,
                drawing: None,
                dialog_name: None,
                ..request
            }),
        })
    }
}

impl AgentStateReportObservation {
    /// The request it carries beside its attention.
    pub(super) fn request(&self) -> Option<PromptRequest> {
        PromptRequest::beside(
            self.attention,
            self.approval_request.as_ref(),
            self.question_request.as_ref(),
        )
    }

    /// It, carrying `request` in place of its own.
    pub(super) fn asking(self, request: Option<PromptRequest>) -> Self {
        let (approval_request, question_request) = match request {
            Some(PromptRequest::Approval(request)) => (Some(*request), None),
            Some(PromptRequest::Question(request)) => (None, Some(request)),
            None => (None, None),
        };
        Self {
            approval_request,
            question_request,
            ..self
        }
    }
}

impl ReportedPrompt {
    /// The prompt `report` asks.
    pub(super) fn of(report: &AgentStateReportObservation) -> Self {
        Self {
            attention: report.attention,
            request: report.request(),
            source_sequence: report.causality.as_ref().map(|event| event.sequence),
        }
    }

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
            request: None,
            source_sequence: None,
        }
    }

    /// The dialog its request is asked with, if its adapter knows it.
    pub(super) fn dialog(&self) -> Option<&AgentApprovalDialog> {
        self.request.as_ref()?.dialog()
    }

    /// Whether `dialog`, a status that reports one open, is this prompt's: the
    /// dialog its request names, or any question for a question that carries
    /// no request. A request that names no dialog is shown by none.
    pub(super) fn is_shown_by(&self, dialog: &ProgramStatusProjection) -> bool {
        match (dialog.blocked_kind, &self.request) {
            (Some(ProgramStatusBlockedKind::Permission), Some(PromptRequest::Approval(_)))
            | (Some(ProgramStatusBlockedKind::Question), Some(PromptRequest::Question(_))) => self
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
    /// which they learn of only if it takes an answer. One asked in its dialog
    /// alone they do not see.
    pub(super) fn shown_request(&self) -> Option<PromptRequest> {
        self.request
            .as_ref()
            .filter(|request| !request.is_terminal_only())
            .map(PromptRequest::shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_protocol::{
        AgentApprovalChoice, AgentQuestion, AgentQuestionDialogDrawing, AgentQuestionOption,
        ProgramStatusState,
    };

    fn approval(name: Option<&str>) -> ReportedPrompt {
        ReportedPrompt {
            attention: AgentRuntimeAttention::ApprovalRequired,
            request: Some(PromptRequest::Approval(Box::new(AgentApprovalRequest {
                tool_name: "Bash".into(),
                summary: "cargo test".into(),
                choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
                whole: true,
                dialog: name.map(|name| AgentApprovalDialog {
                    name: name.into(),
                    drawing: None,
                    terminal_only: false,
                }),
                dialog_name: None,
                always: None,
                reason: None,
            }))),
            source_sequence: None,
        }
    }

    fn question(name: Option<&str>) -> ReportedPrompt {
        ReportedPrompt {
            attention: AgentRuntimeAttention::InputRequired,
            request: Some(PromptRequest::Question(AgentQuestionRequest {
                questions: vec![AgentQuestion {
                    header: "Database".into(),
                    question: "Which?".into(),
                    options: vec![AgentQuestionOption {
                        label: "SQLite".into(),
                        description: String::new(),
                    }],
                    multi_select: false,
                    other_answer: true,
                }],
                dialog: name.map(|name| AgentApprovalDialog {
                    name: name.into(),
                    drawing: None,
                    terminal_only: false,
                }),
                ..Default::default()
            })),
            source_sequence: None,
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
            request: None,
            source_sequence: None,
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

    #[test]
    fn a_question_that_names_its_dialog_is_shown_by_that_dialog_alone() {
        let asks = |name| dialog(Some(ProgramStatusBlockedKind::Question), name);
        let named = question(Some("answer: Which? (SQLite)"));
        assert!(named.is_shown_by(&asks(Some("answer: Which? (SQLite)"))));
        for other in [Some("answer: Which? (SQLite · PostgreSQL)"), None] {
            assert!(!named.is_shown_by(&asks(other)), "{other:?}");
        }
        let permits = dialog(
            Some(ProgramStatusBlockedKind::Permission),
            Some("answer: Which? (SQLite)"),
        );
        assert!(!named.is_shown_by(&permits));
        assert!(!question(None).is_shown_by(&asks(Some("answer: Which? (SQLite)"))));
        assert!(named.shares_its_name_with(&question(Some("answer: Which? (SQLite)"))));
    }

    #[test]
    fn surfaces_see_a_request_without_its_dialog() {
        let Some(PromptRequest::Question(shown)) =
            question(Some("answer: Which? (SQLite)")).shown_request()
        else {
            panic!("a question shows as a question");
        };
        assert_eq!((shown.dialog, shown.dialog_name), (None, None));
        assert_eq!(shown.questions[0].question, "Which?");
        // One whose drawing its adapter knows names its dialog, without the
        // drawing.
        let mut drawn = question(Some("answer: Which? (SQLite)"));
        if let Some(PromptRequest::Question(request)) = &mut drawn.request {
            request.drawing = Some(Box::new(AgentQuestionDialogDrawing {
                title: "Ask · Database".into(),
                other_option: Some("Type something else".into()),
                hint: "enter to select".into(),
                keys: vec!["1".into()],
            }));
        }
        let Some(PromptRequest::Question(shown)) = drawn.shown_request() else {
            panic!("a question shows as a question");
        };
        assert_eq!(
            (shown.dialog, shown.drawing, shown.dialog_name.as_deref()),
            (None, None, Some("answer: Which? (SQLite)"))
        );
        let Some(PromptRequest::Question(unshown)) = drawn.request.and_then(PromptRequest::unshown)
        else {
            panic!("a question shows as a question");
        };
        assert_eq!((unshown.drawing, unshown.dialog_name), (None, None));
        let Some(PromptRequest::Approval(shown)) =
            approval(Some("approve Bash: cargo test")).shown_request()
        else {
            panic!("an approval shows as an approval");
        };
        assert_eq!((shown.dialog, shown.dialog_name), (None, None));
        // Why the program asks comes from its dialog, never from a reporter.
        let mut said = approval(Some("approve Bash: cargo test"));
        if let Some(PromptRequest::Approval(request)) = &mut said.request {
            request.reason = Some("Reported".into());
        }
        let Some(PromptRequest::Approval(shown)) = said.shown_request() else {
            panic!("an approval shows as an approval");
        };
        assert_eq!(shown.reason, None);
        let Some(PromptRequest::Approval(unshown)) = said.request.and_then(PromptRequest::unshown)
        else {
            panic!("an approval shows as an approval");
        };
        assert_eq!(unshown.reason, None);
    }

    #[test]
    fn a_request_asked_in_its_dialog_alone_is_shown_by_it_and_seen_nowhere_else() {
        let mut plan = approval(Some("approve plan"));
        if let Some(PromptRequest::Approval(request)) = &mut plan.request {
            request.tool_name = "ExitPlanMode".into();
            request.summary = String::new();
            request.whole = false;
            request.dialog.as_mut().unwrap().terminal_only = true;
        }
        let permits = |name| dialog(Some(ProgramStatusBlockedKind::Permission), Some(name));
        assert!(plan.is_shown_by(&permits("approve plan")));
        assert!(!plan.is_shown_by(&permits("approve Bash: cargo test")));
        assert_eq!(
            plan.dialog().map(|dialog| dialog.name.as_str()),
            Some("approve plan")
        );
        assert_eq!(plan.shown_request(), None);
        assert_eq!(plan.request.clone().and_then(PromptRequest::unshown), None);
    }
}
