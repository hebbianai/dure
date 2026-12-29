//! One retained recovery intent linking the runtime and turn-effect journals.

use serde::{Deserialize, Serialize};

use crate::{
    AgentContinueTurnRequestV1, AgentExecutionProfileV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionProfileV1, AgentTimelineFailureV1, AgentTurnEffectReceiptV1,
    AgentTurnFailureReasonV1, DomainIdErrorV1, DomainStoreFuture, OperationIdV1,
    ProviderAccountNameV1, ProviderAccountRoomV1, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1, WorkflowPromptDeliveryEvidenceV1,
    agent_runtime_transition_identity,
};

/// The provider evidence kind a runtime records in the failed turn, before
/// its failure, with `{"resetsAtMs": <unix ms>}`: when the provider said the
/// limit that refused the turn resets.
pub const AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1: &str = "usage_limit_reset";

/// What stopped the previous turn, as the prompt that continues it says.
#[must_use]
pub const fn turn_stopped_by(cause: Option<crate::AccountRecoveryCauseV1>) -> &'static str {
    match cause {
        Some(crate::AccountRecoveryCauseV1::SignedOut) => {
            "Your previous turn stopped because this account's sign-in expired."
        }
        Some(crate::AccountRecoveryCauseV1::Limit) | None => {
            "Your previous turn stopped at a usage limit."
        }
    }
}

/// What automatic recovery continues a Chat's turn with when that turn has no
/// input of its own to send again: one Claude ran on its own, to read what its
/// background work returned (#2790).
#[must_use]
pub fn continue_stopped_turn(cause: crate::AccountRecoveryCauseV1) -> String {
    format!(
        "{} Continue where you left off.",
        turn_stopped_by(Some(cause))
    )
}

/// The providers whose terminals say that a passing fault cut a turn off
/// (#4529): Claude in its records, and Codex to the driver Dure runs it under.
/// What other programs report doesn't tell a lost connection from an error
/// that lasts.
pub const PASSING_FAULT_PROVIDERS: &[&str] = &["claude", "codex"];

/// Whether `provider` is one of [`PASSING_FAULT_PROVIDERS`].
#[must_use]
pub fn repairs_terminal_faults(provider: &str) -> bool {
    PASSING_FAULT_PROVIDERS.contains(&provider)
}

/// How long after it a passing fault is still taken up (#4529). The work has
/// moved on from an older one, such as one from before Dure went on by itself.
pub const PASSING_FAULT_TAKEN_WITHIN_MS: i64 = 60 * 60_000;
/// How long recovery gets to take up a new fault: a Host pass, and the time
/// Claude gets to write its record.
pub const PASSING_FAULT_DECIDED_WITHIN_MS: i64 = 45_000;
/// How long after a try was due its error stays no news, by the time the
/// backend ran. One that still waits for the provider then goes on waiting,
/// but whoever started the agent may have a way to go on without it.
pub const PASSING_FAULT_REPAIRED_WITHIN_MS: i64 = 60 * 60_000;

/// What an agent is told as it goes on after a passing fault (#4529). A turn
/// that a fault cut off may have run commands, so its input is never sent
/// again.
pub const CONTINUE_AFTER_FAULT_V1: &str = "Your last answer was cut off by a lost connection or a \
    fault at the provider. Continue where you left off; before you run a command again that you \
    had started, check what it has done.";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRecoveryRecordV1 {
    pub schema_version: u16,
    pub attempt_id: String,
    pub source: AgentInteractionBindingV1,
    pub source_selection_revision: i64,
    pub failure: AgentTimelineFailureV1,
    pub input: String,
    pub is_goal_continuation: bool,
    pub goal_revision: Option<u64>,
    pub policy_revision: u64,
    pub target: Option<ProviderRecoveryAccountV1>,
    /// Logins this attempt found it cannot use, in the order they were set
    /// aside: signed out, the source's own login, or a target that failed to
    /// start. Selection skips them for the rest of the attempt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unusable_targets: Vec<ProviderCredentialProfileV1>,
    /// Logins this attempt did not move to because they belong to another
    /// organization than the source's, or to one not known, and the policy
    /// does not group them with it. Selection skips them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_organization_targets: Vec<ProviderCredentialProfileV1>,
    /// A person kept the Agent on its account, so this attempt never moves
    /// it: it waits for the reported reset when the policy continues after
    /// one, and otherwise stops.
    #[serde(default, skip_serializing_if = "crate::provider_recovery::is_false")]
    pub pinned: bool,
    /// The Agent runs on a registered account its provider's policy leaves
    /// off the list, and no person turned recovery on for it, so this
    /// attempt never moves it either; see `ProviderRecoveryPolicyV1::shares`.
    #[serde(default, skip_serializing_if = "crate::provider_recovery::is_false")]
    pub unlisted: bool,
    /// With no target, when the same account resends the input: the reset
    /// the provider reported for this failure plus a stable jitter. A turn
    /// sent this way never waits again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at_ms: Option<i64>,
    /// Once present, the existing turn-effect receipt owns the send outcome.
    pub continuation: Option<AgentContinueTurnRequestV1>,
    pub stopped: Option<AgentRecoveryStopV1>,
    pub created_at_ms: i64,
}

