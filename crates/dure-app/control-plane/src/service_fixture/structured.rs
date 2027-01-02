use super::*;
use dure_session_runtime::workflow_launch::started_hosts::Generation;

use crate::structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntime,
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
    StructuredProviderRuntimeFuture, StructuredProviderRuntimeRegistry, StructuredStop,
    StructuredStopFuture,
};

pub(crate) struct CountingStructuredRuntime {
    pub(crate) supports_new_sessions: bool,
    pub(crate) attach_count: Arc<AtomicUsize>,
    pub(crate) attach_error: Option<StructuredProviderRuntimeErrorKindV1>,
}

pub(crate) fn install_runtime(
    state: &mut ServiceState,
    provider_id: ProviderIdV1,
    stop_error: Option<StructuredProviderRuntimeErrorKindV1>,
) -> Arc<AtomicUsize> {
    let stop_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stop_count),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    stop_count
}

pub(crate) struct BusyStructuredRuntime {
    pub(crate) stop_count: Arc<AtomicUsize>,
    pub(crate) attach_count: Arc<AtomicUsize>,
    pub(crate) stop_error: Option<StructuredProviderRuntimeErrorKindV1>,
}

pub(crate) struct RepairableReplacementRuntime {
    pub(crate) store: Arc<dure_app_sqlite::SqliteDomainStore>,
    pub(crate) stop_count: Arc<AtomicUsize>,
    pub(crate) open_count: Arc<AtomicUsize>,
    pub(crate) first_failure_kind: StructuredProviderRuntimeErrorKindV1,
    pub(crate) second_failure_kind: Option<StructuredProviderRuntimeErrorKindV1>,
    pub(crate) succeed_on_retry: bool,
}

pub(crate) struct ReplacementLineageRuntime {
    pub(crate) store: Arc<dure_app_sqlite::SqliteDomainStore>,
    pub(crate) open_count: Arc<AtomicUsize>,
    pub(crate) retire_count: Arc<AtomicUsize>,
    pub(crate) observed_replacement_authorities:
        Arc<StdMutex<Vec<AgentRuntimeReplacementAuthorityV1>>>,
}

/// A Chat runtime that runs one binding in exactly one Hmux Session
/// generation, whose launch record may name its relay Session, and whose
/// provider answers for that binding as `activity` says.
#[derive(Clone)]
pub(crate) struct HostingChatRuntime {
    pub(crate) session: WorkflowSessionGenerationV1,
    pub(crate) binding: AgentInteractionBindingV1,
    pub(crate) recorded_relay: Option<String>,
    pub(crate) activity: ProviderActivity,
}

/// What a test Chat runtime's provider says when asked what it is doing.
#[derive(Clone, Copy)]
pub(crate) enum ProviderActivity {
    /// It doesn't report background work. Asked anyway, it answers that
    /// background work runs, so a reader that asks it shows that.
    Unreported,
    /// It reports background work, and answers this; `None` can't say now.
    Reports(Option<crate::hmux_session_inspection::AgentActivityEvidence>),
    /// It reports background work, and never answers.
    Hangs,
}

impl ProviderActivity {
    /// It reports background work, and answers whether such work runs;
    /// `None` can't say now.
    pub(crate) fn background_work(runs: Option<bool>) -> Self {
        Self::Reports(Some(
            crate::hmux_session_inspection::AgentActivityEvidence {
                background_work: runs,
                ..Default::default()
            },
        ))
    }
}

impl HostingChatRuntime {
    /// Runs an Agent no test reads in `session`.
    pub(crate) fn new(session: WorkflowSessionGenerationV1) -> Self {
        let binding = AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-hosted").unwrap(),
            agent_id: AgentIdV1::new("agent-hosted").unwrap(),
            provider_id: session.provider_id.clone(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: None,
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-hosted".into(),
                provider_epoch: "provider-hosted".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-hosted").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        Self {
            session,
            binding,
            recorded_relay: None,
            activity: ProviderActivity::Unreported,
        }
    }
}

impl StructuredProviderRuntime for HostingChatRuntime {
    fn open(
        &self,
        _request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn live_generation<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<Generation>> {
        Box::pin(async move {
            Ok(self
                .binding
                .same_runtime_authority(binding)
                .then(|| Generation::of(&self.session)))
        })
    }

    fn hosted_binding<'a>(
        &'a self,
        session: &'a WorkflowSessionGenerationV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentInteractionBindingV1>> {
        Box::pin(async move { Ok((*session == self.session).then(|| self.binding.clone())) })
    }

