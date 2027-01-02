//! A delayed replacement stays in the existing journal, not a second registry.
use super::*;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AgentRuntimeDeferredTargetV1 {
    Waiting,
    /// One request stops the source and wakes it on the same conversation,
    /// or fresh when it never had one (`wakeAfterStop`). Only an admitted
    /// journal holds it: the write that records the stop grants the wake, so
    /// it is `Requested` from then on, and a retained source, or a wake the
    /// store refuses, leaves `Waiting`.
    WakeAfterStop,
    Requested {
        operation_id: OperationIdV1,
        requested_at_ms: i64,
    },
}

/// The failure an Agent's last turn stopped on before it rested (#3928).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRestAfterFailureV1 {
    /// `None` when nothing this build knows says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentTurnFailureReasonV1>,
}

/// What came of an Agent's rest ([`AgentRuntimeTransitionRecordV1::rest_outcome`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentRestOutcomeV1 {
    /// It rests, or is about to wake.
    Rests,
    Woken,
    /// Its first start failed, also when a later one worked.
    WakeFailed,
}

impl AgentRuntimeTransitionRecordV1 {
    /// A deliberate continuation ends a requested wake without an attempt
    /// to start its target. The journal still needs the reason it stopped.
    pub const CONVERSATION_CONTINUED: &str = "conversation_continued";

    #[must_use]
    pub fn conversation_continued(&self) -> bool {
        self.state == AgentRuntimeTransitionStateV1::Superseded
            && self.target_failure.as_ref().is_some_and(|failure| {
                failure.kind == AgentRuntimeTargetFailureKindV1::TargetInvalid
                    && failure.provider_code == Self::CONVERSATION_CONTINUED
            })
    }

    /// Persist the same-conversation replacement intent before stopping.
    /// Admission is not proof that the live provider is safe to stop.
    pub fn admitted_deferred(
        intent: AgentRuntimeTransitionIntentV1,
    ) -> Result<Self, DomainStoreErrorV1> {
        Self::admitted_with_activation(intent, Some(AgentRuntimeDeferredTargetV1::Waiting))
    }

    /// This rest of an Agent whose last turn failed.
    #[must_use]
    pub fn resting_after(mut self, failure: Option<AgentRestAfterFailureV1>) -> Self {
        self.rests_after_failure = failure;
        self
    }

    /// The failure the Agent's last turn stopped on, for as long as it rests.
    #[must_use]
    pub fn resting_failure(&self) -> Option<AgentRestAfterFailureV1> {
        self.rests_after_failure.filter(|_| self.is_resting())
    }

    #[must_use]
    pub fn target_is_deferred(&self) -> bool {
        matches!(
            self.deferred_target,
            Some(
                AgentRuntimeDeferredTargetV1::Waiting | AgentRuntimeDeferredTargetV1::WakeAfterStop
            )
        )
    }