impl AgentRecoveryRecordV1 {
    /// Why the attempt keeps the Agent on its own account, while it has no
    /// target: a person pinned it there, its account is left off the
    /// recovery list, or every other account it could use belongs to another
    /// organization.
    #[must_use]
    pub fn held(&self) -> Option<AgentRecoveryHoldV1> {
        hold(
            self.target.as_ref(),
            self.pinned,
            self.unlisted,
            &self.other_organization_targets,
        )
    }
}

impl AgentNativeRecoveryRecordV1 {
    /// See `AgentRecoveryRecordV1::held`.
    #[must_use]
    pub fn held(&self) -> Option<AgentRecoveryHoldV1> {
        hold(
            self.target.as_ref(),
            self.pinned,
            self.unlisted,
            &self.other_organization_targets,
        )
    }
}

fn hold(
    target: Option<&ProviderRecoveryAccountV1>,
    pinned: bool,
    unlisted: bool,
    other_organization_targets: &[ProviderCredentialProfileV1],
) -> Option<AgentRecoveryHoldV1> {
    if target.is_some() {
        None
    } else if pinned {
        Some(AgentRecoveryHoldV1::Pinned)
    } else if unlisted {
        Some(AgentRecoveryHoldV1::Unlisted)
    } else if !other_organization_targets.is_empty() {
        Some(AgentRecoveryHoldV1::OtherOrganization)
    } else {
        None
    }
}

/// A native terminal turn its Host saw settle on a typed API failure: the
/// exact error episode (terminal epoch and attention) and why it failed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNativeTurnFailureV1 {
    pub terminal_epoch: String,
    /// The Host's attention the failure stood in. For Claude's limit dialog
    /// it stays the dialog's after the dialog was closed, though the Host
    /// then shows none.
    pub attention_id: String,
    pub reason: AgentTurnFailureReasonV1,
    pub observed_at_ms: i64,
    /// How many turns the Host saw complete in this terminal before the
    /// failure. A turn that left prompts scheduled is not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_completed_count: Option<u64>,
    /// When the failed login's limit resets, as its provider last reported
    /// the fuller current window to this host. Both are read only when
    /// continuing after a reset is on, so other observations keep their
    /// stored shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resets_at_ms: Option<i64>,
    /// The generation of the login the failed process was started on, when
    /// the Agent's selection names its account ID alone and the host proved
    /// it. Kept here because the process is gone once a target failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_credential_generation: Option<String>,
    /// When the Agent may go on with another provider by itself. Read only
    /// where its person allowed that, so other observations keep their stored
    /// shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go_on_window: Option<AgentGoOnWindowV1>,
}

/// From when until when a terminal Agent at its limit may go on with another
/// provider (#2857).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentGoOnWindowV1 {
    /// When the turn stopped, as its Host says, which is before it was
    /// observed when no backend ran.
    pub stopped_at_ms: i64,
    /// When the limit is over, after which the Agent's own provider goes on.
    pub limit_ends_at_ms: i64,
}

/// A native terminal's failure with what decides whether it starts a new wait.
#[derive(Clone, Copy, Debug)]
pub struct AgentNativeFailureObservationV1<'a> {
    pub failure: &'a AgentNativeTurnFailureV1,
    /// When the conversation last finished a turn, as the provider's own
    /// records say. The Host counts no turn that left prompts scheduled
    /// (#3611). Attempts don't keep it: it can be read again.
    pub last_turn_finished_at_ms: Option<i64>,
    /// The provider's own records say that this provider error passes by
    /// itself (`AgentTurnFailureCauseV1::passing`), so the same terminal goes
    /// on after a short wait, whatever the provider's recovery policy.
    pub passes: bool,
}

impl<'a> From<&'a AgentNativeTurnFailureV1> for AgentNativeFailureObservationV1<'a> {
    fn from(failure: &'a AgentNativeTurnFailureV1) -> Self {
        Self {
            failure,
            last_turn_finished_at_ms: None,
            passes: false,
        }
    }
}

/// What the owner observed of a failure that the store itself doesn't hold.
#[derive(Clone, Copy, Debug)]
pub enum AgentFailureObservationV1<'a> {
    /// The settled failure the Host of a native terminal Agent showed.
    Native(AgentNativeFailureObservationV1<'a>),
    /// When the quota that a Chat Agent's last turn stopped at resets, by its
    /// account's usage reading: agy reports no reset with the turn (#1925).
    QuotaReset(i64),
}

