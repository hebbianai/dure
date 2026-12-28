use std::time::Duration;
use std::{borrow::Cow, fmt};

use hmux_host::local_protocol::{
    AGENT_PROMPT_CAPABILITY, AgentPromptCapabilitySelection,
    LEGACY_INITIAL_AGENT_PROMPT_CAPABILITY, PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY,
};
use hmux_host::local_protocol::{
    AgentRuntimeStateProjection, AnswerRefusal, DismissLimitMenuReceipt, DismissLimitMenuRefusal,
    DismissLimitMenuState, OperationReceiptReason, SessionFence,
};
use hmux_host::session_host::{SessionHost, SessionHostError};
use hmux_host::terminal_replay::{ProgramStatusRead, SubmitWrite};

#[cfg(any(windows, test))]
use crate::controller_input::SubmitScanner;
use crate::controller_input_effect::ControllerInputEffect;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum InputAdmission {
    Ordinary,
    AgentPrompt(ParsedAgentPromptAdmission),
    /// Automated body plus optional submit, admitted only while the
    /// terminal is not its person's within `scope`: no unsubmitted draft, or
    /// for a write over the draft only what holds the keys
    /// (`TerminalReplay::input_reserved_within`).
    DraftGuarded {
        wait: Duration,
        scope: hmux_host::terminal_replay::DraftGuardScope,
    },
    /// Keys that answer one pending attention, admitted only while that
    /// attention is current, no key input reached the PTY since it was raised
    /// and, for an approval, the terminal shows the dialog they answer.
    AttentionResponse(hmux_host::terminal_replay::AttentionResponse),
    /// Answers for the hook that waits for them, under that same rule. They
    /// write nothing to the PTY (`question_answers`).
    QuestionAnswers(hmux_host::terminal_replay::QuestionAnswers),
    /// The person's Enter or Backspaces for the unsent draft the Host
    /// counted, admitted only while that exact draft revision is current and
    /// no dialog, question or approval holds the keys.
    DraftResolution {
        expected_draft_revision: u64,
    },
    /// The Host's own Enter for a sender whose Enter the program never read
    /// (`resubmit`), admitted only while the text still waits on that Enter
    /// alone (`SessionHost::resubmit_admitted`).
    Resubmit,
    /// A single bare Escape requested by a managed caller to close the
    /// provider's usage-limit menu after the limit resets, admitted only while
    /// that menu is still open on the settled screen and untouched by the
    /// person within the quiet window (`SessionHost::dismiss_limit_menu_admitted`).
    DismissLimitMenu,
}

/// The only key a `DismissLimitMenu` request can ever encode: one bare Escape,
/// never Enter or text.
pub(crate) fn dismiss_limit_menu_escape_intent() -> terminal_state_protocol::InputIntent {
    terminal_state_protocol::InputIntent {
        intent: Some(terminal_state_protocol::input_intent::Intent::Key(
            terminal_state_protocol::KeyInputIntent {
                key: "Escape".to_string(),
                code: "Escape".to_string(),
                modifiers: 0,
                repeat: false,
            },
        )),
    }
}

/// Projects one `DismissLimitMenu` PTY transaction outcome into its wire
/// receipt, shared by the Unix and Windows Hosts.
pub(crate) fn dismiss_limit_menu_receipt(
    request_id: String,
    outcome: InputTransactionOutcome,
) -> DismissLimitMenuReceipt {
    let (state, reason) = match outcome {
        InputTransactionOutcome::Written => (DismissLimitMenuState::Written, None),
        InputTransactionOutcome::LimitMenuRefused(refusal) => {
            (DismissLimitMenuState::Refused, Some(refusal))
        }
        InputTransactionOutcome::NotWritten(OperationReceiptReason::HostExiting) => (
            DismissLimitMenuState::Refused,
            Some(DismissLimitMenuRefusal::HostExiting),
        ),
        InputTransactionOutcome::NotWritten(
            OperationReceiptReason::AuthorizationDenied
            | OperationReceiptReason::ControllerConflict
            | OperationReceiptReason::StaleControllerGeneration,
        ) => (
            DismissLimitMenuState::Refused,
            Some(DismissLimitMenuRefusal::AuthorizationDenied),
        ),
        InputTransactionOutcome::NotWritten(_)
        | InputTransactionOutcome::Failed(_)
        | InputTransactionOutcome::HandedOver
        | InputTransactionOutcome::AnswersRefused(_) => (
            DismissLimitMenuState::Failed,
            Some(DismissLimitMenuRefusal::PtyWriteFailed),
        ),
    };
    DismissLimitMenuReceipt {
        request_id,
        state,
        reason,
    }
}