    /// The wake that the stop of a journal admitted with
    /// [`AgentRuntimeDeferredTargetV1::WakeAfterStop`] grants, once `self`
    /// records that stop. It follows from the transition's own identity, so
    /// no client names it and a replayed stop recognises it.
    pub fn wake_after_stop(
        &self,
        woken_at_ms: i64,
    ) -> Result<AgentRuntimeTransitionWakeRequestV1, DomainStoreErrorV1> {
        Ok(AgentRuntimeTransitionWakeRequestV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: self.intent.operation_id.clone(),
            expected_journal_revision: self.journal_revision,
            wake_operation_id: wake_after_stop_operation_id(&self.intent.operation_id)?,
            woken_at_ms,
        })
    }

    /// The source stopped and its own stop granted the wake, and nothing has
    /// happened to the journal since: no repair moved it on.
    #[must_use]
    pub(super) fn woken_by_its_stop(&self) -> bool {
        self.state == AgentRuntimeTransitionStateV1::SourceStopped
            && self.last_repair_operation_id.is_none()
            && matches!(&self.deferred_target,
                Some(AgentRuntimeDeferredTargetV1::Requested { operation_id, .. })
                    if wake_after_stop_operation_id(&self.intent.operation_id)
                        .is_ok_and(|derived| derived == *operation_id))
    }

    /// The provider may already have started, even before its launch is journaled.
    #[must_use]
    pub fn is_requested_chat_wake(&self) -> bool {
        self.intent.target_interaction_profile == AgentInteractionProfileV1::StructuredProtocol
            && matches!(
                self.deferred_target,
                Some(AgentRuntimeDeferredTargetV1::Requested { .. })
            )
    }

    /// The source has stopped and no replacement effect has been authorized.
    #[must_use]
    pub fn is_dormant(&self) -> bool {
        self.state == AgentRuntimeTransitionStateV1::SourceStopped && self.target_is_deferred()
    }

    /// It hibernated: dormant on the account it ran on. A Chat that ended at
    /// its account's limit is dormant too once recovery prepared its next
    /// account, but it never went to rest (#3280).
    #[must_use]
    pub fn is_resting(&self) -> bool {
        self.is_dormant() && keeps_its_account(&self.intent)
    }

    /// What came of the rest this journal was: `None` when it was none, such
    /// as a restart that wakes by its own stop, or its source never stopped.
    #[must_use]
    pub fn rest_outcome(&self) -> Option<AgentRestOutcomeV1> {
        use AgentRuntimeTransitionStateV1 as Stage;
        if !keeps_its_account(&self.intent) {
            return None;
        }
        match self.deferred_target.as_ref()? {
            // Superseded, it was resumed or ended by something else.
            AgentRuntimeDeferredTargetV1::Waiting
                if matches!(self.state, Stage::SourceStopped | Stage::Superseded) =>
            {
                Some(AgentRestOutcomeV1::Rests)
            }
            AgentRuntimeDeferredTargetV1::Requested { operation_id, .. }
                if wake_after_stop_operation_id(&self.intent.operation_id)
                    .is_ok_and(|own| own != *operation_id) =>
            {
                Some(
                    if self.last_repair_operation_id.is_some()
                        || self.state == Stage::RepairRequired
                        || (self.state == Stage::Superseded && !self.conversation_continued())
                    {
                        AgentRestOutcomeV1::WakeFailed
                    } else if self.state == Stage::Committed {
                        AgentRestOutcomeV1::Woken
                    } else {
                        AgentRestOutcomeV1::Rests
                    },
                )
            }
            _ => None,
        }
    }

    /// The conversation of a dormant Chat runtime, which wakes on the same
    /// conversation. Input given to it waits in its queue until then.
    #[must_use]
    pub fn dormant_conversation(&self) -> Option<&AgentInteractionBindingV1> {
        match &self.intent.source_authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }
                if self.is_dormant()
                    && self.intent.target_interaction_profile
                        == AgentInteractionProfileV1::StructuredProtocol =>
            {
                Some(binding)
            }
            _ => None,
        }
    }

    /// Journal permission only; adapters still validate the exact runtime fence.
    #[must_use]
    pub fn permits_target_effects(&self) -> bool {
        self.state == AgentRuntimeTransitionStateV1::SourceStopped && !self.target_is_deferred()
    }
}

pub(super) fn validate(record: &AgentRuntimeTransitionRecordV1) -> Result<(), DomainStoreErrorV1> {
    let Some(activation) = &record.deferred_target else {
        if record.rests_after_failure.is_some() {
            return Err(invalid("restsAfterFailure", "is only valid for a rest"));
        }
        return Ok(());
    };
    let intent = &record.intent;
    let execution_preserved = keeps_its_account(intent);
    // Account recovery can prepare an ended Chat's next account using the
    // same waiting journal. It grants neither a wake nor a failed-turn replay.
    let next_account = matches!(
        intent.source_authority,
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
    ) && intent.target_provider_id.is_none()
        && intent.continues_turn_stopped_by.is_none()
        && activation != &AgentRuntimeDeferredTargetV1::WakeAfterStop;
    // A plain hibernation never discards live work. A native restart that
    // wakes after its stop may end background work left after an ended turn
    // while keeping its conversation (`stop_background_work`), and keeps that
    // policy if the stop is later retained or wakes.
    let stops_background_work = intent.source_stop_policy
        == AgentRuntimeSourceStopPolicyV1::Discard
        && matches!(
            intent.source_authority,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. }
        )
        && intent.provider_conversation_ref.as_option().is_some()
        && !(*activation == AgentRuntimeDeferredTargetV1::Waiting
            && record.state == AgentRuntimeTransitionStateV1::Admitted);
    // A target with no conversation starts fresh: a restart of an Agent
    // never given a message. Admission alone decides which sources may.
    if (!intent.source_stop_policy.requires_idle() && !stops_background_work)
        || intent.source.interaction_profile != intent.target_interaction_profile
        || (!execution_preserved && !next_account)
        || intent.launch_selection_changed()
        || record.predecessor_operation_id.is_some()
    {
        return Err(invalid(
            "deferredTarget",
            "must preserve the source runtime and launch settings",
        ));
    }
    // Only a restart someone asked for may end a provider that holds
    // scheduled prompts; an idle hibernation never does.
    if record.state == AgentRuntimeTransitionStateV1::Admitted
        && intent.pending_scheduled_prompts.is_some()
        && activation != &AgentRuntimeDeferredTargetV1::WakeAfterStop
    {
        return Err(invalid(
            "deferredTarget",
            "only a hibernation that wakes after its stop may end scheduled prompts",
        ));
    }
    match activation {
        AgentRuntimeDeferredTargetV1::Waiting | AgentRuntimeDeferredTargetV1::WakeAfterStop => {
            let state_holds_it = if activation == &AgentRuntimeDeferredTargetV1::Waiting {
                matches!(
                    record.state,
                    AgentRuntimeTransitionStateV1::Admitted
                        | AgentRuntimeTransitionStateV1::SourceRetained
                        | AgentRuntimeTransitionStateV1::SourceStopped
                        | AgentRuntimeTransitionStateV1::Superseded
                )
            } else {
                record.state == AgentRuntimeTransitionStateV1::Admitted
            };
            if !state_holds_it
                || record.last_repair_operation_id.is_some()
                || record.target_failure.is_some()
                || record.replacement_authority.is_some()
                || record.post_start_rejections > 0
            {
                return Err(invalid(
                    "deferredTarget",
                    "cannot perform target effects before an explicit wake",
                ));
            }
        }
        AgentRuntimeDeferredTargetV1::Requested {
            operation_id,
            requested_at_ms,
        } => {
            if matches!(
                record.state,
                AgentRuntimeTransitionStateV1::Admitted
                    | AgentRuntimeTransitionStateV1::SourceRetained
            ) || operation_id == &intent.operation_id
                || Some(operation_id) == record.last_repair_operation_id.as_ref()
                || Some(operation_id) == record.superseded_by_operation_id.as_ref()
                || *requested_at_ms < record.created_at_ms
                || *requested_at_ms > record.updated_at_ms
            {
                return Err(invalid(
                    "deferredTarget",
                    "wake identity or history is inconsistent",
                ));
            }
        }
    }
    Ok(())
}