    fn source_activity<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<
        'a,
        Option<crate::hmux_session_inspection::AgentActivityEvidence>,
    > {
        let answer = match self.activity {
            ProviderActivity::Unreported => {
                Some(crate::hmux_session_inspection::AgentActivityEvidence {
                    background_work: Some(true),
                    ..Default::default()
                })
            }
            ProviderActivity::Reports(activity) => activity,
            ProviderActivity::Hangs => return Box::pin(std::future::pending()),
        };
        let exact = binding.same_runtime_authority(&self.binding);
        Box::pin(async move { Ok(answer.filter(|_| exact)) })
    }

    fn reports_background_work(&self) -> bool {
        !matches!(self.activity, ProviderActivity::Unreported)
    }

    fn recorded_relay_session(&self, binding: &AgentInteractionBindingV1) -> Option<String> {
        self.recorded_relay
            .clone()
            .filter(|_| binding.same_runtime_authority(&self.binding))
    }
}

impl CountingStructuredRuntime {
    pub(crate) fn unavailable() -> StructuredProviderRuntimeErrorV1 {
        StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
            // Not a refusal: counting_structured_runtime_unavailable
            "counting_structured_runtime_unavailable",
        )
    }
}

/// A structured runtime whose cloud preflight passes and which starts nothing: the
/// project-accounts and kept-place tests of both test builds share it.
pub(crate) struct CloudPreflightRuntime;