/// The fenced writes one writable attachment may send, as the capabilities
/// it selected grant them. Each one that is not granted refuses rather than
/// degrading to ordinary keys.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct FencedInputGrants {
    pub(crate) draft_guarded: hmux_runtime_contract::DraftGuardedInput,
    pub(crate) attention_response: hmux_runtime_contract::AttentionResponseInput,
    pub(crate) draft_resolution: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParsedAgentPromptAdmission {
    target: hmux_host::terminal_replay::AgentPromptTarget,
    wait: Duration,
    /// The prompt across its sender's retries, for the prompts unsent input
    /// holds back.
    key: hmux_host::terminal_replay::AgentPromptKey,
    /// The distinct messages an inbox wake's sender counted behind it.
    messages: Option<hmux_host::terminal_replay::HeldMessages>,
    /// A fresh prompt its sender leaves with the Host when its start is still
    /// converging at the end of `wait` (`held_fresh_prompt`).
    hold_until_admitted: bool,
}

/// The distinct messages an inbox wake's sender counted behind it, as the
/// Host keeps them. The intent was validated, so the bounds hold.
fn held_messages(
    held: &terminal_state_protocol::HeldMessages,
) -> hmux_host::terminal_replay::HeldMessages {
    use terminal_state_protocol::held_messages_sender::Sender;
    hmux_host::terminal_replay::HeldMessages {
        count: u64::from(held.count),
        senders: held
            .senders
            .iter()
            .map(|sender| hmux_host::local_protocol::HeldMessageSender {
                agent_id: match &sender.sender {
                    Some(Sender::AgentId(agent_id)) => Some(agent_id.clone()),
                    _ => None,
                },
                label: match &sender.sender {
                    Some(Sender::Label(label)) => Some(label.clone()),
                    _ => None,
                },
                decision_answer: matches!(sender.sender, Some(Sender::DecisionAnswer(_))),
                messages: u64::from(sender.messages),
            })
            .collect(),
    }
}

impl InputAdmission {
    pub(crate) fn from_validated_structured(
        intent: &terminal_state_protocol::input_intent::Intent,
        agent_prompt_selection: Option<AgentPromptCapabilitySelection>,
        process_observed_agent_prompt: bool,
        agent_prompt_while_working: bool,
        host_provider_id: &str,
        fenced: FencedInputGrants,
    ) -> Result<Self, &'static str> {
        use terminal_state_protocol::{agent_prompt_input_intent, input_intent};

        if let input_intent::Intent::DraftResolution(resolution) = intent {
            // Never degrade to ordinary keys: an unnegotiated decision is an
            // authorization refusal, not an unfenced Enter or Backspace.
            return if fenced.draft_resolution {
                Ok(Self::DraftResolution {
                    expected_draft_revision: resolution.expected_draft_revision,
                })
            } else {
                Err(hmux_runtime_contract::TERMINAL_DRAFT_RESOLUTION_INPUT_CAPABILITY)
            };
        }