impl<'a> From<AgentNativeFailureObservationV1<'a>> for AgentFailureObservationV1<'a> {
    fn from(native: AgentNativeFailureObservationV1<'a>) -> Self {
        Self::Native(native)
    }
}

impl<'a> From<&'a AgentNativeTurnFailureV1> for AgentFailureObservationV1<'a> {
    fn from(failure: &'a AgentNativeTurnFailureV1) -> Self {
        Self::Native(failure.into())
    }
}

/// Where the one continuation prompt of a native recovery stands. It is
/// claimed before the prompt is written, so a prompt that may already have
/// been written is never written again.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentNativeRecoveryContinuationV1 {
    NotStarted,
    Claimed {
        #[serde(rename = "deliveryIdempotencyKey")]
        delivery_idempotency_key: String,
    },
    Delivered {
        evidence: WorkflowPromptDeliveryEvidenceV1,
    },
}

/// The recovery of a native terminal Agent: the same runtime replacement as
/// a conversation recovery, keyed by the Host's failure episode instead of a
/// timeline row, and continued with one prompt to the resumed conversation.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNativeRecoveryRecordV1 {
    pub schema_version: u16,
    pub attempt_id: String,
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    pub source_execution_profile: AgentExecutionProfileV1,
    pub source_selection_revision: i64,
    pub native_failure: AgentNativeTurnFailureV1,
    pub policy_revision: u64,
    pub target: Option<ProviderRecoveryAccountV1>,
    /// Logins this attempt found it cannot use, in the order they were set
    /// aside: signed out, the source's own login, or a target that failed to
    /// start. Selection skips them for the rest of the attempt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unusable_targets: Vec<ProviderCredentialProfileV1>,
    /// See `AgentRecoveryRecordV1::other_organization_targets`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_organization_targets: Vec<ProviderCredentialProfileV1>,
    /// See `AgentRecoveryRecordV1::pinned`.
    #[serde(default, skip_serializing_if = "crate::provider_recovery::is_false")]
    pub pinned: bool,
    /// See `AgentRecoveryRecordV1::unlisted`.
    #[serde(default, skip_serializing_if = "crate::provider_recovery::is_false")]
    pub unlisted: bool,
    /// With no target, when the same terminal receives the continuation: the
    /// reported reset plus a stable jitter. A terminal that fails again
    /// before completing another turn never waits again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at_ms: Option<i64>,
    /// How often a move to another provider was given up because its person
    /// typed in the terminal just before the stop. Each starts a new runtime
    /// transition once the text is gone.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub kept_for_text: u32,
    /// Always present, so queries written before native recoveries (which
    /// select `$.continuation IS NULL`) never take a native row for theirs.
    pub continuation: AgentNativeRecoveryContinuationV1,
    pub stopped: Option<AgentRecoveryStopV1>,
    pub created_at_ms: i64,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// One retained recovery attempt, of a conversation or a native terminal.
/// The shapes have distinct required fields (`source` and `nativeFailure`),
/// so every stored row decodes as exactly one of them.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AgentRecoveryAttemptV1 {
    Conversation(Box<AgentRecoveryRecordV1>),
    Native(Box<AgentNativeRecoveryRecordV1>),
}

impl AgentRecoveryAttemptV1 {
    /// The conversation attempt, or `None` for a native one.
    #[must_use]
    pub fn into_conversation(self) -> Option<AgentRecoveryRecordV1> {
        match self {
            Self::Conversation(record) => Some(*record),
            Self::Native(_) => None,
        }
    }

    #[must_use]
    pub fn attempt_id(&self) -> &str {
        match self {
            Self::Conversation(record) => &record.attempt_id,
            Self::Native(record) => &record.attempt_id,
        }
    }

    #[must_use]
    pub fn agent_id(&self) -> &AgentIdV1 {
        match self {
            Self::Conversation(record) => &record.source.agent_id,
            Self::Native(record) => &record.agent_id,
        }
    }

    #[must_use]
    pub fn provider_id(&self) -> &ProviderIdV1 {
        match self {
            Self::Conversation(record) => &record.source.provider_id,
            Self::Native(record) => &record.provider_id,
        }
    }

    /// The runtime mode the failure happened in; recovery keeps it.
    #[must_use]
    pub fn source_interaction_profile(&self) -> AgentInteractionProfileV1 {
        match self {
            Self::Conversation(_) => AgentInteractionProfileV1::StructuredProtocol,
            Self::Native(_) => AgentInteractionProfileV1::NativeCli,
        }
    }

