use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeReplacementAuthorityV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionRecordV1,
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, AgentTimelineStore, ProviderIdV1,
    ProviderPermissionModeV1, WorkflowSessionGenerationV1,
};

use crate::claude_structured_runtime::{
    ClaudeStructuredOpenRequestV1, ClaudeStructuredRuntimeErrorV1, ClaudeStructuredRuntimeManager,
    RecordedFailure,
};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::provider_extension::StructuredSessionSource;
use crate::provider_turn_settings::ProviderTurnSettings;
use dure_app_sqlite::SqliteDomainStore;
use hmux_client::{ManagedStopOutcome, ProviderStateEnvironment, SessionDescriptor};

/// Names the Dure Agent a Chat agent's own tool processes run for, so a
/// `dure run` started from one of its tool shells can record that Agent as
/// the new Run's parent. It is a fact the agent's tools read, not a rule the
/// agent has to follow. Each structured provider sets it the one way its
/// process tree passes environment to tool shells.
pub(crate) const AGENT_ID_ENVIRONMENT_KEY: &str = "DURE_AGENT_ID";
/// How long a reader waits on what a provider reports about its background
/// work ([`StructuredProviderRuntimeRegistry::source_work`]).
pub(crate) const BACKGROUND_WORK_READ: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(200)
} else {
    std::time::Duration::from_secs(1)
};

/// What a provider that reports its background work says it runs now
/// ([`StructuredProviderRuntimeRegistry::source_work`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProviderWork {
    /// A turn. One it began by itself runs before the conversation records
    /// it, a moment later (#2836).
    Turn,
    /// Work it started, such as a shell or a subagent, that still runs after
    /// its turn ended.
    Background,
    /// Neither.
    Idle,
}

/// A provider read that hadn't finished by its deadline. It goes on by
/// itself, so the provider may still answer a later read.
#[derive(Debug)]
pub(crate) struct Unanswered;

#[derive(Clone, Debug)]
pub(crate) struct StructuredProviderOpenRequestV1 {
    pub agent_id: AgentIdV1,
    pub execution_profile: AgentExecutionProfileV1,
    pub provider_conversation_ref: Option<String>,
    pub permission_mode: ProviderPermissionModeV1,
    pub model: Option<AgentSpawnModelSelectionV1>,
    pub effort: Option<AgentSpawnEffortSelectionV1>,
}