        if let input_intent::Intent::AttentionResponse(response) = intent {
            // Never degrade to ordinary keys: an unnegotiated answer is an
            // authorization refusal, not unfenced input.
            if let Some(answers) = question_answers::of(response) {
                return if fenced.attention_response.answers {
                    Ok(Self::QuestionAnswers(answers))
                } else {
                    Err(hmux_runtime_contract::TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY)
                };
            }
            return if fenced.attention_response.keys {
                Ok(Self::AttentionResponse(
                    hmux_host::terminal_replay::AttentionResponse {
                        expected_attention_id: response.expected_attention_id.clone(),
                        key: match response.keys.as_slice() {
                            [key] if key.modifiers == 0 && !key.repeat => Some(key.key.clone()),
                            _ => None,
                        },
                        arrived_at: std::time::Instant::now(),
                    },
                ))
            } else {
                Err(hmux_runtime_contract::TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY)
            };
        }
        if let input_intent::Intent::DraftGuarded(guarded) = intent {
            use hmux_host::terminal_replay::DraftGuardScope;
            // Never degrade to an ordinary write: an unnegotiated guard, or
            // keys or a write over the draft the attachment did not
            // negotiate, is an authorization refusal, not an unguarded paste.
            return match fenced.draft_guarded.missing_capability(
                hmux_runtime_contract::DraftGuardExtensions {
                    keys: !guarded.keys.is_empty(),
                    over_draft: guarded.over_draft,
                },
            ) {
                Some(capability) => Err(capability),
                None => Ok(Self::DraftGuarded {
                    wait: Duration::from_millis(u64::from(guarded.admission_wait_ms)),
                    scope: if guarded.over_draft {
                        DraftGuardScope::OverDraft
                    } else if let [key] = guarded.keys.as_slice()
                        && !key.repeat
                        && guarded.utf8.is_empty()
                        && !guarded.submit
                        && dure_provider_hooks::program_status::queued_message_key(host_provider_id)
                            == Some((key.key.as_str(), key.code.as_str(), key.modifiers))
                    {
                        DraftGuardScope::QueuedPrompt
                    } else {
                        DraftGuardScope::Whole
                    },
                }),
            };
        }
        let input_intent::Intent::AgentPrompt(prompt) = intent else {
            return Ok(Self::Ordinary);
        };
        let (target, wait) = match prompt.target.as_ref() {
            Some(agent_prompt_input_intent::Target::ProcessObservedFreshAgent(_))
                if agent_prompt_selection == Some(AgentPromptCapabilitySelection::Targeted)
                    && process_observed_agent_prompt =>
            {
                (
                    hmux_host::terminal_replay::AgentPromptTarget::ProcessObservedFreshAgent {
                        expected_provider_id: host_provider_id.to_string(),
                    },
                    Duration::from_millis(u64::from(prompt.admission_wait_ms)),
                )
            }
            Some(agent_prompt_input_intent::Target::FreshAgent(_))
                if agent_prompt_selection.is_some() =>
            {
                (
                    hmux_host::terminal_replay::AgentPromptTarget::FreshAgent,
                    Duration::from_millis(u64::from(prompt.admission_wait_ms)),
                )
            }
            Some(agent_prompt_input_intent::Target::FreshAgent(_)) => {
                return Err(AGENT_PROMPT_CAPABILITY);
            }
            Some(agent_prompt_input_intent::Target::ExistingConversation(target))
                if agent_prompt_selection == Some(AgentPromptCapabilitySelection::Targeted) =>
            {
                (
                    hmux_host::terminal_replay::AgentPromptTarget::ExistingConversation {
                        expected_provider_id: target.expected_provider_id.clone(),
                        expected_conversation_id: target.expected_conversation_id.clone(),
                        // Honoured only when negotiated, like every other
                        // additive prompt behaviour.
                        accepts_input_while_working: target.accepts_input_while_working
                            && agent_prompt_while_working,
                        // Honoured without negotiation: it only ever holds
                        // a prompt back, and only a sender that declared it
                        // is told why.
                        limit_hold_until_unix_ms: (target.limit_hold_until_unix_ms != 0)
                            .then_some(target.limit_hold_until_unix_ms),
                    },
                    // Honoured without negotiation too: the prompt waits only
                    // through the person's own Enter, which a Host that
                    // ignores the field refuses it for at once. The Windows
                    // Host refuses at once, as it does a draft guard's wait.
                    if cfg!(unix) {
                        Duration::from_millis(u64::from(target.own_enter_wait_ms))
                    } else {
                        Duration::ZERO
                    },
                )
            }
            Some(agent_prompt_input_intent::Target::ExistingConversation(_)) => {
                return Err(AGENT_PROMPT_CAPABILITY);
            }
            Some(agent_prompt_input_intent::Target::ProcessObservedFreshAgent(_)) => {
                return Err(PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY);
            }
            None if agent_prompt_selection == Some(AgentPromptCapabilitySelection::LegacyFresh) => {
                (
                    hmux_host::terminal_replay::AgentPromptTarget::FreshAgent,
                    Duration::from_millis(u64::from(prompt.admission_wait_ms)),
                )
            }
            None => return Err(LEGACY_INITIAL_AGENT_PROMPT_CAPABILITY),
        };
        let messages = match prompt.target.as_ref() {
            Some(agent_prompt_input_intent::Target::ExistingConversation(target)) => {
                target.held_messages.as_ref().map(held_messages)
            }
            _ => None,
        };
        // Validation admits the hold for fresh targets only.
        let hold_until_admitted = prompt.hold_until_admitted && target.is_fresh();
        Ok(Self::AgentPrompt(ParsedAgentPromptAdmission {
            target,
            wait,
            key: hmux_host::terminal_replay::AgentPromptKey::of(&prompt.utf8),
            messages,
            hold_until_admitted,
        }))
    }

    /// Explicit person-origin override for a submit given the connection's
    /// [`InputActor`], or `None` to derive origin from [`SubmitWrite`].
    /// Unknown future actor words (`InputActor::Other`) are treated as
    /// non-person.
    pub(crate) fn submit_person_override(
        &self,
        actor: Option<hmux_host::local_protocol::InputActor>,
    ) -> Option<bool> {
        use hmux_host::local_protocol::InputActor;
        match (self, actor) {
            (
                Self::Ordinary | Self::DraftResolution { .. },
                Some(InputActor::Automated | InputActor::Other),
            ) => Some(false),
            (Self::AgentPrompt(prompt), Some(InputActor::Person)) if !prompt.target.is_fresh() => {
                Some(true)
            }
            _ => None,
        }
    }

    /// The write an accepted Enter of this input arrived in, as far as the
    /// Host can tell. Ordinary input is unguarded: a person typing in an
    /// attached terminal, but also `hmux send-keys` and a `dure send` or
    /// `dure enter` that falls back from its draft guard (an older Host or
    /// `hmux`, or the app's route). A draft
    /// resolution is the person's own Enter on the line as it stands. Every
    /// other admitted kind writes for a sender, a fresh agent's brief among
    /// them, and the Host's own Enter writes for the sender it was claimed for.
    /// An attention answer records no submit (its keys are a write only), so it
    /// never reaches the Host as one.
    pub(crate) fn submit_write(&self, text_before_submit: bool) -> SubmitWrite {
        match self {
            Self::Ordinary if text_before_submit => SubmitWrite::OrdinaryText,
            Self::Ordinary => SubmitWrite::OrdinaryEnter,
            Self::DraftResolution { .. } => SubmitWrite::OrdinaryEnter,
            Self::AgentPrompt(prompt) if prompt.target.is_fresh() => SubmitWrite::Brief,
            Self::AgentPrompt(prompt) => match &prompt.target {
                hmux_host::terminal_replay::AgentPromptTarget::ExistingConversation {
                    expected_provider_id,
                    accepts_input_while_working: true,
                    ..
                } if dure_provider_hooks::program_status::queued_message_key(
                    expected_provider_id,
                )
                .is_some() =>
                {
                    SubmitWrite::Queueable
                }
                _ => SubmitWrite::Admitted,
            },
            Self::DraftGuarded { .. } | Self::AttentionResponse(_) | Self::QuestionAnswers(_) => {
                if text_before_submit {
                    SubmitWrite::Admitted
                } else {
                    SubmitWrite::AdmittedEnter
                }
            }
            Self::Resubmit => SubmitWrite::Resubmit,
            Self::DismissLimitMenu => SubmitWrite::AdmittedEnter,
        }
    }

    /// Whether this is a prompt to the conversation whose sender may wait
    /// for the person's own Enter (`own_enter_wait_ms`): such prompts wait in
    /// line, so they are written in the order they came (`PlaceInLine`).
    #[cfg(unix)]
    pub(crate) fn waits_in_line(&self) -> bool {
        matches!(
            self,
            Self::AgentPrompt(prompt) if !prompt.target.is_fresh() && !prompt.wait.is_zero()
        )
    }

    pub(crate) fn agent_prompt(
        &self,
    ) -> Option<(&hmux_host::terminal_replay::AgentPromptTarget, Duration)> {
        match self {
            Self::AgentPrompt(prompt) => Some((&prompt.target, prompt.wait)),
            Self::Ordinary
            | Self::DraftGuarded { .. }
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. } => None,
            Self::Resubmit | Self::DismissLimitMenu => None,
        }
    }

    /// Names why an agent prompt was not written. A message from another
    /// agent that waits out the provider's limit says so
    /// (`SessionHost::holds_agent_prompt`); only a sender that declared the
    /// hold gets that reason. Unsent text refuses a prompt to an existing
    /// conversation: say so, so the sender learns the agent reads its inbox
    /// once that text is submitted rather than that the provider runtime
    /// changed. A prompt the person's input holds back, that text or what
    /// their Enter opened, is counted among the held ones
    /// (`SessionHost::hold_agent_prompt`). Returns the projection to publish
    /// when that count changed. A fresh prompt keeps its own reason: any
    /// earlier write has used its one-shot authority.
    pub(crate) fn agent_prompt_refusal(
        &self,
        host: &mut SessionHost,
        fence: &SessionFence,
        reason: OperationReceiptReason,
    ) -> (OperationReceiptReason, Option<AgentRuntimeStateProjection>) {
        let Self::AgentPrompt(prompt) = self else {
            return (reason, None);
        };
        if reason == OperationReceiptReason::AgentRuntimeChanged
            && matches!(host.holds_agent_prompt(fence, &prompt.target), Ok(true))
        {
            return (OperationReceiptReason::ProviderLimit, None);
        }
        if reason != OperationReceiptReason::AgentRuntimeChanged
            || !matches!(
                prompt.target,
                hmux_host::terminal_replay::AgentPromptTarget::ExistingConversation { .. }
            )
        {
            return (reason, None);
        }
        let reason = if matches!(host.unsent_text_holds_prompts(fence), Ok(true)) {
            OperationReceiptReason::UnsubmittedDraft
        } else {
            reason
        };
        // The refusal stands even if the presentation cannot be republished.
        let held = host
            .hold_agent_prompt(
                fence,
                hmux_host::terminal_replay::HeldAgentPrompt {
                    key: prompt.key,
                    messages: prompt.messages.clone(),
                },
            )
            .ok()
            .flatten();
        (reason, held)
    }

    /// Why this admission refuses before its first byte, read under the
    /// serialized PTY writer: a draft-guarded write finds a person's
    /// unsubmitted draft (unless it goes over the draft), or an open question,
    /// approval prompt or dialog that its text would answer, a first-run
    /// question, an Enter of theirs that may have opened something or a brief on
    /// its way, an attention response finds its attention answered or replaced,
    /// or a draft resolution finds a different draft, one the Host can no
    /// longer count or read, or keys a dialog would take; an admitted draft
    /// resolution acts on the text the person saw
    /// (`SessionHost::admit_draft_resolution`). Agent prompts recheck their
    /// own authority.
    /// An open prompt refuses with the draft's reason: either way the
    /// terminal's input is the person's now, and the wire keeps one stable
    /// refusal that older clients already retry.
    pub(crate) fn refusal_before_first_byte(
        &self,
        host: &mut SessionHost,
        fence: &SessionFence,
        read: ProgramStatusRead,
        paste_open: bool,
    ) -> Result<Option<OperationReceiptReason>, SessionHostError> {
        Ok(match self {
            Self::DraftGuarded {
                scope: hmux_host::terminal_replay::DraftGuardScope::QueuedPrompt,
                ..
            } if paste_open => Some(OperationReceiptReason::UnsubmittedDraft),
            Self::DraftGuarded { scope, .. } => host
                .input_reserved_within(fence, *scope)?
                .then_some(OperationReceiptReason::UnsubmittedDraft),
            // In an open paste the keys are pasted text.
            Self::AttentionResponse(response) => (paste_open
                || !host.attention_response_admitted(fence, response, read)?)
            .then_some(OperationReceiptReason::AttentionChanged),
            Self::DraftResolution {
                expected_draft_revision,
            } => (!host.admit_draft_resolution(fence, *expected_draft_revision)?)
                .then_some(OperationReceiptReason::DraftChanged),
            Self::Resubmit => (!host.resubmit_admitted(fence)?)
                .then_some(OperationReceiptReason::AgentRuntimeChanged),
            Self::Ordinary
            | Self::AgentPrompt(_)
            | Self::QuestionAnswers(_)
            | Self::DismissLimitMenu => None,
        })
    }

    /// Whether a pass of this write applies the provider's readable output
    /// before it decides: every pass before the first byte, since each one
    /// decides again. A sender's write, a draft resolution, an attention's
    /// answer and the Host's own Enter always do: a program draws
    /// and reports a dialog in one go, and those bytes may still sit in the
    /// PTY. Any other write does while the Host sees a dialog
    /// (`terminal_dialog_open`, read only then): its keys count as that
    /// dialog's answer, which a report of rest still in the PTY would
    /// correct.
    #[cfg(unix)]
    pub(crate) fn settles_before_write(
        &self,
        before_first_byte: bool,
        terminal_dialog_open: impl FnOnce() -> bool,
    ) -> bool {
        before_first_byte
            && (matches!(
                self,
                Self::AgentPrompt(_)
                    | Self::DraftGuarded { .. }
                    | Self::DraftResolution { .. }
                    | Self::AttentionResponse(_)
                    | Self::QuestionAnswers(_)
                    | Self::Resubmit
                    | Self::DismissLimitMenu
            ) || terminal_dialog_open())
    }

    /// The text of a fresh prompt its sender asked the Host to hold for its
    /// start (`held_fresh_prompt`), or `None` for every other write.
    pub(crate) fn held_prompt_key(&self) -> Option<hmux_host::terminal_replay::AgentPromptKey> {
        match self {
            Self::AgentPrompt(prompt) if prompt.hold_until_admitted => Some(prompt.key),
            Self::Ordinary
            | Self::AgentPrompt(_)
            | Self::DraftGuarded { .. }
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. } => None,
            Self::Resubmit | Self::DismissLimitMenu => None,
        }
    }

    /// The text of a fresh brief, whether or not its sender asked for the
    /// hold, or `None` for every other write.
    pub(crate) fn fresh_prompt_key(&self) -> Option<hmux_host::terminal_replay::AgentPromptKey> {
        match self {
            Self::AgentPrompt(prompt) if prompt.target.is_fresh() => Some(prompt.key),
            Self::Ordinary
            | Self::AgentPrompt(_)
            | Self::DraftGuarded { .. }
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. } => None,
            Self::Resubmit | Self::DismissLimitMenu => None,
        }
    }

    /// Whether this is a fresh brief whose one attempt something else that
    /// was typed used up (`SessionHost::fresh_prompt_spent`).
    pub(crate) fn fresh_prompt_spent(&self, host: &SessionHost, fence: &SessionFence) -> bool {
        self.fresh_prompt_key().is_some()
            && self
                .agent_prompt()
                .is_some_and(|(target, _)| host.fresh_prompt_spent(fence, target))
    }

    /// Whether this is a fresh brief whose attempt is over in the Host
    /// (`SessionHost::fresh_prompt_attempt_over`); never for other writes.
    pub(crate) fn fresh_prompt_attempt_over(
        &self,
        host: &SessionHost,
        fence: &SessionFence,
    ) -> bool {
        match self {
            Self::AgentPrompt(prompt) => host.fresh_prompt_attempt_over(fence, &prompt.target),
            Self::Ordinary
            | Self::DraftGuarded { .. }
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. } => false,
            Self::Resubmit | Self::DismissLimitMenu => false,
        }
    }

    /// The same admission for the Host's own write of a held prompt: each
    /// pass waits `pass` for its start, and it is never held again.
    pub(crate) fn for_held_write(&self, pass: Duration) -> Self {
        match self {
            Self::AgentPrompt(prompt) => Self::AgentPrompt(ParsedAgentPromptAdmission {
                wait: pass,
                hold_until_admitted: false,
                ..prompt.clone()
            }),
            other => other.clone(),
        }
    }

    /// What remains of the sender's Host wait after `elapsed`, for a write
    /// the settled output still holds back. `None` once it is spent: the
    /// write then refuses as a wait that ran out instead of waiting again.
    #[cfg(unix)]
    pub(crate) fn remaining_host_wait(&self, elapsed: Duration) -> Option<Duration> {
        self.host_wait()?
            .checked_sub(elapsed)
            .filter(|remaining| !remaining.is_zero())
    }

    /// The bounded Host wait for an unsubmitted draft, when this write is
    /// draft-guarded. Only the Unix Host waits; the Windows Host refuses at
    /// once and the client retries within its own budget.
    #[cfg(unix)]
    pub(crate) fn draft_guard_wait(&self) -> Option<Duration> {
        match self {
            Self::DraftGuarded { wait, .. } => Some(*wait),
            Self::Ordinary
            | Self::AgentPrompt(_)
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. }
            | Self::Resubmit
            | Self::DismissLimitMenu => None,
        }
    }

    /// The sender's whole budget for waiting on the Host, when this write
    /// waits for it at all: an agent prompt's or a draft guard's, and for an
    /// approval's answer twice the moment its dialog may still drop keys
    /// (`APPROVAL_ANSWER_DELAY`). The Host offers an answer only once it
    /// follows since when the dialog takes one, so that moment began before
    /// the answer came; the rest is for a dialog drawn again meanwhile.
    #[cfg(unix)]
    pub(crate) fn host_wait(&self) -> Option<Duration> {
        self.agent_prompt()
            .map(|(_, wait)| wait)
            .or_else(|| self.draft_guard_wait())
            .or_else(|| {
                matches!(self, Self::AttentionResponse(_))
                    .then(|| 2 * hmux_host::terminal_replay::APPROVAL_ANSWER_DELAY)
            })
    }

    /// When an approval's answer may be written, if it waits for its dialog
    /// to take keys (`SessionHost::attention_response_ready_at`). Nothing
    /// signals that moment, so the waiter sleeps until it.
    #[cfg(unix)]
    pub(crate) fn answer_ready_at(
        &self,
        host: &SessionHost,
        fence: &SessionFence,
    ) -> Option<std::time::Instant> {
        match self {
            Self::AttentionResponse(response) => host
                .attention_response_ready_at(fence, response)
                .ok()
                .flatten(),
            Self::Ordinary
            | Self::AgentPrompt(_)
            | Self::DraftGuarded { .. }
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. }
            | Self::Resubmit
            | Self::DismissLimitMenu => None,
        }
    }

    /// Whether the Host admits this write now, would after a wait, or
    /// refuses it: an agent prompt reads its own admission, and a
    /// draft-guarded write waits while the terminal's input is the person's.
    /// The bounded wait outside the PTY writer and the check under it, once
    /// the provider's output is settled, read this one answer.
    pub(crate) fn host_readiness(
        &self,
        host: &SessionHost,
        fence: &SessionFence,
    ) -> Result<hmux_host::terminal_replay::AgentPromptAdmission, SessionHostError> {
        use hmux_host::terminal_replay::AgentPromptAdmission;

        Ok(match self {
            Self::AgentPrompt(prompt) => host.agent_prompt_admission(fence, &prompt.target)?,
            Self::DraftGuarded { scope, .. } if host.input_reserved_within(fence, *scope)? => {
                AgentPromptAdmission::Pending
            }
            // The program drew the dialog a moment ago and could drop the key.
            Self::AttentionResponse(response)
                if host.attention_response_waits(fence, response, std::time::Instant::now())? =>
            {
                AgentPromptAdmission::Pending
            }
            Self::Ordinary
            | Self::DraftGuarded { .. }
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. } => AgentPromptAdmission::Eligible,
            Self::Resubmit | Self::DismissLimitMenu => AgentPromptAdmission::Eligible,
        })
    }

    /// Why a write whose Host wait did not end ready was not written, and the
    /// projection to publish when an unsubmitted draft now holds the prompt.
    /// A draft-guarded write that ran out of time names the person's input
    /// (`UnsubmittedDraft`), the stable reason older clients retry.
    #[cfg(unix)]
    pub(crate) fn wait_refusal(
        &self,
        host: &mut SessionHost,
        fence: &SessionFence,
        waited: crate::agent_prompt_admission::AgentPromptWaitOutcome,
        host_exiting: bool,
    ) -> (OperationReceiptReason, Option<AgentRuntimeStateProjection>) {
        use crate::agent_prompt_admission::AgentPromptWaitOutcome;

        match self {
            Self::AgentPrompt(prompt) => {
                let host_exiting = host_exiting
                    || matches!(
                        host.agent_prompt_admission(fence, &prompt.target),
                        Err(SessionHostError::SessionExited | SessionHostError::FenceMismatch)
                    );
                let reason = waited
                    .not_written_reason(host_exiting)
                    .expect("a wait that did not end ready has a refusal reason");
                self.agent_prompt_refusal(host, fence, reason)
            }
            Self::DraftGuarded { .. }
                if waited == AgentPromptWaitOutcome::TimedOut && !host_exiting =>
            {
                (OperationReceiptReason::UnsubmittedDraft, None)
            }
            // Its dialog kept changing: what the card showed may not be there.
            Self::AttentionResponse(_)
                if waited == AgentPromptWaitOutcome::TimedOut && !host_exiting =>
            {
                (OperationReceiptReason::AttentionChanged, None)
            }
            Self::Ordinary
            | Self::DraftGuarded { .. }
            | Self::AttentionResponse(_)
            | Self::QuestionAnswers(_)
            | Self::DraftResolution { .. }
            | Self::Resubmit
            | Self::DismissLimitMenu => (OperationReceiptReason::HostExiting, None),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PtyInput<'a> {
    Bytes(&'a [u8]),
    Structured(&'a terminal_state_protocol::InputIntent),
}

impl<'a> PtyInput<'a> {
    fn encode(
        self,
        _host: &mut SessionHost,
        _fence: &SessionFence,
    ) -> Result<Cow<'a, [u8]>, SessionHostError> {
        match self {
            Self::Bytes(bytes) => Ok(Cow::Borrowed(bytes)),
            Self::Structured(intent) => {
                Ok(Cow::Owned(_host.encode_structured_input(_fence, intent)?))
            }
        }
    }
}

pub(crate) struct InputTransaction {
    pub(crate) outcome: InputTransactionOutcome,
    pub(crate) runtime_state: Option<AgentRuntimeStateProjection>,
    pub(crate) admitted_agent_runtime_revision: Option<u64>,
}

/// The provider-neutral result of one serialized PTY mutation attempt.
/// `NotWritten` includes failures with a proven zero-byte writer prefix;
/// `Failed` means at least one byte reached the PTY.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InputTransactionOutcome {
    Written,
    NotWritten(OperationReceiptReason),
    Failed(OperationReceiptReason),
    /// Answers went to the hook that waits for them, not to the PTY.
    HandedOver,
    AnswersRefused(AnswerRefusal),
    /// A guarded Escape to close a usage-limit menu was refused before any
    /// byte reached the PTY.
    LimitMenuRefused(DismissLimitMenuRefusal),
}

impl InputTransactionOutcome {
    pub(crate) fn is_written(self) -> bool {
        self == Self::Written
    }
}

pub(crate) struct PtyWriteOutcome {
    bytes_written: usize,
    outcome: Result<(), OperationReceiptReason>,
    pending: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputTransactionFailurePhase {
    BeforeWrite,
    AfterWrite,
}

/// Preserves the only boundary that matters when projecting a failed input
/// operation into a receipt: whether the PTY may already have changed.
#[derive(Debug)]
pub(crate) struct InputTransactionFailure {
    phase: InputTransactionFailurePhase,
    source: SessionHostError,
}

impl InputTransactionFailure {
    fn before_write(source: SessionHostError) -> Self {
        Self {
            phase: InputTransactionFailurePhase::BeforeWrite,
            source,
        }
    }

    fn after_write(source: SessionHostError) -> Self {
        Self {
            phase: InputTransactionFailurePhase::AfterWrite,
            source,
        }
    }

    pub(crate) fn may_have_written(&self) -> bool {
        self.phase == InputTransactionFailurePhase::AfterWrite
    }

    pub(crate) fn operation_reason(&self) -> OperationReceiptReason {
        input_operation_reason(&self.source)
    }

    pub(crate) fn detail(&self) -> Option<String> {
        input_operation_detail(&self.source)
    }

    pub(crate) fn outcome(&self) -> InputTransactionOutcome {
        if self.may_have_written() {
            InputTransactionOutcome::Failed(self.operation_reason())
        } else {
            InputTransactionOutcome::NotWritten(self.operation_reason())
        }
    }
}

impl fmt::Display for InputTransactionFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.source, formatter)
    }
}