    #[must_use]
    pub fn source_execution_profile(&self) -> &AgentExecutionProfileV1 {
        match self {
            Self::Conversation(record) => &record.source.execution_profile,
            Self::Native(record) => &record.source_execution_profile,
        }
    }

    /// The login the failed process was started on: `source_execution_profile`
    /// with the generation its failure proved, when it names none itself.
    /// Ownership compares the stored profile; a decision about the login reads
    /// this.
    #[must_use]
    pub fn source_login(&self) -> AgentExecutionProfileV1 {
        self.source_execution_profile().claiming(|_| match self {
            Self::Conversation(_) => None,
            Self::Native(record) => record.native_failure.source_credential_generation.clone(),
        })
    }

    #[must_use]
    pub fn source_selection_revision(&self) -> i64 {
        match self {
            Self::Conversation(record) => record.source_selection_revision,
            Self::Native(record) => record.source_selection_revision,
        }
    }

    #[must_use]
    pub fn target(&self) -> Option<&ProviderRecoveryAccountV1> {
        match self {
            Self::Conversation(record) => record.target.as_ref(),
            Self::Native(record) => record.target.as_ref(),
        }
    }

    pub fn target_mut(&mut self) -> &mut Option<ProviderRecoveryAccountV1> {
        match self {
            Self::Conversation(record) => &mut record.target,
            Self::Native(record) => &mut record.target,
        }
    }

    /// The provider of the target, when the Agent goes on with another one
    /// than it stopped on (#2857).
    #[must_use]
    pub fn other_provider(&self) -> Option<&ProviderIdV1> {
        self.target()
            .map(|target| &target.profile.provider_id)
            .filter(|provider_id| *provider_id != self.provider_id())
    }

    #[must_use]
    pub fn unusable_targets(&self) -> &[ProviderCredentialProfileV1] {
        match self {
            Self::Conversation(record) => &record.unusable_targets,
            Self::Native(record) => &record.unusable_targets,
        }
    }

    /// How many runtime transitions this attempt has left behind: one for
    /// each login set aside and each move kept for unsent text.
    fn runtime_attempts_left(&self) -> usize {
        let kept_for_text = match self {
            Self::Conversation(_) => 0,
            Self::Native(record) => record.kept_for_text as usize,
        };
        self.unusable_targets().len() + kept_for_text
    }

    /// The runtime transition that applies the current target. Each login
    /// set aside starts a new one, so a failed target's journal is replaced
    /// rather than replayed; the first target keeps the attempt's own key.
    #[must_use]
    pub fn runtime_attempt_id(&self) -> String {
        runtime_attempt_at(self.attempt_id(), self.runtime_attempts_left())
    }

    pub fn runtime_operation_id(&self) -> Result<OperationIdV1, DomainIdErrorV1> {
        agent_runtime_transition_identity(&self.runtime_attempt_id()).map(|(id, _)| id)
    }