impl StructuredProviderRuntime for CloudPreflightRuntime {
    fn cloud_preflight(&self) -> StructuredProviderRuntimeFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn open(
        &self,
        _: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move { Ok(binding.clone()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _: StructuredProviderOpenRequestV1,
        _: &'a AgentRuntimeTransitionRecordV1,
        _: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(&'a self, _: &'a AgentInteractionBindingV1) -> StructuredStopFuture<'a> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }
}

impl StructuredProviderRuntime for CountingStructuredRuntime {
    fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        self.supports_new_sessions
            .then_some(())
            .ok_or_else(Self::unavailable)
    }

    fn open(
        &self,
        _request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(Self::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        let attach_count = Arc::clone(&self.attach_count);
        let attach_error = self.attach_error;
        let binding = binding.clone();
        Box::pin(async move {
            attach_count.fetch_add(1, Ordering::SeqCst);
            match attach_error {
                Some(kind) => Err(StructuredProviderRuntimeErrorV1::new(
                    kind,
                    "counting_structured_runtime_recovery_required",
                )),
                None => Ok(binding),
            }
        })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async { Err(Self::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a> {
        Box::pin(async { Ok(StructuredStop::new(ManagedStopOutcome::AlreadyExited, None)) })
    }
}

impl StructuredProviderRuntime for BusyStructuredRuntime {
    fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        Err(CountingStructuredRuntime::unavailable())
    }

    fn open(
        &self,
        _request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        self.attach_count.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(binding.clone()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.stop_count.fetch_add(1, Ordering::SeqCst);
        let stop_error = self.stop_error;
        Box::pin(async move {
            match stop_error {
                Some(kind) => Err(StructuredProviderRuntimeErrorV1::new(
                    kind,
                    "busy_structured_runtime_source_busy",
                )),
                None => Ok(()),
            }
        })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a> {
        self.stop_count.fetch_add(1, Ordering::SeqCst);
        let stop_error = self.stop_error;
        Box::pin(async move {
            match stop_error {
                Some(kind) => Err(StructuredProviderRuntimeErrorV1::new(
                    kind,
                    "busy_structured_runtime_source_busy",
                )),
                None => Ok(StructuredStop::fixture()),
            }
        })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }
}

impl StructuredProviderRuntime for RepairableReplacementRuntime {
    fn open(
        &self,
        _request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move { Ok(binding.clone()) })
    }

    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        let attempt = self.open_count.fetch_add(1, Ordering::SeqCst);
        let failure_kind = match attempt {
            0 => Some(self.first_failure_kind),
            1 => self.second_failure_kind,
            _ => None,
        };
        if self.succeed_on_retry && failure_kind.is_none() {
            let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source } =
                &transition.intent.source_authority
            else {
                unreachable!()
            };
            let store = Arc::clone(&self.store);
            let replacement = AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: source.interaction_session_id.clone(),
                expected_binding_revision: source.binding_revision,
                source: source.runtime.clone(),
                source_execution_profile: source.execution_profile.clone(),
                target: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime-repaired".into(),
                    provider_epoch: "provider-repaired".into(),
                },
                target_execution_profile: request.execution_profile,
                provider_conversation_ref: request.provider_conversation_ref,
                replaced_at_ms: 30,
                target_provider_id: None,
            };
            return Box::pin(async move {
                store
                    .replace_agent_interaction_runtime(&replacement)
                    .await
                    .map_err(|_| {
                        StructuredProviderRuntimeErrorV1::new(
                            StructuredProviderRuntimeErrorKindV1::LaunchFailed,
                            "fixture_binding_replace_failed",
                        )
                    })
            });
        }
        Box::pin(async move {
            Err(StructuredProviderRuntimeErrorV1::new(
                failure_kind.unwrap_or(self.first_failure_kind),
                "fixture_target_start_failed",
            )
            .without_target())
        })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        self.stop_count.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a> {
        Box::pin(async { Ok(StructuredStop::fixture()) })
    }
}

impl StructuredProviderRuntime for ReplacementLineageRuntime {
    fn open(
        &self,
        _request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move { Ok(binding.clone()) })
    }

    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        let attempt = self.open_count.fetch_add(1, Ordering::SeqCst);
        let source = transition
            .replacement_authority
            .as_ref()
            .map(|authority| {
                self.observed_replacement_authorities
                    .lock()
                    .unwrap()
                    .push(authority.clone());
                let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &authority.0
                else {
                    panic!("structured target replacement requires a structured exact fence")
                };
                binding.clone()
            })
            .unwrap_or_else(|| {
                let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
                    &transition.intent.source_authority
                else {
                    panic!("fixture source must be structured")
                };
                binding.clone()
            });
        let store = Arc::clone(&self.store);
        let target_runtime = if attempt == 0 {
            AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-failed-b".into(),
                provider_epoch: "provider-failed-b".into(),
            }
        } else {
            AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-corrected-d".into(),
                provider_epoch: "provider-corrected-d".into(),
            }
        };
        Box::pin(async move {
            let replacement = AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: source.interaction_session_id.clone(),
                expected_binding_revision: source.binding_revision,
                source: source.runtime.clone(),
                source_execution_profile: source.execution_profile.clone(),
                target: target_runtime,
                target_execution_profile: request.execution_profile,
                provider_conversation_ref: request.provider_conversation_ref,
                replaced_at_ms: 30 + attempt as i64,
                target_provider_id: None,
            };
            let replaced = store
                .replace_agent_interaction_runtime(&replacement)
                .await
                .map_err(|_| {
                    StructuredProviderRuntimeErrorV1::new(
                        StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                        "fixture_lineage_binding_replace_failed",
                    )
                })?;
            if attempt == 0 {
                Err(StructuredProviderRuntimeErrorV1::new(
                    StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                    "fixture_lineage_target_failed",
                )
                .with_failed_binding(replaced))
            } else {
                Ok(replaced)
            }
        })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        self.retire_count.fetch_add(1, Ordering::SeqCst);
        let authority = transition
            .replacement_authority
            .as_ref()
            .expect("native successor must own the failed structured fence")
            .clone();
        self.observed_replacement_authorities
            .lock()
            .unwrap()
            .push(authority.clone());
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source } = authority.0
        else {
            panic!("fixture retirement source must be structured")
        };
        let store = Arc::clone(&self.store);
        let target_execution_profile = transition.intent.target_execution_profile.clone();
        Box::pin(async move {
            let target_runtime = AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-tombstone-c".into(),
                provider_epoch: "provider-tombstone-c".into(),
            };
            let current = store
                .agent_interaction_for_agent(&source.agent_id)
                .await
                .map_err(|_| {
                    StructuredProviderRuntimeErrorV1::new(
                        StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                        // Not a refusal: fixture_lineage_retirement_unavailable
                        "fixture_lineage_retirement_unavailable",
                    )
                })?;
            if let Some(current) = current {
                if current.interaction_session_id == source.interaction_session_id
                    && current.agent_id == source.agent_id
                    && current.provider_id == source.provider_id
                    && current.binding_revision == source.binding_revision + 1
                    && current.runtime == target_runtime
                    && current.execution_profile == target_execution_profile
                    && current.provider_conversation_ref == source.provider_conversation_ref
                {
                    return Ok(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current },
                    ));
                }
            }
            let replacement = AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: source.interaction_session_id.clone(),
                expected_binding_revision: source.binding_revision,
                source: source.runtime.clone(),
                source_execution_profile: source.execution_profile.clone(),
                target: target_runtime,
                target_execution_profile,
                provider_conversation_ref: source.provider_conversation_ref.clone(),
                replaced_at_ms: source.updated_at_ms.saturating_add(1),
                target_provider_id: None,
            };
            let retired = store
                .replace_agent_interaction_runtime(&replacement)
                .await
                .map_err(|_| {
                    StructuredProviderRuntimeErrorV1::new(
                        StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                        "fixture_lineage_retirement_failed",
                    )
                })?;
            Ok(AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: retired },
            ))
        })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a> {
        Box::pin(async { Ok(StructuredStop::fixture()) })
    }
}

pub(crate) async fn initialize_structured_source(
    state: &ServiceState,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    initialize_structured_source_for_provider(
        state,
        AgentIdV1::new("coordinator-1").unwrap(),
        ProviderIdV1::new("provider.codex").unwrap(),
    )
    .await
}