/// Admission and result use the same reviewed workspace record. Only adapters
/// that verify the exact provider conversation and cwd may grant this receipt.
#[derive(Clone, Debug)]
pub(crate) struct StructuredProviderWorkspaceOpenReceiptV1 {
    pub binding: AgentInteractionBindingV1,
    pub workspace: dure_app::WorkspaceRecordV1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StructuredProviderRuntimeErrorKindV1 {
    RequestInvalid,
    RuntimeUnavailable,
    CredentialUnavailable,
    CredentialStale,
    SourceBusy,
    RuntimeConflict,
    LaunchFailed,
    /// Durable provider state is quiescent until an explicit mutation advances it.
    ExplicitRecoveryRequired,
    StopFailed,
}

impl StructuredProviderRuntimeErrorKindV1 {
    /// The login the provider would run on can't be used: it is signed out,
    /// gone, or not the one the binding names any more.
    pub(crate) fn is_login_failure(self) -> bool {
        matches!(self, Self::CredentialUnavailable | Self::CredentialStale)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StructuredProviderTargetQuiescenceV1 {
    /// The adapter cannot prove whether a target effect escaped. The
    /// coordinator may retry recovery, but must not advertise RepairRequired
    /// or zero-effect close from this observation.
    Unknown,
    /// The failed attempt performed no target mutation. Any replacement
    /// authority already owned by the transition remains authoritative.
    NoTarget,
    /// The adapter durably cleaned this exact published binding. It is dormant
    /// lineage for one explicit replacement, not a live process handle.
    ExactFailedBinding(Box<AgentInteractionBindingV1>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StructuredProviderRuntimeErrorV1 {
    pub kind: StructuredProviderRuntimeErrorKindV1,
    pub code: String,
    pub target_quiescence: StructuredProviderTargetQuiescenceV1,
    pub target_workspace: Option<Box<dure_app::WorkspaceRecordV1>>,
    /// Evidence behind `code`, carried from the provider runtime so a failed
    /// spawn can say why rather than only which code. Never matched on.
    pub detail: Option<String>,
    /// The failure left the source as it was whatever its kind: a stop whose
    /// idle check could not run touched nothing. Its kind and code still say
    /// why, so a stop that failed to launch isn't reported as busy (#2662).
    pub source_retained: bool,
    /// The login the failure is about when it isn't the Agent's own: a
    /// switch's check of the login it goes to (#2662). The codes are the
    /// same either way, so only this tells the clients which to name.
    pub login: Option<dure_app::AgentRuntimeRetainedLoginV1>,
    /// The exact runtime left after trying to start a replacement for a
    /// missing provider. An uncertain attach or a refused stop has none.
    pub failed_relaunch: Option<Box<dure_app::AgentProviderRuntimeFenceV1>>,
}

impl StructuredProviderRuntimeErrorV1 {
    pub(crate) fn new(kind: StructuredProviderRuntimeErrorKindV1, code: impl Into<String>) -> Self {
        Self {
            kind,
            code: code.into(),
            target_quiescence: StructuredProviderTargetQuiescenceV1::Unknown,
            target_workspace: None,
            detail: None,
            source_retained: false,
            login: None,
            failed_relaunch: None,
        }
    }

    pub(crate) fn at_workspace(mut self, workspace: &dure_app::WorkspaceRecordV1) -> Self {
        if matches!(
            &self.target_quiescence,
            StructuredProviderTargetQuiescenceV1::ExactFailedBinding(_)
        ) {
            self.target_workspace = Some(Box::new(workspace.clone()));
        }
        self
    }

    pub(crate) fn after_relaunch(mut self, binding: &AgentInteractionBindingV1) -> Self {
        if self.kind == StructuredProviderRuntimeErrorKindV1::LaunchFailed {
            self.failed_relaunch = Some(Box::new(binding.runtime.clone()));
        }
        self
    }

    pub(crate) fn with_detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }

    pub(crate) fn without_target(mut self) -> Self {
        self.target_quiescence = StructuredProviderTargetQuiescenceV1::NoTarget;
        self
    }

    pub(crate) fn with_failed_binding(mut self, binding: AgentInteractionBindingV1) -> Self {
        self.target_quiescence =
            StructuredProviderTargetQuiescenceV1::ExactFailedBinding(Box::new(binding));
        self
    }

    pub(crate) fn with_target_quiescence(
        mut self,
        target_quiescence: StructuredProviderTargetQuiescenceV1,
    ) -> Self {
        self.target_quiescence = target_quiescence;
        self
    }

    /// See [`Self::source_retained`].
    pub(crate) fn retaining_source(mut self) -> Self {
        self.source_retained = true;
        self
    }

    /// A failure of the login an account switch goes to, found before
    /// anything stopped (#2662).
    pub(crate) fn of_target_login(mut self) -> Self {
        self.login = Some(dure_app::AgentRuntimeRetainedLoginV1::Target);
        self
    }

    pub(crate) fn retains_source(&self) -> bool {
        self.source_retained
            || matches!(
                self.kind,
                StructuredProviderRuntimeErrorKindV1::RequestInvalid
                    | StructuredProviderRuntimeErrorKindV1::CredentialStale
                    | StructuredProviderRuntimeErrorKindV1::SourceBusy
                    | StructuredProviderRuntimeErrorKindV1::RuntimeConflict
            )
    }
}

pub(crate) type StructuredProviderRuntimeFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, StructuredProviderRuntimeErrorV1>> + Send + 'a>>;

/// Identifies the Host on the exact generation that the adapter stopped.
/// An absent generation has no Host to attest to the stop.
#[derive(Debug)]
pub(crate) struct StructuredStop {
    pub outcome: ManagedStopOutcome,
    pub host_build_version: Option<String>,
}

impl StructuredStop {
    pub(crate) fn new(outcome: ManagedStopOutcome, session: Option<&SessionDescriptor>) -> Self {
        Self {
            outcome,
            host_build_version: session.map(|session| session.host_build_version.clone()),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            outcome: ManagedStopOutcome::Stopped,
            host_build_version: Some("fixture-host".into()),
        }
    }
}

/// What is known of the process behind a structured binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceDriver {
    Running,
    /// Proven gone: only a relaunch would run the conversation again.
    Ended,
    /// Neither is proven, as while a launch or a stop is unfinished, or for
    /// a run in the provider's cloud.
    Unknown,
}

pub(crate) type StructuredStopFuture<'a> = StructuredProviderRuntimeFuture<'a, StructuredStop>;

pub(crate) fn transition_owns_structured_source(
    transition: &AgentRuntimeTransitionRecordV1,
    binding: &AgentInteractionBindingV1,
) -> bool {
    matches!(
        &transition.intent.source_authority,
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source }
            if source == binding
    )
}

/// Resolves the provider conversation for one replacement effect. Fresh is
/// exact absence at admission, but a failed target may already have allocated
/// the identity that every later repair must resume.
pub(crate) fn replacement_provider_conversation_ref(
    planned: Option<&str>,
    failed_target: Option<&AgentInteractionBindingV1>,
) -> Option<String> {
    planned
        .map(str::to_owned)
        .or_else(|| failed_target.and_then(|binding| binding.provider_conversation_ref.clone()))
}

/// Validates the one post-launch binding change permitted by a Fresh target:
/// the provider may publish its newly allocated identity and advance the
/// binding revision exactly once. Resume targets remain exact.
pub(crate) fn replacement_target_conversation_matches(
    planned: Option<&str>,
    candidate: Option<&str>,
    published_binding_revision: i64,
    candidate_binding_revision: i64,
) -> bool {
    match (planned, candidate) {
        (Some(expected), Some(actual)) => {
            expected == actual && candidate_binding_revision == published_binding_revision
        }
        (Some(_), None) => false,
        (None, None) => candidate_binding_revision == published_binding_revision,
        (None, Some(_)) => published_binding_revision
            .checked_add(1)
            .is_some_and(|revision| candidate_binding_revision == revision),
    }
}

/// Provider-private process ownership behind the provider-neutral spawn,
/// inspect, and runtime-transition journals.
pub(crate) trait StructuredProviderRuntime: Send + Sync {
    /// Refuses a login that the provider itself says a new conversation
    /// can't use, without starting one. A provider that can't be asked, or
    /// doesn't answer `within` the time given, refuses nothing: the launch
    /// checks again. Only a positive answer returns true.
    fn confirm_login<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _within: std::time::Duration,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async { Ok(false) })
    }