    /// The runtime transition of every target this attempt has selected so
    /// far, the set-aside ones first and the current one last.
    pub fn runtime_operation_ids(
        &self,
    ) -> impl Iterator<Item = Result<OperationIdV1, DomainIdErrorV1>> + '_ {
        (0..=self.runtime_attempts_left()).map(|index| {
            agent_runtime_transition_identity(&runtime_attempt_at(self.attempt_id(), index))
                .map(|(id, _)| id)
        })
    }

    /// Whether a runtime transition applied one of this attempt's targets.
    #[must_use]
    pub fn owns_runtime_operation(&self, operation_id: &OperationIdV1) -> bool {
        self.runtime_operation_ids()
            .any(|id| id.is_ok_and(|id| &id == operation_id))
    }

    #[must_use]
    pub fn other_organization_targets(&self) -> &[ProviderCredentialProfileV1] {
        match self {
            Self::Conversation(record) => &record.other_organization_targets,
            Self::Native(record) => &record.other_organization_targets,
        }
    }

    /// Why the attempt keeps the Agent on its own account; see
    /// `AgentRecoveryRecordV1::held`.
    #[must_use]
    pub fn held(&self) -> Option<AgentRecoveryHoldV1> {
        match self {
            Self::Conversation(record) => record.held(),
            Self::Native(record) => record.held(),
        }
    }

    #[must_use]
    pub fn stopped(&self) -> Option<&AgentRecoveryStopV1> {
        match self {
            Self::Conversation(record) => record.stopped.as_ref(),
            Self::Native(record) => record.stopped.as_ref(),
        }
    }

    /// Why recovery moves this conversation. Only recoverable failures
    /// prepare an attempt, so a record without one was never prepared.
    #[must_use]
    pub fn cause(&self) -> Option<crate::AccountRecoveryCauseV1> {
        match self {
            Self::Conversation(record) => record.failure.reason,
            Self::Native(record) => record.native_failure.reason,
        }
        .account_recovery_cause()
    }

    /// Whether the attempt goes on in the same terminal or conversation after
    /// a fault that passes by itself (#4529). No other attempt is made for a
    /// provider error, which no account and no reset repairs.
    #[must_use]
    pub fn repairs_passing_fault(&self) -> bool {
        let reason = match self {
            Self::Conversation(record) => record.failure.reason,
            Self::Native(record) => record.native_failure.reason,
        };
        reason == AgentTurnFailureReasonV1::ProviderError
    }

    /// When the failure happened, which a recovery policy must predate.
    #[must_use]
    pub fn failure_created_at_ms(&self) -> i64 {
        match self {
            Self::Conversation(record) => record.failure.created_at_ms,
            Self::Native(record) => record.native_failure.observed_at_ms,
        }
    }

    /// When its own account goes on, while the attempt waits for that. One that
    /// found another provider with room meanwhile waits no more, and keeps the
    /// time in its record for when that move fails.
    #[must_use]
    pub fn resume_at_ms(&self) -> Option<i64> {
        self.recorded_resume_at_ms()
            .filter(|_| self.target().is_none())
    }

    /// The same, also while a target is chosen.
    #[must_use]
    pub fn recorded_resume_at_ms(&self) -> Option<i64> {
        match self {
            Self::Conversation(record) => record.resume_at_ms,
            Self::Native(record) => record.resume_at_ms,
        }
    }

    /// Whether `policy` lets the Agent go on with another provider by itself:
    /// only from a limit it stopped at since its person allowed that, and in
    /// a terminal only until the limit's reset, after which its own provider
    /// goes on.
    #[must_use]
    pub fn goes_on_elsewhere(&self, policy: &ProviderRecoveryPolicyV1, now_ms: i64) -> bool {
        let stopped_at_ms = match self {
            Self::Conversation(record) => Some(record.failure.created_at_ms),
            Self::Native(record) => record
                .native_failure
                .go_on_window
                .filter(|window| now_ms < window.limit_ends_at_ms)
                .map(|window| window.stopped_at_ms),
        };
        self.cause() == Some(crate::AccountRecoveryCauseV1::Limit)
            && stopped_at_ms
                .is_some_and(|at| policy.goes_on_at(self.source_interaction_profile(), at))
    }

    /// Whether `policy` still permits this attempt's plan.
    #[must_use]
    pub fn permitted_by(&self, policy: &ProviderRecoveryPolicyV1) -> bool {
        let failed_at_ms = match self {
            Self::Native(record) if self.other_provider().is_some() => {
                match record.native_failure.go_on_window {
                    Some(window) => window.stopped_at_ms,
                    None => return false,
                }
            }
            _ => self.failure_created_at_ms(),
        };
        policy.permits(
            self.source_interaction_profile(),
            failed_at_ms,
            self.target(),
            self.resume_at_ms().is_some(),
        )
    }
}

fn runtime_attempt_at(attempt_id: &str, index: usize) -> String {
    if index == 0 {
        attempt_id.to_owned()
    } else {
        format!("{attempt_id}-target-{index}")
    }
}

/// Why recovery keeps an Agent on its own account instead of moving it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRecoveryHoldV1 {
    /// A person kept the Agent on its account.
    Pinned,
    /// The Agent runs on a registered account its provider's recovery list
    /// leaves out, and no person turned recovery on for it.
    Unlisted,
    /// A recovery group bounds the Agent's account or every other allowed
    /// account, so recovery cannot move across the group boundary.
    OutsideGroup,
    /// Every other account recovery could use belongs to another
    /// organization than the Agent's account, or to one not known.
    OtherOrganization,
    /// The project's allowed account set holds the Agent on its account
    /// because no other account allowed for this project can take it.
    ProjectAccounts,
}

/// What another account in an Agent's recovery group needs before automatic
/// recovery can move the Agent to it. Read on demand; never stored.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRecoveryGroupAccountNeedV1 {
    /// The account is not on the provider's recovery list.
    NotListed,
    /// The account is signed out.
    SignedOut,
    /// The account's usage window for the Agent is full.
    Full,
    /// The account signs in as the same provider login as the Agent's current
    /// account.
    SameLogin,
    /// No blocker observed now (for example, it recovered after the attempt
    /// stopped).
    Available,
}

/// One target account automatic recovery refused to move to because of a
/// recovery group, with its one-sentence explanation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRecoveryRefusedTargetV1 {
    pub account: String,
    pub reason: String,
}

/// One other account in an Agent's recovery group, and what it needs before
/// recovery can use it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRecoveryGroupAccountStatusV1 {
    pub account_id: String,
    pub account: String,
    pub needs: AgentRecoveryGroupAccountNeedV1,
}