pub(crate) async fn initialize_structured_source_for_provider(
    state: &ServiceState,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    initialize_structured_source_with_conversation(
        state,
        agent_id,
        provider_id,
        Some("conversation-retained"),
    )
    .await
}

pub(crate) async fn initialize_structured_source_with_conversation(
    state: &ServiceState,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
    provider_conversation_ref: Option<&str>,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    initialize_structured_source_on_model(
        state,
        agent_id,
        provider_id,
        provider_conversation_ref,
        None,
    )
    .await
}

pub(crate) async fn initialize_structured_source_on_model(
    state: &ServiceState,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
    provider_conversation_ref: Option<&str>,
    model: Option<&str>,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    initialize_structured_source_on_account(
        state,
        agent_id,
        provider_id,
        provider_conversation_ref,
        model,
        AgentExecutionProfileV1::ProviderDefault,
    )
    .await
}

/// A Chat source on `execution_profile`'s account.
pub(crate) async fn initialize_structured_source_on_account(
    state: &ServiceState,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
    provider_conversation_ref: Option<&str>,
    model: Option<&str>,
    execution_profile: AgentExecutionProfileV1,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    initialize_structured_source_as(
        state,
        agent_id,
        provider_id,
        provider_conversation_ref,
        model,
        execution_profile,
        "interaction-retained",
    )
    .await
}

/// A Chat source whose binding is the interaction session `interaction`, so
/// that several agents of one fixture each have their own.
pub(crate) async fn initialize_structured_source_as(
    state: &ServiceState,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
    provider_conversation_ref: Option<&str>,
    model: Option<&str>,
    execution_profile: AgentExecutionProfileV1,
    interaction: &str,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: execution_profile.clone(),
        permission_mode: ProviderPermissionModeV1::Default,
        model: model.map(|model| dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source)
        .await
        .unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new(interaction).unwrap(),
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        execution_profile,
        provider_conversation_ref: provider_conversation_ref.map(str::to_owned),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-retained".into(),
            provider_epoch: "provider-retained".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-retained").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 10,
        updated_at_ms: 10,
    };
    state
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();
    (source, binding)
}

pub(crate) async fn admit_structured_to_native_transition(
    state: &ServiceState,
) -> (AgentIdV1, ProviderIdV1) {
    let (source, binding) = initialize_structured_source(state).await;
    let agent_id = source.agent_id.clone();
    let provider_id = source.provider_id.clone();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("transition-retained-source").unwrap(),
            idempotency_key: "transition-retained-source-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-retained",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    (agent_id, provider_id)
}

pub(crate) async fn admit_structured_credential_transition(
    state: &ServiceState,
) -> (AgentIdV1, ProviderIdV1, OperationIdV1) {
    let agent_id = AgentIdV1::new("runtime-repair-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    let accounts = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts");
    dure_private_files::create_private_folders(&accounts).unwrap();
    let profile_directory = accounts.join("codex-runtime-repair");
    dure_private_files::create_private_folders(&profile_directory).unwrap();
    let credential = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider_id.as_str().into(),
                reference_id: "runtime-repair-account".into(),
                profile_directory_name: "codex-runtime-repair".into(),
            },
        )
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Runtime repair agent".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let (source, binding) =
        initialize_structured_source_for_provider(state, agent_id, provider_id).await;
    let agent_id = source.agent_id.clone();
    let provider_id = source.provider_id.clone();
    let operation_id = OperationIdV1::new("transition-repair-required").unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "transition-repair-required-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-retained",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: credential.reference_id,
                credential_generation: Some(credential.credential_generation),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    (agent_id, provider_id, operation_id)
}

pub(crate) async fn park_structured_credential_transition(
    state: &ServiceState,
) -> (AgentIdV1, ProviderIdV1, AgentRuntimeTransitionRecordV1) {
    let (agent_id, provider_id, operation_id) = admit_structured_credential_transition(state).await;
    let admitted = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    let parked = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
                    // Not a refusal: fixture_credential_unavailable
                    "fixture_credential_unavailable",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();
    (agent_id, provider_id, parked)
}

pub(crate) async fn admit_structured_close(
    state: &ServiceState,
) -> (AgentIdV1, ProviderIdV1, OperationIdV1) {
    let (source, binding) = initialize_structured_source(state).await;
    let agent_id = source.agent_id.clone();
    let provider_id = source.provider_id.clone();
    let operation_id = OperationIdV1::new("close-retained-source").unwrap();
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "close-retained-source-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            stopped_transition: None,
            requested_at_ms: 20,
        })
        .await
        .unwrap();
    (agent_id, provider_id, operation_id)
}