    /// Only the runtime that can verify the login and list its models
    /// on the same connection returns a catalog.
    fn login_catalog<'a>(
        &'a self,
        _provider: &'a ProviderIdV1,
        _profile: &'a AgentExecutionProfileV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<Vec<serde_json::Value>>> {
        Box::pin(async { Ok(None) })
    }

    fn cloud_preflight(&self) -> StructuredProviderRuntimeFuture<'_, ()> {
        Box::pin(async {
            Err(StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                "cloud_runtime_unsupported",
            ))
        })
    }

    /// Marks the backend as ending: from then on a provider whose
    /// connection ends is left to the next backend rather than stopped
    /// (#2467).
    fn begin_ending(&self) {}

    /// The conversations whose provider still runs where an earlier build of
    /// the backend started it, with that build's code, and that this build
    /// can move to its own (#2553). `None` once no place an earlier build
    /// started is left, as for a runtime that has none: only Claude's does.
    fn conversations_on_older_hosts(
        &self,
    ) -> StructuredProviderRuntimeFuture<'_, Option<Vec<AgentInteractionBindingV1>>> {
        Box::pin(async { Ok(None) })
    }

    /// Marks `binding`'s provider as moving to this build, or no longer: its
    /// end then writes no row that the session ended (#2553).
    fn mark_moving(&self, _binding: &AgentInteractionBindingV1, _moving: bool) {}

    /// Lets go of this runtime's providers before the backend ends, leaving
    /// them running for the next backend, until `deadline` (#2467). Those it
    /// doesn't let go of end with the process, as before.
    fn detach_for_shutdown(
        &self,
        _deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }

    /// Authoritative availability for new Chat sessions. Exact lifecycle
    /// operations remain available when this refuses a new session.
    fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        Ok(())
    }

    /// The version of the provider program this Chat runtime runs, when the
    /// backend pins it apart from the installed CLI that answers
    /// `provider_catalog.read`. `None` when it runs that CLI or cannot say.
    fn runtime_version(&self) -> Option<&str> {
        None
    }

    fn workspace_move_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        Err(StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::RequestInvalid,
            "agent_project_move_structured_unsupported",
        )
        .without_target())
    }

    fn open_workspace_replacement<'a>(
        &'a self,
        _request: StructuredProviderOpenRequestV1,
        _workspace: dure_app::WorkspaceRecordV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _environment: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, StructuredProviderWorkspaceOpenReceiptV1> {
        Box::pin(async {
            Err(StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::RequestInvalid,
                "agent_project_move_structured_unsupported",
            )
            .without_target())
        })
    }

    /// Quiesce only the exact rejected destination named by the journal.
    fn quiesce_workspace_target<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async {
            Err(StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                "agent_project_move_structured_cleanup_unavailable",
            ))
        })
    }

    fn open(
        &self,
        request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>;

    /// Reconnects the detached control plane to an already selected logical
    /// conversation. An adapter may advance a provider runtime generation only
    /// after proving the selected generation is dead; pane state never enters
    /// this lifecycle path.
    fn attach_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>;

    /// `attach_existing` for an explicit Resume, which also starts a runtime
    /// automatic recovery leaves alone because its last start failed.
    fn resume_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        self.attach_existing(selection, binding)
    }

    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>;

    fn stop_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()>;

    /// What the provider's host reports this live source doing, so an
    /// idle-only transition refuses before admission with the reason a
    /// Terminal source gives. `None` when the host cannot say; the idle-only
    /// stop still refuses a busy source after admission.
    fn source_activity<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentActivityEvidence>> {
        Box::pin(async { Ok(None) })
    }

    /// What the provider can confirm of the original driver, even across a
    /// backend restart. Never start or reattach a driver here.
    fn source_driver<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, SourceDriver> {
        Box::pin(async { Ok(SourceDriver::Unknown) })
    }

    /// Whether `binding`'s exact live runtime, attached by this backend,
    /// takes a pick of its model and effort without a restart (#2718), from
    /// its next turn at the latest. `false` when it can't say: a pick
    /// replaces it.
    fn takes_turn_settings<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async { Ok(false) })
    }

    /// Has `binding`'s exact live runtime run `settings`' model and effort
    /// from its next turn at the latest, after their selection is committed
    /// in place. `false` when that runtime no longer runs here: its next launch
    /// reads the committed selection.
    fn take_turn_settings<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _settings: &'a ProviderTurnSettings,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async { Ok(false) })
    }

    /// Whether this runtime starts the target of a move from another
    /// provider's Chat, as a new conversation of its own (#2857). A move to
    /// this provider admits only then.
    fn starts_moved_conversations(&self) -> bool {
        false
    }

    /// Whether [`Self::source_activity`] says if work the provider started
    /// still runs after its turn ended. A reader that wants only that fact
    /// asks no provider that never gives it.
    fn reports_background_work(&self) -> bool {
        false
    }

    /// The exact Hmux generation of the active slot. Never consult a
    /// launch record when deciding which process can receive a value.
    fn live_generation<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<
        'a,
        Option<crate::workflow_launch::started_hosts::Generation>,
    > {
        Box::pin(async { Ok(None) })
    }

    /// The binding of the live Chat runtime of this adapter that runs in this
    /// exact Hmux Session generation. A provider there, and every tool it
    /// starts, carries that Session's `HMUX_*` identity, yet no Agent binds
    /// it as a terminal Session. Orchestration uses this answer to name the
    /// Chat runtime instead of a missing binding, and a Session listing to
    /// name its Agent and state. `None` when the adapter cannot say.
    fn hosted_binding<'a>(
        &'a self,
        _session: &'a WorkflowSessionGenerationV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentInteractionBindingV1>> {
        Box::pin(async { Ok(None) })
    }

    /// The Session ID this adapter's durable launch record gives the relay
    /// of `binding`'s exact runtime, whether or not this backend has
    /// attached that runtime. Its provider runs there all the same before
    /// recovery reaches it after a restart, and while that runtime launches
    /// or stops, when no live answer can say (`hosted_binding`). `None` when
    /// the adapter records none.
    fn recorded_relay_session(&self, _binding: &AgentInteractionBindingV1) -> Option<String> {
        None
    }

    /// Retires the exact failed structured target moved into a corrected
    /// successor before that successor starts a non-structured target.
    fn retire_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1>;

    /// Retire this exact binding. Only a confirmed stop can attest to the
    /// conversation's state at close. An absent runtime has already exited.
    fn stop_current<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a>;

    /// Stops what a failed start may have left running for `binding`, which
    /// no record names as its agent's runtime. Having started nothing is as
    /// good as stopped.
    fn stop_unrecorded<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move { self.stop_current(binding).await.map(drop) })
    }
}