impl std::error::Error for InputTransactionFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

pub(crate) fn input_operation_reason(error: &SessionHostError) -> OperationReceiptReason {
    match error {
        SessionHostError::StaleControllerGeneration => {
            OperationReceiptReason::StaleControllerGeneration
        }
        SessionHostError::SessionExited | SessionHostError::FenceMismatch => {
            OperationReceiptReason::HostExiting
        }
        _ => OperationReceiptReason::ResourceLimit,
    }
}

/// The bounded failure class behind a `ResourceLimit` refusal. The wire
/// reason enum is closed, so every Host failure it cannot name collapses to
/// that catch-all; the detail carries the exact class so the real cause
/// reaches the client instead of a misleading "resource limit". Reasons the
/// enum names exactly carry no detail.
pub(crate) fn input_operation_detail(error: &SessionHostError) -> Option<String> {
    match input_operation_reason(error) {
        OperationReceiptReason::ResourceLimit => Some(error.failure_class().into_owned()),
        _ => None,
    }
}

impl PtyWriteOutcome {
    pub(crate) fn from_progress(
        expected_bytes: usize,
        bytes_written: usize,
        outcome: Result<(), OperationReceiptReason>,
    ) -> Self {
        let exact_write = bytes_written == expected_bytes;
        let bytes_written = bytes_written.min(expected_bytes);
        let outcome = match outcome {
            Ok(()) if exact_write => Ok(()),
            Ok(()) => Err(OperationReceiptReason::PtyWriteFailed),
            Err(reason) => Err(reason),
        };
        Self {
            bytes_written,
            outcome,
            pending: false,
        }
    }
}