/// Read-only explanation of why a recovery group stopped or held an attempt:
/// which targets the group refused, and which accounts in the Agent's own
/// group it could use and what each needs. Computed from existing records;
/// never stored.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRecoveryHeldDetailV1 {
    pub account: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<AgentRecoveryRefusedTargetV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_accounts: Vec<AgentRecoveryGroupAccountStatusV1>,
}

impl AgentRecoveryHoldV1 {
    /// Why recovery keeps an Agent on `source` whatever other accounts are
    /// free, before it looks at any: the person's choice for the Agent when
    /// they made one, and otherwise whether its provider's policy, switching
    /// accounts, shares `source` with the listed accounts. `None` when
    /// recovery may move it, or switches no account at all.
    #[must_use]
    pub fn kept(
        pin: Option<&AgentRecoveryPinV1>,
        policy: Option<&ProviderRecoveryPolicyV1>,
        source: &AgentExecutionProfileV1,
    ) -> Option<Self> {
        match pin {
            Some(pin) => pin.pinned.then_some(Self::Pinned),
            None => policy
                .is_some_and(|policy| policy.enabled && !policy.shares(source))
                .then_some(Self::Unlisted),
        }
    }
}

/// A person's choice for one Agent's automatic recovery, from `dure run
/// --no-recovery`, `dure runs recovery`, the desktop or the phone: keep it on
/// its account (`pinned`), or let recovery move it, even off a registered
/// account its provider's policy leaves off the list. An Agent with no
/// choice follows the policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgentRecoveryPinV1 {
    pub pinned: bool,
    /// When the person made this choice; a repeated pin keeps its time.
    pub chosen_at_ms: i64,
}

/// The code of the stop a person chose for an Agent that waited after a
/// passing fault (#4529). Recovery supersedes attempts by itself, and an older
/// backend reads no stop kind it doesn't know.
pub const AGENT_RECOVERY_LEFT_STOPPED_V1: &str = "agent_recovery_left_stopped";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRecoveryStopV1 {
    Exhausted,
    Superseded,
    Failed { code: String },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// The latest recovery only while its original failure or retained turn owns
/// the current conversation boundary. Historical attempts remain in the journal.
pub struct AgentRecoveryObservationV1 {
    pub attempt_id: String,
    pub failure_item_id: crate::AgentTimelineItemIdV1,
    pub target: Option<ProviderRecoveryAccountV1>,
    /// Present only for a same-account continuation after the limit resets,
    /// so clients that predate it read an unchanged observation otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at_ms: Option<i64>,
    pub stopped: Option<AgentRecoveryStopV1>,
    pub turn_state: Option<crate::AgentTurnEffectStateV1>,
    pub created_at_ms: i64,
}

/// An Agent whose unfinished recovery waits, for its usage limit to reset or
/// for a passing fault to be over: the same account continues it at
/// `resume_at_ms`, a Chat agent by resending its failed turn and a terminal
/// agent with one prompt in the same terminal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRecoveryWaitV1 {
    pub agent_id: AgentIdV1,
    pub attempt_id: String,
    pub resume_at_ms: i64,
    /// See `AgentRecoveryAttemptV1::repairs_passing_fault`. Clients read a
    /// wait's keys exactly, so `agent_recovery.waits` says it beside them.
    #[serde(skip)]
    pub repairs_passing_fault: bool,
    /// Why the turn was cut off, where the conversation itself says so.
    #[serde(skip)]
    pub fault_cause: Option<crate::AgentPassingFaultCauseV1>,
    /// The failure a terminal agent waits after.
    #[serde(skip)]
    pub native_failure: Option<AgentNativeTurnFailureV1>,
}

/// A native terminal Agent whose recovery moves it to another account if
/// its sign-in expires in `terminal_epoch`, the Host generation its checkpoint
/// names and the native scanner probes. It is listed while its provider
/// switches accounts and the pool holds a login it can use, or while its own
/// attempt is moving it. The listing is a promise until the owner takes the
/// episode: `moving_attention_id` is the sign-in episode in that terminal its
/// unfinished attempt is moving, and `stopped_attention_id` the one its
/// latest attempt stopped on without moving it, which waits for a person; a
/// later episode is moved again. An episode neither names is one the owner
/// has not taken yet, so a client gives it only a short while.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSignedOutSwitchV1 {
    pub agent_id: AgentIdV1,
    pub terminal_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving_attention_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_attention_id: Option<String>,
}

/// Logins an attempt sets aside before it selects again, by why: ones it
/// cannot use, and ones outside the source's organization.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AgentRecoverySetAsideV1 {
    pub unusable: Vec<ProviderCredentialProfileV1>,
    pub other_organization: Vec<ProviderCredentialProfileV1>,
    /// Logins of other providers that were last read used up, or that a setting
    /// or their sign-in keeps the Agent from. They are left out of this
    /// selection alone: a later look may find them open.
    pub used_up: Vec<ProviderCredentialProfileV1>,
    /// The move kept the source for text typed just before the stop: no login
    /// is at fault, and the next try needs a runtime transition of its own.
    pub kept_for_text: bool,
    /// The limit a terminal Agent stopped at is over: it goes on with no other
    /// provider for it.
    pub limit_over: bool,
}