/// Bindings read per page, and in all, for Sessions no live Chat runtime
/// answers (`StructuredProviderRuntimeRegistry::hosted_bindings`).
const RECORDED_BINDING_PAGE: usize = 256;
const MAX_RECORDED_BINDINGS: usize = 4096;

/// Sessions asked about by provider and Session ID, with the indices of the
/// answer that asked for each.
type RecordedRelayQuery = BTreeMap<(ProviderIdV1, String), Vec<usize>>;

#[derive(Default)]
pub(crate) struct StructuredProviderRuntimeRegistry {
    runtimes: BTreeMap<ProviderIdV1, Arc<dyn StructuredProviderRuntime>>,
}

impl StructuredProviderRuntimeRegistry {
    /// Marks the backend as ending for every runtime.
    pub(crate) fn begin_ending(&self) {
        for runtime in self.runtimes.values() {
            runtime.begin_ending();
        }
    }

    /// Lets go of every runtime's providers before the backend ends, all at
    /// once, until `deadline`.
    pub(crate) async fn detach_for_shutdown(&self, deadline: tokio::time::Instant) {
        futures_util::future::join_all(
            self.runtimes
                .values()
                .map(|runtime| runtime.detach_for_shutdown(deadline)),
        )
        .await;
    }

    /// The conversations of every runtime whose provider an earlier build's
    /// host still runs (#2553). A runtime that can't say lists none, and the
    /// next scan asks it again. `None` once no runtime has such a host left.
    pub(crate) async fn conversations_on_older_hosts(
        &self,
    ) -> Option<Vec<AgentInteractionBindingV1>> {
        let mut found: Option<Vec<AgentInteractionBindingV1>> = None;
        for runtime in self.runtimes.values() {
            match runtime.conversations_on_older_hosts().await {
                Ok(None) => {}
                Ok(Some(conversations)) => found.get_or_insert_default().extend(conversations),
                Err(_) => {
                    found.get_or_insert_default();
                }
            }
        }
        found
    }