mod prepared;
mod question_answers;
pub(crate) use prepared::{InputStep, PreparedInput};

/// Applies one input with a writer that completes synchronously, as the
/// Windows Host does. Unix advances the same transaction in nonblocking steps
/// without retaining Host state while waiting.
#[cfg(test)]
pub(crate) fn apply_input_transaction(
    host: &mut SessionHost,
    fence: &SessionFence,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    input_effect: ControllerInputEffect,
    admission: InputAdmission,
    write: impl FnOnce(&[u8]) -> PtyWriteOutcome,
) -> Result<InputTransaction, InputTransactionFailure> {
    apply_input_transaction_with_actor(
        host,
        fence,
        scanner,
        input,
        input_effect,
        admission,
        None,
        write,
    )
}

#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_input_transaction_with_actor(
    host: &mut SessionHost,
    fence: &SessionFence,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    input_effect: ControllerInputEffect,
    admission: InputAdmission,
    input_actor: Option<hmux_host::local_protocol::InputActor>,
    write: impl FnOnce(&[u8]) -> PtyWriteOutcome,
) -> Result<InputTransaction, InputTransactionFailure> {
    let prepared = PreparedInput::new(host, fence, input, input_effect, admission)?
        .with_input_actor(input_actor);
    complete_synchronously(
        prepared,
        host,
        fence,
        scanner,
        std::time::Instant::now(),
        write,
    )
}