/// The target runs on the source's own account. Pinning the same legacy native
/// account supplies a resumable target; it does not assert a credential
/// generation for the historical source.
fn keeps_its_account(intent: &AgentRuntimeTransitionIntentV1) -> bool {
    intent.source.execution_profile == intent.target_execution_profile
        || (matches!(
            intent.source_authority,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. }
        ) && matches!(
            (&intent.source.execution_profile, &intent.target_execution_profile),
            (
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: source,
                    credential_generation: None,
                },
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: target,
                    credential_generation: Some(_),
                },
            ) if source == target
        ))
}

fn wake_after_stop_operation_id(
    operation_id: &OperationIdV1,
) -> Result<OperationIdV1, DomainStoreErrorV1> {
    let digest = Sha256::digest(
        format!(
            "dure-agent-runtime-wake-after-stop/v1\0{}",
            operation_id.as_str()
        )
        .as_bytes(),
    );
    OperationIdV1::new(format!("runtime-wake-{digest:x}"))
        .map_err(|_| invalid("wakeOperationId", "derived wake identity is invalid"))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeTransitionWakeRequestV1 {
    pub schema_version: u16,
    pub operation_id: OperationIdV1,
    pub expected_journal_revision: i64,
    pub wake_operation_id: OperationIdV1,
    pub woken_at_ms: i64,
}

impl AgentRuntimeTransitionWakeRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
            || self.operation_id == self.wake_operation_id
        {
            return Err(invalid(
                "wakeOperationId",
                "unsupported schema or repeated transition identity",
            ));
        }
        positive("expectedJournalRevision", self.expected_journal_revision)?;
        timestamp("wokenAtMs", self.woken_at_ms)
    }
}

/// A single journal CAS grants wake effects; retries only observe its result.
pub fn authorize_agent_runtime_transition_wake_v1(
    current: &AgentRuntimeTransitionRecordV1,
    request: &AgentRuntimeTransitionWakeRequestV1,
) -> Result<AgentRuntimeTransitionEffectAuthorizationV1, DomainStoreErrorV1> {
    current.validate()?;
    request.validate()?;
    if current.intent.operation_id != request.operation_id {
        return Err(invalid(
            "operationId",
            "wake targets a different transition",
        ));
    }
    if let Some(AgentRuntimeDeferredTargetV1::Requested { operation_id, .. }) =
        &current.deferred_target
        && operation_id == &request.wake_operation_id
    {
        return Ok(AgentRuntimeTransitionEffectAuthorizationV1::Replayed(
            current.clone(),
        ));
    }
    if current.journal_revision != request.expected_journal_revision {
        return Err(DomainStoreErrorV1::RevisionConflict {
            agent_id: current.intent.source.agent_id.as_str().into(),
            expected_revision: request.expected_journal_revision,
            actual_revision: Some(current.journal_revision),
        });
    }
    if !current.is_dormant() {
        return Err(invalid(
            "deferredTarget",
            "wake requires the exact deferred stopped source",
        ));
    }
    if request.woken_at_ms < current.updated_at_ms {
        return Err(invalid("wokenAtMs", "must not move backward"));
    }
    let mut next = current.clone();
    next.deferred_target = Some(AgentRuntimeDeferredTargetV1::Requested {
        operation_id: request.wake_operation_id.clone(),
        requested_at_ms: request.woken_at_ms,
    });
    next.journal_revision = next
        .journal_revision
        .checked_add(1)
        .ok_or_else(|| invalid("journalRevision", "overflowed"))?;
    next.updated_at_ms = request.woken_at_ms;
    next.validate()?;
    Ok(AgentRuntimeTransitionEffectAuthorizationV1::Authorized(
        next,
    ))
}