    pub(crate) fn register(
        &mut self,
        provider_id: ProviderIdV1,
        runtime: Arc<dyn StructuredProviderRuntime>,
    ) -> Result<(), &'static str> {
        if self.runtimes.contains_key(&provider_id) {
            return Err("structured provider runtime is already registered");
        }
        self.runtimes.insert(provider_id, runtime);
        Ok(())
    }

    pub(crate) fn resolve(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Option<Arc<dyn StructuredProviderRuntime>> {
        self.runtimes.get(provider_id).map(Arc::clone)
    }

    pub(crate) fn new_session_availability(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<(), StructuredProviderRuntimeErrorV1> {
        self.runtimes
            .get(provider_id)
            .ok_or_else(|| {
                StructuredProviderRuntimeErrorV1::new(
                    StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                    "agent_runtime_structured_profile_unavailable",
                )
            })?
            .new_session_availability()
    }

    /// What the provider of `binding`'s exact live runtime reports doing:
    /// the one reading an idle-only transition refuses on and a Session
    /// listing shows. `None` when no runtime of its provider is registered
    /// here, or it can't say now.
    pub(crate) async fn source_activity(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<AgentActivityEvidence> {
        self.resolve(&binding.provider_id)?
            .source_activity(binding)
            .await
            .ok()
            .flatten()
    }

    /// What the provider of `binding`'s exact live runtime runs now, as that
    /// provider reports it: a turn, work it started that still runs after its
    /// turn ended, or neither. `None` when its provider doesn't report its
    /// background work or can't say, and [`Unanswered`] when it hasn't
    /// answered by `deadline`. The read goes on past the deadline rather
    /// than being cut short, so a host it was asking keeps its bookkeeping
    /// whole.
    pub(crate) async fn source_work(
        self: &Arc<Self>,
        binding: &AgentInteractionBindingV1,
        deadline: tokio::time::Instant,
    ) -> Result<Option<ProviderWork>, Unanswered> {
        if !self
            .resolve(&binding.provider_id)
            .is_some_and(|runtime| runtime.reports_background_work())
        {
            return Ok(None);
        }
        let (runtimes, binding) = (Arc::clone(self), binding.clone());
        let read = tokio::spawn(async move { runtimes.source_activity(&binding).await });
        match tokio::time::timeout_at(deadline, read).await {
            Ok(read) => Ok(read.ok().flatten().and_then(|activity| {
                let background = activity.background_work?;
                Some(if activity.working {
                    ProviderWork::Turn
                } else if background {
                    ProviderWork::Background
                } else {
                    ProviderWork::Idle
                })
            })),
            Err(_) => Err(Unanswered),
        }
    }

    /// The pinned program version of this provider's Chat runtime.
    pub(crate) fn runtime_version(&self, provider_id: &ProviderIdV1) -> Option<String> {
        self.runtimes
            .get(provider_id)?
            .runtime_version()
            .map(str::to_owned)
    }

    /// The binding of the Chat runtime that runs in each of these live Hmux
    /// Session generations, where one does. A runtime this backend runs
    /// answers for its exact generation. Any other Session is a Chat
    /// runtime's when the current binding of one of its provider's Agents
    /// records it as its runtime's relay (`recorded_relay_session`): that
    /// provider runs there before recovery reaches it after a restart, and
    /// while it launches or stops. A relay's Session ID names its runtime, so
    /// the record names one Session. When any Session of such a provider is
    /// left unanswered, as a terminal Agent's always is, one pass reads the
    /// launch records of that provider's current bindings, at most
    /// `MAX_RECORDED_BINDINGS` of them.
    pub(crate) async fn hosted_bindings(
        &self,
        store: &SqliteDomainStore,
        sessions: &[WorkflowSessionGenerationV1],
    ) -> Vec<Option<AgentInteractionBindingV1>> {
        let mut hosted = Vec::with_capacity(sessions.len());
        for session in sessions {
            hosted.push(self.live_binding(session).await);
        }
        let mut unanswered = RecordedRelayQuery::new();
        for (index, session) in sessions.iter().enumerate() {
            if hosted[index].is_none() && self.runtimes.contains_key(&session.provider_id) {
                unanswered
                    .entry((session.provider_id.clone(), session.session_id.clone()))
                    .or_default()
                    .push(index);
            }
        }
        for (binding, indices) in self.recorded_relays(store, unanswered).await {
            for index in indices {
                hosted[index] = Some(binding.clone());
            }
        }
        hosted
    }

    /// The Session the launch record of `binding`'s exact runtime gives its
    /// relay. Codex removes that record when the runtime stops, and this is
    /// then the Session ID the runtime started with: the wrong one if its relay
    /// was created again under another ID.
    pub(crate) fn recorded_relay(&self, binding: &AgentInteractionBindingV1) -> Option<String> {
        self.runtimes
            .get(&binding.provider_id)?
            .recorded_relay_session(binding)
    }

    /// The current bindings whose launch record names one of these Sessions
    /// as its runtime's relay, each with the indices that asked for it.
    async fn recorded_relays(
        &self,
        store: &SqliteDomainStore,
        mut sessions: RecordedRelayQuery,
    ) -> Vec<(AgentInteractionBindingV1, Vec<usize>)> {
        let providers: BTreeSet<ProviderIdV1> = sessions
            .keys()
            .map(|(provider_id, _)| provider_id.clone())
            .collect();
        let mut found = Vec::new();
        let mut after = None;
        let mut read = 0;
        while !sessions.is_empty() && read < MAX_RECORDED_BINDINGS {
            let Ok(page) = store
                .agent_interactions(after.as_ref(), RECORDED_BINDING_PAGE)
                .await
            else {
                break;
            };
            read += page.len();
            for binding in page
                .iter()
                .filter(|binding| providers.contains(&binding.provider_id))
            {
                let recorded = self.runtimes[&binding.provider_id]
                    .recorded_relay_session(binding)
                    .and_then(|session_id| {
                        sessions.remove(&(binding.provider_id.clone(), session_id))
                    });
                if let Some(indices) = recorded {
                    found.push((binding.clone(), indices));
                }
            }
            if page.len() < RECORDED_BINDING_PAGE {
                break;
            }
            after = page
                .last()
                .map(|binding| binding.interaction_session_id.clone());
        }
        found
    }

    /// [`Self::hosted_bindings`] of one Session.
    pub(crate) async fn hosted_binding(
        &self,
        store: &SqliteDomainStore,
        session: &WorkflowSessionGenerationV1,
    ) -> Option<AgentInteractionBindingV1> {
        self.hosted_bindings(store, std::slice::from_ref(session))
            .await
            .pop()
            .flatten()
    }

    /// The binding of the live Chat runtime of this Session's provider that
    /// runs in its exact generation, when one does.
    async fn live_binding(
        &self,
        session: &WorkflowSessionGenerationV1,
    ) -> Option<AgentInteractionBindingV1> {
        let runtime = self.runtimes.get(&session.provider_id)?;
        runtime.hosted_binding(session).await.ok().flatten()
    }
}

impl StructuredSessionSource for StructuredProviderRuntimeRegistry {
    fn supports_new_sessions(&self, provider_id: &ProviderIdV1) -> bool {
        self.new_session_availability(provider_id).is_ok()
    }
}

/// Whether a Chat runtime's Hmux Session is this exact generation.
pub(crate) fn runs_session_generation(
    descriptor: &SessionDescriptor,
    session: &WorkflowSessionGenerationV1,
) -> bool {
    descriptor.session_id == session.session_id
        && descriptor.workspace_id == session.workspace_id
        && descriptor.provider_id == session.provider_id.as_str()
        && descriptor.runner_principal == session.runner_principal
        && descriptor.runner_instance == session.runner_instance
        && descriptor.channel_epoch == session.channel_epoch
        && descriptor.host_instance_id == session.host_instance_id
        && descriptor.terminal_epoch == session.terminal_epoch
}

/// Retire the one replacement fence carried by a failed transition before a
/// corrected non-structured successor takes authority. Native replacement
/// fences are returned unchanged because only their owning runtime adapter may
/// retire them.
pub(crate) async fn retire_transition_replacement_source(
    registry: &StructuredProviderRuntimeRegistry,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<Option<AgentRuntimeReplacementAuthorityV1>, StructuredProviderRuntimeErrorV1> {
    let Some(authority) = transition.replacement_authority.as_ref() else {
        return Ok(None);
    };
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &authority.0 else {
        return Ok(Some(authority.clone()));
    };
    let runtime = registry.resolve(&binding.provider_id).ok_or_else(|| {
        StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
            "agent_runtime_structured_profile_unavailable",
        )
    })?;
    runtime
        .retire_replacement_source(transition)
        .await
        .map(Some)
}

impl StructuredProviderRuntime for ClaudeStructuredRuntimeManager<SqliteDomainStore> {
    fn cloud_preflight(&self) -> StructuredProviderRuntimeFuture<'_, ()> {
        Box::pin(crate::claude_structured_runtime::cloud::preflight())
    }

    fn runtime_version(&self) -> Option<&str> {
        self.claude_code_version()
    }

    fn conversations_on_older_hosts(
        &self,
    ) -> StructuredProviderRuntimeFuture<'_, Option<Vec<AgentInteractionBindingV1>>> {
        Box::pin(async {
            ClaudeStructuredRuntimeManager::conversations_on_older_hosts(self)
                .await
                .map_err(claude_error)
        })
    }

    fn mark_moving(&self, binding: &AgentInteractionBindingV1, moving: bool) {
        ClaudeStructuredRuntimeManager::mark_moving(self, binding, moving);
    }

    /// The SDK host counts each Query's background tasks.
    fn reports_background_work(&self) -> bool {
        true
    }

    fn workspace_move_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        self.new_session_availability()
    }

    fn open_workspace_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        workspace: dure_app::WorkspaceRecordV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        environment: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, StructuredProviderWorkspaceOpenReceiptV1> {
        Box::pin(async move {
            self.require_local(&request.agent_id).await?;
            let receipt = ClaudeStructuredRuntimeManager::open_workspace_replacement(
                self,
                claude_request(request),
                &workspace,
                transition,
                environment,
            )
            .await
            .map_err(|failure| {
                claude_error(failure.error)
                    .with_detail(failure.detail)
                    .with_target_quiescence(failure.target_quiescence)
                    .at_workspace(&workspace)
            })?;
            Ok(StructuredProviderWorkspaceOpenReceiptV1 {
                binding: receipt.binding,
                workspace,
            })
        })
    }

    fn quiesce_workspace_target<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move {
            ClaudeStructuredRuntimeManager::quiesce_workspace_target(self, transition)
                .await
                .map_err(claude_error)
        })
    }

    fn open(
        &self,
        request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async move {
            if let Some(run) = self.cloud_run(&request.agent_id).await? {
                return self.open_cloud(claude_request(request), run).await;
            }
            ClaudeStructuredRuntimeManager::open_with_detail(self, claude_request(request))
                .await
                .map(|receipt| receipt.binding)
                .map_err(|failure| claude_error(failure.error).with_detail(failure.detail))
        })
    }

    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            self.require_local(&request.agent_id).await?;
            ClaudeStructuredRuntimeManager::open_replacement(
                self,
                claude_request(request),
                transition,
                provider_state_environment,
            )
            .await
            .map(|receipt| receipt.binding)
            .map_err(|failure| {
                claude_error(failure.error)
                    .with_detail(failure.detail)
                    .with_target_quiescence(failure.target_quiescence)
            })
        })
    }

    fn attach_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(reattach_claude(
            self,
            selection,
            binding,
            RecordedFailure::Park,
        ))
    }

    fn resume_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(reattach_claude(
            self,
            selection,
            binding,
            RecordedFailure::Relaunch,
        ))
    }

    fn stop_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move {
            ClaudeStructuredRuntimeManager::stop_replacement_source(self, transition)
                .await
                .map_err(claude_error)
        })
    }

    fn source_driver<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, SourceDriver> {
        Box::pin(async move {
            if self.cloud_run(&binding.agent_id).await?.is_some() {
                return Ok(SourceDriver::Unknown);
            }
            ClaudeStructuredRuntimeManager::source_driver(self, binding)
                .await
                .map_err(claude_error)
        })
    }

    fn source_activity<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentActivityEvidence>> {
        Box::pin(async move {
            ClaudeStructuredRuntimeManager::source_activity(self, binding)
                .await
                .map_err(claude_error)
        })
    }

    fn takes_turn_settings<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async move {
            ClaudeStructuredRuntimeManager::takes_turn_settings(self, binding)
                .await
                .map_err(claude_error)
        })
    }

    fn take_turn_settings<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        settings: &'a ProviderTurnSettings,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async move {
            ClaudeStructuredRuntimeManager::take_turn_settings(
                self,
                binding,
                &settings.model,
                &settings.effort,
            )
            .await
            .map_err(claude_error)
        })
    }

    fn live_generation<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<
        'a,
        Option<crate::workflow_launch::started_hosts::Generation>,
    > {
        Box::pin(
            async move { Ok(ClaudeStructuredRuntimeManager::live_generation(self, binding).await) },
        )
    }

    fn hosted_binding<'a>(
        &'a self,
        session: &'a WorkflowSessionGenerationV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentInteractionBindingV1>> {
        Box::pin(
            async move { Ok(ClaudeStructuredRuntimeManager::hosted_binding(self, session).await) },
        )
    }

    fn recorded_relay_session(&self, binding: &AgentInteractionBindingV1) -> Option<String> {
        ClaudeStructuredRuntimeManager::recorded_relay_session(self, binding)
    }

    fn retire_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(async move {
            ClaudeStructuredRuntimeManager::retire_replacement_source(self, transition)
                .await
                .map_err(claude_error)
        })
    }

    fn stop_current<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredStopFuture<'a> {
        Box::pin(async move {
            if self.cloud_run(&binding.agent_id).await?.is_some() {
                return self.stop_cloud(binding).await;
            }
            ClaudeStructuredRuntimeManager::stop_terminal(self, binding)
                .await
                .map_err(claude_error)
        })
    }

    fn stop_unrecorded<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move {
            if self.cloud_run(&binding.agent_id).await?.is_some() {
                return self.stop_cloud(binding).await.map(drop);
            }
            ClaudeStructuredRuntimeManager::stop_unrecorded(self, binding)
                .await
                .map_err(claude_error)
        })
    }
}