/// Writes `prepared` whole, decided at `now`. The writer can not apply the
/// provider's readable output before deciding, so an approval's answer, and a
/// key of the person's that is to count as a dialog's answer, need a provider
/// that wrote nothing for a while (`SessionHost::read_without_settling`).
#[cfg(any(windows, test))]
pub(crate) fn complete_synchronously(
    mut prepared: PreparedInput<'_>,
    host: &mut SessionHost,
    fence: &SessionFence,
    scanner: &mut SubmitScanner,
    now: std::time::Instant,
    write: impl FnOnce(&[u8]) -> PtyWriteOutcome,
) -> Result<InputTransaction, InputTransactionFailure> {
    let read = host
        .read_without_settling(fence, now)
        .unwrap_or(ProgramStatusRead::Unsettled);
    match prepared.advance(host, fence, scanner, read, write)? {
        InputStep::Complete(transaction) => Ok(transaction),
        InputStep::Pending(_runtime_state) => {
            unreachable!("a synchronous writer must report completion")
        }
    }
}

#[cfg(test)]
mod failure_phase_tests {
    use super::*;
    use hmux_host::terminal_replay::TerminalReplayError;

    #[test]
    fn unnamed_host_failures_keep_their_class_behind_the_catch_all_reason() {
        let engine = SessionHostError::TerminalReplay(TerminalReplayError::TerminalEngineFailure {
            operation: "encode key",
            code: -1,
        });
        assert_eq!(
            input_operation_reason(&engine),
            OperationReceiptReason::ResourceLimit
        );
        assert_eq!(
            input_operation_detail(&engine).as_deref(),
            Some("replay_engine_failure_neg1_encode_key")
        );
        assert_eq!(
            InputTransactionFailure::before_write(SessionHostError::TerminalReplay(
                TerminalReplayError::InvalidStructuredInput
            ))
            .detail()
            .as_deref(),
            Some("replay_invalid_structured_input")
        );
        assert_eq!(
            input_operation_detail(&SessionHostError::ProviderStillRunning).as_deref(),
            Some("provider_still_running")
        );
    }