pub trait AgentRecoveryStore: Send + Sync {
    /// The person's choice for the Agent's recovery, or `None` when they
    /// made none.
    fn agent_recovery_pin<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryPinV1>>;

    /// Keeps the Agent on its account (`pinned`), or lets recovery move it,
    /// even off an account the policy leaves off its list. An attempt that
    /// has not moved the Agent yet stays on its account from its next
    /// selection. Returns the choice as stored.
    fn put_agent_recovery_pin<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        pinned: bool,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentRecoveryPinV1>;

    /// Why recovery would keep the Agent on its current account at its next
    /// limit whatever other accounts are free (`AgentRecoveryHoldV1::kept`),
    /// or `None` when it may move it.
    fn agent_recovery_kept<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryHoldV1>>;

    /// Why an attempt keeps its Agent on its own account. A wait that began on
    /// an account the list left out no longer names the list once the account
    /// is on it, or a person turned recovery on for the Agent. A stopped
    /// attempt keeps the reason it stopped for.
    fn agent_recovery_held<'a>(
        &'a self,
        attempt_id: &'a str,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryHoldV1>>;

    /// Every open Agent recovery would keep on its account at its next limit
    /// (`AgentRecoveryHoldV1::kept`), and every Agent a person pinned, in
    /// Agent order, so a client shows the hold without asking for each Agent.
    fn agent_recovery_kept_agents(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>>;

    /// Every Agent a person kept on its account, in Agent order. It may name
    /// an Agent whose Run has not started yet, or one that no longer runs.
    fn agent_recovery_pinned(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>>;

    fn latest_agent_recovery<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryObservationV1>>;

    /// Every Agent whose unfinished attempt waits, for a reset or to go on
    /// after a passing fault, Chat and terminal alike, in Agent order. A wait
    /// that a person's input or a stop superseded leaves the list when its
    /// attempt is stopped.
    fn agent_recovery_waits(&self) -> DomainStoreFuture<'_, Vec<AgentRecoveryWaitV1>>;

    /// Why each waiting Agent stays on its own account, reading each
    /// provider's policy, registered accounts and account names at most once.
    fn agent_recovery_wait_holds(&self) -> DomainStoreFuture<'_, Vec<AgentRecoveryHeldWaitV1>>;

    /// What a person chose for the Agent that waits in `attempt_id` after a
    /// passing fault: the wait is over at `now_ms`, or the attempt stops.
    /// False when that attempt no longer waits.
    fn settle_passing_fault<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        attempt_id: &'a str,
        go_on: bool,
        now_ms: i64,
    ) -> DomainStoreFuture<'a, bool>;

    /// Each open Agent whose latest native attempt was for a passing fault in
    /// the terminal it still has, and went on or stopped, with that attempt,
    /// and the latest attempt a person stopped for each Chat.
    fn settled_passing_faults(&self) -> DomainStoreFuture<'_, Vec<AgentRecoveryAttemptV1>>;

    /// Every native terminal Agent whose expired sign-in recovery moves to
    /// another account, in Agent order: by the same preconditions the owner
    /// checks before an attempt exists, and a login selection from the store
    /// alone. A login the owner then finds unusable stops its attempt, which
    /// the entry reports.
    fn agent_signed_out_switches(
        &self,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'_, Vec<AgentSignedOutSwitchV1>>;

    /// Resumes the Agent's unfinished attempt, or reads its current failure
    /// and selects from its owning backend's explicitly configured pool in
    /// the same transaction. `observed` is what the owner saw of that failure
    /// beyond the store; a conversation's failure is its own.
    fn prepare_agent_recovery<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        observed_at_ms: i64,
        observed: Option<AgentFailureObservationV1<'a>>,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryAttemptV1>>;

    fn agent_recovery<'a>(
        &'a self,
        attempt_id: &'a str,
    ) -> DomainStoreFuture<'a, Option<AgentRecoveryAttemptV1>>;

    /// Every attempt recovery made for the Agent, oldest first, Chat and
    /// terminal alike.
    fn agent_recovery_attempts<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Vec<AgentRecoveryAttemptV1>>;

    fn agents_with_recovery(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>>;

    /// Whether all that followed the failure of an unfinished conversation
    /// attempt that waits for a reset is turns the provider began by itself,
    /// ended or still running: nobody wrote to the conversation, and none of
    /// them failed or was stopped. What began them, the timeline doesn't say.
    fn agent_recovery_wait_unwritten<'a>(
        &'a self,
        attempt_id: &'a str,
    ) -> DomainStoreFuture<'a, bool>;

    /// Atomically retains the continuation and admits its turn effect. What
    /// it gives the agent is read then, as the preparation read it: the
    /// failure can name another message by now
    /// (`AgentTimelineFailureV1::is_still`). Replays never receive a fresh
    /// execution claim. A wait for
    /// a reset also outlives what `agent_recovery_wait_unwritten` names: the
    /// caller has checked that the conversation scheduled those turns.
    fn prepare_agent_recovery_turn<'a>(
        &'a self,
        attempt_id: &'a str,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>>;

    /// Like [`Self::prepare_agent_recovery_turn`], using an effective
    /// per-project recovery policy when the Agent's project has a restricted
    /// account set.
    fn prepare_agent_recovery_turn_with_policy<'a>(
        &'a self,
        attempt_id: &'a str,
        observed_at_ms: i64,
        _policy_override: Option<&'a ProviderRecoveryPolicyV1>,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        self.prepare_agent_recovery_turn(attempt_id, observed_at_ms)
    }