async fn reattach_claude(
    manager: &ClaudeStructuredRuntimeManager<SqliteDomainStore>,
    selection: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
    recorded_failure: RecordedFailure,
) -> Result<AgentInteractionBindingV1, StructuredProviderRuntimeErrorV1> {
    if let Some(run) = manager.cloud_run(&selection.agent_id).await? {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: binding.clone(),
        }
        .validate_for_selection(selection)
        .map_err(|_| claude_error(ClaudeStructuredRuntimeErrorV1::RuntimeConflict))?;
        return manager.attach_cloud(binding.clone(), run).await;
    }
    if recorded_failure == RecordedFailure::Relaunch {
        manager
            .resume_existing_with_detail(selection, binding)
            .await
    } else {
        manager
            .attach_existing_with_detail(selection, binding)
            .await
    }
    .map_err(|failure| claude_error(failure.error).with_detail(failure.detail))
}

fn claude_request(request: StructuredProviderOpenRequestV1) -> ClaudeStructuredOpenRequestV1 {
    ClaudeStructuredOpenRequestV1 {
        agent_id: request.agent_id,
        execution_profile: request.execution_profile,
        provider_conversation_ref: request.provider_conversation_ref,
        permission_mode: request.permission_mode,
        model: request.model,
        effort: request.effort,
    }
}