    #[test]
    fn honestly_named_refusals_carry_no_detail() {
        for error in [
            SessionHostError::StaleControllerGeneration,
            SessionHostError::SessionExited,
            SessionHostError::FenceMismatch,
        ] {
            assert_ne!(
                input_operation_reason(&error),
                OperationReceiptReason::ResourceLimit
            );
            assert_eq!(input_operation_detail(&error), None, "{error}");
        }
    }

    #[test]
    fn identical_host_failure_preserves_write_certainty() {
        let before = InputTransactionFailure::before_write(SessionHostError::SessionExited);
        let after = InputTransactionFailure::after_write(SessionHostError::SessionExited);

        assert_eq!(
            before.operation_reason(),
            OperationReceiptReason::HostExiting
        );
        assert!(!before.may_have_written());
        assert_eq!(
            after.operation_reason(),
            OperationReceiptReason::HostExiting
        );
        assert!(after.may_have_written());
    }

    #[test]
    fn stale_controller_failure_is_preserved_as_a_definite_non_write() {
        let failure =
            InputTransactionFailure::before_write(SessionHostError::StaleControllerGeneration);

        assert_eq!(
            failure.operation_reason(),
            OperationReceiptReason::StaleControllerGeneration
        );
        assert!(!failure.may_have_written());
    }
}

#[cfg(test)]
mod tests;