    /// Sets the `set_aside` logins aside for an attempt that has not started its
    /// continuation and selects again from the policy with the same rule as
    /// the first choice, so fresh usage can also reorder it; `rooms` says what
    /// the look at the pool found for the Agent's model. Without a next
    /// account the attempt follows the first choice's rule too: while none of
    /// its targets reached the runtime journal it waits for the reported
    /// reset when the policy continues after one, and otherwise it stops,
    /// `Failed` with `failure_code` when a target failed, else `Exhausted`.
    /// Any other attempt is returned unchanged.
    fn reselect_agent_recovery_target<'a>(
        &'a self,
        attempt_id: &'a str,
        set_aside: &'a AgentRecoverySetAsideV1,
        rooms: &'a [ProviderAccountRoomV1],
        failure_code: Option<&'a str>,
        observed_at_ms: i64,
        last_turn_finished_at_ms: Option<i64>,
    ) -> DomainStoreFuture<'a, AgentRecoveryAttemptV1>;

    /// Stops an attempt whose continuation is not yet owned elsewhere: a
    /// conversation attempt before its turn is admitted, a native attempt
    /// before its prompt is delivered.
    fn stop_agent_recovery<'a>(
        &'a self,
        attempt_id: &'a str,
        reason: &'a AgentRecoveryStopV1,
    ) -> DomainStoreFuture<'a, AgentRecoveryAttemptV1>;

    /// Claims the one continuation prompt of an unstopped native attempt
    /// that has not started it. Returns the attempt as stored afterwards;
    /// only a `Claimed` continuation with this key may write the prompt.
    fn claim_native_agent_recovery_continuation<'a>(
        &'a self,
        attempt_id: &'a str,
        delivery_idempotency_key: &'a str,
    ) -> DomainStoreFuture<'a, AgentNativeRecoveryRecordV1>;

    /// Settles a claimed continuation: delivered with its evidence, or back
    /// to not started when nothing was written.
    fn settle_native_agent_recovery_continuation<'a>(
        &'a self,
        attempt_id: &'a str,
        evidence: Option<&'a WorkflowPromptDeliveryEvidenceV1>,
    ) -> DomainStoreFuture<'a, AgentNativeRecoveryRecordV1>;
}

/// Why a waiting Agent stays on its own account, with its raw display account
/// name when known (stored name, else policy name, else reference ID).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRecoveryHeldWaitV1 {
    pub agent_id: AgentIdV1,
    pub attempt_id: String,
    pub reason: AgentRecoveryHoldV1,
    pub account: Option<String>,
}

/// Resolves the human-readable name for `login` from a provider's stored
/// account names and recovery policy: stored account name by credential
/// generation first, else the name in `policy.accounts`. Returns `None` for
/// the provider's default login or an unnamed credential reference.
#[must_use]
pub fn resolve_account_name(
    names: &[ProviderAccountNameV1],
    policy: Option<&ProviderRecoveryPolicyV1>,
    login: &AgentExecutionProfileV1,
) -> Option<String> {
    if let AgentExecutionProfileV1::CredentialReference {
        credential_generation: Some(generation),
        ..
    } = login
        && let Some(named) = names
            .iter()
            .find(|entry| &entry.credential_generation == generation)
    {
        return Some(named.name.clone());
    }
    match login {
        AgentExecutionProfileV1::ProviderDefault => None,
        AgentExecutionProfileV1::CredentialReference { reference_id, .. } => policy
            .iter()
            .flat_map(|policy| &policy.accounts)
            .find(|account| &account.profile.reference_id == reference_id)
            .map(|account| account.name.clone()),
    }
}