pub(crate) fn claude_error(
    error: ClaudeStructuredRuntimeErrorV1,
) -> StructuredProviderRuntimeErrorV1 {
    use ClaudeStructuredRuntimeErrorV1 as Claude;
    use StructuredProviderRuntimeErrorKindV1 as Kind;

    let kind = match &error {
        Claude::RequestInvalid | Claude::WorkspaceUnavailable => Kind::RequestInvalid,
        Claude::CredentialUnavailable => Kind::CredentialUnavailable,
        Claude::CredentialStale => Kind::CredentialStale,
        Claude::SourceBusy => Kind::SourceBusy,
        Claude::RuntimeConflict => Kind::RuntimeConflict,
        Claude::StopFailed => Kind::StopFailed,
        Claude::RuntimeLaunchRequired
        | Claude::HostAttachFailed
        | Claude::RuntimeNoRoom
        | Claude::RuntimeChanged
        | Claude::RelayReadinessFailed
        | Claude::HostAttachRecoveryRequired
        | Claude::RelayReadinessRecoveryRequired
        | Claude::StartsFailed
        | Claude::ManagedCreateRecoveryRequired => Kind::ExplicitRecoveryRequired,
        Claude::RuntimeUnavailable
        | Claude::RelayLaunchFailed
        | Claude::ManagedCreateRecoveryPending
        | Claude::HostAttachUncertain
        | Claude::JournalFailed => Kind::LaunchFailed,
    };
    StructuredProviderRuntimeErrorV1::new(kind, error.code())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct LifecycleOnlyRuntime(Option<&'static str>);

    impl StructuredProviderRuntime for LifecycleOnlyRuntime {
        fn runtime_version(&self) -> Option<&str> {
            self.0
        }

        fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
            Err(unavailable())
        }

        fn open(
            &self,
            _request: StructuredProviderOpenRequestV1,
        ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
            Box::pin(async { Err(unavailable()) })
        }

        fn attach_existing<'a>(
            &'a self,
            _selection: &'a AgentRuntimeSelectionV1,
            _binding: &'a AgentInteractionBindingV1,
        ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
            Box::pin(async { Err(unavailable()) })
        }

        fn open_replacement<'a>(
            &'a self,
            _request: StructuredProviderOpenRequestV1,
            _transition: &'a AgentRuntimeTransitionRecordV1,
            _provider_state_environment: ProviderStateEnvironment,
        ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
            Box::pin(async { Err(unavailable()) })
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
            Box::pin(async { Err(unavailable()) })
        }

        fn stop_current<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
        ) -> StructuredStopFuture<'a> {
            Box::pin(async { Ok(StructuredStop::fixture()) })
        }
    }

    fn unavailable() -> StructuredProviderRuntimeErrorV1 {
        StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
            "structured_runtime_unavailable",
        )
    }

    #[test]
    fn a_failed_fresh_target_turns_its_allocated_identity_into_exact_resume() {
        let binding = AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: dure_app::AgentInteractionSessionIdV1::new(
                "interaction-fresh-failed",
            )
            .unwrap(),
            agent_id: AgentIdV1::new("agent-fresh-failed").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("allocated-conversation".into()),
            runtime: dure_app::AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-fresh-failed".into(),
                provider_epoch: "provider-fresh-failed".into(),
            },
            timeline_epoch: dure_app::AgentTimelineEpochV1::new("timeline-fresh-failed").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };

        assert_eq!(
            replacement_provider_conversation_ref(None, Some(&binding)).as_deref(),
            Some("allocated-conversation")
        );
        assert_eq!(
            replacement_provider_conversation_ref(Some("planned-resume"), Some(&binding))
                .as_deref(),
            Some("planned-resume")
        );
        assert_eq!(replacement_provider_conversation_ref(None, None), None);
        assert!(replacement_target_conversation_matches(None, None, 2, 2));
        assert!(replacement_target_conversation_matches(
            None,
            Some("allocated-conversation"),
            2,
            3,
        ));
        assert!(!replacement_target_conversation_matches(
            None,
            Some("allocated-conversation"),
            2,
            4,
        ));
        assert!(replacement_target_conversation_matches(
            Some("planned-resume"),
            Some("planned-resume"),
            2,
            2,
        ));
    }

    #[test]
    fn lifecycle_only_runtime_remains_resolvable_without_advertising_chat() {
        let provider = ProviderIdV1::new("codex").unwrap();
        let mut registry = StructuredProviderRuntimeRegistry::default();
        registry
            .register(provider.clone(), Arc::new(LifecycleOnlyRuntime(None)))
            .unwrap();

        assert!(registry.resolve(&provider).is_some());
        assert!(!registry.supports_new_sessions(&provider));
        assert_eq!(registry.runtime_version(&provider), None);
    }

    #[test]
    fn a_runtime_names_the_program_version_it_pins() {
        let pinned = ProviderIdV1::new("claude").unwrap();
        let mut registry = StructuredProviderRuntimeRegistry::default();
        registry
            .register(
                pinned.clone(),
                Arc::new(LifecycleOnlyRuntime(Some("2.1.337"))),
            )
            .unwrap();

        assert_eq!(
            registry.runtime_version(&pinned).as_deref(),
            Some("2.1.337")
        );
        assert_eq!(
            registry.runtime_version(&ProviderIdV1::new("codex").unwrap()),
            None
        );
    }

    #[test]
    fn explicit_claude_launch_recovery_parks_provider_neutral_recovery() {
        for (source, code) in [
            (
                ClaudeStructuredRuntimeErrorV1::RuntimeLaunchRequired,
                "claude_conversation_runtime_unavailable",
            ),
            (
                ClaudeStructuredRuntimeErrorV1::HostAttachRecoveryRequired,
                "claude_conversation_host_attach_failed",
            ),
            (
                ClaudeStructuredRuntimeErrorV1::RuntimeNoRoom,
                "claude_conversation_runtime_no_room",
            ),
            (
                ClaudeStructuredRuntimeErrorV1::RuntimeChanged,
                "claude_conversation_runtime_changed",
            ),
            (
                ClaudeStructuredRuntimeErrorV1::RelayReadinessRecoveryRequired,
                "claude_conversation_relay_readiness_failed",
            ),
            (
                ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired,
                "claude_conversation_managed_create_recovery_required",
            ),
        ] {
            let error = claude_error(source);
            assert_eq!(
                error.kind,
                StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired
            );
            assert_eq!(error.code, code);
        }

        let pending = claude_error(ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryPending);
        assert_eq!(
            pending.kind,
            StructuredProviderRuntimeErrorKindV1::LaunchFailed
        );
        assert_eq!(
            pending.code,
            "claude_conversation_managed_create_recovery_pending"
        );
        assert_eq!(
            pending.target_quiescence,
            StructuredProviderTargetQuiescenceV1::Unknown
        );
    }

    #[test]
    fn stop_failures_retain_source_only_when_no_destructive_effect_occurred() {
        use StructuredProviderRuntimeErrorKindV1 as Kind;

        for kind in [
            Kind::RequestInvalid,
            Kind::CredentialStale,
            Kind::SourceBusy,
            Kind::RuntimeConflict,
        ] {
            assert!(StructuredProviderRuntimeErrorV1::new(kind, "refused").retains_source());
        }
        for kind in [
            Kind::RuntimeUnavailable,
            Kind::CredentialUnavailable,
            Kind::LaunchFailed,
            Kind::ExplicitRecoveryRequired,
            Kind::StopFailed,
        ] {
            assert!(!StructuredProviderRuntimeErrorV1::new(kind, "unknown").retains_source());
        }
    }
}
